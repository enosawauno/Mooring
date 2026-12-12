//! 查/断某台服务器上现有的 SMB 连接。
//!
//! 1219 是客户端的限制：同一个登录会话对一台服务器只保留一套凭据。所以两件事都要能回答——
//! 「现在是谁占着」用于判断能不能复用与是不是本机身份，「断开」是换了账号时的出路。
//!
//! 全部走进程内的 `NetUseEnum` / `WNetCancelConnection2W`：身份随连接表一起返回，
//! 不依赖 PowerShell。查身份那一步一旦落在外壳进程上，GUI 里答不出来时整条路就静默失效。

use crate::shares;

/// 某台服务器上现有的一条 SMB 连接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub server: String,
    pub share: String,
    pub user: String,
}

/// 列出这台服务器上现有的连接。
pub fn list(host: &str) -> Result<Vec<Session>, String> {
    let rows = shares::connections().ok_or("读不到本会话的连接表")?;
    Ok(rows
        .into_iter()
        .filter(|row| shares::belongs_to(&row.remote, host))
        .filter_map(|row| {
            let (server, share) = split_remote(&row.remote)?;
            Some(Session {
                server,
                share,
                user: row.user,
            })
        })
        .collect())
}

/// 断开这台服务器上的现有连接。
///
/// 取消后要复核，真的空了才算成功；返回的是断开前的那份清单，供界面说明断了什么。
pub fn disconnect(host: &str) -> Result<Vec<Session>, String> {
    let rows = list(host)?;
    if rows.is_empty() {
        return Ok(rows);
    }
    if !shares::cancel_connections_to(host) {
        return Err("连接没有断开：可能不在本登录会话里".to_string());
    }
    Ok(rows)
}

/// 这台服务器上现有连接用的账号（去重）。读不到就给空表。
pub fn users(host: &str) -> Vec<String> {
    shares::connection_users(host)
}

/// 把 `\\server\share` 拆成两段。不是 UNC 或缺少共享名的返回 `None`。
pub fn split_remote(remote: &str) -> Option<(String, String)> {
    let rest = remote.trim().trim_start_matches(['\\', '/']);
    let (server, share) = rest.split_once(['\\', '/'])?;
    let share = share.trim_matches(['\\', '/']);
    if server.is_empty() || share.is_empty() {
        return None;
    }
    // 连接指向的是共享，不是共享里的子目录；再往下的路径不参与身份。
    let share = share.split(['\\', '/']).next().unwrap_or(share);
    Some((server.to_string(), share.to_string()))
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
