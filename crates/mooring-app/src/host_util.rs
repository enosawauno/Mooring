//! 宿主层的小工具：共享日志读取、打开路径、互斥锁。
//!
//! 拆出来只为控制 host.rs 的长度；这里没有状态，也不认识 Host。

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use crate::dto::ShareLogRow;

/// 单个共享的全部事件日志，按时间正序，最多 `limit` 行。
///
/// 连 `warn` 与 `intent` 也读，排查「为什么连不上」靠的正是那几行。
pub fn read_share_log(state_dir: &Path, host: &str, share: &str, limit: usize) -> Vec<ShareLogRow> {
    let Ok(file) = std::fs::File::open(state_dir.join("timeline.jsonl")) else {
        return Vec::new();
    };
    let mut rows: Vec<ShareLogRow> = Vec::new();
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        let Some((line_host, line_share, row)) = parse_log_line(&line) else {
            continue;
        };
        if line_host == host && line_share == share {
            rows.push(row);
        }
    }
    if rows.len() > limit {
        let cut = rows.len() - limit;
        rows.drain(0..cut);
    }
    rows
}

fn parse_log_line(line: &str) -> Option<(String, String, ShareLogRow)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let at = value.get("at")?.as_u64()?;
    let host = value.get("host")?.as_str()?.to_string();
    let share = value.get("share")?.as_str()?.to_string();
    let what = value.get("what")?.as_str()?;
    let (kind, text) = match what {
        "dropout" => ("dropout", "已断开".to_string()),
        "recovered" => ("recovered", "已恢复".to_string()),
        "connected" => ("connected", "已连接".to_string()),
        other => {
            if let Some(reason) = other.strip_prefix("warn: ") {
                ("warn", reason.to_string())
            } else if let Some(intent) = other.strip_prefix("intent: ") {
                let text = match intent {
                    "mounted" => "标记为挂载".to_string(),
                    "unmounted" => "标记为卸载".to_string(),
                    _ => intent.to_string(),
                };
                ("intent", text)
            } else {
                ("other", other.to_string())
            }
        }
    };
    Some((host, share, ShareLogRow { at, kind: kind.to_string(), text }))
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

// 汇总与筛选的配对规则必须被外部测试文件锁住，不能只留内联用例。
#[cfg(test)]
#[path = "host_util_tests.rs"]
mod tests;
