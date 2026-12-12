//! 盘符连接：建、查、断。
//!
//! 只碰当前用户会话里的网络连接表，三条边界决定了下面每个分支：
//!
//! 建连接时 `dwFlags` 传 0，即**不写注册表**，所以卸载时不可能删掉用户自己攒下的记住项；
//! 断连同样永远不传「更新配置」，最坏情况是断开一条活连接，下次访问或登录会自己连回来。
//! 盘符上已经有东西就不动它——本地卷、别人的映射、还留着记住项的，都算「这里不是空的」。
//!
//! 超时靠线程而不是 API：`WNetAddConnection2` 没有超时参数，也无法取消。到点先返回，
//! 线程留在原地自己收场。挂载到底成没成由上层重新读连接表判断，这一层不猜。

use std::path::Path;
use std::time::Duration;

use mooring_core::{MountEntry, MountOutcome, UnmountOutcome};

// ── 返回码 ────────────────────────────────────────────────────────────
//
// 这几个码的含义靠实测确认过：同一个盘符上已有「别的远端」，返回的是 85 而不是文档里
// 说的「已有分配」；而只有**记住项**指向别的远端时才是 1202。两者都算占位，分开记
// 只是为了让日志说得清是哪种占位。

/// 这条本地名字没有任何连接，也没有记住项。
pub const NOT_CONNECTED: u32 = 2250;
/// 有记住项，但当前没连着。缓冲区里仍然带着远端路径。
pub const CONNECTION_UNAVAIL: u32 = 1201;
/// 本地设备名已被占用（活连接、本地卷都走这个）。
pub const ALREADY_ASSIGNED: u32 = 85;
/// 本地设备名有记住的连接，但指向的是**另一个**网络资源。
pub const DEVICE_ALREADY_REMEMBERED: u32 = 1202;
/// 用户名或密码不对。
pub const LOGON_FAILURE: u32 = 1326;
/// 服务器不接受这套密码。`WNetAddConnection2` 对非域共享常给这个码，
/// 而不是 1326——实测对 macOS 的 SMB 共享用错密码返回的就是 86。
pub const INVALID_PASSWORD: u32 = 86;
/// 账户受限（时段、登录类型、空密码策略）。
pub const ACCOUNT_RESTRICTION: u32 = 1327;
/// 同一个服务器上已用另一套身份连过，Windows 不允许并存。
pub const SESSION_CREDENTIAL_CONFLICT: u32 = 1219;

/// 盘符当前的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Occupancy {
    /// 空的，可以挂。
    Free,
    /// 本地卷或别的设备占着这个字母。
    LocalVolume,
    /// 已经连着某个远端。
    Connected(String),
    /// 只剩记住项，当前没连着。
    Remembered(String),
}

/// 从挂载点取盘符。
///
/// 只认带冒号的形式：`F:`、`F:\`、`F:/`。不带冒号的路径在 Windows 上可能是相对目录，
/// 当成盘符去操作就是往错的字母上挂东西，宁可判成「这不是盘符」。
pub fn letter_of(mountpoint: &Path) -> Option<char> {
    let text = mountpoint.to_str()?.trim();
    let mut chars = text.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() || chars.next()? != ':' {
        return None;
    }
    // 冒号后面只允许空、或是光秃秃一个分隔符：再往下的东西是盘符里的路径，不是盘符。
    match chars.next() {
        None => Some(first.to_ascii_uppercase()),
        Some('\\') | Some('/') if chars.next().is_none() => Some(first.to_ascii_uppercase()),
        Some(_) => None,
    }
}

/// 拼 UNC 路径。主机或共享名为空时返回 `None`。
///
/// 两端都去空白：从命令行或配置文件传进来的值经常带尾随空格，而带空格的路径不会报
/// 「格式错」，只会变成一台不存在的主机，最终表现为服务器不在——查错会查到完全错的方向。
pub fn unc(host: &str, share: &str) -> Option<String> {
    let host = host.trim();
    let share = share.trim().trim_matches(['\\', '/']);
    if host.is_empty() || share.is_empty() {
        return None;
    }
    Some(format!("\\\\{host}\\{share}"))
}

/// 两个 UNC 是否指同一个共享。
///
/// 比较前统一去掉尾随反斜杠并折叠大小写：UNC 名字本身不区分大小写，而 `\\host\share`
/// 与 `\\host\share\` 是同一件事。主机名别名（IP 与机器名）**不**做等价处理——
/// 那需要解析，解析不到时会给出错误的「不同」，不如老实按字面比。
pub fn same_remote(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches(['\\', '/']).to_ascii_lowercase();
    norm(a) == norm(b)
}

/// 两个服务器名是不是同一台。
///
/// 客户端按名字建会话和映射：`192.0.2.10` 与反查出来的 `NAS-59F` 是两条
/// 独立条目。判断「盘符上这条是不是我们自己挂的」必须把两个名字认成同一台，否则
/// 同一条连接换个写法就被判成别人占的，每次启动都停在「挂载点非空」。
///
/// 反查由调用方做一次传进来：这里只做纯比较，不碰网络，测试才不依赖 DNS。
pub fn same_server(server: &str, host: &str, alias: Option<&str>) -> bool {
    let server = server.trim();
    let host = host.trim();
    server.eq_ignore_ascii_case(host)
        || alias.map_or(false, |name| server.eq_ignore_ascii_case(name.trim()))
}

/// 盘符上这条远端是不是「同一台服务器上的同一个共享」，允许服务器用另一个名字。
pub fn same_remote_for(remote: &str, host: &str, share: &str, alias: Option<&str>) -> bool {
    let Some((server, mounted)) = crate::sessions::split_remote(remote) else {
        return false;
    };
    mounted.eq_ignore_ascii_case(share.trim()) && same_server(&server, host, alias)
}

/// 与 [`plan_mount`] 相同，但把服务器别名算进「同一条」。
pub fn plan_mount_for(
    occ: &Occupancy,
    host: &str,
    share: &str,
    alias: Option<&str>,
) -> Option<MountOutcome> {
    let ours = |remote: &str| same_remote_for(remote, host, share, alias);
    match occ {
        Occupancy::Free => None,
        Occupancy::LocalVolume => Some(MountOutcome::MountpointDirty),
        // 已是目标状态。上层挂完必须再探一次，这里不假装验证过。
        Occupancy::Connected(remote) => Some(if ours(remote) {
            MountOutcome::Ok
        } else {
            MountOutcome::MountpointDirty
        }),
        // 只剩记住项时可以直接重连，不必先删记住项，也就用不着写注册表。
        Occupancy::Remembered(remote) => {
            if ours(remote) {
                None
            } else {
                Some(MountOutcome::MountpointDirty)
            }
        }
    }
}

/// 判定盘符被什么占着。
///
/// 位图来自 `GetLogicalDrives`，只能反映「有本地设备」的字母；**记住项不占位图**，
/// 所以必须再问一次连接表，否则会把一个只剩记住项的字母当成空的。
pub fn occupancy(bits: u32, letter: char, rc: u32, remote: &str) -> Occupancy {
    match rc {
        0 => Occupancy::Connected(remote.to_string()),
        CONNECTION_UNAVAIL => Occupancy::Remembered(remote.to_string()),
        _ if bit_taken(bits, letter) => Occupancy::LocalVolume,
        _ => Occupancy::Free,
    }
}

/// 位图里这一位是否为 1。`GetLogicalDrives` 最低位是 A。
pub fn bit_taken(bits: u32, letter: char) -> bool {
    let lower = letter.to_ascii_uppercase();
    if !lower.is_ascii_uppercase() {
        return false;
    }
    bits & (1u32 << (lower as u32 - 'A' as u32)) != 0
}

/// 挂载前先看要不要真的调 API。
///
/// 返回 `Some` 表示已经有结论，不必再问系统；返回 `None` 表示可以试着建连接。
/// 只有「空的」和「只剩同一条远端的记住项」两种可以往下走——后者实测能直接重连成功，
/// 不需要先删记住项，也就不用去写用户的注册表。
pub fn plan_mount(occ: &Occupancy, expected: &str) -> Option<MountOutcome> {
    match occ {
        Occupancy::Free => None,
        Occupancy::LocalVolume => Some(MountOutcome::MountpointDirty),
        // 已是目标状态。上层挂完必须再探一次，这里不假装验证过。
        Occupancy::Connected(remote) => Some(if same_remote(remote, expected) {
            MountOutcome::Ok
        } else {
            MountOutcome::MountpointDirty
        }),
        // 只剩记住项时可以直接重连，不必先删记住项，也就用不着写注册表。
        Occupancy::Remembered(remote) => {
            if same_remote(remote, expected) {
                None
            } else {
                Some(MountOutcome::MountpointDirty)
            }
        }
    }
}

/// 建连接的返回码翻译成结论。
///
/// 「拒绝访问」不算认证失败：共享权限、NTFS 权限、账户被策略拦住都会给同一个码，
/// 判成密码错会让目标停下等用户改一个本来正确的密码，而问题在别处。
///
/// 但 86 必须算认证失败：它专指「这套密码服务器不接受」，和 1326 是同一件事的两种
/// 说法。漏了它，一个填错的密码会被当成普通失败一路重试，界面上只说「错误码 86」，
/// 既不停手也不告诉人去改密码。
pub fn classify_connect(rc: u32) -> MountOutcome {
    match rc {
        0 => MountOutcome::Ok,
        ALREADY_ASSIGNED | DEVICE_ALREADY_REMEMBERED => MountOutcome::MountpointDirty,
        // 服务器上已有一套别的凭据，客户端拒绝再开一套。这不是密码错。
        SESSION_CREDENTIAL_CONFLICT => MountOutcome::CredentialConflict,
        LOGON_FAILURE | ACCOUNT_RESTRICTION | INVALID_PASSWORD => MountOutcome::AuthRejected,
        // 其余一律带上系统原文：界面能给的唯一排查线索就是这个码与这句话。
        _ => MountOutcome::Other(describe_connect_error(rc)),
    }
}

/// 把 Win32 错误码翻成「码 + 系统原文」。
///
/// 码本身一定要留：系统消息随语言变化，而排障时两边说的常常是同一个码。
fn describe_connect_error(code: u32) -> String {
    let text = sys::error_text(code);
    if text.is_empty() {
        format!("连接失败：错误码 {code}")
    } else {
        format!("连接失败：错误码 {code}（{text}）")
    }
}

/// 断连的返回码翻译成结论。
///
/// 「本来就没连着」算达成目标，不算失败：目标是「这里不再有挂载」，不是「系统返回 0」。
pub fn classify_cancel(rc: u32) -> UnmountOutcome {
    match rc {
        0 => UnmountOutcome::Ok,
        NOT_CONNECTED | CONNECTION_UNAVAIL => UnmountOutcome::AlreadyGone,
        _ => UnmountOutcome::Failed,
    }
}

/// 按位图与已有映射分成「空着的」和「占着的」两组。
///
/// 两路合起来才是完整的占用集合：位图漏掉只剩记住项的网络映射，连接表漏掉本地卷。
pub fn split_letters(bits: u32, mapped: &[char]) -> (Vec<char>, Vec<char>) {
    let mut free = Vec::new();
    let mut busy = Vec::new();
    for byte in b'A'..=b'Z' {
        let letter = byte as char;
        if bit_taken(bits, letter) || mapped.iter().any(|m| m.eq_ignore_ascii_case(&letter)) {
            busy.push(letter);
        } else {
            free.push(letter);
        }
    }
    (free, busy)
}

/// 只留下确实连着的条目。
///
/// `Get-SmbMapping` 会把只剩记住项的映射也列出来，状态词是 `Unavailable`。直接当成
/// 「还挂着」会得出「六个共享都好好的」这种结论，而它们一个都打不开；反过来把它们
/// 丢掉最坏也只是多挂一次，而挂载会自己认出「已经是目标状态」。
pub fn retain_connected(
    entries: Vec<MountEntry>,
    connected: impl Fn(&Path) -> bool,
) -> Vec<MountEntry> {
    entries
        .into_iter()
        .filter(|entry| connected(&entry.mountpoint))
        .collect()
}

/// 把一次调用放到线程里，最多等 `timeout`。
///
/// 等不到就先返回：调用不可取消，线程会继续跑完。这不是泄漏——平台 API 没有取消接口，
/// 掐断线程只会让连接表停在一个谁都不知道的状态。迟到的结果由上层重新读表来纠正。
/// 这台服务器的另一个名字（反查机器名）。
///
/// 客户端的凭据表按**名字**建条目：用 IP 连和用机器名连是两条独立会话。占用者往往只占了
/// 其中一条（多半是自己或别的程序随手输的 IP），换另一条名字就能用配置里的账号挂上，
/// 不必让用户改配置——凭据仍按原主机取，密码不用重输。
pub fn reverse_name(host: &str) -> Option<String> {
    #[cfg(windows)]
    {
        sys_alias::reverse(host)
    }
    #[cfg(not(windows))]
    {
        let _ = host;
        None
    }
}

#[cfg(windows)]
mod sys_alias {
    use std::net::Ipv4Addr;

    /// `sockaddr_in`：族、端口、地址、未用。
    #[repr(C)]
    struct SockAddrIn {
        family: u16,
        port: u16,
        addr: [u8; 4],
        zero: [u8; 8],
    }

    const AF_INET: u16 = 2;
    /// `NI_NAMEREQD`：反查不到名字就报错，不要退回点分地址。
    const NI_NAMEREQD: i32 = 0x4;

    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAStartup(version: u16, data: *mut u8) -> i32;
        fn WSACleanup() -> i32;
        fn GetNameInfoW(
            sa: *const SockAddrIn,
            len: i32,
            host: *mut u16,
            host_len: u32,
            service: *mut u16,
            service_len: u32,
            flags: i32,
        ) -> i32;
    }

    pub fn reverse(host: &str) -> Option<String> {
        let ip: Ipv4Addr = host.trim().parse().ok()?;
        // WSADATA 实际约 400 字节；给足空间，避免按版本差异写出界。
        let mut data = [0u8; 512];
        unsafe {
            if WSAStartup(0x0202, data.as_mut_ptr()) != 0 {
                return None;
            }
        }
        let sa = SockAddrIn {
            family: AF_INET,
            port: 0,
            addr: ip.octets(),
            zero: [0; 8],
        };
        let mut buf = [0u16; 256];
        let rc = unsafe {
            GetNameInfoW(
                &sa,
                std::mem::size_of::<SockAddrIn>() as i32,
                buf.as_mut_ptr(),
                buf.len() as u32,
                std::ptr::null_mut(),
                0,
                NI_NAMEREQD,
            )
        };
        unsafe {
            WSACleanup();
        }
        if rc != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..end]).trim().to_string();
        if name.is_empty() || name.eq_ignore_ascii_case(host.trim()) {
            None
        } else {
            Some(name)
        }
    }
}

/// 这个盘符上连接的远端。没有连接或只剩记住项时给 `None`。
pub fn remote_at(letter: char) -> Option<String> {
    let (rc, remote) = sys::get_connection(letter);
    if rc != 0 || remote.trim().is_empty() {
        None
    } else {
        Some(remote)
    }
}

/// 让资源管理器按真实的挂载状态刷新这个盘符。
pub fn notify_shell(letter: char, added: bool) {
    sys::notify_shell(letter, added);
}

/// 盘符上的远端是不是**同一台服务器的另一个共享**。
///
/// 只认这一种：改了共享名（`Test` → `personal_folder`）之后，盘符上还留着旧共享的连接。
/// 别的服务器的共享可能是人自己挂的，不能替人拆，所以那种情况一律不接管。
pub fn same_host_other_share(
    remote: &str,
    host: &str,
    share: &str,
    alias: Option<&str>,
) -> bool {
    let Some((server, mounted)) = crate::sessions::split_remote(remote) else {
        return false;
    };
    if !same_server(&server, host, alias) {
        return false;
    }
    !mounted.eq_ignore_ascii_case(share.trim())
}

pub(crate) fn within<T: Send + 'static>(
    timeout: Duration,
    task: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(task());
    });
    rx.recv_timeout(timeout).ok()
}

/// 这个盘符上是不是已经有东西。
pub fn is_taken(letter: char) -> bool {
    let (rc, _) = sys::get_connection(letter);
    rc != NOT_CONNECTED || bit_taken(sys::logical_drives(), letter)
}

/// 这个盘符是不是连着。
pub fn is_connected(mountpoint: &Path) -> bool {
    match letter_of(mountpoint) {
        Some(letter) => sys::get_connection(letter).0 == 0,
        // 不是盘符的本地路径在 Windows 上不该出现在 SMB 映射表里，出现也验不了。
        None => false,
    }
}

/// 当前空着的盘符。
///
/// 只是给诊断与配置建议用的参考，**不能**当成挂载的前置判据：从看到这一眼到真正建连接
/// 之间，别的程序完全可能把字母占走。真正的判据是建连接那一刻的返回码。
pub fn free_letters() -> Vec<char> {
    let bits = sys::logical_drives();
    let mapped: Vec<char> = (b'A'..=b'Z')
        .map(|b| b as char)
        .filter(|&c| sys::get_connection(c).0 != NOT_CONNECTED)
        .collect();
    split_letters(bits, &mapped).0
}

/// 在指定盘符上建连接。
pub fn mount_at(
    letter: char,
    host: &str,
    share: &str,
    creds: Option<(String, String)>,
    timeout: Duration,
) -> MountOutcome {
    let alias = reverse_name(host);

    let (rc, remote) = sys::get_connection(letter);
    let occ = occupancy(sys::logical_drives(), letter, rc, &remote);
    if let Some(outcome) = plan_mount_for(&occ, host, share, alias.as_deref()) {
        return outcome;
    }

    // 先把身份铺好，再挂共享：共享这一步不带凭据，只能复用刚建的那条会话。
    let name = match crate::session::ensure(host, share, creds.as_ref(), timeout) {
        Ok(name) => name,
        Err(outcome) => return outcome,
    };
    let Some(want) = unc(&name, share) else {
        return MountOutcome::Other(format!("共享路径拼不出来：{name}/{share}"));
    };

    let target = want.clone();
    match within(timeout, move || sys::add_connection(letter, &target, None)) {
        // 到点没回来：连接建没建成不知道，当成失败让上层去读表。单独记成超时，
        // 日志里才分得清是服务器不回还是别的错。
        None => MountOutcome::Timeout,
        Some(code) => {
            // 预检与建连接之间可能被别人抢走，85 就是那一刻的样子。
            // 抢到的若是同一台的另一个名字，也算已经到位。
            let landed = sys::get_connection(letter).1;
            if code == ALREADY_ASSIGNED
                && (same_remote(&landed, &want)
                    || same_remote_for(&landed, host, share, alias.as_deref()))
            {
                return MountOutcome::Ok;
            }
            let outcome = classify_connect(code);
            if !matches!(outcome, MountOutcome::Ok) {
                eprintln!("挂载 {letter}: 失败，WNetAddConnection2 返回 {code}（{outcome:?}）");
            }
            outcome
        }
    }
}

/// 不带盘符地建一条会话（远端给 `\\server\share`）。
///
/// 之后挂共享时不再传凭据：客户端只有一个身份可复用，也就不会拿两套凭据对象比出 1219。
pub(crate) fn open_session(remote: &str, creds: Option<(String, String)>) -> u32 {
    let pair = creds
        .as_ref()
        .map(|(user, secret)| (user.as_str(), secret.as_str()));
    sys::add_session(remote, pair)
}

/// 断掉指定盘符上的连接。
///
/// 只剩记住项的一律不动：那不是挂载，删它等于替用户放弃一个他攒下的盘符。
/// 断开活连接时也不更新注册表，所以哪怕断错了，用户下次访问就回来了。
pub fn unmount_at(letter: char, timeout: Duration) -> UnmountOutcome {
    match sys::get_connection(letter).0 {
        NOT_CONNECTED | CONNECTION_UNAVAIL => UnmountOutcome::AlreadyGone,
        _ => match within(timeout, move || sys::cancel_connection(letter)) {
            None => UnmountOutcome::Timeout,
            // 卸载不发通知：紧跟着的挂载会发「盘符出现」，两条挨太近会被外壳合并掉，
            // 反而让新名字不显示。盘符消失本身外壳自己会处理。
            Some(rc) => classify_cancel(rc),
        },
    }
}

#[cfg(windows)]
mod sys {

    /// `NETRESOURCEW`：四个 DWORD 后跟四个指针，没有额外的对齐要求。
    #[repr(C)]
    struct NetResourceW {
        scope: u32,
        kind: u32,
        display_type: u32,
        usage: u32,
        local: *const u16,
        remote: *const u16,
        comment: *const u16,
        provider: *const u16,
    }

    // 结构体与系统头文件对不上时，越界的字段会被当成指针解引用。
    const _: () = assert!(
        std::mem::size_of::<NetResourceW>() == 16 + 4 * std::mem::size_of::<*const u16>()
    );

    const RESOURCETYPE_DISK: u32 = 1;
    /// 建连接时用的标志：0 表示不写注册表，重启后不自动重连。
    const NO_PERSIST: u32 = 0;
    /// 断连时用的标志：0 表示不动注册表里的记住项。
    const KEEP_PROFILE: u32 = 0;
    const FORCE: i32 = 1;

    #[link(name = "mpr")]
    extern "system" {
        fn WNetAddConnection2W(
            resource: *const NetResourceW,
            password: *const u16,
            user: *const u16,
            flags: u32,
        ) -> u32;
        fn WNetGetConnectionW(local: *const u16, remote: *mut u16, len: *mut u32) -> u32;
        fn WNetCancelConnection2W(name: *const u16, flags: u32, force: i32) -> u32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalDrives() -> u32;
        fn FormatMessageW(
            flags: u32,
            source: *const core::ffi::c_void,
            message_id: u32,
            language_id: u32,
            buffer: *mut u16,
            size: u32,
            arguments: *const *const i8,
        ) -> u32;
    }

    /// 系统错误码的原文。取不到就给空串，调用方自己退化成「只说码」。
    pub fn error_text(code: u32) -> String {
        const FORMAT_MESSAGE_FROM_SYSTEM: u32 = 0x0000_1000;
        const FORMAT_MESSAGE_IGNORE_INSERTS: u32 = 0x0000_0200;
        let mut buf = [0u16; 512];
        let len = unsafe {
            FormatMessageW(
                FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
                core::ptr::null(),
                code,
                0,
                buf.as_mut_ptr(),
                buf.len() as u32,
                core::ptr::null(),
            )
        };
        if len == 0 {
            return String::new();
        }
        let text = from_wide(&buf[..len as usize]);
        // 系统消息结尾常带换行与句点，进时间线会被打成两行。
        text.trim().trim_end_matches('。').trim().to_string()
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn from_wide(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(
            event: i32,
            flags: u32,
            item1: *const core::ffi::c_void,
            item2: *const core::ffi::c_void,
        );
    }

    /// 告诉资源管理器这个盘符出现了 / 消失了。
    ///
    /// 换共享时只挂新连接不够：外壳手里那份「盘符 → 显示名」还留着旧的，必须**先**让它
    /// 看到盘符消失、**再**看到出现，名字才会换成新的。事件与顺序都不能省。
    pub fn notify_shell(letter: char, added: bool) {
        const SHCNE_DRIVEREMOVED: i32 = 0x0000_0080;
        const SHCNE_DRIVEADD: i32 = 0x0000_0100;
        const SHCNF_PATHW: u32 = 0x0005;
        /// 立刻投出去，不等调用方返回。
        const SHCNF_FLUSHNOWAIT: u32 = 0x1000;
        let mut path: Vec<u16> = format!("{}:\\", letter).encode_utf16().collect();
        path.push(0);
        path.push(0);
        let event = if added {
            SHCNE_DRIVEADD
        } else {
            SHCNE_DRIVEREMOVED
        };
        unsafe {
            SHChangeNotify(
                event,
                SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                path.as_ptr() as *const core::ffi::c_void,
                core::ptr::null(),
            );
        }
    }

    pub fn logical_drives() -> u32 {
        unsafe { GetLogicalDrives() }
    }

    /// 问连接表。返回码非 0 时缓冲区也可能有远端路径：只剩记住项时就是这个样子。
    pub fn get_connection(letter: char) -> (u32, String) {
        let name = wide(&format!("{}:", letter));
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let rc = unsafe { WNetGetConnectionW(name.as_ptr(), buf.as_mut_ptr(), &mut len) };
        (rc, from_wide(&buf))
    }

    /// 建连接。
    ///
    /// 给了凭据就用它，没给就传空、交给系统用当前身份的凭据。密码走 `WNetAddConnection2W`
    /// 的入参，**不经过命令行**——拼进 argv 会把它写进 `ps` 与进程审计日志。
    ///
    /// 不带交互标志：需要凭据时由系统直接拒绝，不会弹出账号密码对话框把调用挂在那里。
    pub fn add_connection(letter: char, remote: &str, creds: Option<(&str, &str)>) -> u32 {
        let local = wide(&format!("{}:", letter));
        add_resource(Some(&local), remote, creds)
    }

    /// 建一条不带盘符的会话。`local` 传空，连接表里仍能看到它（远端路径做句柄）。
    pub fn add_session(remote: &str, creds: Option<(&str, &str)>) -> u32 {
        add_resource(None, remote, creds)
    }

    fn add_resource(local: Option<&Vec<u16>>, remote: &str, creds: Option<(&str, &str)>) -> u32 {
        let target = wide(remote);
        let user = creds.map(|(name, _)| wide(name));
        let pass = creds.map(|(_, secret)| wide(secret));
        let resource = NetResourceW {
            scope: 0,
            kind: RESOURCETYPE_DISK,
            display_type: 0,
            usage: 0,
            local: local.map_or(std::ptr::null(), |name| name.as_ptr()),
            remote: target.as_ptr(),
            comment: std::ptr::null(),
            provider: std::ptr::null(),
        };
        let user_ptr = user.as_ref().map_or(std::ptr::null(), |w| w.as_ptr());
        let pass_ptr = pass.as_ref().map_or(std::ptr::null(), |w| w.as_ptr());
        unsafe { WNetAddConnection2W(&resource, pass_ptr, user_ptr, NO_PERSIST) }
    }

    pub fn cancel_connection(letter: char) -> u32 {
        let name = wide(&format!("{}:", letter));
        unsafe { WNetCancelConnection2W(name.as_ptr(), KEEP_PROFILE, FORCE) }
    }
}

#[cfg(not(windows))]
mod sys {
    use super::NOT_CONNECTED;

    /// `ERROR_NOT_SUPPORTED`：这一端没有盘符。
    const NOT_SUPPORTED: u32 = 50;

    pub fn logical_drives() -> u32 {
        0
    }

    pub fn get_connection(_letter: char) -> (u32, String) {
        (NOT_CONNECTED, String::new())
    }

    pub fn add_connection(_letter: char, _remote: &str, _creds: Option<(&str, &str)>) -> u32 {
        NOT_SUPPORTED
    }

    pub fn add_session(_remote: &str, _creds: Option<(&str, &str)>) -> u32 {
        NOT_SUPPORTED
    }

    pub fn cancel_connection(_letter: char) -> u32 {
        NOT_SUPPORTED
    }

    /// 这一端没有资源管理器要通知。
    pub fn notify_shell(_letter: char, _added: bool) {}

    /// 这一端没有 Win32 错误表，交给调用方退化成「只说码」。
    pub fn error_text(_code: u32) -> String {
        String::new()
    }
}
