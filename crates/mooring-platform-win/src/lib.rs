//! Windows 平台层。
//!
//! 唯一允许出现 `WNetAddConnection2`、凭据管理器与盘符操作的地方。核心层不得反向依赖
//! 本 crate。只做用户会话内的进程，不碰 Session 0——那里映射的盘用户看不见。
//!
//! 骨架阶段先固定 crate 边界，真实实现随后接入。

/// 平台标识，供日志与诊断区分来源，避免两端日志混在一起排查。
pub fn platform_name() -> &'static str {
    "windows"
}
