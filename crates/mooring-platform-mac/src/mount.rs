//! 挂载与卸载。
//!
//! 两个动作都跑外部命令，都可能因为服务器不回话而卡住，超时一律由 `proc` 兜住。
//!
//! 挂载成功后**不能**据此认为已经可用：命令返回 0 只说明它自己没报错，
//! 而挂载返回值本身不可信，上层必须再探一次才认。
//! 卸载的成败也不看返回码，只看挂载还在不在。

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use mooring_core::{MountOutcome, Target, UnmountOutcome};

use crate::proc::{run_with_deadline, RunResult};

/// 绝对路径：PATH 里出现同名程序就会换掉判据。
const MOUNT_SMBFS: &str = "/sbin/mount_smbfs";
const UMOUNT: &str = "/sbin/umount";

/// 挂载点当前的样子。
#[derive(Debug, PartialEq, Eq)]
pub enum MountpointState {
    /// 目录不存在，需要先建出来。
    Missing,
    /// 目录存在且为空，可以直接挂。
    Empty,
    /// 里面有东西。挂上去会把这些文件盖住，之后写入落到本机磁盘。
    Dirty,
}

/// 看挂载点能不能挂。
///
/// 这里用 `read_dir` 读的是本地目录，前提是调用方已经确认挂载表里没有这条路径——
/// 若它其实是个还挂着的死挂载，这个调用会卡在不可中断睡眠里，杀不掉。
/// 这个顺序不是优化，是把「可能永久阻塞」的调用挡在一个已经确认过的前提之后。
pub fn inspect_mountpoint(path: &Path) -> std::io::Result<MountpointState> {
    match std::fs::read_dir(path) {
        Ok(mut entries) => Ok(if entries.next().is_some() {
            MountpointState::Dirty
        } else {
            MountpointState::Empty
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(MountpointState::Missing),
        Err(err) => Err(err),
    }
}

/// 挂载。
pub fn mount(target: &Target<'_>, timeout: Duration) -> MountOutcome {
    match inspect_mountpoint(target.mountpoint) {
        // 挂载点非空就停手，绝不自行清理：那里面可能是用户放的本地文件。
        Ok(MountpointState::Dirty) => return MountOutcome::MountpointDirty,
        Ok(MountpointState::Missing) => {
            if std::fs::create_dir_all(target.mountpoint).is_err() {
                return MountOutcome::Other;
            }
        }
        Ok(MountpointState::Empty) => {}
        Err(_) => return MountOutcome::Other,
    }

    // `-N` 不弹密码框，走钥匙串里的条目；无人值守时不会挂在那里等输入。
    let url = format!("//{}@{}/{}", target.username, target.host, target.share);
    let mut cmd = Command::new(MOUNT_SMBFS);
    cmd.arg("-N").arg(&url).arg(target.mountpoint);

    match run_with_deadline(&mut cmd, timeout) {
        // 到点未返回：命令已被回收，但挂载成没成不知道。当成失败让上层去查表，
        // 比在这里猜一个结论安全。单独记成超时，日志里才分得清是服务器不回还是别的错。
        RunResult::Hung => MountOutcome::Timeout,
        RunResult::Done { code, stderr, .. } => classify_mount(code, &stderr),
    }
}

/// 把挂载命令的输出翻译成结论。
///
/// 只有服务器明确拒绝凭据才算认证失败。「权限不足」不在此列——它同样出现在共享权限、
/// 本地挂载点权限上，把它们当成密码错会让目标直接停手等用户，而真正的问题在别处。
pub fn classify_mount(code: i32, stderr: &str) -> MountOutcome {
    if code == 0 {
        return MountOutcome::Ok;
    }
    let text = stderr.to_ascii_lowercase();
    if text.contains("authentication") {
        MountOutcome::AuthRejected
    } else if text.contains("already mounted")
        || text.contains("file exists")
        || text.contains("resource busy")
        || text.contains("device busy")
    {
        MountOutcome::Busy
    } else {
        MountOutcome::Other
    }
}

/// 卸载。
pub fn unmount(mountpoint: &Path, timeout: Duration) -> UnmountOutcome {
    let mut cmd = Command::new(UMOUNT);
    cmd.arg("-f").arg(mountpoint);

    match run_with_deadline(&mut cmd, timeout) {
        RunResult::Hung => UnmountOutcome::Timeout,
        RunResult::Done { code, stderr, .. } => classify_umount(code, &stderr),
    }
}

/// 卸载的成败看「挂载还在不在」，不看返回码。
///
/// 死挂载放到十分钟后再卸，命令会报 `not currently mounted` 并返回非零，而挂载确实
/// 已经没了。把它判成失败，上层就会去重试一件已经完成的事。
pub fn classify_umount(code: i32, stderr: &str) -> UnmountOutcome {
    if code == 0 {
        return UnmountOutcome::Ok;
    }
    let text = stderr.to_ascii_lowercase();
    if text.contains("not currently mounted") || text.contains("not mounted") {
        UnmountOutcome::AlreadyGone
    } else {
        UnmountOutcome::Failed
    }
}
