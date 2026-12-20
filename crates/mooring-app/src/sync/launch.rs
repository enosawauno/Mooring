//! 引擎启动的纯参数构造：定位二进制、remote 环境变量、rc 参数、obscure 与端口解析。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mooring_cli::{SyncBackend, SyncTask};

use super::htpasswd::HTPASSWD_FILE;

/// 固定的 rclone remote 名；env 变量前缀由它导出。
pub const REMOTE_NAME: &str = "mooring";
const REMOTE_ENV_PREFIX: &str = "RCLONE_CONFIG_MOORING_";
/// rclone 启动日志里报告 RC 端口的标记。
pub const RC_PORT_MARKER: &str = "Serving remote control on http://127.0.0.1:";
/// 一次性 remote 配置文件：目前只承载 `host_keys`（环境变量实测无效）。
pub const REMOTE_CONFIG_FILE: &str = "rclone-remote.conf";
/// obscure 子进程硬超时。
pub const OBSCURE_TIMEOUT: Duration = Duration::from_secs(2);

pub fn binary_name() -> &'static str {
    if cfg!(windows) {
        "rclone.exe"
    } else {
        "rclone"
    }
}

/// 按固定顺序找 rclone：显式覆盖 → 随包资源目录 → 与可执行文件同目录。
pub fn locate_rclone_with(
    exe: &Path,
    resources: Option<&Path>,
    override_path: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = override_path {
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }
    if let Some(dir) = resources {
        let candidate = dir.join(binary_name());
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(parent) = exe.parent() {
        let candidate = parent.join(binary_name());
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// 读取环境变量 `MOORING_RCLONE` 作为开发/测试覆盖。
pub fn locate_rclone(exe: &Path, resources: Option<&Path>) -> Option<PathBuf> {
    let override_path = std::env::var_os("MOORING_RCLONE").map(PathBuf::from);
    locate_rclone_with(exe, resources, override_path.as_deref())
}

/// remote 的环境变量注入表。密码必须是已经 obscure 过的形式；明文密码不进任何参数。
pub fn remote_env(
    task: &SyncTask,
    username: &str,
    obscured_password: &str,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut push = |suffix: &str, value: &str| {
        out.push((format!("{REMOTE_ENV_PREFIX}{suffix}"), value.to_string()));
    };
    push("TYPE", task.backend.as_str());
    push("USER", username);
    push("PASS", obscured_password);
    match task.backend {
        SyncBackend::Smb => {
            push("HOST", &task.host);
            push("PORT", &task.port.to_string());
        }
        SyncBackend::Webdav => {
            push("URL", &format!("https://{}:{}", task.host, task.port));
            push("VENDOR", "other");
        }
        SyncBackend::Sftp => {
            push("HOST", &task.host);
            push("PORT", &task.port.to_string());
        }
    }
    out
}

/// 把确认过的 known_hosts 路径写进一次性配置文件；返回该文件路径。
pub fn write_host_keys_config(state_dir: &Path, host_keys: &Path) -> Result<PathBuf, String> {
    let text = format!("[mooring]\nhost_keys = {}\n", host_keys.display());
    let path = state_dir.join(REMOTE_CONFIG_FILE);
    std::fs::create_dir_all(state_dir).map_err(|err| format!("建不了状态目录：{err}"))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|err| format!("写不了 remote 配置：{err}"))?;
    std::fs::rename(&tmp, &path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        format!("保存 remote 配置失败：{err}")
    })?;
    Ok(path)
}

/// 需要额外配置文件的 backend（目前只有 SFTP 的 host_keys）。SFTP 缺已确认指纹就报错，
/// 不让 rclone 在不校验主机密钥的情况下连出去。
pub fn host_keys_config(task: &SyncTask, state_dir: &Path) -> Result<Option<PathBuf>, String> {
    if task.backend != SyncBackend::Sftp {
        return Ok(None);
    }
    let keys = super::sftp_keys::stored_host_keys(state_dir, task)
        .ok_or_else(|| "SFTP 任务还没有确认主机指纹".to_string())?;
    write_host_keys_config(state_dir, &keys).map(Some)
}

/// 引擎参数加上一次性配置文件。`--config` 是全局选项，必须排在 `rcd` 子命令前。
pub fn engine_args_with_config(state_dir: &Path, config: Option<&Path>) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(path) = config {
        args.push("--config".to_string());
        args.push(path.display().to_string());
    }
    args.extend(engine_args(state_dir));
    args
}

/// rclone 命令行（目前给 `lsf -R` 预检用）需要的东西：程序路径、全局参数、remote 环境变量。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RcloneCli {
    pub program: PathBuf,
    pub global_args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// 组装某个任务的 rclone CLI 上下文：密码只放环境变量里的 obscure 值，
/// host_keys 走 `--config` 指向的一次性配置文件，环境变量里不出现 HOST_KEYS。
pub fn task_cli(
    task: &SyncTask,
    state_dir: &Path,
    rclone: &Path,
    username: &str,
    obscured_password: &str,
) -> Result<RcloneCli, String> {
    let config = host_keys_config(task, state_dir)?;
    let mut global_args = Vec::new();
    if let Some(path) = config {
        global_args.push("--config".to_string());
        global_args.push(path.display().to_string());
    }
    Ok(RcloneCli {
        program: rclone.to_path_buf(),
        global_args,
        env: remote_env(task, username, obscured_password),
    })
}

/// rclone 引擎启动参数：`rcd` 子命令提供 RC API（`rcd` 不接受 `--rc`），
/// 只绑 loopback 随机端口 + htpasswd，不开 rc-serve，不把密码放进 argv。
pub fn engine_args(state_dir: &Path) -> Vec<String> {
    vec![
        "rcd".to_string(),
        "--rc-addr".to_string(),
        "127.0.0.1:0".to_string(),
        "--rc-htpasswd".to_string(),
        state_dir.join(HTPASSWD_FILE).display().to_string(),
        "--use-json-log".to_string(),
        "--retries".to_string(),
        "1".to_string(),
        "--low-level-retries".to_string(),
        "1".to_string(),
        "--retries-sleep".to_string(),
        "0".to_string(),
    ]
}

/// 从 rclone 启动日志里读 RC 实际端口；行里没有标记或端口非法时返回 `None`。
pub fn parse_rc_port(line: &str) -> Option<u16> {
    let after = line.split(RC_PORT_MARKER).nth(1)?;
    let digits: String = after.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let port: u16 = digits.parse().ok()?;
    if port == 0 {
        return None;
    }
    let rest = &after[digits.len()..];
    if rest.is_empty() || rest.starts_with('/') || rest.starts_with(' ') || rest.starts_with('"') {
        Some(port)
    } else {
        None
    }
}

/// 用 rclone `obscure -` 把密码转成混淆形式：密码只走 stdin，不进 argv。
pub fn obscure_password(rclone: &Path, password: &str) -> Result<String, String> {
    obscure_password_with_timeout(rclone, password, OBSCURE_TIMEOUT)
}

pub fn obscure_password_with_timeout(
    rclone: &Path,
    password: &str,
    timeout: Duration,
) -> Result<String, String> {
    let mut child = Command::new(rclone)
        .args(["obscure", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("起不了 rclone obscure：{err}"))?;

    {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "拿不到 rclone obscure 的标准输入".to_string())?;
        stdin
            .write_all(password.as_bytes())
            .map_err(|err| format!("写不进 rclone obscure 的标准输入：{err}"))?;
    }

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("rclone obscure 超时".to_string());
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等 rclone obscure 失败：{err}"));
            }
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|err| format!("读 rclone obscure 输出失败：{err}"))?;
    if !output.status.success() {
        return Err(format!(
            "rclone obscure 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| "rclone obscure 输出不是 UTF-8".to_string())?;
    let value = text.lines().next().unwrap_or("").trim().to_string();
    if value.is_empty() {
        return Err("rclone obscure 没有输出".to_string());
    }
    Ok(value)
}
