//! 宿主层的小工具：时间线读取、打开路径、互斥锁。
//!
//! 拆出来只为控制 host.rs 的长度；这里没有状态，也不认识 Host。

use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use crate::dto::TimelineRow;

/// 时间线：只读已经落盘的那份，倒序取最近 `limit` 行。
pub fn read_timeline(state_dir: &Path, limit: usize) -> Vec<TimelineRow> {
    let Ok(text) = std::fs::read_to_string(state_dir.join("timeline.jsonl")) else {
        return Vec::new();
    };
    let mut rows: Vec<TimelineRow> = text.lines().filter_map(parse_line).collect();
    rows.reverse();
    rows.truncate(limit);
    rows
}

pub(crate) fn parse_line(line: &str) -> Option<TimelineRow> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let at = value.get("at")?.as_u64()?;
    let what = value.get("what")?.as_str()?.to_string();
    if what != "dropout" && what != "recovered" {
        return None;
    }
    Some(TimelineRow {
        at,
        host: value.get("host")?.as_str()?.to_string(),
        share: value.get("share")?.as_str()?.to_string(),
        what,
    })
}

pub fn open_path(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg(path);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("explorer");
        command.arg(path);
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("打不开 {}：{err}", path.display()))
}

pub fn interval_secs(interval: mooring_core::Interval) -> u64 {
    match interval {
        mooring_core::Interval::Secs15 => 15,
        mooring_core::Interval::Secs30 => 30,
        mooring_core::Interval::Custom(secs) => secs,
    }
}

pub fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|poison| poison.into_inner())
}
