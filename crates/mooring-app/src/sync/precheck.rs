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

use mooring_cli::sync::{build_filter_rules, CaseScan, CASE_SCAN_DIR_ENTRY_LIMIT};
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

/// 大小写冲突里被改名的新文件：相对路径按 `/` 分隔，`to` 在目标端多出 `_conflict` 后缀。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseRename {
    pub from: String,
    pub to: String,
}

/// 一次预检的完整结果：冲突展示用 groups，真正执行用 renames 与目录排除。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CasePlan {
    pub collisions: Vec<Vec<String>>,
    pub skipped_dirs: Vec<String>,
    pub renames: Vec<CaseRename>,
    /// 仅同名文件夹冲突：仍整组排除，无法按文件后缀改名。
    pub dir_exclusions: Vec<String>,
}

impl CasePlan {
    pub fn scan(&self) -> CaseScan {
        CaseScan {
            collisions: self.collisions.clone(),
            skipped_dirs: self.skipped_dirs.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TaskCaseExclusions {
    /// 冲突组：每组是仅大小写不同的相对路径，组内已排序。
    pub groups: Vec<Vec<String>>,
    /// 需要按改名复制的新文件。
    #[serde(default)]
    pub renames: Vec<CaseRename>,
    /// 目录冲突导致的整组排除路径。
    #[serde(default)]
    pub dir_exclusions: Vec<String>,
    /// 因单目录条目超上限而跳过的目录。
    #[serde(default)]
    pub skipped_dirs: Vec<String>,
    #[serde(default)]
    pub at_ms: u64,
}

impl TaskCaseExclusions {
    /// 旧版本把冲突组整组排除、没有 renames/dir_exclusions 字段，保持原有行为直到重检。
    fn legacy_groups(&self) -> bool {
        self.renames.is_empty() && self.dir_exclusions.is_empty() && !self.groups.is_empty()
    }

    /// 真实同步时主 copy 要排除的源路径：改名的原文件 + 目录冲突整组。
    pub fn all_excluded(&self) -> Vec<String> {
        let mut out: Vec<String> = self.renames.iter().map(|item| item.from.clone()).collect();
        if self.legacy_groups() {
            out.extend(self.groups.iter().flatten().cloned());
        } else {
            out.extend(self.dir_exclusions.iter().cloned());
        }
        out.sort();
        out.dedup();
        out
    }

    /// 预演按规则排除统计用：改名文件不是被排除，只是换了名字。
    pub fn preview_excluded(&self) -> Vec<String> {
        let mut out: Vec<String> = if self.legacy_groups() {
            self.groups.iter().flatten().cloned().collect()
        } else {
            self.dir_exclusions.clone()
        };
        out.sort();
        out.dedup();
        out
    }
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

/// 给过滤规则第 3 层用的扁平排除路径。
pub fn excluded_paths(state_dir: &Path, task_id: &str) -> Vec<String> {
    task_case_exclusions(state_dir, task_id).all_excluded()
}

/// 预演排除统计用：只包含目录冲突整组，改名的文件仍会传输。
pub fn preview_excluded_paths(state_dir: &Path, task_id: &str) -> Vec<String> {
    task_case_exclusions(state_dir, task_id).preview_excluded()
}

pub fn save_case_exclusions(
    state_dir: &Path,
    task_id: &str,
    plan: &CasePlan,
    at_ms: u64,
) -> Result<(), String> {
    let _guard = lock();
    let mut map = read_case_exclusions(state_dir);
    map.insert(
        task_id.to_string(),
        TaskCaseExclusions {
            groups: plan.collisions.clone(),
            renames: plan.renames.clone(),
            dir_exclusions: plan.dir_exclusions.clone(),
            skipped_dirs: plan.skipped_dirs.clone(),
            at_ms,
        },
    );
    let text = serde_json::to_string_pretty(&map)
        .map_err(|err| format!("序列化预检排除表失败：{err}"))?;
    write_atomic(&exclusions_path(state_dir), &format!("{text}\n"))
}

/// 预检失败时给界面的一句人话，不把 rclone 原始 stderr 铺进弹窗。
pub fn precheck_warning(err: &str) -> String {
    let lower = err.to_ascii_lowercase();
    let reason = if lower.contains("permission denied") {
        "源或目标里有文件夹无权限读取"
    } else if lower.contains("connection refused")
        || lower.contains("timeout")
        || lower.contains("no route")
        || lower.contains("network is unreachable")
    {
        "暂时连不上源或目标目录"
    } else {
        "读取源或目标目录失败"
    };
    format!("大小写冲突检测未完成：{reason}（不影响同步）")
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

/// 把 `lsf` 的一行拆成「父目录、名字、是否目录」；目录条目末尾的 `/` 用于识别。
fn parse_lsf_line(raw: &str) -> Option<(String, String, bool)> {
    let line = raw.trim_end_matches(['\r', '\n']);
    let trimmed = line.trim_start_matches('/');
    let is_dir = trimmed.ends_with('/');
    let trimmed = trimmed.trim_end_matches('/');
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
                Some((dir.to_string(), name.to_string(), is_dir))
            }
        }
        None => Some((String::new(), trimmed.to_string(), is_dir)),
    }
}

/// 把逐行输出切成目录块：同父目录的连续行合成一块。
struct DirBlocks<'a> {
    lines: &'a mut dyn Iterator<Item = String>,
    lookahead: Option<(String, String, bool)>,
}

impl<'a> DirBlocks<'a> {
    fn new(lines: &'a mut dyn Iterator<Item = String>) -> Self {
        DirBlocks {
            lines,
            lookahead: None,
        }
    }

    fn next_entry(&mut self) -> Option<(String, String, bool)> {
        loop {
            let line = self.lines.next()?;
            if let Some(entry) = parse_lsf_line(&line) {
                return Some(entry);
            }
        }
    }

    fn next_block(&mut self) -> Option<(String, Vec<(String, bool)>)> {
        let (dir, first_name, first_dir) = match self.lookahead.take() {
            Some(entry) => entry,
            None => self.next_entry()?,
        };
        let mut names = vec![(first_name, first_dir)];
        while let Some((next_dir, next_name, next_is_dir)) = self.next_entry() {
            if next_dir == dir {
                names.push((next_name, next_is_dir));
            } else {
                self.lookahead = Some((next_dir, next_name, next_is_dir));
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

fn join_dir(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn conflict_candidate(name: &str, number: u32) -> String {
    let suffix = if number <= 1 {
        "_conflict".to_string()
    } else {
        format!("_conflict-{number}")
    };
    match name.rfind('.') {
        Some(pos) if pos > 0 && pos + 1 < name.len() => {
            format!("{}{}{}", &name[..pos], suffix, &name[pos..])
        }
        _ => format!("{name}{suffix}"),
    }
}

fn unique_conflict_name(name: &str, taken: &mut std::collections::BTreeSet<String>) -> String {
    let mut number = 1u32;
    loop {
        let candidate = conflict_candidate(name, number);
        let key = candidate.to_lowercase();
        if !taken.contains(&key) {
            taken.insert(key);
            return candidate;
        }
        number += 1;
    }
}

#[derive(Default)]
struct NameFlag {
    is_dir: bool,
    source: bool,
    target: bool,
}

/// 处理同一个目录块：找出仅大小写不同的组；文件夹整组排除，文件给新增一侧改名。
fn plan_block(
    dir: &str,
    source_names: &[(String, bool)],
    target_names: &[(String, bool)],
    limit: usize,
    out: &mut CasePlan,
) {
    if source_names.len() + target_names.len() > limit {
        out.skipped_dirs.push(dir.to_string());
        return;
    }
    let mut index: BTreeMap<String, BTreeMap<String, NameFlag>> = BTreeMap::new();
    let mut taken: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (name, is_dir) in source_names {
        taken.insert(name.to_lowercase());
        let flag = index
            .entry(name.to_lowercase())
            .or_default()
            .entry(name.clone())
            .or_default();
        flag.is_dir |= *is_dir;
        flag.source = true;
    }
    for (name, is_dir) in target_names {
        taken.insert(name.to_lowercase());
        let flag = index
            .entry(name.to_lowercase())
            .or_default()
            .entry(name.clone())
            .or_default();
        flag.is_dir |= *is_dir;
        flag.target = true;
    }
    for variants in index.values() {
        if variants.len() <= 1 {
            continue;
        }
        let names: Vec<String> = variants.keys().cloned().collect();
        let paths: Vec<String> = names.iter().map(|name| join_dir(dir, name)).collect();
        out.collisions.push(paths.clone());
        if variants.values().any(|flag| flag.is_dir) {
            out.dir_exclusions.extend(paths);
            continue;
        }
        let target_set: std::collections::BTreeSet<&String> = variants
            .iter()
            .filter(|(_, flag)| flag.target)
            .map(|(name, _)| name)
            .collect();
        let source_list: Vec<String> = variants
            .iter()
            .filter(|(_, flag)| flag.source)
            .map(|(name, _)| name.clone())
            .collect();
        let incoming: Vec<String> = if target_set.is_empty() {
            // 目标端没有同名项时，保留排序在前的一个，其余依次加冲突后缀。
            source_list.into_iter().skip(1).collect()
        } else {
            source_list
                .into_iter()
                .filter(|name| !target_set.contains(name))
                .collect()
        };
        for old_name in incoming {
            let new_name = unique_conflict_name(&old_name, &mut taken);
            out.renames.push(CaseRename {
                from: join_dir(dir, &old_name),
                to: join_dir(dir, &new_name),
            });
        }
    }
}

/// 流式归并两侧目录块并生成完整方案；内存只留当前目录的折叠索引。
pub fn detect_case_plan(
    source: &mut dyn Iterator<Item = String>,
    target: &mut dyn Iterator<Item = String>,
    per_dir_limit: usize,
) -> CasePlan {
    let mut plan = CasePlan::default();
    let mut source_blocks = DirBlocks::new(source);
    let mut target_blocks = DirBlocks::new(target);
    let mut left = source_blocks.next_block();
    let mut right = target_blocks.next_block();

    loop {
        match (&left, &right) {
            (None, None) => break,
            (Some((dir, names)), None) => {
                plan_block(dir, names, &[], per_dir_limit, &mut plan);
                left = source_blocks.next_block();
            }
            (None, Some((dir, names))) => {
                plan_block(dir, &[], names, per_dir_limit, &mut plan);
                right = target_blocks.next_block();
            }
            (Some((left_dir, left_names)), Some((right_dir, right_names))) => {
                match cmp_dir(left_dir, right_dir) {
                    std::cmp::Ordering::Less => {
                        plan_block(left_dir, left_names, &[], per_dir_limit, &mut plan);
                        left = source_blocks.next_block();
                    }
                    std::cmp::Ordering::Greater => {
                        plan_block(right_dir, &[], right_names, per_dir_limit, &mut plan);
                        right = target_blocks.next_block();
                    }
                    std::cmp::Ordering::Equal => {
                        plan_block(left_dir, left_names, right_names, per_dir_limit, &mut plan);
                        left = source_blocks.next_block();
                        right = target_blocks.next_block();
                    }
                }
            }
        }
    }
    plan
}

/// 兼容旧调用：只返回冲突组与跳过目录。
pub fn detect_case_conflicts(
    source: &mut dyn Iterator<Item = String>,
    target: &mut dyn Iterator<Item = String>,
    per_dir_limit: usize,
) -> CaseScan {
    detect_case_plan(source, target, per_dir_limit).scan()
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
) -> Result<CasePlan, String> {
    let source_target = task.source.display().to_string();
    let remote_target = connection_string(task, state_dir, auth)?;
    // 预检只看本次任务真正会同步的内容：树白名单、自定义规则与预设排除（含系统目录）与同步共用，
    // 既不会因为无权读取的系统目录判失败，也不会把树外/规则排除的文件误加改名复制。
    let filter_rules = build_filter_rules(task, &[]);
    let mut extra_args: Vec<String> = Vec::new();
    for rule in &filter_rules {
        extra_args.push("--filter".to_string());
        extra_args.push(rule.clone());
    }
    let mut source = LsfStream::spawn(rclone, &extra_args, &source_target)?;
    let mut target = match LsfStream::spawn(rclone, &extra_args, &remote_target) {
        Ok(stream) => stream,
        Err(err) => {
            let _ = source.finish();
            return Err(err);
        }
    };
    let plan = detect_case_plan(&mut source, &mut target, CASE_SCAN_DIR_ENTRY_LIMIT);
    source.finish()?;
    target.finish()?;
    save_case_exclusions(state_dir, &task.id, &plan, now_ms)?;
    Ok(plan)
}
