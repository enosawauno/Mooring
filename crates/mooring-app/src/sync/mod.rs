//! rclone 引擎的进程基础设施：htpasswd、启动参数与环境、引擎记录、守护进程。
//!
//! 凭据只在真正启动/访问目标端时才被读入并经环境变量注入，启动入口不经过这些函数。

pub mod bwlimit;
pub mod conflict;
pub mod form_history;
pub mod guard;
pub mod htpasswd;
pub mod launch;
pub mod persist;
pub mod precheck;
pub mod preview_stats;
pub mod rc;
pub mod reachability;
pub mod record;
pub mod remote_browse;
pub mod retry;
pub mod routing;
pub mod runner;
pub mod service;
pub mod sftp_keys;
pub mod trigger;
pub mod webdav_cert;

#[cfg(test)]
#[path = "tests/sync.rs"]
mod sync_test;

#[cfg(test)]
#[path = "tests/trigger.rs"]
mod trigger_test;

#[cfg(test)]
#[path = "tests/precheck.rs"]
mod precheck_test;

#[cfg(test)]
#[path = "tests/sftp_keys.rs"]
mod sftp_keys_test;

#[cfg(test)]
#[path = "tests/launch_cache.rs"]
mod launch_cache_test;

#[cfg(test)]
#[path = "tests/remote_browse.rs"]
mod remote_browse_test;

#[cfg(test)]
#[path = "tests/webdav_cert.rs"]
mod webdav_cert_test;

#[cfg(test)]
#[path = "tests/routing.rs"]
mod routing_test;

#[cfg(test)]
#[path = "tests/form_history.rs"]
mod form_history_test;

#[cfg(test)]
#[path = "tests/preview_stats.rs"]
mod preview_stats_test;

#[cfg(test)]
#[path = "tests/conflict.rs"]
mod conflict_test;

#[cfg(test)]
#[path = "tests/file_events.rs"]
mod file_events_test;
