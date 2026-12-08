//! macOS 平台层。
//!
//! 唯一允许出现 Keychain、NetFS、`mount_smbfs` 与 `umount` 的地方。核心层不得反向依赖
//! 本 crate；平台差异集中在这里，上层只看到 trait。
//!
//! 目前只接了探针。其余四个方法返回「明确不可用」而不是「看起来成功」——
//! 没接的功能让调用方拿到失败，比拿到一个假成功安全。

pub mod smbutil;

use std::path::Path;
use std::time::Duration;

use mooring_core::{
    EventPoll, EventSource, MountEntry, MountOutcome, Platform, ProbeOutcome, Target,
    UnmountOutcome,
};

/// 平台标识，供日志与诊断区分来源，避免两端日志混在一起排查。
pub fn platform_name() -> &'static str {
    "macos"
}

/// macOS 实现。
pub struct MacPlatform;

impl Platform for MacPlatform {
    fn probe(&self, target: &Target<'_>, timeout: Duration) -> ProbeOutcome {
        smbutil::probe(target, timeout)
    }

    /// 尚未实现。返回 `Other` 而不是 `Ok`：让调用方拿到失败，而不是以为挂上了。
    fn mount(&self, _target: &Target<'_>, _timeout: Duration) -> MountOutcome {
        MountOutcome::Other
    }

    /// 尚未实现。返回 `Failed` 而不是 `AlreadyGone`：后者会被当成「已经不在」。
    fn unmount(&self, _mountpoint: &Path, _timeout: Duration) -> UnmountOutcome {
        UnmountOutcome::Failed
    }

    /// 尚未实现。返回 `None` 而不是空表——读不到不能伪装成没挂载，
    /// 否则上层会以为「全掉了」而发起一轮重挂。
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        None
    }

    /// 尚未实现。返回的源永远报关闭，上层据此退化为纯轮询。
    fn watch(&self) -> Box<dyn EventSource> {
        Box::new(NoEvents)
    }
}

struct NoEvents;

impl EventSource for NoEvents {
    fn poll(&self, _wait: Duration) -> EventPoll {
        EventPoll::Closed
    }
}
