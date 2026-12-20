//! 大小写折叠索引：按父目录分组，只保留当前目录的折叠索引，找出仅大小写不同的碰撞。
//!
//! 输入按目录分组流式处理（`lsf -R` 的输出满足这一点），不保留全树。单目录条目超过上限时
//! 跳过该目录并记告警：百万级单目录会把内存拖爆，而跳过至少是可见的。

use std::collections::BTreeMap;

/// 单目录条目超过这个数就跳过检测并告警。
pub const CASE_SCAN_DIR_ENTRY_LIMIT: usize = 100_000;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CaseScan {
    /// 每组仅大小写不同的相对路径，组内已排序。
    pub collisions: Vec<Vec<String>>,
    /// 因条目超上限而跳过的目录。
    pub skipped_dirs: Vec<String>,
}

fn flush(
    dir: &str,
    skipped: bool,
    index: &mut BTreeMap<String, BTreeMap<String, String>>,
    scan: &mut CaseScan,
) {
    if skipped {
        scan.skipped_dirs.push(dir.to_string());
    } else {
        for names in index.values() {
            if names.len() > 1 {
                let mut group: Vec<String> = names.values().cloned().collect();
                group.sort();
                scan.collisions.push(group);
            }
        }
    }
    index.clear();
}

/// 扫描一批相对路径（`/` 分隔），返回冲突组与跳过的目录。
pub fn scan_case_collisions<I, S>(paths: I, per_dir_limit: usize) -> CaseScan
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut scan = CaseScan::default();
    let mut current_dir: Option<String> = None;
    let mut entries_in_dir = 0usize;
    let mut skipped = false;
    let mut index: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

    for raw in paths {
        let path = raw.as_ref().trim().trim_end_matches('/');
        if path.is_empty() {
            continue;
        }
        let (dir, name) = match path.rfind('/') {
            Some(pos) => (&path[..pos], &path[pos + 1..]),
            None => ("", path),
        };
        if name.is_empty() {
            continue;
        }
        if current_dir.as_deref() != Some(dir) {
            if let Some(previous) = current_dir.take() {
                flush(&previous, skipped, &mut index, &mut scan);
            }
            current_dir = Some(dir.to_string());
            entries_in_dir = 0;
            skipped = false;
            index.clear();
        }
        if skipped {
            continue;
        }
        entries_in_dir += 1;
        if entries_in_dir > per_dir_limit {
            skipped = true;
            index.clear();
            continue;
        }
        index
            .entry(name.to_lowercase())
            .or_default()
            .insert(name.to_string(), path.to_string());
    }
    if let Some(previous) = current_dir.take() {
        flush(&previous, skipped, &mut index, &mut scan);
    }
    scan
}
