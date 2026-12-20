//! 同步状态落盘：进度、历史、日志、时间线。
//!
//! 进度是单文件 JSON，UI 读本地文件；历史与日志是 JSONL，按 50 次 / 30 天滚动清理；
//! 时间线复用现有 4 MiB 滚动文件，只写关键事件，与挂载事件分字段区分。

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const PROGRESS_FILE: &str = "sync-progress.json";
pub const HISTORY_FILE: &str = "sync-history.jsonl";
pub const LOG_FILE: &str = "sync-log.jsonl";
pub const TIMELINE_FILE: &str = "timeline.jsonl";
pub const TIMELINE_PREV_FILE: &str = "timeline.1.jsonl";
pub const RETENTION_LIMIT_RUNS: usize = 50;
pub const RETENTION_WINDOW_MS: u64 = 30 * 24 * 60 * 60 * 1000;
pub const TIMELINE_MAX_BYTES: u64 = 4 * 1024 * 1024;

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
            transfers: 0,
            total_transfers: 0,
            errors: 0,
            eta_secs: None,
            message: String::new(),
            failures: Vec::new(),
        }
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

fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("建不了目录：{err}"))?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|err| format!("写不了 {}：{err}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|err| format!("改名失败：{err}"))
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

/// 日志清理：某任务只留最近 50 次触发且不早于 30 天的条目；其它任务原样保留。
pub fn prune_logs(entries: Vec<SyncLogEntry>, task_id: &str, now_ms: u64) -> Vec<SyncLogEntry> {
    let cutoff = now_ms.saturating_sub(RETENTION_WINDOW_MS);
    let mut runs: BTreeMap<u64, u64> = BTreeMap::new();
    for entry in entries
        .iter()
        .filter(|entry| entry.task_id == task_id && entry.at_ms >= cutoff)
    {
        let slot = runs.entry(entry.run_id).or_insert(0);
        *slot = (*slot).max(entry.at_ms);
    }
    let mut ordered: Vec<(u64, u64)> = runs.into_iter().collect();
    ordered.sort_by_key(|(_, at)| *at);
    if ordered.len() > RETENTION_LIMIT_RUNS {
        let cut = ordered.len() - RETENTION_LIMIT_RUNS;
        ordered.drain(0..cut);
    }
    let keep: Vec<u64> = ordered.into_iter().map(|(run_id, _)| run_id).collect();
    entries
        .into_iter()
        .filter(|entry| entry.task_id != task_id || keep.contains(&entry.run_id))
        .collect()
}

pub fn append_logs(state_dir: &Path, new_entries: &[SyncLogEntry]) -> Result<(), String> {
    if new_entries.is_empty() {
        return Ok(());
    }
    let path = state_dir.join(LOG_FILE);
    let mut entries = read_jsonl::<SyncLogEntry>(&path);
    let now_ms = new_entries
        .iter()
        .map(|entry| entry.at_ms)
        .max()
        .unwrap_or(0);
    let task_id = new_entries[0].task_id.clone();
    entries.extend(new_entries.iter().cloned());
    let kept = prune_logs(entries, &task_id, now_ms);
    write_jsonl(&path, &kept)
}

pub fn read_logs(state_dir: &Path) -> Vec<SyncLogEntry> {
    read_jsonl(&state_dir.join(LOG_FILE))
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
