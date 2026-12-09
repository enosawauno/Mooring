//! macOS 平台层。
//!
//! 唯一允许出现 Keychain、NetFS、`mount_smbfs` 与 `umount` 的地方。核心层不得反向依赖
//! 本 crate；平台差异集中在这里，上层只看到 trait。
//!
//! 五个方法全部接上：探针、挂载、卸载、挂载表、事件源。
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
        smbutil::probe(target, timeout)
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

    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(watch::InterfaceWatcher::new())
    }
}
