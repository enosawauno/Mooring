//! 宿主层的小工具：时间线读取、打开路径、互斥锁。
//!
//! 拆出来只为控制 host.rs 的长度；这里没有状态，也不认识 Host。

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use crate::dto::{ShareLogRow, TimelineRow, TimelineView};

/// 时间线的一页：全机汇总加选定共享的最近若干条。
///
/// 汇总按「断开 → 恢复」配对算持续时长；没有恢复的断开不计入平均，
/// 否则一次长断会把平均拉到无法解释。筛选只作用于列表，不作用于汇总——
/// 页面顶部回答的是「这台机器断过几回」，不是「这一条断过几回」。
pub fn timeline_page(
    state_dir: &Path,
    share: Option<(&str, &str)>,
    limit: usize,
) -> TimelineView {
    let Ok(file) = std::fs::File::open(state_dir.join("timeline.jsonl")) else {
        return TimelineView::default();
    };
    // 逐行读，不把整份文件先拼成一个 String：这份文件上限 4 MiB，
    // 多一次整块分配没有意义，而且逐行读在文件变长时是平的。
    let mut rows: Vec<TimelineRow> = Vec::new();
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        if let Some(row) = parse_line(&line) {
            rows.push(row);
        }
    }
    let (dropouts, recoveries, recovery_avg_ms) = summarize(&rows);

    if let Some((host, share)) = share {
        rows.retain(|row| row.host == host && row.share == share);
    }
    rows.reverse();
    rows.truncate(limit);

    TimelineView {
        dropouts,
        recoveries,
        recovery_avg_ms,
        rows,
    }
}

/// 断开次数、恢复次数、平均恢复时长。
///
/// 配对按 `(主机, 共享)` 分别记：A 的断开配不上 B 的恢复，跨共享配对会把平均算成噪音。
/// 同一共享重复断开时以最近一次为准——恢复时长要量的是「最后一次掉下去多久回来」。
/// 恢复次数只算接上一次断开的那些：孤立的一条 `recovered` 不计数，否则页面会写出
/// 「0 次断开、1 次恢复」这种自相矛盾的数字。
fn summarize(rows: &[TimelineRow]) -> (usize, usize, Option<u64>) {
    let mut dropouts = 0usize;
    let mut recoveries = 0usize;
    let mut pending: Vec<(&str, &str, u64)> = Vec::new();
    let mut total_ms = 0u64;
    let mut pairs = 0u64;

    for row in rows {
        match row.what.as_str() {
            "dropout" => {
                dropouts += 1;
                match pending
                    .iter_mut()
                    .find(|(host, share, _)| *host == row.host && *share == row.share)
                {
                    Some(slot) => slot.2 = row.at,
                    None => pending.push((&row.host, &row.share, row.at)),
                }
            }
            "recovered" => {
                if let Some(index) = pending
                    .iter()
                    .position(|(host, share, _)| *host == row.host && *share == row.share)
                {
                    let (_, _, since) = pending.remove(index);
                    recoveries += 1;
                    if row.at > since {
                        total_ms += row.at - since;
                        pairs += 1;
                    }
                }
            }
            _ => {}
        }
    }

    let avg = (pairs > 0).then(|| total_ms / pairs);
    (dropouts, recoveries, avg)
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
