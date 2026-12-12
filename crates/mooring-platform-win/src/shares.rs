//! 列出某个账号在服务器上可见的 SMB 共享。
//!
//! 用户点出来的一次性动作，不在巡检路径上：它要用刚输入、尚未落盘的密码，所以不能走
//! `Platform::probe`。密码只进 `WNetAddConnection2W` 的入参，**不进 argv**——拼进
//! `net use \\host\share /user:... <密码>` 会让它出现在 `ps` 与进程审计日志里。
//!
//! 枚举共享必须先有一条到服务器的会话，否则 `NetShareEnum` 只会回「拒绝访问」。会话建成
//! deviceless 的 `\\host\IPC$`：不占盘符、不写注册表。用完只拆**自己建的**这一条——
//! 先查这台主机上原本有没有连接，有就不建也不拆。拆掉资源管理器正在用的会话，用户挂着的
//! 盘符会跟着断。
//!
//! 超时靠线程而不是 API：两个调用都没有取消接口。到点先返回，线程留在原地，等它自己走完
//! 并拆掉自己建的连接。若到点直接放弃而不清理，一次失败的扫描会留下一条会话，之后挂载
//! 这条共享就会撞上「同一服务器另一套凭据」而失败。

use std::time::Duration;

/// 用户点一次最多等多久。与 macOS 端同一口径，界面不用按平台改文案。
pub const SCAN_TIMEOUT: Duration = Duration::from_secs(5);

/// 扫描失败的类型。认证、冲突、权限三种必须分开：它们的处置方式完全不同。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareError {
    /// 账号或密码不对。
    AuthRejected,
    /// 这台服务器上已经有另一套凭据的会话，客户端在本地就拒了。
    Conflict,
    /// 认证过了，但没有列出共享的权限。
    Denied,
    /// 主机不可达。
    HostDown,
    Timeout,
    Other,
}

impl ShareError {
    /// 界面文案。冲突与认证失败必须分开说，否则用户会去改一个本来正确的密码。
    pub fn message(self) -> &'static str {
        match self {
            ShareError::AuthRejected => "凭据被拒，检查用户名或密码",
            ShareError::Conflict => "这台服务器上已有别的连接，先断开再扫描",
            ShareError::Denied => "账号已登录，但没有列出共享的权限",
            ShareError::HostDown => "主机不可达",
            ShareError::Timeout => "扫描超时",
            ShareError::Other => "扫描失败",
        }
    }
}

/// 拼 IPC$ 的 UNC 路径。主机名两侧的空白与反斜杠都吃掉。
pub fn ipc_path(host: &str) -> String {
    let host = host.trim().trim_matches(['\\', '/']);
    format!("\\\\{host}\\IPC$")
}

/// 这条连接是不是通往指定主机（不含主机本身要完全相等，防止 `nas.lan` 命中 `nas.lan2`）。
pub fn belongs_to(remote: &str, host: &str) -> bool {
    let remote = remote.trim().trim_start_matches(['\\', '/']);
    let host = host.trim().trim_matches(['\\', '/']);
    if host.is_empty() {
        return false;
    }
    match remote.split_once('\\') {
        Some((name, _)) => name.eq_ignore_ascii_case(host),
        None => false,
    }
}

/// 这个共享类型是否该出现在选择列表里。
///
/// 只要普通磁盘共享：打印队列与 IPC 不是用户要挂的东西；`$` 结尾的管理共享（`C$`、
/// `ADMIN$`）带 `STYPE_SPECIAL` 位，普通账号点进去也只会得到「拒绝访问」。真要用隐藏共享
/// 仍可在输入框里手敲名字。
pub fn listable(share_type: u32) -> bool {
    share_type & 0xFFFF == STYPE_DISKTREE && share_type & (STYPE_SPECIAL | STYPE_TEMPORARY) == 0
}

/// 过滤、去重、按不区分大小写排序。
pub fn visible_names(rows: &[(String, u32)]) -> Vec<String> {
    let mut names: Vec<String> = rows
        .iter()
        .filter(|(name, kind)| listable(*kind) && !name.trim().is_empty())
        .map(|(name, _)| name.trim().to_string())
        .collect();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// 枚举阶段的返回码翻译成结论。
///
/// 原本就有一条到该主机的会话时，「拒绝访问」通常不是权限不足，而是那套会话用的是
/// 另一套身份——客户端不会再开第二条。判成「没有列举权限」会把人引去查共享权限，
/// 而那正是最容易被误诊的一类失败。
pub fn classify_enumerate(rc: u32, existed: bool) -> ShareError {
    if existed && rc == ACCESS_DENIED {
        return ShareError::Conflict;
    }
    classify(rc)
}

/// 建连接与枚举共享的返回码翻译成结论。
pub fn classify(rc: u32) -> ShareError {
    match rc {
        LOGON_FAILURE | INVALID_PASSWORD | ACCOUNT_RESTRICTION => ShareError::AuthRejected,
        SESSION_CREDENTIAL_CONFLICT => ShareError::Conflict,
        ACCESS_DENIED => ShareError::Denied,
        BAD_NETPATH | BAD_NET_NAME | NETNAME_DELETED | NETWORK_UNREACHABLE | HOST_UNREACHABLE
        | REM_NOT_LIST | DUP_NAME | RPC_SERVER_UNAVAILABLE | NOT_SUPPORTED => ShareError::HostDown,
        _ => ShareError::Other,
    }
}

/// 父进程侧：扫描并返回共享名。
///
/// `timeout` 只是「用户最多等多久」，不是「调用会在那时停止」——两个 API 都没有取消接口。
/// 线程会继续跑完、拆掉自己建的连接，只是结果不再有人接收。
pub fn list(
    host: &str,
    user: &str,
    password: &str,
    timeout: Duration,
) -> Result<Vec<String>, ShareError> {
    let host = host.trim().trim_matches(['\\', '/']).to_string();
    if host.is_empty() {
        return Err(ShareError::Other);
    }
    let user = user.trim().to_string();
    let password = password.to_string();

    match within(timeout, move || scan_blocking(&host, &user, &password)) {
        None => Err(ShareError::Timeout),
        Some(result) => result,
    }
}

/// 真正干活的一轮：查旧连接 → 建会话 → 枚举 → 只拆自己建的。
fn scan_blocking(host: &str, user: &str, password: &str) -> Result<Vec<String>, ShareError> {
    let ipc = ipc_path(host);
    // `None` 表示查不出来。查不出来时既不能断定「原本没有」，也不能断定「原本有」：
    // 建会话照做（否则扫描永远失败），但不去拆——不知道是谁的会话就不动它。
    let known = sys::has_connection_to(host);
    let existed = known == Some(true);

    let mut created = false;
    let mut owned = false;
    if !existed {
        let rc = sys::add_deviceless(&ipc, user, password);
        if rc != 0 {
            return Err(classify(rc));
        }
        created = true;
        // 只有确认过「原本没有连接」，这条会话才确定是自己建的。
        owned = known == Some(false);
    }

    let result = sys::enumerate(host).map(|rows| visible_names(&rows));

    // 原本就有连接时，那条会话可能是资源管理器或别的程序建的；拆它等于替别人断线。
    if created && owned {
        sys::cancel(&ipc);
    }

    result.map_err(|rc| classify_enumerate(rc, existed))
}

/// 把一次调用放到线程里，最多等 `timeout`。
fn within<T: Send + 'static>(
    timeout: Duration,
    task: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(task());
    });
    rx.recv_timeout(timeout).ok()
}

/// 本会话里的一条网络连接：本地名（盘符，可空）、远端路径与客户端实际使用的身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub local: String,
    pub remote: String,
    /// `域\账号` 或裸账号；取不到时为空串。
    pub user: String,
}

/// 本会话里的全部连接。
///
/// 只看得见当前登录会话：换一个会话指同一台主机，这里查不到，也不该去动它。
pub fn connections() -> Option<Vec<Connection>> {
    sys::connections().map(|rows| {
        rows.into_iter()
            .map(|(local, remote, user)| Connection { local, remote, user })
            .collect()
    })
}

/// 本会话里到这台主机的连接（远端路径）。读不到返回 `None`。
pub fn connection_remotes(host: &str) -> Option<Vec<String>> {
    connections().map(|rows| {
        rows.into_iter()
            .filter(|row| belongs_to(&row.remote, host))
            .map(|row| row.remote)
            .collect()
    })
}

/// 本会话里到这台主机的连接用的账号（去重）。读不到或没有账号时给空表。
pub fn connection_users(host: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for row in connections().unwrap_or_default() {
        if !belongs_to(&row.remote, host) || row.user.trim().is_empty() {
            continue;
        }
        let user = row.user.trim().to_string();
        if !names.iter().any(|seen| seen.eq_ignore_ascii_case(&user)) {
            names.push(user);
        }
    }
    names
}

/// 取消本会话里到这台主机的全部连接，并复核确实没了。
///
/// 有盘符的按盘符取消：盘符是连接对象在本地会话里的句柄，比远端路径可靠——
/// 实测按远端路径取消会失败，连接原样留着。复核之后才返回成功；失败时带回每条的返回码，
/// 界面与诊断才有得可查，而不是一句「没断开」。
pub fn cancel_connections_to(host: &str) -> Result<(), String> {
    cancel_names(&[host.to_string()])
}

/// 同上，但这台服务器可能有两个名字（IP 与机器名），一次清干净。
///
/// 只清一个名字会留下另一条会话：下次按配置那个名字建连接时，客户端仍拿两套凭据对象
/// 去比，1219 照旧。
pub fn cancel_names(names: &[String]) -> Result<(), String> {
    let rows = connections().ok_or("读不到本会话的连接表")?;
    let rows: Vec<Connection> = rows
        .into_iter()
        .filter(|row| names.iter().any(|name| belongs_to(&row.remote, name)))
        .collect();
    if rows.is_empty() {
        return Ok(());
    }

    let mut failures = Vec::new();
    for row in &rows {
        let handle = if row.local.trim().is_empty() {
            &row.remote
        } else {
            &row.local
        };
        let rc = sys::cancel_remote(handle);
        // 「本来就没连着」与「只剩记住项」也算达成目标：要的是这里不再有连接，
        // 不是系统返回 0。把它们判成失败，会让上层放弃一次其实已经清干净的重挂。
        if rc != 0 && rc != crate::connect::NOT_CONNECTED && rc != crate::connect::CONNECTION_UNAVAIL {
            failures.push(format!("{handle}={rc}"));
        }
    }
    if !failures.is_empty() {
        return Err(failures.join(","));
    }

    // 复核。系统收走会话需要一点时间，给它几次机会，但不无限等。
    for _ in 0..5 {
        match connection_remotes_any(names) {
            Some(rest) if rest.is_empty() => return Ok(()),
            Some(_) => std::thread::sleep(Duration::from_millis(100)),
            None => return Err("复核时读不到连接表".to_string()),
        }
    }
    Err("取消后连接仍在".to_string())
}

/// 本会话里到这些名字（同一台服务器的两个写法）的连接远端。读不到返回 `None`。
pub fn connection_remotes_any(names: &[String]) -> Option<Vec<String>> {
    connections().map(|rows| {
        rows.into_iter()
            .filter(|row| names.iter().any(|name| belongs_to(&row.remote, name)))
            .map(|row| row.remote)
            .collect()
    })
}

// ── 返回码与共享类型 ──────────────────────────────────────────────────

/// `STYPE_DISKTREE`：普通磁盘共享。
const STYPE_DISKTREE: u32 = 0;
/// `STYPE_SPECIAL`：隐藏共享（`C$`、`ADMIN$`）与系统创建的临时共享都带这一位。
const STYPE_SPECIAL: u32 = 0x8000_0000;
/// `STYPE_TEMPORARY`：系统自己建的临时共享，用户不会想挂它。
const STYPE_TEMPORARY: u32 = 0x4000_0000;

const ACCESS_DENIED: u32 = 5;
const NOT_SUPPORTED: u32 = 50;
const BAD_NETPATH: u32 = 53;
const NETNAME_DELETED: u32 = 64;
const BAD_NET_NAME: u32 = 67;
const REM_NOT_LIST: u32 = 51;
const DUP_NAME: u32 = 52;
const INVALID_PASSWORD: u32 = 86;
const SESSION_CREDENTIAL_CONFLICT: u32 = 1219;
const NETWORK_UNREACHABLE: u32 = 1231;
const HOST_UNREACHABLE: u32 = 1232;
const LOGON_FAILURE: u32 = 1326;
const ACCOUNT_RESTRICTION: u32 = 1327;
const RPC_SERVER_UNAVAILABLE: u32 = 1722;
/// `ERROR_MORE_DATA`：缓冲区装不下全部条目。按需分配时不该出现，出现了就先用这一批。
const ERROR_MORE_DATA: u32 = 234;

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;

    /// `NETRESOURCEW`：四个 DWORD 后跟四个指针。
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

    /// `SHARE_INFO_1`：名字、类型、备注。
    #[repr(C)]
    struct ShareInfo1 {
        netname: *const u16,
        share_type: u32,
        remark: *const u16,
    }

    /// `USE_INFO_2`：在 1 级的基础上多出用户名与域名。
    ///
    /// 用 2 级而不是 1 级，是因为身份必须能读出来——1 级只有远端路径，
    /// 判「这条会话是谁的」还得再叫一个 PowerShell，而它在 GUI 进程里不一定答得出来。
    #[repr(C)]
    struct UseInfo2 {
        local: *const u16,
        remote: *const u16,
        password: *const u16,
        status: u32,
        asg_type: u32,
        refcount: u32,
        usecount: u32,
        username: *const u16,
        domainname: *const u16,
    }

    // 结构体与系统头文件对不上时，越界的字段会被当成指针解引用。
    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(std::mem::size_of::<ShareInfo1>() == 24);
    #[cfg(target_pointer_width = "32")]
    const _: () = assert!(std::mem::size_of::<ShareInfo1>() == 12);
    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(std::mem::size_of::<UseInfo2>() == 56);
    #[cfg(target_pointer_width = "32")]
    const _: () = assert!(std::mem::size_of::<UseInfo2>() == 36);

    const RESOURCETYPE_DISK: u32 = 1;
    /// 建连接时不用本地名，也不写注册表：这条会话只活到 `cancel` 为止。
    const NO_LOCAL_NAME: *const u16 = std::ptr::null();
    const NO_PERSIST: u32 = 0;
    /// 拆连接时不动注册表里的记住项。
    const KEEP_PROFILE: u32 = 0;
    const FORCE: i32 = 1;
    const MAX_PREFERRED_LENGTH: u32 = 0xFFFF_FFFF;
    const LEVEL_1: u32 = 1;
    /// `USE_INFO_2` 的级别：多带用户名与域名。
    const LEVEL_2: u32 = 2;

    #[link(name = "mpr")]
    extern "system" {
        fn WNetAddConnection2W(
            resource: *const NetResourceW,
            password: *const u16,
            user: *const u16,
            flags: u32,
        ) -> u32;
        fn WNetCancelConnection2W(name: *const u16, flags: u32, force: i32) -> u32;
    }

    #[link(name = "netapi32")]
    extern "system" {
        fn NetShareEnum(
            server: *const u16,
            level: u32,
            buffer: *mut *mut u8,
            max_length: u32,
            read: *mut u32,
            total: *mut u32,
            resume: *mut u32,
        ) -> u32;
        fn NetUseEnum(
            server: *const u16,
            level: u32,
            buffer: *mut *mut u8,
            max_length: u32,
            read: *mut u32,
            total: *mut u32,
            resume: *mut u32,
        ) -> u32;
        fn NetApiBufferFree(buffer: *mut c_void) -> u32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn from_wide_ptr(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        // 上限只是防一个坏指针把进程读穿；正常名字远短于它。
        while len < 32_768 && unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
    }

    /// 当前登录会话里的连接：远端路径与登录身份。
    ///
    /// 返回 `None` 表示查不出来。把「不知道」当成「没有」，会去拆一条可能是别人的会话。
    pub fn connections() -> Option<Vec<(String, String, String)>> {
        let mut buffer: *mut u8 = std::ptr::null_mut();
        let mut read = 0u32;
        let mut total = 0u32;
        let mut resume = 0u32;
        let rc = unsafe {
            NetUseEnum(
                std::ptr::null(),
                LEVEL_2,
                &mut buffer,
                MAX_PREFERRED_LENGTH,
                &mut read,
                &mut total,
                &mut resume,
            )
        };
        if rc != 0 && rc != super::ERROR_MORE_DATA {
            if !buffer.is_null() {
                unsafe {
                    NetApiBufferFree(buffer as *mut c_void);
                }
            }
            return None;
        }
        if buffer.is_null() {
            return Some(Vec::new());
        }

        let mut rows_out = Vec::with_capacity(read as usize);
        if read > 0 {
            let rows =
                unsafe { std::slice::from_raw_parts(buffer as *const UseInfo2, read as usize) };
            for row in rows {
                let user = from_wide_ptr(row.username);
                let domain = from_wide_ptr(row.domainname);
                let user = match (domain.trim().is_empty(), user.trim().is_empty()) {
                    (true, _) => user,
                    (false, true) => domain,
                    (false, false) => format!("{domain}\\{user}"),
                };
                rows_out.push((
                    from_wide_ptr(row.local),
                    from_wide_ptr(row.remote),
                    user,
                ));
            }
        }
        unsafe {
            NetApiBufferFree(buffer as *mut c_void);
        }
        Some(rows_out)
    }

    /// 这台主机上有没有已建立的连接（含 deviceless 的 IPC$）。
    pub fn has_connection_to(host: &str) -> Option<bool> {
        connections().map(|rows| {
            rows.iter()
                .any(|(_, remote, _)| super::belongs_to(remote, host))
        })
    }

    /// 按远端路径取消一条连接。不动注册表里的记住项。
    pub fn cancel_remote(remote: &str) -> u32 {
        let name = wide(remote);
        unsafe { WNetCancelConnection2W(name.as_ptr(), KEEP_PROFILE, FORCE) }
    }

    /// 建一条 deviceless 的 IPC$ 会话。返回码由调用方翻译。
    pub fn add_deviceless(remote: &str, user: &str, password: &str) -> u32 {
        let target = wide(remote);
        let user = if user.is_empty() {
            Vec::new()
        } else {
            wide(user)
        };
        let pass = if password.is_empty() {
            Vec::new()
        } else {
            wide(password)
        };
        let resource = NetResourceW {
            scope: 0,
            kind: RESOURCETYPE_DISK,
            display_type: 0,
            usage: 0,
            local: NO_LOCAL_NAME,
            remote: target.as_ptr(),
            comment: std::ptr::null(),
            provider: std::ptr::null(),
        };
        // 空用户名与空密码传 NULL：WNetAddConnection2W 会把空串当成「这一项没给」，
        // 传 NULL 才是明确地交给系统用当前身份。
        let user_ptr = if user.is_empty() {
            std::ptr::null()
        } else {
            user.as_ptr()
        };
        let pass_ptr = if pass.is_empty() {
            std::ptr::null()
        } else {
            pass.as_ptr()
        };
        unsafe { WNetAddConnection2W(&resource, pass_ptr, user_ptr, NO_PERSIST) }
    }

    /// 拆掉这条会话。失败不重试：它可能已经被别的路径收走了。
    pub fn cancel(remote: &str) {
        let name = wide(remote);
        unsafe {
            WNetCancelConnection2W(name.as_ptr(), KEEP_PROFILE, FORCE);
        }
    }

    /// 枚举共享。返回 `(名字, 类型)` 原始行，过滤交给纯函数。
    pub fn enumerate(host: &str) -> Result<Vec<(String, u32)>, u32> {
        let server = wide(&format!("\\\\{host}"));
        let mut buffer: *mut u8 = std::ptr::null_mut();
        let mut read = 0u32;
        let mut total = 0u32;
        let mut resume = 0u32;
        let rc = unsafe {
            NetShareEnum(
                server.as_ptr(),
                LEVEL_1,
                &mut buffer,
                MAX_PREFERRED_LENGTH,
                &mut read,
                &mut total,
                &mut resume,
            )
        };
        // 234 = `ERROR_MORE_DATA`：缓冲区按需分配时不该出现，出现了也说明前面这批是好的。
        if rc != 0 && rc != 234 {
            return Err(rc);
        }
        if buffer.is_null() {
            return Ok(Vec::new());
        }

        let mut rows = Vec::with_capacity(read as usize);
        if read > 0 {
            let entries =
                unsafe { std::slice::from_raw_parts(buffer as *const ShareInfo1, read as usize) };
            for entry in entries {
                rows.push((from_wide_ptr(entry.netname), entry.share_type));
            }
        }
        unsafe {
            NetApiBufferFree(buffer as *mut c_void);
        }
        Ok(rows)
    }
}

#[cfg(not(windows))]
mod sys {
    //! 这一端没有 Win32 网络 API。保留同名函数让上层照常编译，调用会明确失败。

    const NOT_SUPPORTED: u32 = 50;

    pub fn connections() -> Option<Vec<(String, String, String)>> {
        None
    }

    pub fn has_connection_to(_host: &str) -> Option<bool> {
        Some(false)
    }

    pub fn cancel_remote(_remote: &str) -> u32 {
        NOT_SUPPORTED
    }

    pub fn add_deviceless(_remote: &str, _user: &str, _password: &str) -> u32 {
        NOT_SUPPORTED
    }

    pub fn cancel(_remote: &str) {}

    pub fn enumerate(_host: &str) -> Result<Vec<(String, u32)>, u32> {
        Err(NOT_SUPPORTED)
    }
}
