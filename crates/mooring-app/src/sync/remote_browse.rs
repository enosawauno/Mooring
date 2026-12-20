//! 远端目录浏览：把 rclone 的目录列表翻译成界面可点选的路径。
//!
//! 三种后端的远端路径写法不同（SMB 共享内路径、WebDAV 根下路径、SFTP 绝对路径），
//! 这里按后端归一化、拼接与求父目录；界面只拿返回的最终 path，不用自己拼前缀。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mooring_cli::SyncBackend;

use super::launch::{connection_string_for, obscure_password, RemoteAuth};
use crate::dto::{SyncRemoteBrowseDraft, SyncRemoteDirsView, SyncRemoteEntryView};

/// 一次远端目录列表的硬超时：目录浏览是交互动作，不能无限等网络。
pub const BROWSE_TIMEOUT: Duration = Duration::from_secs(10);

fn backend_of(name: &str) -> Result<SyncBackend, String> {
    match name.trim() {
        "smb" => Ok(SyncBackend::Smb),
        "webdav" => Ok(SyncBackend::Webdav),
        "sftp" => Ok(SyncBackend::Sftp),
        other => Err(format!("不支持的协议：{other}")),
    }
}

/// 按表单草稿列出远端目录。凭据只用于本次调用：优先草稿填的值，缺的从 `lookup` 取；
/// 密码经 `rclone obscure` 后进连接串，不落盘、不写配置。
pub fn browse_remote(
    draft: &SyncRemoteBrowseDraft,
    state_dir: &Path,
    locate_rclone: &dyn Fn() -> Result<PathBuf, String>,
    lookup: &dyn Fn(&str) -> Option<(String, String)>,
) -> Result<SyncRemoteDirsView, String> {
    let backend = backend_of(&draft.backend)?;
    let host = draft.host.trim();
    if host.is_empty() {
        return Err("请先填写主机地址".to_string());
    }
    let port = match draft.port.unwrap_or(0) {
        0 => backend.default_port(),
        value => value,
    };
    let credential_host = if draft.credential_host.trim().is_empty() {
        host.to_string()
    } else {
        draft.credential_host.trim().to_string()
    };
    let stored = lookup(&credential_host);
    let username = if draft.username.trim().is_empty() {
        stored
            .as_ref()
            .map(|(user, _)| user.clone())
            .unwrap_or_default()
    } else {
        draft.username.trim().to_string()
    };
    let password = if draft.password.is_empty() {
        stored
            .as_ref()
            .map(|(_, pass)| pass.clone())
            .unwrap_or_default()
    } else {
        draft.password.clone()
    };
    if username.is_empty() || password.is_empty() {
        return Err("请先填写用户名和密码，再浏览远端目录".to_string());
    }
    // 凭据检查通过后才找 rclone：缺凭据时应先提示填账号，不报「找不到 rclone」。
    let rclone = locate_rclone()?;
    let obscured = obscure_password(&rclone, &password)?;
    let auth = RemoteAuth {
        username,
        obscured_password: obscured,
    };
    let current = normalize_current(backend, &draft.path);
    let connection = connection_string_for(backend, host, port, &current, state_dir, &auth)
        .map_err(|err| {
            if backend == SyncBackend::Sftp && err.contains("指纹") {
                format!("{err}：先保存任务并在详情页确认主机指纹，再回来选择远端目录")
            } else {
                err
            }
        })?;
    let names = list_remote_dirs(&rclone, &connection, BROWSE_TIMEOUT)?;
    let entries = names
        .into_iter()
        .map(|name| {
            let path = join_path(backend, &current, &name);
            SyncRemoteEntryView { name, path }
        })
        .collect();
    Ok(SyncRemoteDirsView {
        path: current.clone(),
        parent: parent_path(backend, &current),
        entries,
    })
}

/// 把用户填写的路径规整成该后端的规范形态：
/// SMB 的根是空串（共享根），WebDAV/SFTP 的根是 `/`。
pub fn normalize_current(backend: SyncBackend, path: &str) -> String {
    let trimmed = path.trim();
    match backend {
        SyncBackend::Smb => trimmed.trim_matches('/').to_string(),
        SyncBackend::Webdav | SyncBackend::Sftp => {
            let clean = trimmed.trim_matches('/');
            format!("/{clean}")
        }
    }
}

/// 当前目录下的子目录完整路径。
pub fn join_path(backend: SyncBackend, current: &str, name: &str) -> String {
    let name = name.trim().trim_matches('/');
    match backend {
        SyncBackend::Smb => {
            if current.is_empty() {
                name.to_string()
            } else {
                format!("{current}/{name}")
            }
        }
        SyncBackend::Webdav | SyncBackend::Sftp => {
            let base = current.trim_end_matches('/');
            format!("{base}/{name}")
        }
    }
}

/// 上一级路径；`None` 表示已经在根。
pub fn parent_path(backend: SyncBackend, current: &str) -> Option<String> {
    match backend {
        SyncBackend::Smb => {
            if current.is_empty() {
                None
            } else if let Some(index) = current.rfind('/') {
                Some(current[..index].to_string())
            } else {
                Some(String::new())
            }
        }
        SyncBackend::Webdav | SyncBackend::Sftp => {
            if current == "/" {
                None
            } else if let Some(index) = current.rfind('/') {
                if index == 0 {
                    Some("/".to_string())
                } else {
                    Some(current[..index].to_string())
                }
            } else {
                Some("/".to_string())
            }
        }
    }
}

/// `rclone lsf --dirs-only --format p` 的输出按行解析成目录名，去掉尾随 `/` 并去重。
pub fn parse_dir_listing(stdout: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in stdout.lines() {
        let name = line.trim().trim_end_matches('/').trim();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        if !names.iter().any(|item| item == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// 执行 `rclone lsf --dirs-only --format p <connection>`，硬超时 `timeout`。
pub fn list_remote_dirs(
    rclone: &Path,
    connection: &str,
    timeout: Duration,
) -> Result<Vec<String>, String> {
    let mut child = Command::new(rclone)
        .args(["lsf", "--dirs-only", "--format", "p", connection])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("起不了 rclone：{err}"))?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = pipe.read_to_string(&mut buf);
        }
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_string(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = stdout_reader.join().unwrap_or_default();
                let err = stderr_reader.join().unwrap_or_default();
                if !status.success() {
                    let detail = err.trim();
                    return Err(if detail.is_empty() {
                        "读取远端目录失败".to_string()
                    } else {
                        format!("读取远端目录失败：{detail}")
                    });
                }
                return Ok(parse_dir_listing(&out));
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(40));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err("读取远端目录超时".to_string());
            }
        }
    }
}
