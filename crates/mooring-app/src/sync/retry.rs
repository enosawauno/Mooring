//! 同步任务的重试/退避判定：一次触发内最多重试 5 次，认证失败立即停。

use std::time::Duration;

use mooring_cli::sync::SyncExit;

pub const MAX_RETRIES: u32 = 5;
pub const MAX_BACKOFF_SECS: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskOutcome {
    Success,
    Retryable,
    AuthRejected,
    Fatal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecision {
    DoneSuccess,
    AuthStop,
    GiveUp,
    RetryAfter(Duration),
}

/// 失败分类：认证命中优先于退出码；只有 `RetryError`(5) 可以重试。
pub fn classify_failure(exit_code: i32, auth_rejected: bool) -> TaskOutcome {
    if auth_rejected {
        TaskOutcome::AuthRejected
    } else if SyncExit::from_code(exit_code).is_retryable() {
        TaskOutcome::Retryable
    } else {
        TaskOutcome::Fatal
    }
}

/// 第 `attempt` 次失败后等待多久（1 次失败 → 1 秒，之后翻倍，封顶 30 秒）。
pub fn retry_delay(attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(6);
    let secs = 1u64.checked_shl(exponent).unwrap_or(MAX_BACKOFF_SECS);
    Duration::from_secs(secs.min(MAX_BACKOFF_SECS))
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RetryState {
    failures: u32,
}

impl RetryState {
    pub fn new() -> Self {
        RetryState::default()
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }

    pub fn record(&mut self, outcome: TaskOutcome) -> RetryDecision {
        match outcome {
            TaskOutcome::Success => {
                self.failures = 0;
                RetryDecision::DoneSuccess
            }
            TaskOutcome::AuthRejected => RetryDecision::AuthStop,
            TaskOutcome::Fatal => RetryDecision::GiveUp,
            TaskOutcome::Retryable => {
                self.failures += 1;
                if self.failures > MAX_RETRIES {
                    RetryDecision::GiveUp
                } else {
                    RetryDecision::RetryAfter(retry_delay(self.failures))
                }
            }
        }
    }
}
