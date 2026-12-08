//! 探针：请求报文对不对、响应怎么判、超时是否真的截断。
//!
//! 造假响应比连真服务器可靠：真服务器只能回答「通」，而这里要验的是「不通的几种情形
//! 分别落到哪一类」。只有一条真机用例，默认忽略，主机走环境变量。

use std::time::{Duration, Instant};

use mooring_core::ProbeOutcome;
use mooring_platform_win::negotiate::{classify, framed, negotiate_request, probe};

fn response(status: u32, command: u16) -> [u8; 64] {
    let mut header = [0u8; 64];
    header[..4].copy_from_slice(&[0xFE, b'S', b'M', b'B']);
    header[4..6].copy_from_slice(&64u16.to_le_bytes());
    header[8..12].copy_from_slice(&status.to_le_bytes());
    header[12..14].copy_from_slice(&command.to_le_bytes());
    header
}

/// 4 字节会话头：`0x00` + 3 字节大端长度。
///
/// 少了它，三台被测服务器（本机 macOS、对端 Windows、两台群晖）全部立刻重置连接。
#[test]
fn the_packet_carries_a_session_header() {
    let payload = negotiate_request();
    let packet = framed(&payload);
    assert_eq!(packet[0], 0);
    let len = u32::from_be_bytes([0, packet[1], packet[2], packet[3]]) as usize;
    assert_eq!(len, payload.len(), "长度字段要写报文的实际长度");
    assert_eq!(&packet[4..], payload.as_slice());
}

#[test]
fn the_request_is_a_well_formed_negotiate() {
    let packet = negotiate_request();
    assert_eq!(&packet[..4], &[0xFE, b'S', b'M', b'B'], "协议头必须是 \\xFESMB");
    assert_eq!(u16::from_le_bytes([packet[4], packet[5]]), 64, "头长度固定 64");
    assert_eq!(u16::from_le_bytes([packet[12], packet[13]]), 0, "命令是协商");
    // 64 字节头 + 36 字节体 + 4 个方言
    assert_eq!(packet.len(), 64 + 36 + 4 * 2);
    assert_eq!(
        u16::from_le_bytes([packet[64], packet[65]]),
        36,
        "请求体的 StructureSize 固定 36"
    );
    assert_eq!(u16::from_le_bytes([packet[66], packet[67]]), 4, "四个方言");
}

#[test]
fn a_successful_negotiation_means_the_service_answered() {
    assert_eq!(classify(&response(0, 0)), ProbeOutcome::Ok);
}

#[test]
fn a_rejected_negotiation_is_not_healthy() {
    // STATUS_NOT_SUPPORTED 之类：服务器答了，但没形成我们要的连接。
    assert_eq!(classify(&response(0xC000_00BB, 0)), ProbeOutcome::HostDown);
}

#[test]
fn an_smb1_server_is_not_a_usable_connection() {
    let mut header = response(0, 0);
    header[0] = 0xFF; // SMB1 的 `\xFFSMB`
    assert_eq!(classify(&header), ProbeOutcome::HostDown);
}

#[test]
fn nonsense_on_the_wire_is_not_healthy() {
    assert_eq!(classify(&[0u8; 64]), ProbeOutcome::HostDown);
    assert_eq!(classify(&[0u8; 16]), ProbeOutcome::HostDown, "短报文不算答");
}

#[test]
fn a_response_to_another_command_is_not_healthy() {
    // 回的不是协商（例如某个通知），说明对面没在按这次请求说话。
    assert_eq!(classify(&response(0, 4)), ProbeOutcome::HostDown);
}

#[test]
fn an_unreachable_host_fails_within_the_timeout() {
    let started = Instant::now();
    let outcome = probe("192.0.2.1", Duration::from_millis(300));
    assert_eq!(outcome, ProbeOutcome::HostDown);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "必须在给定超时附近返回，实测 {:?}",
        started.elapsed()
    );
}

/// 主机名两边的空白必须被吃掉。
///
/// 解析失败在这里的表现等同于「主机不在」，所以一个多余的空格会让整台机器永远显示断开，
/// 而且没有任何线索。实测踩过：`set VAR=value && cmd` 会把空格算进变量。
#[test]
fn surrounding_whitespace_does_not_make_a_host_unreachable() {
    let started = Instant::now();
    let outcome = probe("  192.0.2.1  ", Duration::from_millis(300));
    assert_eq!(outcome, ProbeOutcome::HostDown);
    assert!(
        started.elapsed() >= Duration::from_millis(200),
        "应当真的去连了才失败；解析失败会立刻返回，那正是这条要防的"
    );
}

/// 真机探一次。`MOORING_PROBE_HOST` 给主机名或地址。
#[ignore = "需要一台真的 SMB 主机，手动执行"]
#[test]
fn real_probe_reaches_a_live_smb_service() {
    let host = std::env::var("MOORING_PROBE_HOST").expect("需要 MOORING_PROBE_HOST");
    assert_eq!(
        probe(&host, Duration::from_secs(3)),
        ProbeOutcome::Ok,
        "健康的 SMB 服务应当答得出协商"
    );
}
