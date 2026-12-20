//! macOS 平台层。
//!
//! 唯一允许出现 Keychain、NetFS、`mount_smbfs` 与 `umount` 的地方。核心层不得反向依赖
//! 本 crate；平台差异集中在这里，上层只看到 trait。
//!
//! 六个方法全部接上：探针、挂载、卸载、挂载表、事件源、目录监听。
//!
//! 事件源并非系统事件，而是定期取接口快照做差分——理由见 `watch`。它能报网络变化，
//! 报不出系统唤醒与卷被外部卸载，这两类仍靠巡检兜住。

pub mod identity;
pub mod mount;
pub mod mounts;
// 只有 macOS 有 NetFS；别的平台上这个模块连编译都不该参与。
#[cfg(target_os = "macos")]
pub mod netfs;
pub mod proc;
// 共享扫描走 script/smbutil，Windows 上不编译。
#[cfg(target_os = "macos")]
pub mod shares;
pub mod smbutil;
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
    "macos"
}

/// 按主机查用户名与密码。应用把凭据文件包成这个形状递进来，平台层不知道它存在哪儿。
pub type CredentialLookup = Arc<dyn Fn(&str) -> Option<(String, String)> + Send + Sync>;

/// macOS 实现。
///
/// 没有凭据来源时行为与从前一致：走系统里已有的条目（用户以前用访达连过的那次）。
pub struct MacPlatform {
    credentials: Option<CredentialLookup>,
}

impl MacPlatform {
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

impl Default for MacPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl Platform for MacPlatform {
    fn probe(&self, target: &Target<'_>, timeout: Duration) -> ProbeOutcome {
        soften_auth(smbutil::probe(target, timeout), self.credentials_for(target.host).is_some())
    }

    fn mount(&self, target: &Target<'_>, timeout: Duration) -> MountOutcome {
        crate::mount::mount(target, timeout, self.credentials_for(target.host))
    }

    fn unmount(&self, mountpoint: &Path, timeout: Duration) -> UnmountOutcome {
        crate::mount::unmount(mountpoint, timeout)
    }

    /// 读内核里那份挂载表缓存。读不到返回 `None`，不返回空表——后者会被当成「全掉了」。
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        mounts::read()
    }

    /// 系统里负责网络挂载的代理僵住时，把它重启。
    ///
    /// 实测过的现场：开机同时挂多个还没就绪的服务器，`NetAuthSysAgent` 会一直挂在
    /// 某一次调用上不返回；之后**每一次** NetFS 挂载都卡在它里面，按时超时，
    /// 看上去就是「全都挂不上」。杀掉它之后系统会按需拉一个新的，同一次调用立刻返回。
    ///
    /// 只杀这一个固定名字的系统组件，不用通配符；失败就返回 `None`，不重试。
    fn revive_mount_agent(&self) -> Option<String> {
        let status = std::process::Command::new("/usr/bin/killall")
            .arg("NetAuthSysAgent")
            .status()
            .ok()?;
        if status.success() {
            Some("网络挂载代理没有响，已把它重启，下一轮重新挂".into())
        } else {
            None
        }
    }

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

/// `smbutil -N` 只肯用系统钥匙串。钥匙串里那条记录可能属于**另一个账号**
/// （访达连过一次留下的「无用户账户」），于是认证被拒——但这只证明服务器在应答，
/// 不能证明凭据文件里的密码不对。库里有自己的密码时，把判定交给挂载那一步。
fn soften_auth(outcome: ProbeOutcome, has_credentials: bool) -> ProbeOutcome {
    if has_credentials && matches!(outcome, ProbeOutcome::AuthRejected) {
        ProbeOutcome::Ok
    } else {
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_credentials_soften_a_keychain_auth_rejection() {
        assert_eq!(soften_auth(ProbeOutcome::AuthRejected, true), ProbeOutcome::Ok);
    }

    #[test]
    fn without_credentials_an_auth_rejection_stays_an_auth_rejection() {
        assert_eq!(
            soften_auth(ProbeOutcome::AuthRejected, false),
            ProbeOutcome::AuthRejected
        );
    }

    #[test]
    fn other_outcomes_are_not_touched() {
        assert_eq!(soften_auth(ProbeOutcome::HostDown, true), ProbeOutcome::HostDown);
        assert_eq!(soften_auth(ProbeOutcome::Ok, true), ProbeOutcome::Ok);
    }
}
