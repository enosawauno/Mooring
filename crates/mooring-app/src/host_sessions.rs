//! 查/断某台服务器上现有的 SMB 连接。只在 Windows 上有意义：1219 是客户端的限制。
//!
//! 走 PowerShell 而不是再引一套 WMI 绑定：这里只需要两条只读/清理命令，
//! 且只在用户点「断开旧连接」时执行，不在巡检路径上。

use crate::dto::HostSession;

#[cfg(windows)]
pub fn list(host: &str) -> Result<Vec<HostSession>, String> {
    let host = quote(host);
    run(&format!(
        "$ErrorActionPreference='SilentlyContinue'\n\
         [Console]::OutputEncoding=[Text.Encoding]::UTF8\n\
         Get-SmbConnection -ServerName '{host}' | ForEach-Object {{ \
         '{{0}}|{{1}}|{{2}}' -f $_.ServerName,$_.ShareName,$_.UserName }}"
    ))
}

#[cfg(windows)]
pub fn disconnect(host: &str) -> Result<Vec<HostSession>, String> {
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

#[cfg(not(windows))]
pub fn list(_host: &str) -> Result<Vec<HostSession>, String> {
    Err("1219 只会出现在 Windows 上；这里没有可断开的连接".to_string())
}

#[cfg(not(windows))]
pub fn disconnect(_host: &str) -> Result<Vec<HostSession>, String> {
    Err("1219 只会出现在 Windows 上；这里没有可断开的连接".to_string())
}

#[cfg(windows)]
fn run(script: &str) -> Result<Vec<HostSession>, String> {
    let mut powershell = std::process::Command::new("powershell");
    // 会话列表是后台查询，不能让用户看到控制台窗口。
    crate::console::quiet(&mut powershell);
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
#[cfg(any(windows, test))]
fn quote(text: &str) -> String {
    text.replace('\'', "''")
}

/// PowerShell 输出 `server|share|user` 一行一条。坏行跳过：一条读不出来
/// 不该让整次「断开」没有结果。
#[cfg(any(windows, test))]
fn parse(text: &str) -> Vec<HostSession> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.trim().split('|');
            let server = parts.next()?.trim();
            let share = parts.next()?.trim();
            let user = parts.next()?.trim();
            if server.is_empty() || share.is_empty() {
                return None;
            }
            Some(HostSession {
                server: server.to_string(),
                share: share.to_string(),
                user: user.to_string(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{parse, quote};

    #[test]
    fn only_complete_session_lines_survive() {
        let rows = parse(
            "192.0.2.10|share-a|EXAMPLE\\local\n\
             坏行\n\
             192.0.2.10|share-b|user\n",
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].share, "share-a");
        assert_eq!(rows[0].user, "EXAMPLE\\local");
        assert_eq!(rows[1].user, "user");
    }

    #[test]
    fn a_quote_in_the_host_cannot_break_the_script() {
        assert_eq!(quote("nas'x"), "nas''x");
    }
}
