//! 平台无关核心。
//!
//! 这一层不出现任何平台 API，也不依赖平台绑定 crate。原因不是洁癖：状态机一旦绑上
//! 某个系统的 SDK，就只能在那个系统上跑测试，另一端的迁移错误会拖到用户机器上才暴露。
//!
//! 平台能力经 trait 注入，实现在 `mooring-platform-*`。本 crate 只负责判定与调度。

pub mod engine;
pub mod platform;
pub mod scheduler;
pub mod state;
pub mod store;

pub use engine::{Engine, Recorder, Silent};
pub use store::{FileRecorder, Intents};
pub use platform::{
    Capacity, DirEventSource, DirPoll, EventPoll, EventSource, MountEntry, MountOutcome, Platform,
    ProbeOutcome, Target, UnmountOutcome, WatchError, WatchEvent,
};
pub use scheduler::{Command, Entry, Goal, MountFact, Scheduler, TargetId, Tick};
pub use state::{
    Action, Event, Intent, Interval, Machine, Observation, Outcome, Policy, State, SystemEvent,
    TeardownOutcome, Timeline, UserAction,
};

/// 工作区版本，供 CLI、日志与诊断输出引用。
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
