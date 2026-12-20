//! 无人值守巡检的入口：配置解析、计划、主循环。
//!
//! 分成 lib 与 bin 两层，是为了让「读配置」和「怎么跑」能被测试直接调——`main` 里只剩
//! 参数解析，那一层没有值得测的逻辑。

pub mod config;
pub mod control;
pub mod json;
pub mod run;
pub mod sync;

pub use config::{
    parse, Config, SyncBackend, SyncConfig, SyncMode, SyncRules, SyncTask, SyncTrigger,
    TargetConfig, TreeEntry, WindowControls,
};
pub use run::{default_state_dir, plan, serve, state_dir, Plan, DEFAULT_LOG_EVERY};

/// 版本号，供 `--version` 与日志引用。
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
