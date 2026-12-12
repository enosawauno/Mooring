//! 查/断某台服务器上现有的 SMB 连接。
//!
//! 1219 是客户端的限制：同一个登录会话对一台服务器只保留一套凭据。所以两件事都要能回答——
//! 「现在是谁占着」用于判断能不能复用，「断开」是用户换了账号时的出路。
//!
//! 走 PowerShell 而不是再引一套 WMI 绑定：两条命令都只在用户点按钮或挂载撞上 1219 时执行，
//! 不在巡检路径上。

/// 某台服务器上现有的一条 SMB 连接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub server: String,
    pub share: String,
    pub user: String,
}

/// 列出这台服务器上现有的连接。
#[cfg(windows)]
pub fn list(host: &str) -> Result<Vec<Session>, String> {
    let host = quote(host);
    run(&format!(
        "$ErrorActionPreference='SilentlyContinue'\n\
         [Console]::OutputEncoding=[Text.Encoding]::UTF8\n\
         Get-SmbConnection -ServerName '{host}' | ForEach-Object {{ \
         '{{0}}|{{1}}|{{2}}' -f $_.ServerName,$_.ShareName,$_.UserName }}"
    ))
}

/// 断开这台服务器上的现有连接。每一条按服务端共享名精确删除，不做通配。
#[cfg(windows)]
pub fn disconnect(host: &str) -> Result<Vec<Session>, String> {
    let host = quote(host);
    run(&format!(
        "$ErrorActionPreference='SilentlyContinue'\n\
         [Console]::OutputEncoding=[Text.Encoding]::UTF8\n\
         $rows = Get-SmbConnection -ServerName '{host}'\n\
         foreach ($row in $rows) {{\n\
           $remote = '\\\\' + $row.ServerName + '\\' + $row.ShareName\n\
           & net use $remote /delete /y | Out-Null\n\
           '{{0}}|{{1}}|{{2}}' -f $row.ServerName,$row.ShareName,$row.UserName\n\
         }}"
    ))
}

/// 这台服务器上现有连接用的账号（去重）。读不到就给空表——调用方据此放弃复用，
/// 而不是把「不知道」当成「没有」。
#[cfg(windows)]
pub fn users(host: &str) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(rows) = list(host) {
        for row in rows {
            let name = row.user.trim().to_string();
            if !name.is_empty() && !names.iter().any(|seen: &String| seen.eq_ignore_ascii_case(&name)) {
                names.push(name);
            }
        }
    }
    names
}

#[cfg(not(windows))]
pub fn list(_host: &str) -> Result<Vec<Session>, String> {
    Err("1219 只会出现在 Windows 上；这里没有可断开的连接".to_string())
}

#[cfg(not(windows))]
pub fn disconnect(_host: &str) -> Result<Vec<Session>, String> {
    Err("1219 只会出现在 Windows 上；这里没有可断开的连接".to_string())
}

#[cfg(not(windows))]
pub fn users(_host: &str) -> Vec<String> {
    Vec::new()
}

/// 两个用户名是不是同一个账号。
///
/// 客户端给出的写法不统一：`NAS\enosawa`、`enosawa@nas`、光秃秃的 `enosawa` 都出现过。
/// 拿整串比会把同一个账号判成两套，进而去做一次不必要的断开。
pub fn same_account(a: &str, b: &str) -> bool {
    let left = plain_account(a);
    let right = plain_account(b);
    !left.is_empty() && left.eq_ignore_ascii_case(right)
}

/// 这条会话的身份是不是本机账号（`<机器名>\<用户>`）。
///
/// 本机身份只可能来自「没给凭据时系统拿当前登录身份去连」——那不是服务器上配的账号。
/// 占用它时配置里的服务器账号永远挂不上，而且断开它不会带走任何人故意建立的服务器会话。
pub fn is_local_identity(account: &str, computer: &str) -> bool {
    let computer = computer.trim();
    if computer.is_empty() {
        return false;
    }
    match account.split_once('\\') {
        Some((domain, _)) => domain.eq_ignore_ascii_case(computer),
        None => false,
    }
}

fn plain_account(name: &str) -> &str {
    let tail = name.rsplit('\\').next().unwrap_or(name);
    let tail = tail.split('@').next().unwrap_or(tail);
    tail.trim()
}

#[cfg(windows)]
fn run(script: &str) -> Result<Vec<Session>, String> {
    // 绝对路径：GUI 进程的 PATH 不保证含 PowerShell；靠 PATH 解析失败时，
    // 身份读不到，复用分支就永远不会触发。
    const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    let mut powershell = std::process::Command::new(POWERSHELL);
    // 会话列表是后台查询，不能让用户看到控制台窗口。
    crate::process::quiet(&mut powershell);
    let out = powershell
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .map_err(|err| format!("叫不出 PowerShell：{err}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse(&String::from_utf8_lossy(&out.stdout)))
}

/// PowerShell 单引号字符串里，单引号要写成两个。
///
/// 公开是为了能离线测：主机名来自用户输入，漏了转义就能改写整条脚本。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn quote(text: &str) -> String {
    text.replace('\'', "''")
}

/// PowerShell 输出 `server|share|user` 一行一条。坏行跳过：一条读不出来
/// 不该让整次查询没有结果。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse(text: &str) -> Vec<Session> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.trim().split('|');
            let server = parts.next()?.trim();
            let share = parts.next()?.trim();
            let user = parts.next()?.trim();
            if server.is_empty() || share.is_empty() {
                return None;
            }
            Some(Session {
                server: server.to_string(),
                share: share.to_string(),
                user: user.to_string(),
            })
        })
        .collect()
}
