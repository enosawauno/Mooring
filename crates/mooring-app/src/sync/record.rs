//! `engine.json`：守护与引擎的身份记录，以及按身份核对后的无主回收。
//!
//! 记录里的 pid 可能被系统复用，不能只凭 pid 杀进程；回收前要核对进程启动时间与可执行文件。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::htpasswd::{remove_htpasswd, HTPASSWD_FILE};

pub const ENGINE_RECORD_FILE: &str = "engine.json";
/// 进程启动时间允许的误差（毫秒）：ps 等来源的精度只到秒级。
const IDENTITY_TOLERANCE_MS: u64 = 3000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineRecord {
    pub guard_pid: u32,
    pub engine_pid: u32,
    pub port: u16,
    pub started_at: u64,
    pub executable: String,
    #[serde(default)]
    pub guard_executable: String,
}

impl EngineRecord {
    pub fn engine_matches(&self, pid: u32, started_at: u64, executable: &str) -> bool {
        pid == self.engine_pid
            && started_at.abs_diff(self.started_at) <= IDENTITY_TOLERANCE_MS
            && executable == self.executable
    }

    pub fn guard_matches(&self, pid: u32, started_at: u64, executable: &str) -> bool {
        pid == self.guard_pid
            && started_at.abs_diff(self.started_at) <= IDENTITY_TOLERANCE_MS
            && executable == self.guard_executable
    }
}

/// 进程的当前身份；探针取不到时返回 `None`，表示「无法确认」，不是「不存在」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub started_at: u64,
    pub executable: String,
}

pub trait ProcessProbe {
    fn identity(&self, pid: u32) -> Option<ProcessIdentity>;
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReclaimOutcome {
    pub removed_record: bool,
    pub killed_engine: Option<u32>,
}

pub fn record_path(state_dir: &Path) -> PathBuf {
    state_dir.join(ENGINE_RECORD_FILE)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

pub fn write_engine_record(state_dir: &Path, record: &EngineRecord) -> Result<(), String> {
    let text = serde_json::to_string(record).map_err(|err| format!("engine.json 序列化失败：{err}"))?;
    let path = record_path(state_dir);
    let tmp = path.with_extension("json.tmp");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("建不了状态目录：{err}"))?;
    }
    std::fs::write(&tmp, text).map_err(|err| format!("写不了 {}：{err}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|err| format!("改名失败：{err}"))
}

pub fn read_engine_record(state_dir: &Path) -> Option<EngineRecord> {
    let raw = std::fs::read_to_string(record_path(state_dir)).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn remove_engine_record(state_dir: &Path) {
    let _ = std::fs::remove_file(record_path(state_dir));
}

/// 启动或回收时调用：确认记录里的守护已不在（或 pid 已被别的进程复用）才回收。
/// 只有引擎身份也核对通过才会杀引擎；无法确认身份时宁可不杀，只清记录与 htpasswd。
pub fn reclaim_stale_engine(
    state_dir: &Path,
    probe: &dyn ProcessProbe,
    kill: &dyn Fn(u32),
) -> ReclaimOutcome {
    let Some(record) = read_engine_record(state_dir) else {
        return ReclaimOutcome::default();
    };

    if let Some(identity) = probe.identity(record.guard_pid) {
        if record.guard_matches(record.guard_pid, identity.started_at, &identity.executable) {
            return ReclaimOutcome::default();
        }
    }

    let mut killed_engine = None;
    if let Some(identity) = probe.identity(record.engine_pid) {
        if record.engine_matches(record.engine_pid, identity.started_at, &identity.executable) {
            kill(record.engine_pid);
            killed_engine = Some(record.engine_pid);
        }
    }
    remove_htpasswd(&state_dir.join(HTPASSWD_FILE));
    remove_engine_record(state_dir);
    ReclaimOutcome {
        removed_record: true,
        killed_engine,
    }
}
