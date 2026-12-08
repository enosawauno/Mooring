//! 探针：在 TCP 上完成一次 SMB2 协商，只问「服务在不在答」。
//!
//! 为什么不是 `net use \\host\share`：Windows 上没有只读的「建一次短会话」，那条命令会真的
//! 建连接，而**同一个共享的连接对象与用户的盘符是同一个**——删它可能连带删掉用户的盘符。
//!
//! 为什么不是「连一下 445 端口」：实测把 SMB 服务停掉之后端口仍在监听，连接照样成功。
//! 那次实验证明的是「门开着」，而协商能证明「屋里有人」——服务停了，握手不会有回应。
//!
//! 为什么自带超时：Windows 客户端的保活超时约七十秒，等它等于把巡检拖死（见靶场记录）。
//! 这里的超时落在 TCP 的读写上，到点直接返回，没有子进程要回收。
//!
//! **答不出的两件事**：共享还在不在、凭据对不对。协商发生在认证之前，这两件事只能由
//! 挂载动作回答，所以 Windows 端不会产生「认证被拒」这种探针结论。

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use mooring_core::ProbeOutcome;

/// SMB 直接跑在 445 上。
const PORT: u16 = 445;

/// 协议头第一段：`\xFESMB`。
const SMB2_MAGIC: [u8; 4] = [0xFE, b'S', b'M', b'B'];

/// SMB1 的协议头首字节。收到它就是「服务器只会说更老的话」，不是我们要的连接。
const SMB1_MAGIC_FIRST: u8 = 0xFF;

/// 协商请求的方言：2.0.2 / 2.1 / 3.0 / 3.0.2。
///
/// 不含 3.1.1：那个方言要求附带一串协商上下文，回退到更老的方言已经足够回答「服务在不在」，
/// 没必要为此把请求体写复杂、多一处出错的地方。
const DIALECTS: [u16; 4] = [0x0202, 0x0210, 0x0300, 0x0302];

/// 探一次。
///
/// `timeout` 是整次探测的上限：解析地址、建连、写请求、读响应共用它。
pub fn probe(host: &str, timeout: Duration) -> ProbeOutcome {
    let deadline = Instant::now() + timeout;
    // 首尾空白会让解析直接失败，而失败在这里的表现是「主机不在」——一个配错的空格
    // 会让整台机器永远显示断开，且没有任何线索。宁可在这里吃掉它。
    let host = host.trim();

    // 解析失败与解不上地址在判定上是同一件事：没答。域名解析本身没有超时参数，
    // 这是这条路径唯一不受 `timeout` 约束的地方，写在这里而不是假装它不存在。
    let addr = match (host, PORT).to_socket_addrs().ok().and_then(|mut it| it.next()) {
        Some(addr) => addr,
        None => return ProbeOutcome::HostDown,
    };

    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(stream) => stream,
        Err(_) => return ProbeOutcome::HostDown,
    };

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return ProbeOutcome::Hung;
    }
    let _ = stream.set_read_timeout(Some(remaining));
    let _ = stream.set_write_timeout(Some(remaining));

    if stream.write_all(&framed(&negotiate_request())).is_err() {
        return ProbeOutcome::HostDown;
    }

    match read_message(&mut stream) {
        Ok(payload) => classify(&payload),
        Err(ReadError::Timeout) => ProbeOutcome::Hung,
        Err(ReadError::Broken) => ProbeOutcome::HostDown,
    }
}

enum ReadError {
    /// 到点还没把话说完：连上了但对面没答完，与「没答」不同。
    Timeout,
    /// 对面断开、只吐了半截，或长度字段离谱。
    Broken,
}

/// 读一条消息，并去掉传输层会话头。
///
/// 抓到的真实客户端在 SMB2 报文前面还带 4 字节会话头（`00` + 3 字节大端长度）。
/// 本机 macOS、对端 Windows 与两台群晖都只吃这种写法：去掉这 4 字节直接发 SMB2 头，
/// 三台全部重置连接——所以这里既按会话头发，也按会话头读，同时容忍对面不带。
fn read_message(stream: &mut TcpStream) -> Result<Vec<u8>, ReadError> {
    let mut first = [0u8; 4];
    stream.read_exact(&mut first).map_err(to_read_error)?;

    if first[0] == 0 {
        let len = u32::from_be_bytes([0, first[1], first[2], first[3]]) as usize;
        if len < 64 || len > 1 << 20 {
            return Err(ReadError::Broken);
        }
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).map_err(to_read_error)?;
        return Ok(payload);
    }

    // 没带会话头：这 4 字节已经是 SMB2 协议头，补齐剩下的。
    let mut payload = vec![0u8; 64];
    payload[..4].copy_from_slice(&first);
    stream.read_exact(&mut payload[4..]).map_err(to_read_error)?;
    Ok(payload)
}

fn to_read_error(err: std::io::Error) -> ReadError {
    match err.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => ReadError::Timeout,
        _ => ReadError::Broken,
    }
}

/// 把响应头翻译成结论。
///
/// 只看协议头：`Status` 为 0 说明服务器接受了这次协商。方言被拒、需要更老的协议、
/// 报文不成形，都在这里归为「没形成会话」——与「主机不在」同一个桶，
/// 因为对上层来说两者都是「这条连接建不起来」。
pub fn classify(header: &[u8]) -> ProbeOutcome {
    if header.len() < 64 {
        return ProbeOutcome::HostDown;
    }
    if header[0] == SMB1_MAGIC_FIRST {
        // 只会说 SMB1 的服务器：握手对不上，建不起我们要的连接。
        return ProbeOutcome::HostDown;
    }
    if header[..4] != SMB2_MAGIC {
        return ProbeOutcome::HostDown;
    }
    // Status 在偏移 8，命令在偏移 12（都要小端读）。
    let status = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let command = u16::from_le_bytes([header[12], header[13]]);
    if command != 0 {
        // 我们要的是协商响应。回的不是协商，说明对面在按别的节奏说话。
        return ProbeOutcome::HostDown;
    }
    if status == 0 {
        ProbeOutcome::Ok
    } else {
        ProbeOutcome::HostDown
    }
}

/// 给 SMB2 报文套上 4 字节会话头：`0x00` + 3 字节大端长度。
///
/// 这不是可选的装饰。实测把裸 SMB2 报文直接写进连接，本机 macOS、对端 Windows 与两台
/// 群晖全部立刻重置连接；套上这 4 字节之后三台都正常回应。抓真实客户端的字节才看到这一层。
pub fn framed(payload: &[u8]) -> Vec<u8> {
    let len = payload.len() as u32;
    let mut out = Vec::with_capacity(payload.len() + 4);
    out.push(0);
    out.extend_from_slice(&len.to_be_bytes()[1..]);
    out.extend_from_slice(payload);
    out
}

/// 一次 SMB2 NEGOTIATE 请求：64 字节头 + 36 字节请求体 + 方言表。
pub fn negotiate_request() -> Vec<u8> {
    let mut packet = Vec::with_capacity(64 + 36 + DIALECTS.len() * 2);

    // ── 头（64 字节）────────────────────────────────────────────
    packet.extend_from_slice(&SMB2_MAGIC);
    packet.extend_from_slice(&64u16.to_le_bytes()); // StructureSize 固定 64
    packet.extend_from_slice(&0u16.to_le_bytes()); // CreditCharge
    // 请求里这 4 字节是 ChannelSequence + Reserved，响应里是 Status。整段占 4 字节。
    packet.extend_from_slice(&0u32.to_le_bytes());
    packet.extend_from_slice(&0u16.to_le_bytes()); // Command：NEGOTIATE = 0
    packet.extend_from_slice(&1u16.to_le_bytes()); // CreditRequest
    packet.extend_from_slice(&0u32.to_le_bytes()); // Flags
    packet.extend_from_slice(&0u32.to_le_bytes()); // NextCommand
    packet.extend_from_slice(&0u64.to_le_bytes()); // MessageId
    packet.extend_from_slice(&0u32.to_le_bytes()); // Reserved（同步消息里是 ProcessId）
    packet.extend_from_slice(&0u32.to_le_bytes()); // TreeId
    packet.extend_from_slice(&0u64.to_le_bytes()); // SessionId
    packet.extend_from_slice(&[0u8; 16]); // Signature：未签名时全 0

    // ── 请求体 ─────────────────────────────────────────────────
    packet.extend_from_slice(&36u16.to_le_bytes()); // StructureSize 固定 36
    packet.extend_from_slice(&(DIALECTS.len() as u16).to_le_bytes());
    packet.extend_from_slice(&1u16.to_le_bytes()); // SecurityMode：允许签名
    packet.extend_from_slice(&0u16.to_le_bytes()); // Reserved
    packet.extend_from_slice(&0u32.to_le_bytes()); // Capabilities
    packet.extend_from_slice(&[0u8; 16]); // ClientGuid：探针不需要身份，留空
    packet.extend_from_slice(&0u64.to_le_bytes()); // ClientStartTime
    for dialect in DIALECTS {
        packet.extend_from_slice(&dialect.to_le_bytes());
    }

    packet
}
