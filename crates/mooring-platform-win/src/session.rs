//! 一台服务器只留一套身份。
//!
//! Windows 按**服务器名字**记会话，按**凭据对象**判冲突。带着凭据去挂同一台服务器上的
//! 第二个共享，客户端会拿两套凭据对象比较，得出 1219；此后再靠错误码去猜「占用的是谁、
//! 换成哪个名字」，总会有一种写法没覆盖——IP 与机器名、本机身份、无凭据复用，补一种漏一种。
//!
//! 这里把顺序倒过来：先在这台服务器上建一条**不带盘符**的会话（连到本次要挂的那个共享），
//! 之后所有共享都**不带凭据**去挂。它们只能复用那一条身份，客户端没有第二套凭据可比，1219 从源头上
//! 不出现。会话在哪个名字上，后续共用哪个名字：换名字等于再开一条，等于把问题请回来。

use std::time::Duration;

use mooring_core::MountOutcome;

use crate::{connect, sessions, shares};

/// 下一次挂载该怎么处理现有会话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// 已有同账号的会话：继续用它，名字是它实际使用的那个。
    Reuse(String),
    /// 占用的是本机身份：断开之后重新建。
    DropLocal(String),
    /// 没有任何连接：按配置里这个名字建。
    Establish(String),
    /// 被另一个服务器账号占着：不能替人断开。
    Conflict(String),
}

/// 只做判定，不碰系统。
///
/// `known` 是这台服务器（含别名）现有的连接：`(服务器名, 账号)`，账号可能为空。
/// `alias` 是 `host` 的反查名；调用方没查就传 `None`，这里不自己去查 DNS。
pub fn plan(
    host: &str,
    alias: Option<&str>,
    known: &[(String, String)],
    user: &str,
    computer: &str,
) -> Plan {
    let host = host.trim();
    let alias = alias.map(str::trim).filter(|name| !name.is_empty());
    let matching: Vec<&(String, String)> = known
        .iter()
        .filter(|(server, _)| connect::same_server(server, host, alias))
        .collect();

    // 同账号优先：已经有身份了，就不该再建第二套。
    if let Some((server, _)) = matching
        .iter()
        .find(|(_, who)| sessions::same_account(who, user))
    {
        // 配置里那个名字上也有同账号会话时，优先用它；否则沿用它所在的名字。
        let name = if matching
            .iter()
            .any(|(s, who)| s.eq_ignore_ascii_case(host) && sessions::same_account(who, user))
        {
            host.to_string()
        } else {
            server.clone()
        };
        return Plan::Reuse(name);
    }

    if matching
        .iter()
        .any(|(_, who)| sessions::is_local_identity(who, computer))
    {
        return Plan::DropLocal(host.to_string());
    }

    if let Some((_, who)) = matching.iter().find(|(_, who)| !who.trim().is_empty()) {
        return Plan::Conflict(who.clone());
    }

    Plan::Establish(host.to_string())
}

/// 确保这台服务器上有一条本应用身份的会话，返回后续挂载要用的服务器名。
///
/// 没有凭据时如实退回「交给系统用当前身份」，与从前一致。
pub fn ensure(
    host: &str,
    share: &str,
    creds: Option<&(String, String)>,
    timeout: Duration,
) -> Result<String, MountOutcome> {
    let Some((user, secret)) = creds else {
        return Ok(host.trim().to_string());
    };
    let alias = connect::reverse_name(host);
    let computer = std::env::var("COMPUTERNAME").unwrap_or_default();

    match plan(
        host,
        alias.as_deref(),
        &known(host, alias.as_deref()),
        user,
        &computer,
    ) {
        Plan::Reuse(name) => Ok(name),
        Plan::Conflict(_) => Err(MountOutcome::CredentialConflict),
        Plan::DropLocal(name) => {
            let mut names = vec![name];
            if let Some(alias) = alias.as_deref() {
                names.push(alias.to_string());
            }
            connect::within(timeout, move || shares::cancel_names(&names))
                .ok_or(MountOutcome::Timeout)?
                .map_err(|reason| {
                    MountOutcome::Other(format!("清不掉占用的本机会话：{reason}"))
                })?;
            establish(host, host, share, alias.as_deref(), user, secret, timeout)
        }
        Plan::Establish(name) => {
            establish(host, &name, share, alias.as_deref(), user, secret, timeout)
        }
    }
}

/// 在 `name` 上建会话。`host` 只用于判定服务器身份（可能和 `name` 是同一台的两个写法）。
fn establish(
    host: &str,
    name: &str,
    share: &str,
    alias: Option<&str>,
    user: &str,
    secret: &str,
    timeout: Duration,
) -> Result<String, MountOutcome> {
    // 连这个共享本身，而不是 `IPC$`：不为一条会话去要求服务器开放 IPC$ 权限，
    // 能挂上这个共享的账号，一定能建这条连接。
    let Some(remote) = connect::unc(name, share) else {
        return Err(MountOutcome::Other(format!("共享路径拼不出来：{name}/{share}")));
    };
    let pair = (user.to_string(), secret.to_string());
    let rc = connect::within(timeout, move || connect::open_session(&remote, Some(pair)))
        .ok_or(MountOutcome::Timeout)?;
    match rc {
        0 => Ok(name.trim().to_string()),
        // 建之前看没有连接、建的时候却撞上：占用在这两步之间出现。只重读一次——
        // 同账号就复用它，别的账号交回冲突。不再猜第二种写法。
        1219 => {
            let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
            match plan(host, alias, &known(host, alias), user, &computer) {
                Plan::Reuse(other) => Ok(other),
                _ => Err(MountOutcome::CredentialConflict),
            }
        }
        code => Err(connect::classify_connect(code)),
    }
}

/// 这台服务器（含别名）现有的连接与账号。
fn known(host: &str, alias: Option<&str>) -> Vec<(String, String)> {
    shares::connections()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| {
            let (server, _) = sessions::split_remote(&row.remote)?;
            connect::same_server(&server, host, alias).then_some((server, row.user))
        })
        .collect()
}
