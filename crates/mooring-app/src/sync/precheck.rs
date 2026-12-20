//! 大小写冲突一次性预检：流式合并源与目标的 `lsf -R`，按父目录只保留折叠索引。
//!
//! 只在保存/修改任务与手动「重新检测」时跑：把源与目标两侧的目录块按目录顺序归并，
//! 每个目录只装当前目录的名字索引，检测仅大小写不同的碰撞；单目录条目超上限跳过并记告警。
//! 冲突组整组写进任务持久排除表，之后每次同步都由过滤规则第 3 层带出；重检时以新结果整体替换。
//!
//! 目录块顺序依赖 `rclone lsf -R` 的深度优先、同层按名排序的输出；两侧都来自同一个
//! rclone，归并时按路径分段比较即可对齐同一目录。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;

use serde::{Deserialize, Serialize};

use mooring_cli::sync::{scan_case_collisions, CaseScan, CASE_SCAN_DIR_ENTRY_LIMIT};
use mooring_cli::SyncTask;

use super::launch::{connection_string, RemoteAuth};
use super::persist::write_atomic;

pub const CASE_EXCLUSIONS_FILE: &str = "sync-case-exclusions.json";

static EXCLUSIONS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock() -> MutexGuard<'static, ()> {
    EXCLUSIONS_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TaskCaseExclusions {
    /// 冲突组：每组是仅大小写不同的相对路径，组内已排序。
    pub groups: Vec<Vec<String>>,
    /// 因单目录条目超上限而跳过的目录。
    #[serde(default)]
    pub skipped_dirs: Vec<String>,
    #[serde(default)]
    pub at_ms: u64,
}

fn exclusions_path(state_dir: &Path) -> PathBuf {
    state_dir.join(CASE_EXCLUSIONS_FILE)
}

pub fn read_case_exclusions(state_dir: &Path) -> BTreeMap<String, TaskCaseExclusions> {
    let Ok(text) = std::fs::read_to_string(exclusions_path(state_dir)) else {
        return BTreeMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn task_case_exclusions(state_dir: &Path, task_id: &str) -> TaskCaseExclusions {
    read_case_exclusions(state_dir)
        .remove(task_id)
        .unwrap_or_default()
}

/// 给过滤规则第 3 层用的扁平排除路径：冲突组里每个成员都要排除，单个都不能漏。
pub fn excluded_paths(state_dir: &Path, task_id: &str) -> Vec<String> {
    let task = task_case_exclusions(state_dir, task_id);
    let mut out: Vec<String> = task
        .groups
        .into_iter()
        .flat_map(|group| group.into_iter())
        .collect();
    out.sort();
    out.dedup();
    out
}

pub fn save_case_exclusions(
    state_dir: &Path,
    task_id: &str,
    scan: &CaseScan,
    at_ms: u64,
) -> Result<(), String> {
    let _guard = lock();
    let mut map = read_case_exclusions(state_dir);
    map.insert(
        task_id.to_string(),
        TaskCaseExclusions {
            groups: scan.collisions.clone(),
            skipped_dirs: scan.skipped_dirs.clone(),
            at_ms,
        },
    );
    let text = serde_json::to_string_pretty(&map)
        .map_err(|err| format!("序列化预检排除表失败：{err}"))?;
    write_atomic(&exclusions_path(state_dir), &format!("{text}\n"))
}

pub fn clear_case_exclusions(state_dir: &Path, task_id: &str) -> Result<(), String> {
    let _guard = lock();
    let mut map = read_case_exclusions(state_dir);
    if map.remove(task_id).is_none() {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&map)
        .map_err(|err| format!("序列化预检排除表失败：{err}"))?;
    write_atomic(&exclusions_path(state_dir), &format!("{text}\n"))
}

/// 把 `lsf` 的一行拆成「父目录、名字」；目录条目末尾的 `/` 去掉。
fn parse_lsf_line(raw: &str) -> Option<(String, String)> {
    let line = raw.trim_end_matches(['\r', '\n']);
    let trimmed = line.trim_start_matches('/').trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(pos) => {
            let dir = &trimmed[..pos];
            let name = &trimmed[pos + 1..];
            if name.is_empty() {
                None
            } else {
                Some((dir.to_string(), name.to_string()))
            }
        }
        None => Some((String::new(), trimmed.to_string())),
    }
}

/// 把逐行输出切成目录块：同父目录的连续行合成一块。
struct DirBlocks<'a> {
    lines: &'a mut dyn Iterator<Item = String>,
    lookahead: Option<(String, String)>,
}

impl<'a> DirBlocks<'a> {
    fn new(lines: &'a mut dyn Iterator<Item = String>) -> Self {
        DirBlocks {
            lines,
            lookahead: None,
        }
    }

    fn next_entry(&mut self) -> Option<(String, String)> {
        loop {
            let line = self.lines.next()?;
            if let Some(entry) = parse_lsf_line(&line) {
                return Some(entry);
            }
        }
    }

    fn next_block(&mut self) -> Option<(String, Vec<String>)> {
        let (dir, first) = match self.lookahead.take() {
            Some(entry) => entry,
            None => self.next_entry()?,
        };
        let mut names = vec![first];
        while let Some((next_dir, next_name)) = self.next_entry() {
            if next_dir == dir {
                names.push(next_name);
            } else {
                self.lookahead = Some((next_dir, next_name));
                break;
            }
        }
        Some((dir, names))
    }
}

fn cmp_dir(left: &str, right: &str) -> std::cmp::Ordering {
    let a: Vec<&str> = left.split('/').filter(|part| !part.is_empty()).collect();
    let b: Vec<&str> = right.split('/').filter(|part| !part.is_empty()).collect();
    a.cmp(&b)
}

fn scan_block(dir: &str, names: &[String], limit: usize, out: &mut CaseScan) {
    let paths: Vec<String> = names
        .iter()
        .map(|name| {
            if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            }
        })
        .collect();
    let scan = scan_case_collisions(paths.iter(), limit);
    out.collisions.extend(scan.collisions);
    out.skipped_dirs.extend(scan.skipped_dirs);
}

/// 流式归并两侧目录块并检测冲突；内存只留当前目录的折叠索引。
pub fn detect_case_conflicts(
    source: &mut dyn Iterator<Item = String>,
    target: &mut dyn Iterator<Item = String>,
    per_dir_limit: usize,
) -> CaseScan {
    let mut scan = CaseScan::default();
    let mut source_blocks = DirBlocks::new(source);
    let mut target_blocks = DirBlocks::new(target);
    let mut left = source_blocks.next_block();
    let mut right = target_blocks.next_block();

    loop {
        match (&left, &right) {
            (None, None) => break,
            (Some((dir, names)), None) => {
                scan_block(dir, names, per_dir_limit, &mut scan);
                left = source_blocks.next_block();
            }
            (None, Some((dir, names))) => {
                scan_block(dir, names, per_dir_limit, &mut scan);
                right = target_blocks.next_block();
            }
            (Some((left_dir, left_names)), Some((right_dir, right_names))) => {
                match cmp_dir(left_dir, right_dir) {
                    std::cmp::Ordering::Less => {
                        scan_block(left_dir, left_names, per_dir_limit, &mut scan);
                        left = source_blocks.next_block();
                    }
                    std::cmp::Ordering::Greater => {
                        scan_block(right_dir, right_names, per_dir_limit, &mut scan);
                        right = target_blocks.next_block();
                    }
                    std::cmp::Ordering::Equal => {
                        let mut names = left_names.clone();
                        names.extend(right_names.iter().cloned());
                        scan_block(left_dir, &names, per_dir_limit, &mut scan);
                        left = source_blocks.next_block();
                        right = target_blocks.next_block();
                    }
                }
            }
        }
    }
    scan
}

/// 一个 `rclone lsf -R` 子进程的逐行输出。
pub struct LsfStream {
    child: Child,
    stdout: BufReader<ChildStdout>,
    stderr: Option<JoinHandle<String>>,
    error: Option<String>,
    finished: bool,
}

impl LsfStream {
    fn spawn(program: &Path, extra_args: &[String], target: &str) -> Result<Self, String> {
        let mut child = Command::new(program)
            .args(["lsf", "-R"])
            .args(extra_args)
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("起不了 rclone lsf：{err}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "拿不到 rclone lsf 标准输出".to_string())?;
        let stderr = child.stderr.take().map(|mut err| {
            std::thread::spawn(move || {
                let mut text = String::new();
                let _ = err.read_to_string(&mut text);
                text
            })
        });
        Ok(LsfStream {
            child,
            stdout: BufReader::new(stdout),
            stderr,
            error: None,
            finished: false,
        })
    }

    fn postprocess(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        let status = self.child.wait();
        let stderr = self
            .stderr
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        match status {
            Ok(status) if status.success() => {}
            Ok(status) => {
                self.error = Some(format!(
                    "rclone lsf 退出码 {}：{}",
                    status.code().unwrap_or(-1),
                    stderr.trim()
                ));
            }
            Err(err) => self.error = Some(format!("等 rclone lsf 失败：{err}")),
        }
    }

    /// 读到结束并检查退出码；用于预检两侧的收尾。
    pub fn finish(mut self) -> Result<(), String> {
        while self.next().is_some() {}
        match self.error.take() {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

impl Iterator for LsfStream {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        if self.finished {
            return None;
        }
        let mut buffer = Vec::new();
        match self.stdout.read_until(b'\n', &mut buffer) {
            Ok(0) => {
                self.postprocess();
                None
            }
            Ok(_) => {
                while matches!(buffer.last(), Some(b'\n' | b'\r')) {
                    buffer.pop();
                }
                Some(String::from_utf8_lossy(&buffer).into_owned())
            }
            Err(err) => {
                self.error = Some(format!("读 rclone lsf 输出失败：{err}"));
                self.finished = true;
                let _ = self.child.kill();
                let _ = self.child.wait();
                None
            }
        }
    }
}

impl Drop for LsfStream {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// 跑一次预检：源用本地路径、目标用按任务现拼的连接字符串，两侧流式读入并归并。
pub fn run_precheck(
    task: &SyncTask,
    state_dir: &Path,
    auth: &RemoteAuth,
    rclone: &Path,
    now_ms: u64,
) -> Result<CaseScan, String> {
    let source_target = task.source.display().to_string();
    let remote_target = connection_string(task, state_dir, auth)?;
    let ca_args = super::webdav_cert::cert_args_for(state_dir, task.backend, &task.host, task.port);
    let mut source = LsfStream::spawn(rclone, &[], &source_target)?;
    let mut target = match LsfStream::spawn(rclone, &ca_args, &remote_target) {
        Ok(stream) => stream,
        Err(err) => {
            let _ = source.finish();
            return Err(err);
        }
    };
    let scan = detect_case_conflicts(&mut source, &mut target, CASE_SCAN_DIR_ENTRY_LIMIT);
    source.finish()?;
    target.finish()?;
    save_case_exclusions(state_dir, &task.id, &scan, now_ms)?;
    Ok(scan)
}
