//! Windows 平台层。
//!
//! 唯一允许出现 `WNetAddConnection2`、凭据管理器与盘符操作的地方。核心层不得反向依赖
//! 本 crate。只做用户会话内的进程，不碰 Session 0——那里映射的盘用户看不见。
//!
//! 目前只接了挂载表。探针、挂载、解除仍是**明确不可用**的桩，原因写在各自的实现上：
//! Windows 上「新建一次短会话」没有只读版本，建了之后要不要删、删了会不会动到用户已有的
//! 盘符，是个还没定的取舍。没定之前返回失败，比返回一个看起来成功的值安全。

pub mod mappings;

use std::path::Path;
use std::time::Duration;

use mooring_core::{
    EventPoll, EventSource, MountEntry, MountOutcome, Platform, ProbeOutcome, Target,
    UnmountOutcome,
};

/// 平台标识，供日志与诊断区分来源，避免两端日志混在一起排查。
pub fn platform_name() -> &'static str {
    "windows"
}

/// Windows 实现。
pub struct WindowsPlatform;

impl Platform for WindowsPlatform {
    /// 未接。Windows 上没有只读的「新建一次短会话」：`net use \\host\share` 会真的建连接，
    /// 而同一共享的删除动作可能连带用户已有的盘符。机制未定之前不实现。
    ///
    /// 返回 `Hung`（没有答案），不返回 `Ok`（看起来通了）。`HostDown` 也不合适——那是在
    /// 断言主机确实不可达，而我们根本没去问。上层不得把这里的任何一个值当成证据。
    fn probe(&self, _target: &Target<'_>, _timeout: Duration) -> ProbeOutcome {
        ProbeOutcome::Hung
    }

    /// 未接。返回 `Other` 而不是 `Ok`：让调用方拿到失败，而不是以为挂上了。
    fn mount(&self, _target: &Target<'_>, _timeout: Duration) -> MountOutcome {
        MountOutcome::Other
    }

    /// 未接。返回 `Failed` 而不是 `AlreadyGone`：后者会被当成「已经不在」。
    fn unmount(&self, _mountpoint: &Path, _timeout: Duration) -> UnmountOutcome {
        UnmountOutcome::Failed
    }

    /// 读 `Get-SmbMapping`。读不到返回 `None`，不返回空表——后者会被当成「全掉了」。
    fn list_mounts(&self) -> Option<Vec<MountEntry>> {
        mappings::read()
    }

    /// 未接。Windows 上还没有不打扰用户的接口变化来源，如实报关闭，让调用方退化为纯轮询。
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
