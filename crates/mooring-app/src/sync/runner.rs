//! 同步任务执行编排：首跑预演判定、并发闸门、发起并等待 job、失败分类与日志判断。

use std::time::Duration;

use mooring_cli::{SyncBackend, SyncTask};
use mooring_cli::sync::{is_auth_failure, is_auth_failure_line};

use super::persist::{failure_from_log_line, SyncFailure};
use super::rc::{CopyRequest, JobStatus, RcClient};
use super::retry::{classify_failure, TaskOutcome};

/// 首跑且目标非空才强制预演；目标为空直接跑。
pub fn preview_required(is_first_run: bool, target_is_empty: bool) -> bool {
    is_first_run && !target_is_empty
}

/// 任务并发闸门（1–4）：满了直接跳过，不排队。
#[derive(Debug, Clone)]
pub struct ConcurrencyGate {
    limit: usize,
    running: usize,
}

impl ConcurrencyGate {
    pub fn new(limit: usize) -> Self {
        ConcurrencyGate {
            limit: limit.clamp(1, 4),
            running: 0,
        }
    }

    pub fn try_enter(&mut self) -> bool {
        if self.running >= self.limit {
            return false;
        }
        self.running += 1;
        true
    }

    pub fn leave(&mut self) {
        if self.running > 0 {
            self.running -= 1;
        }
    }

    pub fn running(&self) -> usize {
        self.running
    }
}

pub fn copy_request(task: &SyncTask, dry_run: bool, filter_rules: Vec<String>) -> CopyRequest {
    CopyRequest::from_task(task, dry_run, filter_rules)
}

/// 发起 `sync/copy` 并轮询 `job/status` 直到结束。
pub fn start_and_wait(
    client: &RcClient,
    request: &CopyRequest,
    poll_interval: Duration,
    max_polls: u32,
) -> Result<JobStatus, String> {
    let jobid = client.start_copy(request).map_err(|err| err.to_string())?;
    for poll in 0..max_polls {
        let status = client.job_status(jobid).map_err(|err| err.to_string())?;
        if status.finished {
            return Ok(status);
        }
        if poll + 1 < max_polls {
            std::thread::sleep(poll_interval);
        }
    }
    Err("等待同步任务结束超时".to_string())
}

/// 把一次 job 的结束状态归类：认证失败优先，只有退出码 5 可重试。
pub fn outcome_of(status: &JobStatus, auth_rejected: bool, backend: SyncBackend) -> TaskOutcome {
    if status.success {
        return TaskOutcome::Success;
    }
    let auth_in_error = is_auth_failure(backend, "critical", &status.error)
        || is_auth_failure(backend, "error", &status.error);
    if auth_rejected || auth_in_error {
        return TaskOutcome::AuthRejected;
    }
    classify_failure(status.exit_code.unwrap_or(1), false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogVerdict {
    AuthRejected,
    Failure(SyncFailure),
    Ignore,
}

/// 处理一行 rclone JSON 日志：认证命中立即停；带 object/error 的失败条目单独标注、继续同步。
pub fn ingest_log_line(backend: SyncBackend, line: &str, at_ms: u64) -> LogVerdict {
    if is_auth_failure_line(backend, line) {
        return LogVerdict::AuthRejected;
    }
    match failure_from_log_line(line, at_ms) {
        Some(failure) => LogVerdict::Failure(failure),
        None => LogVerdict::Ignore,
    }
}
