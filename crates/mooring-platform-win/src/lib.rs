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

pub mod capacity;
pub mod connect;
pub mod identity;
pub mod mappings;
pub mod negotiate;
pub mod process;
pub mod session;
pub mod sessions;
pub mod shares;
pub mod watch;
pub mod watch_directory;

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

/// 挂载成功的那一次顺带读一遍容量，读表时只取缓存。
///
/// 只在「连接刚建好、服务器刚答过」这个时刻问，所以不落在死映射上；读不到就算了，
/// 容量不参与状态判定，界面不画环即可。
fn settle(letter: char, outcome: MountOutcome) -> MountOutcome {
    if matches!(outcome, MountOutcome::Ok) {
        capacity::refresh(letter, capacity::TIMEOUT);
    }
    outcome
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
                let alias = connect::reverse_name(target.host);
                if connect::same_host_other_share(&remote, target.host, target.share, alias.as_deref())
                {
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
                    return settle(letter, retry);
                }
            }
        }
        settle(letter, outcome)
    }

    /// 断掉该盘符上的连接。只剩记住项的不动——那不是挂载。
    fn unmount(&self, mountpoint: &Path, timeout: Duration) -> UnmountOutcome {
        let Some(letter) = connect::letter_of(mountpoint) else {
            return UnmountOutcome::Failed;
        };
        let outcome = connect::unmount_at(letter, timeout);
        // 盘符一空，缓存里那份容量就不属于任何人了；留着会让下一次读表把旧数字配给新共享。
        if outcome.is_success() {
            capacity::forget(letter);
        }
        outcome
    }

    /// 读 `Get-SmbMapping`，再逐个问连接表，只留下确实连着的。
    ///
    /// 两步都要：映射表知道远端是谁，连接表知道它现在还通不通。只读前者会把「只剩记住项」
    /// 的条目当成挂载，于是一排打不开的盘符在界面上显示为正常。
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        let mut rows = connect::retain_connected(mappings::read()?, connect::is_connected);
        // 补读：升级前就挂着的盘没有挂载动作可依附，缓存里自然是空的。这里每个盘符
        // 每进程只补一次（`claim_attempt`），最坏情况下这一轮多花一次 2 秒上限；
        // 之后再没有缓存就等下一次真挂载，绝不按秒去问。
        for entry in rows.iter_mut() {
            let Some(letter) = connect::letter_of(&entry.mountpoint) else {
                continue;
            };
            if entry.capacity.is_none() && capacity::claim_attempt(letter) {
                capacity::refresh(letter, capacity::TIMEOUT);
            }
            if entry.capacity.is_none() {
                entry.capacity = capacity::cached(letter);
            }
        }
        Some(rows)
    }

    /// 未接。Windows 上还没有不打扰用户的接口变化来源，如实报关闭，让调用方退化为纯轮询。
    /// 网络接口变化的事件源。注册不上就如实报 `Closed`，由上层退化为纯轮询。
    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(watch::InterfaceWatcher::new())
    }

    fn watch_directory(
        &self,
        path: &Path,
    ) -> Result<Box<dyn mooring_core::DirEventSource>, mooring_core::WatchError> {
        watch_directory::watch_directory(path)
    }
}

