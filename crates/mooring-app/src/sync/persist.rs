//! 同步状态落盘：进度、历史、日志、时间线。
//!
//! 进度是单文件 JSON，UI 读本地文件；历史与日志是 JSONL，按 50 次 / 30 天滚动清理；
//! 时间线复用现有 4 MiB 滚动文件，只写关键事件，与挂载事件分字段区分。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const PROGRESS_FILE: &str = "sync-progress.json";
pub const HISTORY_FILE: &str = "sync-history.jsonl";
pub const LOG_DIR: &str = "sync-logs";
pub const TIMELINE_FILE: &str = "timeline.jsonl";
pub const TIMELINE_PREV_FILE: &str = "timeline.1.jsonl";
pub const RETENTION_LIMIT_RUNS: usize = 50;
/// 速度曲线固定窗口：每秒一点，共 60 点。
pub const SPEED_SAMPLES_MAX: usize = 60;
pub const RETENTION_WINDOW_MS: u64 = 30 * 24 * 60 * 60 * 1000;
pub const TIMELINE_MAX_BYTES: u64 = 4 * 1024 * 1024;

static STATE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn state_lock() -> MutexGuard<'static, ()> {
    STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncFailure {
    pub path: String,
    pub reason: String,
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncProgress {
    pub task_id: String,
    pub state: String,
    pub at_ms: u64,
    pub bytes: u64,
    pub total_bytes: u64,
    pub speed: f64,
    /// 每秒一次的原始速度采样（字节/秒），最近 60 个点。
    #[serde(default)]
    pub speed_samples: Vec<u64>,
    /// 本次尝试已运行毫秒数，完成态用 bytes / elapsed_ms 算平均速度。
    #[serde(default)]
    pub elapsed_ms: u64,
    pub transfers: u64,
    pub total_transfers: u64,
    pub errors: u64,
    pub eta_secs: Option<u64>,
    pub message: String,
    pub failures: Vec<SyncFailure>,
}

impl SyncProgress {
    pub fn new(task_id: &str, state: &str, at_ms: u64) -> Self {
        SyncProgress {
            task_id: task_id.to_string(),
            state: state.to_string(),
            at_ms,
            bytes: 0,
            total_bytes: 0,
            speed: 0.0,
            speed_samples: Vec::new(),
            elapsed_ms: 0,
            transfers: 0,
            total_transfers: 0,
            errors: 0,
            eta_secs: None,
            message: String::new(),
            failures: Vec::new(),
        }
    }
}

/// 追加一个速度采样：非有限、负数与 0 一律按 0 记；只留最近 60 点。
pub fn push_speed_sample(samples: &mut Vec<u64>, bytes_per_sec: f64) {
    let value = if bytes_per_sec.is_finite() && bytes_per_sec > 0.0 {
        bytes_per_sec.round().min(1e15) as u64
    } else {
        0
    };
    samples.push(value);
    if samples.len() > SPEED_SAMPLES_MAX {
        let excess = samples.len() - SPEED_SAMPLES_MAX;
        samples.drain(..excess);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncHistoryEntry {
    pub task_id: String,
    pub run_id: u64,
    pub at_ms: u64,
    pub result: String,
    pub bytes: u64,
    pub files: u64,
    pub failures: u64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncLogEntry {
    pub task_id: String,
    pub run_id: u64,
    pub at_ms: u64,
    pub kind: String,
    pub path: Option<String>,
    pub reason: Option<String>,
}

pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("建不了目录：{err}"))?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("state");
    let tmp = path.with_file_name(format!("{file_name}.{}.{seq}.tmp", std::process::id()));
    std::fs::write(&tmp, text).map_err(|err| format!("写不了 {}：{err}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        format!("改名失败：{err}")
    })
}

fn read_jsonl<T: for<'de> Deserialize<'de>>(path: &Path) -> Vec<T> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str(line.trim()).ok())
        .collect()
}

fn write_jsonl<T: Serialize>(path: &Path, items: &[T]) -> Result<(), String> {
    let mut out = String::new();
    for item in items {
        let line = serde_json::to_string(item).map_err(|err| format!("序列化失败：{err}"))?;
        out.push_str(&line);
        out.push('\n');
    }
    write_atomic(path, &out)
}

pub fn read_progress(state_dir: &Path) -> BTreeMap<String, SyncProgress> {
    let path = state_dir.join(PROGRESS_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn write_progress(
    state_dir: &Path,
    progress: &BTreeMap<String, SyncProgress>,
) -> Result<(), String> {
    let text = serde_json::to_string_pretty(progress)
        .map_err(|err| format!("进度序列化失败：{err}"))?;
    write_atomic(&state_dir.join(PROGRESS_FILE), &format!("{text}\n"))
}

pub fn set_progress(state_dir: &Path, progress: SyncProgress) -> Result<(), String> {
    let _guard = state_lock();
    let mut map = read_progress(state_dir);
    map.insert(progress.task_id.clone(), progress);
    write_progress(state_dir, &map)
}

/// 历史清理：只留某任务的最近 50 次且不早于 30 天；其它任务的行原样保留。
pub fn prune_history(
    entries: Vec<SyncHistoryEntry>,
    task_id: &str,
    now_ms: u64,
) -> Vec<SyncHistoryEntry> {
    let cutoff = now_ms.saturating_sub(RETENTION_WINDOW_MS);
    let mut mine: Vec<&SyncHistoryEntry> = entries
        .iter()
        .filter(|entry| entry.task_id == task_id && entry.at_ms >= cutoff)
        .collect();
    mine.sort_by_key(|entry| entry.at_ms);
    if mine.len() > RETENTION_LIMIT_RUNS {
        let cut = mine.len() - RETENTION_LIMIT_RUNS;
        mine.drain(0..cut);
    }
    let keep: Vec<u64> = mine.iter().map(|entry| entry.run_id).collect();
    entries
        .into_iter()
        .filter(|entry| entry.task_id != task_id || keep.contains(&entry.run_id))
        .collect()
}

pub fn append_history(state_dir: &Path, entry: SyncHistoryEntry) -> Result<(), String> {
    let _guard = state_lock();
    let path = state_dir.join(HISTORY_FILE);
    let mut entries = read_jsonl::<SyncHistoryEntry>(&path);
    let now_ms = entry.at_ms;
    let task_id = entry.task_id.clone();
    entries.push(entry);
    let kept = prune_history(entries, &task_id, now_ms);
    write_jsonl(&path, &kept)
}

pub fn read_history(state_dir: &Path) -> Vec<SyncHistoryEntry> {
    read_jsonl(&state_dir.join(HISTORY_FILE))
}

/// 源或目标位置变更后清掉该任务的全部历史：下一次执行回到首次预演并重新询问冲突处理方式。
pub fn reset_task_history(state_dir: &Path, task_id: &str) -> Result<(), String> {
    let _guard = state_lock();
    let path = state_dir.join(HISTORY_FILE);
    let entries = read_jsonl::<SyncHistoryEntry>(&path);
    let kept: Vec<SyncHistoryEntry> = entries
        .into_iter()
        .filter(|entry| entry.task_id != task_id)
        .collect();
    write_jsonl(&path, &kept)
}

fn fnv1a(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn log_dir(state_dir: &Path) -> PathBuf {
    state_dir.join(LOG_DIR)
}

fn log_file_path(state_dir: &Path, task_id: &str, run_id: u64) -> PathBuf {
    log_dir(state_dir).join(format!("{:016x}-{run_id}.jsonl", fnv1a(task_id)))
}

/// 日志按「一次任务一份」存 `sync-logs/`，每任务保留最近 50 次且不早于 30 天。
pub fn append_logs(state_dir: &Path, new_entries: &[SyncLogEntry]) -> Result<(), String> {
    if new_entries.is_empty() {
        return Ok(());
    }
    let tasks = append_log_rows(state_dir, new_entries)?;
    let now_ms = new_entries.iter().map(|entry| entry.at_ms).max().unwrap_or(0);
    for task_id in tasks {
        prune_log_files(state_dir, &task_id, now_ms)?;
    }
    Ok(())
}

/// 运行中逐批落盘：只追加不清理。清理会遍历并解析该任务全部历史日志文件，
/// 放到每个轮询批次里做会让正在同步的任务反复读盘；收尾时由 `prune_task_logs` 统一清。
pub fn append_logs_streaming(state_dir: &Path, new_entries: &[SyncLogEntry]) -> Result<(), String> {
    append_log_rows(state_dir, new_entries).map(|_| ())
}

/// 同步收尾时按保留规则清理一次该任务的旧日志文件。
pub fn prune_task_logs(state_dir: &Path, task_id: &str, now_ms: u64) -> Result<(), String> {
    prune_log_files(state_dir, task_id, now_ms)
}

fn append_log_rows(
    state_dir: &Path,
    new_entries: &[SyncLogEntry],
) -> Result<BTreeSet<String>, String> {
    if new_entries.is_empty() {
        return Ok(BTreeSet::new());
    }
    let _guard = state_lock();
    let dir = log_dir(state_dir);
    std::fs::create_dir_all(&dir).map_err(|err| format!("建不了日志目录：{err}"))?;

    let mut groups: BTreeMap<(String, u64), Vec<&SyncLogEntry>> = BTreeMap::new();
    let mut tasks: BTreeSet<String> = BTreeSet::new();
    for entry in new_entries {
        groups
            .entry((entry.task_id.clone(), entry.run_id))
            .or_default()
            .push(entry);
        tasks.insert(entry.task_id.clone());
    }

    for ((task_id, run_id), entries) in groups {
        let path = log_file_path(state_dir, &task_id, run_id);
        let mut text = String::new();
        for entry in entries {
            let line = serde_json::to_string(entry).map_err(|err| format!("序列化失败：{err}"))?;
            text.push_str(&line);
            text.push('\n');
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|err| format!("写不了 {}：{err}", path.display()))?;
        file.write_all(text.as_bytes())
            .map_err(|err| format!("写不了 {}：{err}", path.display()))?;
    }
    Ok(tasks)
}

fn prune_log_files(state_dir: &Path, task_id: &str, now_ms: u64) -> Result<(), String> {
    let dir = log_dir(state_dir);
    let Ok(read_dir) = std::fs::read_dir(&dir) else {
        return Ok(());
    };
    let cutoff = now_ms.saturating_sub(RETENTION_WINDOW_MS);
    let mut runs: Vec<(u64, u64, PathBuf)> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let entries: Vec<SyncLogEntry> = read_jsonl(&path);
        let mine: Vec<&SyncLogEntry> = entries
            .iter()
            .filter(|entry| entry.task_id == task_id)
            .collect();
        let Some(first) = mine.first() else {
            continue;
        };
        let latest = mine.iter().map(|entry| entry.at_ms).max().unwrap_or(first.at_ms);
        if latest < cutoff {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        runs.push((latest, first.run_id, path));
    }
    runs.sort_by_key(|(at_ms, run_id, _)| (*at_ms, *run_id));
    if runs.len() > RETENTION_LIMIT_RUNS {
        let cut = runs.len() - RETENTION_LIMIT_RUNS;
        for (_, _, path) in runs.drain(0..cut) {
            let _ = std::fs::remove_file(path);
        }
    }
    Ok(())
}

pub fn read_logs(state_dir: &Path) -> Vec<SyncLogEntry> {
    let dir = log_dir(state_dir);
    let Ok(read_dir) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        out.extend(read_jsonl::<SyncLogEntry>(&path));
    }
    out.sort_by_key(|entry| (entry.at_ms, entry.run_id));
    out
}

/// 某任务最近一次运行的逐文件日志：只读最新 run 的那份文件，并保留末尾 `limit` 条。
///
/// 详情页要的是「这次任务执行到哪了」；若把所有历史运行的全部文件事件都读出来，
/// INFO 级日志会随文件数增长到从磁盘读到界面都卡住。返回的条数按发生顺序排列，
/// 第二项是本次运行的原始总条数，供界面判断是否发生了截断。
pub fn read_latest_run_logs(
    state_dir: &Path,
    task_id: &str,
    limit: usize,
) -> (Vec<SyncLogEntry>, usize) {
    let dir = log_dir(state_dir);
    let Ok(read_dir) = std::fs::read_dir(&dir) else {
        return (Vec::new(), 0);
    };
    let prefix = format!("{:016x}-", fnv1a(task_id));
    let mut latest: Option<(u64, PathBuf)> = None;
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(run_id) = name
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".jsonl"))
            .and_then(|text| text.parse::<u64>().ok())
        else {
            continue;
        };
        if latest.as_ref().map_or(true, |(best, _)| run_id > *best) {
            latest = Some((run_id, path));
        }
    }
    let Some((_, path)) = latest else {
        return (Vec::new(), 0);
    };
    let mut rows: Vec<SyncLogEntry> = read_jsonl::<SyncLogEntry>(&path)
        .into_iter()
        .filter(|entry| entry.task_id == task_id)
        .collect();
    let total = rows.len();
    if limit > 0 && rows.len() > limit {
        let cut = rows.len() - limit;
        rows.drain(0..cut);
    }
    (rows, total)
}

/// 逐文件成功事件的类型：rclone INFO 级 `Copied/Deleted/Moved` 各占一行。
///
/// 只记动作与路径，不记字节数——那是汇总的事，文件级只要「哪个文件、怎么了」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileEventKind {
    Copied,
    Deleted,
    Moved,
}

impl FileEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FileEventKind::Copied => "copied",
            FileEventKind::Deleted => "deleted",
            FileEventKind::Moved => "moved",
        }
    }
}

/// 一条逐文件成功事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEvent {
    pub kind: FileEventKind,
    pub path: String,
    /// 原文动作（如 `a.txt: Copied (new)`），界面照原样显示。
    pub reason: String,
}

/// 从 rclone `--use-json-log` 的 INFO 事件取逐文件成功条目。
///
/// 只有 level=info 且带 object 且 msg 命中 Copied/Deleted/Moved 才算；
/// 汇总行、Notice、错误行都不算——错误由失败解析器单独处理，不能重复进成功列表。
pub fn file_event_from_log_line(line: &str, at_ms: u64) -> Option<FileEvent> {
    let _ = at_ms;
    let value: Value = serde_json::from_str(line).ok()?;
    let level = value.get("level")?.as_str()?;
    if !level.eq_ignore_ascii_case("info") {
        return None;
    }
    let path = value.get("object")?.as_str()?.trim().to_string();
    if path.is_empty() {
        return None;
    }
    let msg = value.get("msg")?.as_str()?.trim();
    if msg.is_empty() {
        return None;
    }
    let kind = if msg.contains("Copied") {
        FileEventKind::Copied
    } else if msg.contains("Deleted") {
        FileEventKind::Deleted
    } else if msg.contains("Moved") || msg.contains("Renamed") {
        FileEventKind::Moved
    } else {
        return None;
    };
    let reason = if msg.contains(':') {
        msg.to_string()
    } else {
        format!("{path}: {msg}")
    };
    Some(FileEvent {
        kind,
        path,
        reason,
    })
}

/// 从 rclone `--use-json-log` 的逐条错误事件取结构化失败条目。
pub fn failure_from_log_line(line: &str, at_ms: u64) -> Option<SyncFailure> {
    let value: Value = serde_json::from_str(line).ok()?;
    let level = value.get("level")?.as_str()?;
    if !level.eq_ignore_ascii_case("error") && !level.eq_ignore_ascii_case("critical") {
        return None;
    }
    let path = value.get("object")?.as_str()?.trim().to_string();
    let reason = value
        .get("error")
        .and_then(Value::as_str)
        .or_else(|| value.get("msg").and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_string();
    if path.is_empty() || reason.is_empty() {
        return None;
    }
    Some(SyncFailure {
        path,
        reason,
        at_ms,
    })
}

/// 时间线关键事件：任务开始/完成/失败、引擎重启、连续不可达告警。
pub fn timeline_event_line(
    event: &str,
    task_id: Option<&str>,
    reason: Option<&str>,
    at_ms: u64,
) -> String {
    let mut object = serde_json::Map::new();
    object.insert("at".to_string(), json!(at_ms));
    object.insert("what".to_string(), json!(format!("sync: {event}")));
    if let Some(task_id) = task_id {
        object.insert("task".to_string(), json!(task_id));
    }
    if let Some(reason) = reason {
        object.insert("reason".to_string(), json!(reason));
    }
    Value::Object(object).to_string()
}

pub fn append_timeline_event(
    state_dir: &Path,
    event: &str,
    task_id: Option<&str>,
    reason: Option<&str>,
    at_ms: u64,
) -> Result<(), String> {
    let line = timeline_event_line(event, task_id, reason, at_ms);
    append_timeline_raw(state_dir, &line, TIMELINE_MAX_BYTES)
}

fn timeline_path(state_dir: &Path) -> PathBuf {
    state_dir.join(TIMELINE_FILE)
}

/// 复用现有时间线文件与滚动策略：超过上限就把当前文件滚成 `timeline.1.jsonl`。
pub fn append_timeline_raw(state_dir: &Path, line: &str, max_bytes: u64) -> Result<(), String> {
    let _guard = state_lock();
    std::fs::create_dir_all(state_dir).map_err(|err| format!("建不了状态目录：{err}"))?;
    let path = timeline_path(state_dir);
    if std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0) > max_bytes {
        let prev = state_dir.join(TIMELINE_PREV_FILE);
        let _ = std::fs::remove_file(&prev);
        let _ = std::fs::rename(&path, &prev);
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|err| format!("打不开时间线：{err}"))?;
    writeln!(file, "{line}").map_err(|err| format!("时间线写入失败：{err}"))
}

/// 任务是否已有真实传输历史（dry-run 记录不算）。
pub fn has_real_history(state_dir: &Path, task_id: &str) -> bool {
    read_history(state_dir)
        .iter()
        .any(|row| row.task_id == task_id && row.result != "dry_run")
}

/// 自动触发失败时写入进度与时间线，界面据此显示失败原因。
pub fn record_failure(state_dir: &Path, task_id: &str, reason: &str, at_ms: u64) {
    let mut progress = SyncProgress::new(task_id, "failed", at_ms);
    progress.message = format!("触发失败：{reason}");
    let _ = set_progress(state_dir, progress);
    let _ = append_timeline_event(state_dir, "failed", Some(task_id), Some(reason), at_ms);
}
