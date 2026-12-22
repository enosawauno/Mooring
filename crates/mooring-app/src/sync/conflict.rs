//! 冲突文件处理：目标非空时的两侧对比统计，以及按任务持久化的同名文件处理策略。
//!
//! 列表用 `rclone lsjson -R --files-only` 拉源与目标的相对路径、大小、修改时间，
//! 在本地归并后给出新增 / 覆盖 / 相同 / 目标独有；每条命令都有硬超时，拖垮预览不算同步失败。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use mooring_cli::{SyncBackend, SyncTask};

use super::launch::{connection_string, RemoteAuth};
use super::persist::write_atomic;

pub const POLICY_FILE: &str = "sync-conflict-policy.json";
pub const SCAN_TIMEOUT: Duration = Duration::from_secs(30);

/// 目标端修改时间按后端精度截断：SFTP/WebDAV 常见秒级，SMB 为 100ns；
/// 留 1 秒容差，避免同一文件因截断被算成待覆盖。
const MTIME_TOLERANCE_NS: i128 = 1_000_000_000;

static POLICY_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn policy_lock() -> MutexGuard<'static, ()> {
    POLICY_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 同名文件处理策略。`Compare` 是 rclone 默认比较语义，`Ignore` 只传目标没有的新增，
/// `Cutoff` 把源端修改时间早于截止时间的同名文件视为相同、不覆盖。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum ConflictPolicy {
    #[default]
    Compare,
    Ignore,
    Cutoff {
        cutoff_ms: u64,
    },
}

impl ConflictPolicy {
    /// 从界面确认请求里解析：只有 compare / ignore / cutoff 会落盘，pause 与其他值拒绝。
    pub fn from_choice(mode: &str, cutoff_ms: Option<u64>) -> Result<Self, String> {
        match mode.trim() {
            "compare" => Ok(ConflictPolicy::Compare),
            "ignore" => Ok(ConflictPolicy::Ignore),
            "cutoff" => match cutoff_ms {
                Some(value) if value > 0 => Ok(ConflictPolicy::Cutoff { cutoff_ms: value }),
                _ => Err("截止时间无效".to_string()),
            },
            "pause" => Err("已选择暂不执行，任务未开始".to_string()),
            other => Err(format!("不支持的冲突处理方式 `{other}`")),
        }
    }

    pub fn mode_name(&self) -> &'static str {
        match self {
            ConflictPolicy::Compare => "compare",
            ConflictPolicy::Ignore => "ignore",
            ConflictPolicy::Cutoff { .. } => "cutoff",
        }
    }

    pub fn cutoff_ms(&self) -> Option<u64> {
        match self {
            ConflictPolicy::Cutoff { cutoff_ms } => Some(*cutoff_ms),
            _ => None,
        }
    }
}

/// 一次运行里的一轮 `sync/copy`；`cutoff_ms` 是这一轮要换算成 `MaxAge` 的绝对截止时间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyPhase {
    pub ignore_existing: bool,
    pub cutoff_ms: Option<u64>,
}

/// 同名文件处理策略在一次运行上的执行方式。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConflictChoice {
    #[default]
    Compare,
    IgnoreExisting,
    Cutoff {
        cutoff_ms: u64,
    },
}

impl ConflictChoice {
    /// 截止时间策略拆成两轮：先只补目标没有的新增，再只覆盖源端不早于截止时间的文件；
    /// 逐文件生成过滤规则在目录大时会把规则数与列表内存一起放大，这里改用 rclone 原生参数。
    pub fn phases_at(&self, now_ms: u64) -> Vec<CopyPhase> {
        match *self {
            ConflictChoice::Compare => vec![CopyPhase {
                ignore_existing: false,
                cutoff_ms: None,
            }],
            ConflictChoice::IgnoreExisting => vec![CopyPhase {
                ignore_existing: true,
                cutoff_ms: None,
            }],
            ConflictChoice::Cutoff { cutoff_ms } => {
                let mut phases = vec![CopyPhase {
                    ignore_existing: true,
                    cutoff_ms: None,
                }];
                if now_ms > cutoff_ms {
                    phases.push(CopyPhase {
                        ignore_existing: false,
                        cutoff_ms: Some(cutoff_ms),
                    });
                }
                phases
            }
        }
    }
}

#[cfg(test)]
pub const NO_CONFLICT: ConflictChoice = ConflictChoice::Compare;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OverwriteEntry {
    pub modified_ms: u64,
    pub size: u64,
}

/// 两侧同一次对比的统计结果；覆盖候选带源端修改时间与大小，界面切换策略时本地重算。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct PreviewDiff {
    pub target_files: u64,
    pub same_name: u64,
    pub new_files: u64,
    pub new_bytes: u64,
    pub same_files: u64,
    pub target_only: u64,
    pub overwrite: Vec<OverwriteEntry>,
}

#[derive(Debug, Clone, Copy)]
struct FileMeta {
    size: u64,
    mtime_ns: i128,
}

#[derive(Deserialize)]
struct LsjsonEntry {
    #[serde(rename = "Path")]
    path: String,
    #[serde(rename = "Size")]
    size: u64,
    #[serde(rename = "ModTime")]
    mod_time: String,
    #[serde(rename = "IsDir", default)]
    is_dir: bool,
}

struct ListingError {
    message: String,
    not_found: bool,
}

impl ListingError {
    fn other(message: impl Into<String>) -> Self {
        ListingError {
            message: message.into(),
            not_found: false,
        }
    }

    fn missing() -> Self {
        ListingError {
            message: "目标路径不存在".to_string(),
            not_found: true,
        }
    }
}

fn policy_path(state_dir: &Path) -> PathBuf {
    state_dir.join(POLICY_FILE)
}

fn read_policies(state_dir: &Path) -> BTreeMap<String, ConflictPolicy> {
    let text = match std::fs::read_to_string(policy_path(state_dir)) {
        Ok(text) => text,
        Err(_) => return BTreeMap::new(),
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn load_policy(state_dir: &Path, task_id: &str) -> Option<ConflictPolicy> {
    let _guard = policy_lock();
    read_policies(state_dir).get(task_id).copied()
}

pub fn save_policy(state_dir: &Path, task_id: &str, policy: ConflictPolicy) -> Result<(), String> {
    let _guard = policy_lock();
    let mut map = read_policies(state_dir);
    map.insert(task_id.to_string(), policy);
    let text =
        serde_json::to_string_pretty(&map).map_err(|err| format!("序列化冲突策略失败：{err}"))?;
    write_atomic(&policy_path(state_dir), &format!("{text}\n"))
}

pub fn clear_policy(state_dir: &Path, task_id: &str) -> Result<(), String> {
    let _guard = policy_lock();
    let mut map = read_policies(state_dir);
    if map.remove(task_id).is_none() {
        return Ok(());
    }
    let text =
        serde_json::to_string_pretty(&map).map_err(|err| format!("序列化冲突策略失败：{err}"))?;
    write_atomic(&policy_path(state_dir), &format!("{text}\n"))
}

/// 两侧差异统计：源与目标套用同一套过滤规则；目标目录不存在时按空目标处理。
pub fn scan_diff(
    rclone: &Path,
    task: &SyncTask,
    state_dir: &Path,
    auth: &RemoteAuth,
    filter_rules: &[String],
) -> Result<PreviewDiff, String> {
    let source =
        list_side(rclone, task, state_dir, auth, filter_rules, true).map_err(|err| err.message)?;
    let target = match list_side(rclone, task, state_dir, auth, filter_rules, false) {
        Ok(map) => map,
        Err(err) if err.not_found => BTreeMap::new(),
        Err(err) => return Err(err.message),
    };
    let case_insensitive = task.backend == SyncBackend::Smb;
    let mut folded: BTreeMap<String, String> = BTreeMap::new();
    if case_insensitive {
        for key in target.keys() {
            folded.insert(key.to_lowercase(), key.clone());
        }
    }
    let mut matched_target: BTreeSet<String> = BTreeSet::new();
    let mut diff = PreviewDiff {
        target_files: target.len() as u64,
        ..PreviewDiff::default()
    };
    for (path, meta) in &source {
        let target_key = if case_insensitive {
            folded.get(&path.to_lowercase())
        } else {
            Some(path)
        };
        let Some(key) = target_key else {
            diff.new_files += 1;
            diff.new_bytes += meta.size;
            continue;
        };
        matched_target.insert(key.clone());
        let dest = target.get(key).expect("目标列表里应当有对应路径");
        if dest.size == meta.size && mtime_close(dest.mtime_ns, meta.mtime_ns) {
            diff.same_files += 1;
        } else {
            diff.overwrite.push(OverwriteEntry {
                modified_ms: (meta.mtime_ns / 1_000_000) as u64,
                size: meta.size,
            });
        }
    }
    diff.target_only = target
        .keys()
        .filter(|path| !matched_target.contains(*path))
        .count() as u64;
    diff.same_name = diff.same_files + diff.overwrite.len() as u64;
    Ok(diff)
}

fn mtime_close(left: i128, right: i128) -> bool {
    (left - right).abs() <= MTIME_TOLERANCE_NS
}

/// 列一侧；`source_side` 为真时用本地源路径，否则拼目标连接串。
fn list_side(
    rclone: &Path,
    task: &SyncTask,
    state_dir: &Path,
    auth: &RemoteAuth,
    filter_rules: &[String],
    source_side: bool,
) -> Result<BTreeMap<String, FileMeta>, ListingError> {
    let mut args: Vec<String> = vec![
        "lsjson".to_string(),
        "-R".to_string(),
        "--files-only".to_string(),
    ];
    for rule in filter_rules {
        args.push("--filter".to_string());
        args.push(rule.clone());
    }
    let target = if source_side {
        task.source.display().to_string()
    } else {
        connection_string(task, state_dir, auth).map_err(ListingError::other)?
    };
    args.push(target);
    match run_listing(rclone, &args) {
        Ok(map) => Ok(map),
        Err(err) if source_side && err.not_found => Err(ListingError::other("源目录不存在")),
        Err(err) => Err(err),
    }
}

fn run_listing(rclone: &Path, args: &[String]) -> Result<BTreeMap<String, FileMeta>, ListingError> {
    let mut child = Command::new(rclone)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| ListingError::other(format!("起不了 rclone：{err}")))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_reader = std::thread::spawn(move || match stdout {
        Some(pipe) => parse_listing(pipe),
        None => Err("读取目录列表失败".to_string()),
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut pipe) = stderr {
            let _ = pipe.read_to_string(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + SCAN_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(ListingError::other("读取目录列表超时"));
            }
        }
    };
    let parsed = out_reader
        .join()
        .unwrap_or_else(|_| Err("读取目录列表失败".to_string()));
    let errors = err_reader.join().unwrap_or_default();
    if !status.success() {
        if missing_listing(&errors) {
            return Err(ListingError::missing());
        }
        let message = super::remote_browse::clean_rclone_error(&errors, "读取目录列表失败");
        return Err(ListingError::other(message));
    }
    parsed.map_err(ListingError::other)
}

fn parse_listing(reader: impl Read) -> Result<BTreeMap<String, FileMeta>, String> {
    struct ListingVisitor;

    impl<'de> Visitor<'de> for ListingVisitor {
        type Value = BTreeMap<String, FileMeta>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("rclone lsjson 输出数组")
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: SeqAccess<'de>,
        {
            let mut map = BTreeMap::new();
            while let Some(entry) = seq.next_element::<LsjsonEntry>()? {
                if entry.is_dir {
                    continue;
                }
                let mtime_ns = parse_rfc3339_ns(&entry.mod_time).ok_or_else(|| {
                    de::Error::custom(format!("无法解析修改时间：{}", entry.mod_time))
                })?;
                map.insert(
                    entry.path,
                    FileMeta {
                        size: entry.size,
                        mtime_ns,
                    },
                );
            }
            Ok(map)
        }
    }

    let mut de = serde_json::Deserializer::from_reader(reader);
    let map = de
        .deserialize_seq(ListingVisitor)
        .map_err(|err| format!("解析目录列表失败：{err}"))?;
    de.end().map_err(|err| format!("解析目录列表失败：{err}"))?;
    Ok(map)
}

fn missing_listing(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    const NEEDLES: &[&str] = &[
        "directory not found",
        "object not found",
        "file not found",
        "path not found",
        "no such file or directory",
        "doesn't exist",
        "does not exist",
        "404 not found",
    ];
    NEEDLES.iter().any(|needle| lower.contains(needle))
}

/// 解析 RFC3339 时间为纳秒时间戳（UTC 纪元起），只支持 rclone 输出的
/// `YYYY-MM-DDTHH:MM:SS.nnnnnnnnnZ` 或带 `±HH:MM` 偏移的形式。
fn parse_rfc3339_ns(text: &str) -> Option<i128> {
    let t = text.trim();
    let (main, offset_secs) = if let Some(rest) = t.strip_suffix('Z') {
        (rest, 0i64)
    } else if t.len() > 10 {
        let tail = &t[10..];
        let pos = tail.rfind(['+', '-'])?;
        let at = 10 + pos;
        let zone = &t[at + 1..];
        let mut parts = zone.split(':');
        let hours: i64 = parts.next()?.parse().ok()?;
        let minutes: i64 = parts.next()?.parse().ok()?;
        let sign = if t.as_bytes()[at] == b'+' { 1 } else { -1 };
        (&t[..at], sign * (hours * 3600 + minutes * 60))
    } else {
        return None;
    };
    if main.len() < 19 {
        return None;
    }
    let year: i64 = main.get(0..4)?.parse().ok()?;
    let month: i64 = main.get(5..7)?.parse().ok()?;
    let day: i64 = main.get(8..10)?.parse().ok()?;
    let hour: i64 = main.get(11..13)?.parse().ok()?;
    let minute: i64 = main.get(14..16)?.parse().ok()?;
    let second: i64 = main.get(17..19)?.parse().ok()?;
    let mut frac_ns: i128 = 0;
    if let Some(rest) = main.get(19..) {
        if let Some(digits) = rest.strip_prefix('.') {
            let mut scale: i128 = 100_000_000;
            for ch in digits.chars() {
                let digit = ch.to_digit(10)? as i128;
                frac_ns += digit * scale;
                scale /= 10;
                if scale == 0 {
                    break;
                }
            }
        }
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset_secs;
    Some(secs as i128 * 1_000_000_000 + frac_ns)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
