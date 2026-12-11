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

use crate::proc::{run_with_deadline, run_with_input, RunResult};

/// 绝对路径：PATH 里出现同名程序就会换掉判据。
const MOUNT_SMBFS: &str = "/sbin/mount_smbfs";
const UMOUNT: &str = "/sbin/umount";

/// 辅助进程的位置，由应用启动时写进环境变量——平台层不去猜自己被装在哪。
const HELPER_ENV: &str = "MOORING_HELPER";
/// 辅助进程的开关。它在那里调 NetFS：凭据走内存，不经过命令行。
pub const HELPER_FLAG: &str = "--smb-mount-helper";
/// 辅助进程约定的退出码：0 挂上了，3 凭据被拒，其余算别的错。
const HELPER_AUTH: i32 = 3;

/// 交给辅助进程的四段，用 NUL 分隔：URL、用户名、密码、挂载点。
///
/// 不用命令行也不用 JSON：前者会把密码写进 `ps`，后者要么引第三方库、要么自己写转义。
/// NUL 在四个字段里都不可能出现（密码框也打不进去），所以切分不会有歧义。
pub fn helper_payload(url: &str, user: &str, password: &str, mountpoint: &std::path::Path) -> Vec<u8> {
    let mut out = Vec::new();
    for part in [url, user, password, &mountpoint.display().to_string()] {
        out.extend_from_slice(part.as_bytes());
        out.push(0);
    }
    out
}

/// 把辅助进程写回来的四段读成元组。
pub fn parse_payload(raw: &[u8]) -> Option<(String, String, String, String)> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut parts = text.split('\0');
    let url = parts.next()?.to_string();
    let user = parts.next()?.to_string();
    let password = parts.next()?.to_string();
    let mountpoint = parts.next()?.to_string();
    if url.is_empty() || mountpoint.is_empty() {
        return None;
    }
    Some((url, user, password, mountpoint))
}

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
///
/// 给了凭据就走辅助进程（NetFS，密码只走标准输入）；没给就走系统已有的条目——
/// 那是老用户用访达连过一次之后的样子，回退保留，免得升级之后突然挂不上。
pub fn mount(
    target: &Target<'_>,
    timeout: Duration,
    creds: Option<(String, String)>,
) -> MountOutcome {
    match inspect_mountpoint(target.mountpoint) {
        // 挂载点非空就停手，绝不自行清理：那里面可能是用户放的本地文件。
        Ok(MountpointState::Dirty) => return MountOutcome::MountpointDirty,
        Ok(MountpointState::Missing) => {
            if let Err(err) = std::fs::create_dir_all(target.mountpoint) {
                return MountOutcome::Other(format!("挂载点建不出来：{err}"));
            }
        }
        Ok(MountpointState::Empty) => {}
        Err(err) => return MountOutcome::Other(format!("挂载点读不了：{err}")),
    }

    if let Some((user, password)) = creds {
        match std::env::var_os(HELPER_ENV) {
            Some(helper) => {
                return mount_with_helper(
                    std::path::Path::new(&helper),
                    target,
                    &user,
                    &password,
                    timeout,
                )
            }
            // 没有辅助进程就没法既不暴露 argv 又带密码。宁可退回系统凭据，也不拼 URL。
            None => eprintln!("没有配置 MOORING_HELPER，退回系统凭据挂载"),
        }
    }

    // `-N` 不弹密码框，走钥匙串里的条目；无人值守时不会挂在那里等输入。
    let url = format!(
        "//{}@{}/{}",
        target.username,
        target.host,
        encode_share(target.share)
    );
    let mut cmd = Command::new(MOUNT_SMBFS);
    cmd.arg("-N").arg(&url).arg(target.mountpoint);

    match run_with_deadline(&mut cmd, timeout) {
        // 到点未返回：命令已被回收，但挂载成没成不知道。当成失败让上层去查表，
        // 比在这里猜一个结论安全。单独记成超时，日志里才分得清是服务器不回还是别的错。
        RunResult::Hung => MountOutcome::Timeout,
        RunResult::Done { code, stderr, .. } => classify_mount(code, &stderr),
    }
}

/// 让辅助进程去挂：它调 NetFS，密码只经过管道。
///
/// 辅助进程可以被杀掉，所以这条路同样有硬超时——NetFS 自己不会返回，杀进程是唯一出路。
fn mount_with_helper(
    helper: &Path,
    target: &Target<'_>,
    user: &str,
    password: &str,
    timeout: Duration,
) -> MountOutcome {
    let url = format!("smb://{}/{}", target.host, encode_share(target.share));
    let payload = helper_payload(&url, user, password, target.mountpoint);

    let mut cmd = Command::new(helper);
    cmd.arg(HELPER_FLAG);
    match run_with_input(&mut cmd, &payload, timeout) {
        RunResult::Hung => MountOutcome::Timeout,
        RunResult::Done { code, stderr, .. } => match code {
            0 => MountOutcome::Ok,
            HELPER_AUTH => {
                if !stderr.trim().is_empty() {
                    eprintln!("凭据被拒：{}", stderr.trim());
                }
                MountOutcome::AuthRejected
            }
            _ => {
                if !stderr.trim().is_empty() {
                    eprintln!("带凭据挂载失败：{}", stderr.trim());
                }
                MountOutcome::Other(describe_mount_failure(code, &stderr))
            }
        },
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
        MountOutcome::Other(describe_mount_failure(code, stderr))
    }
}

/// 挂载失败的原文。有 stderr 就用它（mount_smbfs 的报错比退出码有用得多），
/// 没有就给退出码，绝不返回一句空话。
fn describe_mount_failure(code: i32, stderr: &str) -> String {
    let detail = stderr.trim();
    if detail.is_empty() {
        format!("挂载失败：退出码 {code}")
    } else {
        format!("挂载失败：{detail}")
    }
}

/// 卸载。`-f` 只给死挂载用：它会直接切断文件系统，正在写入的文件可能丢数据。
pub fn unmount(mountpoint: &Path, timeout: Duration) -> UnmountOutcome {
    unmount_with(mountpoint, timeout, true)
}

/// 普通卸载，不加强制。把现有挂载挪到托管路径时用它：那是用户还在用的卷，
/// 卸不掉就应当失败并让人先关掉文件，而不是替他打断写入。
pub fn unmount_soft(mountpoint: &Path, timeout: Duration) -> UnmountOutcome {
    unmount_with(mountpoint, timeout, false)
}

fn unmount_with(mountpoint: &Path, timeout: Duration, force: bool) -> UnmountOutcome {
    let mut cmd = Command::new(UMOUNT);
    if force {
        cmd.arg("-f");
    }
    cmd.arg(mountpoint);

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

/// 共享名放进 URL 前按路径段编码。
///
/// 空格不是合法的 URL 字符：`CFURLCreateWithString` 遇到未编码的空格会判整条 URL 无效，
/// 挂载直接失败。中文、`#`、`?`、`%` 同理。只保留 unreserved 字符，其余按 UTF-8 字节转义。
pub fn encode_share(share: &str) -> String {
    let mut out = String::with_capacity(share.len());
    for byte in share.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_in_share_names_are_encoded() {
        assert_eq!(encode_share("Ultrastar SN640"), "Ultrastar%20SN640");
        assert_eq!(encode_share("SN 640"), "SN%20640");
    }

    #[test]
    fn plain_share_names_are_left_alone() {
        assert_eq!(encode_share("TestRange"), "TestRange");
        assert_eq!(encode_share("media-2024_v1.2"), "media-2024_v1.2");
    }

    #[test]
    fn chinese_share_names_encode_as_utf8_bytes() {
        assert_eq!(encode_share("机械存储池"), "%E6%9C%BA%E6%A2%B0%E5%AD%98%E5%82%A8%E6%B1%A0");
    }

    #[test]
    fn reserved_characters_are_escaped() {
        assert_eq!(encode_share("a#b?c%"), "a%23b%3Fc%25");
    }
}
