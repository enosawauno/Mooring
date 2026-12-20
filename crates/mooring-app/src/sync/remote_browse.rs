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
    let requested_port = match draft.port.unwrap_or(0) {
        0 => backend.default_port(),
        value => value,
    };
    let port = super::routing::effective_port(backend, host, requested_port);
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
    // SMB 的远端路径是共享内相对路径；若用户（或旧任务）填成 /vol1/... 这种绝对路径，
    // 直接按共享根开始并告知，避免一打开就报 Network Name Not Found。
    let requested = draft.path.trim();
    let smb_absolute = backend == SyncBackend::Smb && requested.starts_with('/');
    let current = if smb_absolute {
        String::new()
    } else {
        normalize_current(backend, requested)
    };
    let notice = if smb_absolute {
        Some("原路径不是 SMB 共享内路径，已从共享根目录开始".to_string())
    } else if port != requested_port {
        Some(format!(
            "{requested_port} 端口无法连接，已自动改用 {port}"
        ))
    } else {
        None
    };
    let connection = connection_string_for(backend, host, port, &current, state_dir, &auth)
        .map_err(|err| {
            if backend == SyncBackend::Sftp && err.contains("指纹") {
                format!("{err}：先保存任务并在详情页确认主机指纹，再回来选择远端目录")
            } else {
                err
            }
        })?;
    let extra_args = super::webdav_cert::cert_args_for(state_dir, backend, host, port);
    let names = list_remote_dirs(&rclone, &extra_args, &connection, BROWSE_TIMEOUT)?;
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
        notice,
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

/// 从 rclone 的 stderr 里取一行可读的原因：去掉时间戳/级别前缀、NOTICE 行与含连接串
/// （带 obscured 密码）的整句；取不到时退回 `fallback`。
pub fn clean_rclone_error(stderr: &str, fallback: &str) -> String {
    let mut chosen: Option<String> = None;
    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.contains("NOTICE:") {
            continue;
        }
        let detail = if let Some(index) = trimmed.find("CRITICAL:") {
            Some(trimmed[index + "CRITICAL:".len()..].trim().to_string())
        } else if let Some(index) = trimmed.find("ERROR :") {
            Some(trimmed[index + "ERROR :".len()..].trim().to_string())
        } else {
            None
        };
        if let Some(detail) = detail {
            if !detail.is_empty() {
                chosen = Some(detail);
            }
        }
    }
    let Some(mut message) = chosen else {
        return fallback.to_string();
    };
    if let Some(rest) = message.strip_prefix("Failed to create file system for ") {
        if let Some((_, reason)) = rest.split_once("\": ") {
            message = reason.trim().to_string();
        }
    }
    let message = message.trim_start_matches(": ").trim().to_string();
    if message.is_empty() {
        fallback.to_string()
    } else {
        message
    }
}

/// 执行 `rclone lsf --dirs-only --format p <connection>`，硬超时 `timeout`。
pub fn list_remote_dirs(
    rclone: &Path,
    extra_args: &[String],
    connection: &str,
    timeout: Duration,
) -> Result<Vec<String>, String> {
    let mut child = Command::new(rclone)
        .args(["lsf", "--dirs-only", "--format", "p"])
        .args(extra_args)
        .arg(connection)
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
                    let reason = clean_rclone_error(&err, "rclone 返回非零退出码");
                    return Err(format!("读取远端目录失败：{reason}"));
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
                return Err("读取远端目录失败：超时（10 秒内没有响应）".to_string());
            }
        }
    }
}
