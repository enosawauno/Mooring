//! Windows 平台层。
//!
//! 唯一允许出现 `WNetAddConnection2`、凭据管理器与盘符操作的地方。核心层不得反向依赖
//! 本 crate。只做用户会话内的进程，不碰 Session 0——那里映射的盘用户看不见。
//!
//! 挂载点是盘符，不是目录：Windows 没有「把共享挂到某个空目录」这回事，只有一个字母。
//! 所以「挂载点非空」在这端等于「这个字母已经被占」——本地卷、别人的映射、只剩记住项的，
//! 三种都算占，一律不碰。
//!
//! 事件源仍是空的：Windows 上还没有不打扰用户的接口变化来源。如实报关闭，让调用方
//! 退化成纯轮询，比假装能收到事件安全。

pub mod connect;
pub mod identity;
pub mod mappings;
pub mod negotiate;
pub mod process;
pub mod sessions;
pub mod shares;
pub mod watch;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mooring_core::{
    EventSource, MountEntry, MountOutcome, Platform, ProbeOutcome, Target, UnmountOutcome,
};

/// 平台标识，供日志与诊断区分来源，避免两端日志混在一起排查。
pub fn platform_name() -> &'static str {
    "windows"
}

/// 按主机查用户名与密码。应用把凭据文件包成这个形状递进来，平台层不知道它存在哪儿。
pub type CredentialLookup = Arc<dyn Fn(&str) -> Option<(String, String)> + Send + Sync>;

/// Windows 实现。
///
/// 没有凭据来源时行为与从前一致：交给系统用当前身份的凭据。
pub struct WindowsPlatform {
    credentials: Option<CredentialLookup>,
}

impl WindowsPlatform {
    pub fn new() -> Self {
        Self { credentials: None }
    }

    pub fn with_credentials(lookup: CredentialLookup) -> Self {
        Self {
            credentials: Some(lookup),
        }
    }

    fn credentials_for(&self, host: &str) -> Option<(String, String)> {
        self.credentials.as_ref().and_then(|lookup| lookup(host))
    }
}

impl Default for WindowsPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl Platform for WindowsPlatform {
    /// 在 TCP 上完成一次 SMB2 协商，只问「服务在不在答」。
    ///
    /// 不建连接、不碰盘符：Windows 上没有只读的「建一次短会话」，`net use` 建出来的
    /// 连接对象与用户的盘符是同一个，删它可能连带删掉用户的盘符。
    fn probe(&self, target: &Target<'_>, timeout: Duration) -> ProbeOutcome {
        negotiate::probe(target.host, timeout)
    }

    /// 在指定盘符上建连接。盘符被占就不动它，见 [`connect::plan_mount`]。
    ///
    /// 应用管着凭据时，查不到就明确失败，不回退到系统身份：空凭据会让 Windows 拿当前
    /// 登录的本机账号去连，那会撞在这台服务器已有的会话上，失败信息还会指向密码。
    fn mount(&self, target: &Target<'_>, timeout: Duration) -> MountOutcome {
        let Some(letter) = connect::letter_of(target.mountpoint) else {
            return MountOutcome::Other(format!(
                "挂载点不是盘符：{}",
                target.mountpoint.display()
            ));
        };
        let creds = match self.credentials.as_ref() {
            None => None,
            Some(_) => match self.credentials_for(target.host) {
                Some(pair) => Some(pair),
                None => return MountOutcome::NoCredential,
            },
        };

        let outcome = connect::mount_at(letter, target.host, target.share, creds.clone(), timeout);

        // 改了共享名之后盘符上还留着旧共享：同一台服务器的另一个共享，直接换成配置里那个。
        // 只接管这一种情形——别的服务器的共享可能是人自己挂的，不能替人拆。
        if matches!(outcome, MountOutcome::MountpointDirty) {
            if let Some(remote) = connect::remote_at(letter) {
                if connect::same_host_other_share(&remote, target.host, target.share) {
                    let _ = connect::within(Duration::from_secs(5), move || {
                        connect::unmount_at(letter, Duration::from_secs(5))
                    });
                    // 外壳要**看见盘符先消失**，再挂新的才会换显示名；拆完立刻挂，它会继续
                    // 显示上一个共享的名字（实测 20 秒都不变）。实测：等 3 秒、报「移除」、
                    // 挂上、报「出现」，资源管理器在 1 秒内换成新名字。
                    std::thread::sleep(Duration::from_millis(3000));
                    connect::notify_shell(letter, false);
                    let retry =
                        connect::mount_at(letter, target.host, target.share, creds, timeout);
                    connect::notify_shell(letter, true);
                    return retry;
                }
            }
        }
        if !matches!(outcome, MountOutcome::CredentialConflict) {
            return outcome;
        }

        // 1219 有两种：占用会话是另一个账号（断哪条不能替人做主），
        // 和占用会话就是配置里这个账号——后者只是客户端拿两套凭据对象比出了差异，
        // 再去点「断开旧连接」纯属替客户端擦屁股。确认账号相同后，
        // 不带凭据再挂一次：那次调用会复用现有会话，不会再建第二套身份。
        let Some((user, _)) = creds.as_ref() else {
            return outcome;
        };
        let host = target.host.to_string();
        let occupying = connect::within(Duration::from_secs(5), move || {
            sessions::users(&host)
        })
        .unwrap_or_default();
        #[cfg(debug_assertions)]
        trace_1219(
            target.host,
            user,
            &occupying,
            &shares::connection_remotes(target.host),
            None,
            "",
        );
        if occupying
            .iter()
            .any(|name| sessions::same_account(name, user))
        {
            return connect::mount_at(letter, target.host, target.share, None, timeout);
        }

        // 客户端的凭据表按名字建条目：IP 与机器名是两条独立会话。占用者只占了 IP 那条时，
        // 换成反查到的机器名再挂一次即可，凭据仍按原主机取——不改配置、不重输密码、不重启。
        if let Some(alias) = connect::reverse_name(target.host) {
            let outcome = connect::mount_at(letter, &alias, target.share, creds.clone(), timeout);
            #[cfg(debug_assertions)]
            trace_1219(
                target.host,
                user,
                &occupying,
                &shares::connection_remotes(target.host),
                None,
                &format!("alias={alias} retry={outcome:?}"),
            );
            if !matches!(outcome, MountOutcome::CredentialConflict) {
                return outcome;
            }
        }

        // 占用身份是本机账号（`<机器名>\<用户>`）时没有选择余地：本机身份只来自
        // 「没给凭据时系统拿当前登录身份去连」，它不是服务器上的账号，占着就永远挂不上。
        // 断开它不会带走任何人故意建立的服务器会话——那种身份这里一律不动，仍由人工处理。
        let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
        if occupying
            .iter()
            .any(|name| sessions::is_local_identity(name, &computer))
        {
            let host = target.host.to_string();
            let cleared = connect::within(Duration::from_secs(5), move || {
                shares::cancel_connections_to(&host)
            });
            #[cfg(debug_assertions)]
            trace_1219(
                target.host,
                user,
                &occupying,
                &shares::connection_remotes(target.host),
                cleared.as_ref(),
                "",
            );
            if let Some(Ok(())) = cleared {
                // 取消连接与系统真正收走那条 SMB 会话之间有时间差：紧接着重挂可能还撞一次。
                // 等一下再试，仍不行就把结论交回去，不无限等。
                std::thread::sleep(Duration::from_millis(1200));
                let retry = connect::mount_at(letter, target.host, target.share, creds.clone(), timeout);
                #[cfg(debug_assertions)]
                trace_1219(
                    target.host,
                    user,
                    &occupying,
                    &shares::connection_remotes(target.host),
                    None,
                    &format!("retry={retry:?}"),
                );
                return retry;
            }
        }
        outcome
    }

    /// 断掉该盘符上的连接。只剩记住项的不动——那不是挂载。
    fn unmount(&self, mountpoint: &Path, timeout: Duration) -> UnmountOutcome {
        let Some(letter) = connect::letter_of(mountpoint) else {
            return UnmountOutcome::Failed;
        };
        connect::unmount_at(letter, timeout)
    }

    /// 读 `Get-SmbMapping`，再逐个问连接表，只留下确实连着的。
    ///
    /// 两步都要：映射表知道远端是谁，连接表知道它现在还通不通。只读前者会把「只剩记住项」
    /// 的条目当成挂载，于是一排打不开的盘符在界面上显示为正常。
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        mappings::read().map(|rows| connect::retain_connected(rows, connect::is_connected))
    }

    /// 未接。Windows 上还没有不打扰用户的接口变化来源，如实报关闭，让调用方退化为纯轮询。
    /// 网络接口变化的事件源。注册不上就如实报 `Closed`，由上层退化为纯轮询。
    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(watch::InterfaceWatcher::new())
    }
}

/// 1219 现场的诊断记录：占用身份、本会话能看到哪些连接、是否拆成功。
///
/// 只在调试构建里写临时文件。这几种失败在界面上长得一模一样（都是一句 1219），
/// 不落到文件里就没法回答「到底卡在读身份、拆连接，还是拆完还是冲突」。
#[cfg(debug_assertions)]
fn trace_1219(
    host: &str,
    user: &str,
    occupying: &[String],
    remotes: &Option<Vec<String>>,
    cleared: Option<&Result<(), String>>,
    note: &str,
) {
    use std::io::Write;
    let path = std::env::temp_dir().join("mooring-1219.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
        let _ = writeln!(
            file,
            "host={host} user={user} computer={computer} occupying={occupying:?} \
             locals={:?} remotes={remotes:?} cleared={cleared:?} note={note}",
            shares::connections()
                .unwrap_or_default()
                .iter()
                .map(|row| (row.local.clone(), row.remote.clone()))
                .collect::<Vec<_>>()
        );
    }
}
