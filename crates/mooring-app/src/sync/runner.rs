//! 同步任务执行编排：可达性 → 发起并轮询 job → 进度/日志落盘 → 失败分类与退避重试。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use mooring_cli::sync::{build_filter_rules, is_auth_failure, is_auth_failure_line};
use mooring_cli::{SyncBackend, SyncTask};

use super::launch::RemoteAuth;
use super::persist::{
    append_history, append_logs, append_timeline_event, failure_from_log_line, push_speed_sample,
    set_progress, SyncFailure, SyncHistoryEntry, SyncLogEntry, SyncProgress,
};
use super::rc::{stats_group, CopyRequest, JobStatus, RcClient, SyncStats};
use super::reachability::{probe_tcp, HostReachability, PROBE_TIMEOUT};
use super::retry::{RetryDecision, RetryState, TaskOutcome};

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

pub fn copy_request(
    task: &SyncTask,
    state_dir: &Path,
    auth: &RemoteAuth,
    dry_run: bool,
    filter_rules: Vec<String>,
) -> Result<CopyRequest, String> {
    CopyRequest::from_task(task, state_dir, auth, dry_run, filter_rules)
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

/// 把 job 的错误文本归类。RC 的 `job/status` 不带 rclone 退出码（实测只有
/// `finished/success/error`），所以只能按已观测的报文分类：
/// 认证命中优先；连接/超时类可重试；其余（如 `directory not found`）不重试。
pub fn classify_job_error(error: &str) -> TaskOutcome {
    let lower = error.to_ascii_lowercase();
    if lower.is_empty() {
        return TaskOutcome::Fatal;
    }
    const RETRYABLE: &[&str] = &[
        "connection refused",
        "connection reset",
        "connection timed out",
        "i/o timeout",
        "timeout",
        "no route to host",
        "network is unreachable",
        "temporary failure",
        "broken pipe",
        "unexpected eof",
    ];
    if RETRYABLE.iter().any(|needle| lower.contains(needle)) {
        TaskOutcome::Retryable
    } else {
        TaskOutcome::Fatal
    }
}

/// 把一次 job 的结束状态归类：认证失败优先，其次按错误报文分可重试/永久失败。
pub fn outcome_of(status: &JobStatus, auth_rejected: bool, backend: SyncBackend) -> TaskOutcome {
    if status.success {
        return TaskOutcome::Success;
    }
    let auth_in_error = is_auth_failure(backend, "critical", &status.error)
        || is_auth_failure(backend, "error", &status.error);
    if auth_rejected || auth_in_error {
        return TaskOutcome::AuthRejected;
    }
    classify_job_error(&status.error)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogVerdict {
    AuthRejected,
    Failure(SyncFailure),
    Ignore,
}

/// 处理一行 rclone JSON 日志：认证命中立即停；带 object 的失败条目单独标注、继续同步。
pub fn ingest_log_line(backend: SyncBackend, line: &str, at_ms: u64) -> LogVerdict {
    if is_auth_failure_line(backend, line) {
        return LogVerdict::AuthRejected;
    }
    match failure_from_log_line(line, at_ms) {
        Some(failure) => LogVerdict::Failure(failure),
        None => LogVerdict::Ignore,
    }
}

/// 增量读取引擎原始日志，供单次任务消费认证失败与逐文件失败事件。
struct LogTail {
    path: Option<PathBuf>,
    offset: u64,
}

impl LogTail {
    fn new(path: Option<&Path>) -> Self {
        LogTail {
            path: path.map(PathBuf::from),
            offset: 0,
        }
    }

    fn drain(
        &mut self,
        backend: SyncBackend,
        at_ms: u64,
        failures: &mut Vec<SyncFailure>,
    ) -> bool {
        let Some(path) = self.path.clone() else {
            return false;
        };
        let Ok(mut file) = File::open(&path) else {
            return false;
        };
        let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        if len < self.offset {
            self.offset = 0;
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return false;
        }
        let mut text = String::new();
        if file.read_to_string(&mut text).is_err() {
            return false;
        }
        let complete = text.rfind('\n').map(|index| index + 1).unwrap_or(0);
        self.offset += complete as u64;
        let mut auth = false;
        for line in text[..complete].lines() {
            match ingest_log_line(backend, line, at_ms) {
                LogVerdict::AuthRejected => auth = true,
                LogVerdict::Failure(failure) => failures.push(failure),
                LogVerdict::Ignore => {}
            }
        }
        auth
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Success,
    Previewed,
    AuthRejected,
    Failed,
    SkippedUnreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    pub status: RunStatus,
    pub attempts: u32,
    pub bytes: u64,
    pub files: u64,
    pub failures: Vec<SyncFailure>,
    pub message: String,
}

pub struct TaskRunRequest<'a> {
    pub task: &'a SyncTask,
    pub state_dir: &'a Path,
    /// 本次运行的凭据（obscured），由调用方在真正访问目标端时从 Vault 取出。
    pub auth: &'a RemoteAuth,
    pub dry_run: bool,
    pub run_id: u64,
    pub now_ms: u64,
    pub poll_interval: Duration,
    pub max_polls: u32,
    pub engine_log: Option<&'a Path>,
}

fn progress_from_stats(
    task_id: &str,
    state: &str,
    at_ms: u64,
    stats: &SyncStats,
    speed_samples: &[u64],
) -> SyncProgress {
    let mut progress = SyncProgress::new(task_id, state, at_ms);
    progress.bytes = stats.bytes;
    progress.total_bytes = stats.total_bytes;
    progress.speed = stats.speed;
    progress.speed_samples = speed_samples.to_vec();
    progress.elapsed_ms = stats.elapsed_ms;
    progress.transfers = stats.transfers;
    progress.total_transfers = stats.total_transfers;
    progress.errors = stats.errors;
    progress.eta_secs = if stats.speed > 0.0 && stats.total_bytes > stats.bytes {
        Some(((stats.total_bytes - stats.bytes) as f64 / stats.speed) as u64)
    } else {
        None
    };
    progress
}

fn persist_failures(
    state_dir: &Path,
    task_id: &str,
    run_id: u64,
    failures: &[SyncFailure],
) -> Result<(), String> {
    if failures.is_empty() {
        return Ok(());
    }
    let entries: Vec<SyncLogEntry> = failures
        .iter()
        .map(|failure| SyncLogEntry {
            task_id: task_id.to_string(),
            run_id,
            at_ms: failure.at_ms,
            kind: "failure".to_string(),
            path: Some(failure.path.clone()),
            reason: Some(failure.reason.clone()),
        })
        .collect();
    append_logs(state_dir, &entries)
}

fn finish(
    request: &TaskRunRequest<'_>,
    status: RunStatus,
    attempts: u32,
    stats: &SyncStats,
    speed_samples: &[u64],
    failures: &[SyncFailure],
    message: &str,
    result: &str,
    progress_state: &str,
    timeline_event: &str,
) -> Result<RunReport, String> {
    let task = request.task;
    let mut progress =
        progress_from_stats(&task.id, progress_state, request.now_ms, stats, speed_samples);
    progress.message = message.to_string();
    progress.failures = failures.to_vec();
    set_progress(request.state_dir, progress)?;
    persist_failures(request.state_dir, &task.id, request.run_id, failures)?;
    append_history(
        request.state_dir,
        SyncHistoryEntry {
            task_id: task.id.clone(),
            run_id: request.run_id,
            at_ms: request.now_ms,
            result: result.to_string(),
            bytes: stats.bytes,
            files: stats.transfers,
            failures: failures.len() as u64,
            message: message.to_string(),
        },
    )?;
    append_timeline_event(
        request.state_dir,
        timeline_event,
        Some(&task.id),
        if message.is_empty() { None } else { Some(message) },
        request.now_ms,
    )?;
    Ok(RunReport {
        status,
        attempts,
        bytes: stats.bytes,
        files: stats.transfers,
        failures: failures.to_vec(),
        message: message.to_string(),
    })
}

/// 执行一次同步任务触发的完整循环：可达性检查 → 尝试（含退避重试）→ 落盘。
pub fn run_task(
    client: &RcClient,
    request: &TaskRunRequest<'_>,
    reachability: &mut HostReachability,
    sleep: &mut dyn FnMut(Duration),
) -> Result<RunReport, String> {
    let task = request.task;
    let mut reach_probe = |host: &str, port: u16| probe_tcp(host, port, PROBE_TIMEOUT);
    let reach = reachability.check(&task.host, task.port, request.now_ms, &mut reach_probe);
    if !reach.reachable {
        let progress = {
            let mut progress = SyncProgress::new(&task.id, "skipped", request.now_ms);
            progress.message = "目标不可达，跳过本次".to_string();
            progress
        };
        set_progress(request.state_dir, progress)?;
        if reach.warn_unreachable {
            append_timeline_event(
                request.state_dir,
                "unreachable",
                Some(&task.id),
                Some(&format!("{}:{}", task.host, task.port)),
                request.now_ms,
            )?;
        }
        return Ok(RunReport {
            status: RunStatus::SkippedUnreachable,
            attempts: 0,
            bytes: 0,
            files: 0,
            failures: Vec::new(),
            message: "目标不可达，跳过本次".to_string(),
        });
    }

    let case_exclusions = super::precheck::excluded_paths(request.state_dir, &task.id);
    let filter_rules = build_filter_rules(task, &case_exclusions);
    let initial_state = if request.dry_run { "dry_run" } else { "running" };
    set_progress(
        request.state_dir,
        progress_from_stats(&task.id, initial_state, request.now_ms, &SyncStats::default(), &[]),
    )?;
    append_timeline_event(
        request.state_dir,
        "started",
        Some(&task.id),
        None,
        request.now_ms,
    )?;

    let mut retry = RetryState::new();
    let mut attempts = 0u32;
    let mut failures: Vec<SyncFailure> = Vec::new();
    let mut speed_samples: Vec<u64> = Vec::new();
    let mut next_sample_ms = 0u64;
    let mut log_tail = LogTail::new(request.engine_log);

    loop {
        attempts += 1;
        next_sample_ms = 0;
        let group = stats_group(&task.id, request.run_id, attempts);
        let copy = copy_request(
            task,
            request.state_dir,
            request.auth,
            request.dry_run,
            filter_rules.clone(),
        )?
        .with_group(group.clone());
        let jobid = client.start_copy(&copy).map_err(|err| err.to_string())?;
        let mut auth_hit = false;
        let mut stats = SyncStats::default();
        let mut status;
        let mut poll = 0u32;
        loop {
            status = client.job_status(jobid).map_err(|err| err.to_string())?;
            if log_tail.drain(task.backend, request.now_ms, &mut failures) {
                auth_hit = true;
            }
            if let Ok(current) = client.stats(&group) {
                stats = current;
                if !request.dry_run
                    && (next_sample_ms == 0 || stats.elapsed_ms >= next_sample_ms)
                {
                    push_speed_sample(&mut speed_samples, stats.speed);
                    next_sample_ms = stats.elapsed_ms.saturating_add(1000);
                }
                let running_state = if request.dry_run { "dry_run" } else { "running" };
                let mut progress = progress_from_stats(
                    &task.id,
                    running_state,
                    request.now_ms,
                    &stats,
                    &speed_samples,
                );
                progress.failures = failures.clone();
                set_progress(request.state_dir, progress)?;
            }
            poll += 1;
            if status.finished {
                break;
            }
            if poll >= request.max_polls {
                let report = finish(
                    request,
                    RunStatus::Failed,
                    attempts,
                    &stats,
                    &speed_samples,
                    &failures,
                    "等待同步任务结束超时",
                    "failed",
                    "failed",
                    "failed",
                )?;
                return Ok(report);
            }
            sleep(request.poll_interval);
        }
        if log_tail.drain(task.backend, request.now_ms, &mut failures) {
            auth_hit = true;
        }

        let outcome = outcome_of(&status, auth_hit, task.backend);
        match outcome {
            TaskOutcome::Success => {
                let (status_kind, result, progress_state, event) = if request.dry_run {
                    (RunStatus::Previewed, "dry_run", "dry_run", "previewed")
                } else {
                    (RunStatus::Success, "success", "success", "done")
                };
                return finish(
                    request,
                    status_kind,
                    attempts,
                    &stats,
                    &speed_samples,
                    &failures,
                    "",
                    result,
                    progress_state,
                    event,
                );
            }
            TaskOutcome::AuthRejected => {
                return finish(
                    request,
                    RunStatus::AuthRejected,
                    attempts,
                    &stats,
                    &speed_samples,
                    &failures,
                    &status.error,
                    "snagged",
                    "snagged",
                    "failed",
                );
            }
            TaskOutcome::Retryable | TaskOutcome::Fatal => {
                match retry.record(outcome) {
                    RetryDecision::RetryAfter(delay) => {
                        let mut progress = progress_from_stats(
                            &task.id,
                            "retrying",
                            request.now_ms,
                            &stats,
                            &speed_samples,
                        );
                        progress.message = status.error.clone();
                        progress.failures = failures.clone();
                        set_progress(request.state_dir, progress)?;
                        sleep(delay);
                    }
                    RetryDecision::DoneSuccess => {}
                    RetryDecision::AuthStop => {
                        return finish(
                            request,
                            RunStatus::AuthRejected,
                            attempts,
                            &stats,
                            &speed_samples,
                            &failures,
                            &status.error,
                            "snagged",
                            "snagged",
                            "failed",
                        );
                    }
                    RetryDecision::GiveUp => {
                        return finish(
                            request,
                            RunStatus::Failed,
                            attempts,
                            &stats,
                            &speed_samples,
                            &failures,
                            &status.error,
                            "failed",
                            "failed",
                            "failed",
                        );
                    }
                }
            }
        }
    }
}
