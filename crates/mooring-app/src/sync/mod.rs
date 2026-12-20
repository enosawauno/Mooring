//! rclone 引擎的进程基础设施：htpasswd、启动参数与环境、引擎记录、守护进程。
//!
//! 凭据只在真正启动/访问目标端时才被读入并经环境变量注入，启动入口不经过这些函数。

pub mod guard;
pub mod htpasswd;
pub mod launch;
pub mod record;

#[cfg(test)]
mod sync_tests;
