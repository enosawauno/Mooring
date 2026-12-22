//! 预览统计：按最终过滤规则统计被排除的源文件数量。
//!
//! rclone 的 dry-run 只报将传输的文件与字节，不报被规则挡掉的文件数；
//! 这里用同一套过滤规则对比「全部源文件」与「规则放行源文件」两次 lsf 列表得到差值。
//! 两次列表都用硬超时，统计失败只返回错误由调用方降级，不能拖垮预览本身。

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mooring_cli::SyncTask;

pub const COUNT_TIMEOUT: Duration = Duration::from_secs(120);

fn count_listed_files(
    rclone: &Path,
    source: &Path,
    filters: &[String],
) -> Result<u64, String> {
    let mut command = Command::new(rclone);
    command.args(["lsf", "-R", "--files-only"]);
    for rule in filters {
        command.arg("--filter").arg(rule);
    }
    command
        .arg(source)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|err| format!("起不了 rclone：{err}"))?;
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_string(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + COUNT_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().unwrap_or_default();
                // rclone 6 = 次要错误：整盘根目录里的系统保护目录（如 .Trashes）
                // 打不开时它会把其余文件照常列完再以 6 退出。这里只差数量，
                // 列表本身仍完整可用；按 0 以外的非零一律报错会让整盘统计永远失败。
                if !status.success() && status.code() != Some(6) {
                    return Err("统计源文件失败".to_string());
                }
                return Ok(out.lines().filter(|line| !line.trim().is_empty()).count() as u64);
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err("统计源文件超时".to_string());
            }
        }
    }
}

/// 按给定过滤规则统计源目录里被排除的文件数（全部文件数 - 规则放行文件数）。
pub fn count_excluded_files(
    rclone: &Path,
    source: &Path,
    filter_rules: &[String],
) -> Result<u64, String> {
    let total = count_listed_files(rclone, source, &[])?;
    let included = count_listed_files(rclone, source, filter_rules)?;
    Ok(total.saturating_sub(included))
}

/// 用任务当前的完整过滤规则（只含目录冲突整组排除，改名的文件仍会传）统计被排除文件数。
pub fn count_excluded_for_task(
    rclone: &Path,
    task: &SyncTask,
    state_dir: &Path,
) -> Result<u64, String> {
    let exclusions = super::precheck::preview_excluded_paths(state_dir, &task.id);
    let rules = mooring_cli::sync::build_filter_rules(task, &exclusions);
    count_excluded_files(rclone, &task.source, &rules)
}
