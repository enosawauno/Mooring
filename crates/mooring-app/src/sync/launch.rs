//! 引擎启动与 rclone 调用的纯参数构造：定位二进制、连接字符串、rc 参数、obscure 与端口解析。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mooring_cli::{SyncBackend, SyncTask};

use super::htpasswd::HTPASSWD_FILE;

/// rclone 启动日志里报告 RC 端口的标记。
pub const RC_PORT_MARKER: &str = "Serving remote control on http://127.0.0.1:";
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
///
/// 常规顺序查不到时，调试构建再回落到仓库 `target/rclone` 下缓存的同平台二进制
/// （`scripts/fetch_rclone.py fetch` 解包的位置），开发时不必手动设环境变量。
pub fn locate_rclone(exe: &Path, resources: Option<&Path>) -> Option<PathBuf> {
    let override_path = std::env::var_os("MOORING_RCLONE").map(PathBuf::from);
    if let Some(found) = locate_rclone_with(exe, resources, override_path.as_deref()) {
        return Some(found);
    }
    #[cfg(debug_assertions)]
    {
        let platform = if cfg!(windows) {
            "windows-amd64"
        } else if cfg!(target_arch = "aarch64") {
            "darwin-arm64"
        } else {
            "darwin-amd64"
        };
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rclone");
        if let Some(found) = find_cached_rclone_under(&root, platform) {
            return Some(found);
        }
    }
    None
}

/// 在形如 `target/rclone/<version>/<platform>/<解包目录>/` 的缓存根下找当前平台二进制。
#[cfg(any(debug_assertions, test))]
pub(super) fn find_cached_rclone_under(root: &Path, platform: &str) -> Option<PathBuf> {
    let mut versions: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    versions.sort();
    versions.reverse();
    for version in versions {
        let platform_dir = version.join(platform);
        let Ok(entries) = std::fs::read_dir(&platform_dir) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            let candidate = dir.join(binary_name());
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 单次目标端访问的凭据。密码必须是已经 obscure 过的值；明文不进任何参数、文件或环境变量。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAuth {
    pub username: String,
    pub obscured_password: String,
}

/// 连接字符串里的参数值：含逗号、冒号或空白时用双引号包起来（rclone 按引号解析）；
/// 值里再出现引号或反斜杠时无法可靠转义，直接拒掉而不是拼出一个会错位的连接串。
fn quote_field(value: &str) -> Result<String, String> {
    if value.chars().any(char::is_control) {
        return Err(format!("连接参数含控制字符：{value:?}"));
    }
    let needs_quote = value.contains(',')
        || value.contains(':')
        || value.contains('"')
        || value.chars().any(char::is_whitespace);
    if !needs_quote {
        return Ok(value.to_string());
    }
    if value.contains('"') || value.contains('\\') {
        return Err(format!("连接参数含引号或反斜杠，无法安全转义：{value}"));
    }
    Ok(format!("\"{value}\""))
}

/// 按任务现拼 rclone 连接字符串（`:backend,k=v,...:<path>`），不依赖命名 remote。
///
/// 命名 remote 是进程级的，共享引擎里多个任务会互相覆盖；连接字符串跑每次请求自己的配置，
/// 密码只在这个字符串里以 obscure 形式出现（只在内存与 loopback RC 请求体里，不落盘）。
/// SFTP 的 `host_keys` 必须是内联公钥条目（`"ssh-ed25519 AAAA..."`）——rclone 该项不接受路径。
pub fn connection_string(
    task: &SyncTask,
    state_dir: &Path,
    auth: &RemoteAuth,
) -> Result<String, String> {
    connection_string_for(
        task.backend,
        &task.host,
        task.port,
        &task.path,
        state_dir,
        auth,
    )
}

/// 与 `connection_string` 相同，但不要求构造完整 `SyncTask`；供远端目录浏览等轻量调用使用。
pub fn connection_string_for(
    backend: SyncBackend,
    host: &str,
    port: u16,
    path: &str,
    state_dir: &Path,
    auth: &RemoteAuth,
) -> Result<String, String> {
    if path.chars().any(char::is_control) {
        return Err("同步目标路径含控制字符".to_string());
    }
    let user = quote_field(&auth.username)?;
    let password = quote_field(&auth.obscured_password)?;
    let encoding = quote_field(mooring_cli::sync::backend_encoding(backend))?;

    let mut params: Vec<String> = Vec::new();
    match backend {
        SyncBackend::Smb => {
            params.push(format!("host={}", quote_field(host)?));
            params.push(format!("port={port}"));
        }
        SyncBackend::Webdav => {
            params.push(format!(
                "url={}",
                quote_field(&format!("https://{host}:{port}"))?
            ));
            params.push("vendor=other".to_string());
        }
        SyncBackend::Sftp => {
            let keys = super::sftp_keys::confirmed_key_entry_for(state_dir, host, port)
                .ok_or_else(|| "SFTP 任务还没有确认主机指纹".to_string())?;
            params.push(format!("host={}", quote_field(host)?));
            params.push(format!("port={port}"));
            params.push(format!("user={user}"));
            params.push(format!("pass={password}"));
            params.push(format!("encoding={encoding}"));
            params.push(format!("host_keys={}", quote_field(&keys)?));
            return Ok(format!(":sftp,{}:{}", params.join(","), path));
        }
    }
    params.push(format!("user={user}"));
    params.push(format!("pass={password}"));
    params.push(format!("encoding={encoding}"));
    if backend == SyncBackend::Webdav {
        // rclone 的 --ca-cert 仍会按 URL host 校验 SAN，自签证书没有 SAN 时走不通。
        // 连接前由 webdav_cert::verify_webdav_trust 抓证书比对指纹承担校验，
        // 这里让 rclone 跳过它那套校验；校验失败时根本不会发起连接。
        params.push("override.no_check_certificate=true".to_string());
    }
    Ok(format!(":{},{}:{}", backend.as_str(), params.join(","), path))
}

/// rclone 引擎启动参数：`rcd` 子命令提供 RC API（`rcd` 不接受 `--rc`），
/// 只绑 loopback 随机端口 + htpasswd，不开 rc-serve，不把密码放进 argv。
pub fn engine_args(state_dir: &Path) -> Vec<String> {
    let args = vec![
        "rcd".to_string(),
        "--rc-addr".to_string(),
        "127.0.0.1:0".to_string(),
        "--rc-htpasswd".to_string(),
        state_dir.join(HTPASSWD_FILE).display().to_string(),
        "--use-json-log".to_string(),
        // 逐文件成功事件（Copied/Deleted/Moved）只在 INFO 级落盘，默认 NOTICE 会漏掉。
        "--log-level".to_string(),
        "INFO".to_string(),
        "--retries".to_string(),
        "1".to_string(),
        "--low-level-retries".to_string(),
        "1".to_string(),
        "--retries-sleep".to_string(),
        "0".to_string(),
    ];
    // WebDAV 的 TLS 校验已前移到连接前的指纹比对，连接串带 override；引擎不再注入 --ca-cert。
    let _ = state_dir;
    args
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
