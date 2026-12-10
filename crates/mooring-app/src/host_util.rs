//! 宿主层的小工具：时间线读取、打开路径、互斥锁。
//!
//! 拆出来只为控制 host.rs 的长度；这里没有状态，也不认识 Host。

use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use crate::dto::{ShareLogRow, TimelineRow};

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

/// 单个共享的全部事件日志，按时间正序，最多 `limit` 行。
///
/// 与时间线页不同：这里连 `warn` 与 `intent` 也读，排查「为什么连不上」靠的正是那几行。
pub fn read_share_log(state_dir: &Path, host: &str, share: &str, limit: usize) -> Vec<ShareLogRow> {
    let Ok(text) = std::fs::read_to_string(state_dir.join("timeline.jsonl")) else {
        return Vec::new();
    };
    let mut rows: Vec<ShareLogRow> = text
        .lines()
        .filter_map(parse_log_line)
        .filter(|(line_host, line_share, _)| line_host == host && line_share == share)
        .map(|(_, _, row)| row)
        .collect();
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

#[cfg(test)]
mod tests {
    use super::read_share_log;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn a_share_log_keeps_only_that_share_in_time_order() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("mooring-share-log-{stamp}"));
        fs::create_dir_all(&dir).expect("建不出临时目录");
        fs::write(
            dir.join("timeline.jsonl"),
            concat!(
                "{\"at\":1,\"host\":\"nas\",\"share\":\"media\",\"what\":\"connected\"}\n",
                "{\"at\":2,\"host\":\"nas\",\"share\":\"media\",\"what\":\"warn: 挂载点被占用\"}\n",
                "{\"at\":3,\"host\":\"nas\",\"share\":\"other\",\"what\":\"dropout\"}\n",
                "{\"at\":4,\"host\":\"nas\",\"share\":\"media\",\"what\":\"recovered\"}\n"
            ),
        )
        .expect("写得进去");

        let rows = read_share_log(&dir, "nas", "media", 10);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].kind, "connected");
        assert_eq!(rows[1].kind, "warn");
        assert_eq!(rows[1].text, "挂载点被占用");
        assert_eq!(rows[2].at, 4, "按时间正序，收尾是最新一条");

        let tail = read_share_log(&dir, "nas", "media", 2);
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0].at, 2);
        assert_eq!(tail[1].at, 4);

        let _ = fs::remove_dir_all(&dir);
    }
}
