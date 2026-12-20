//! 同步功能的纯逻辑层：过滤规则翻译、大小写折叠索引、退出码与认证失败识别、
//! 限速时段、后端编码表。这里不做 I/O，输入全部由参数传入，便于单测锁住。

pub mod bwlimit;
pub mod casefold;
pub mod encoding;
pub mod filter;
pub mod outcome;

pub use bwlimit::{
    effective_bandwidth_limit_mb, is_free_bandwidth_time, FREE_WINDOW_END_HOUR,
    FREE_WINDOW_START_HOUR,
};
pub use casefold::{scan_case_collisions, CaseScan, CASE_SCAN_DIR_ENTRY_LIMIT};
pub use encoding::backend_encoding;
pub use filter::{
    build_filter_rules, escape_filter_pattern, validate_custom_rules, PRESET_EXCLUDES,
};
pub use outcome::{is_auth_failure, is_auth_failure_line, SyncExit};
