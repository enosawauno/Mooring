//! SFTP 主机指纹：`ssh-keyscan` 取样、SHA256 指纹、确认后存 known_hosts。
//!
//! rclone 默认不校验 SFTP 主机密钥，`--sftp-pin-host-key` 又会不经确认自动接受首钥，
//! 环境变量 `RCLONE_CONFIG_*_HOST_KEYS` 实测也不生效。所以固定指纹只能这样做：
//! Mooring 自己跑 `ssh-keyscan` 取公钥、算出 SHA256 指纹给界面展示，用户确认后把
//! known_hosts 行写到状态目录留档；注入时取内联公钥条目（`"ssh-ed25519 AAAA..."`）
//! 拼进 rclone 连接字符串。rclone 的 `host_keys` 选项要的是公钥本身，写文件路径会被
//! 当成公钥解析而报错，不能走那条路。没有已确认的指纹就不允许启动 SFTP 任务——缺它时
//! rclone 会不告警地连接任意主机。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use mooring_cli::{SyncBackend, SyncTask};

use super::htpasswd::base64_encode;

pub const HOST_KEYS_DIR: &str = "sync-sftp-keys";
/// `ssh-keyscan` 子进程硬超时；连接超时另由 `-T` 交给它自己。
pub const KEYSCAN_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    pub key_type: String,
    /// 公钥的 base64 原文。
    pub key: String,
    /// known_hosts 格式的一整行，写文件与展示都用它。
    pub line: String,
    /// 形如 `SHA256:...`，末尾不带 `=` 填充。
    pub fingerprint: String,
}

fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for byte in text.bytes() {
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("公钥不是合法 base64".to_string()),
        };
        buffer = (buffer << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1u32 << bits) - 1;
        }
    }
    Ok(out)
}

/// OpenSSH 风格的 SHA256 指纹：对公钥二进制取 SHA256，base64 后去掉 `=` 填充。
pub fn fingerprint_of(public_key_base64: &str) -> Result<String, String> {
    let raw = base64_decode(public_key_base64)?;
    let digest = Sha256::digest(&raw);
    let encoded = base64_encode(&digest);
    Ok(format!("SHA256:{}", encoded.trim_end_matches('=')))
}

/// 解析 `ssh-keyscan` 输出。注释行、错误行与不合法公钥跳过，不因一行坏数据丢掉整份结果。
pub fn parse_keyscan(output: &str) -> Vec<HostKey> {
    let mut keys = Vec::new();
    for raw in output.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(host), Some(key_type), Some(key)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        // 只要已知公钥类型：`ssh-keyscan` 的连接错误行也会凑出三个词，靠类型前缀挡掉。
        let known_type = key_type.starts_with("ssh-")
            || key_type.starts_with("ecdsa-")
            || key_type.starts_with("sk-");
        if !known_type || key.contains(':') {
            continue;
        }
        let Ok(fingerprint) = fingerprint_of(key) else {
            continue;
        };
        keys.push(HostKey {
            key_type: key_type.to_string(),
            key: key.to_string(),
            line: format!("{host} {key_type} {key}"),
            fingerprint,
        });
    }
    keys
}

/// 跑 `ssh-keyscan` 取主机公钥。可替换可执行文件路径，便于用假脚本验流程与超时。
pub fn scan_host_keys_with(
    keyscan: &Path,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<Vec<HostKey>, String> {
    let mut child = Command::new(keyscan)
        .args([
            "-T",
            "4",
            "-p",
            &port.to_string(),
            host,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("起不了 ssh-keyscan：{err}"))?;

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
                return Err("ssh-keyscan 超时".to_string());
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等 ssh-keyscan 失败：{err}"));
            }
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|err| format!("读 ssh-keyscan 输出失败：{err}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let keys = parse_keyscan(&text);
    if keys.is_empty() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            "ssh-keyscan 没有返回主机公钥".to_string()
        } else {
            format!("ssh-keyscan 没有返回主机公钥：{detail}")
        });
    }
    Ok(keys)
}

/// 正式入口：`MOORING_SSH_KEYSCAN` 可覆盖程序路径，否则走 PATH 里的 `ssh-keyscan`。
pub fn scan_host_keys(host: &str, port: u16) -> Result<Vec<HostKey>, String> {
    let binary = std::env::var_os("MOORING_SSH_KEYSCAN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("ssh-keyscan"));
    scan_host_keys_with(&binary, host, port, KEYSCAN_TIMEOUT)
}

fn fnv1a(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 某个 `host:port` 对应的 known_hosts 文件。按 host+port 分开，不同端口不同主机密钥。
pub fn host_keys_path(state_dir: &Path, host: &str, port: u16) -> PathBuf {
    let key = format!("{}:{port}", host.to_ascii_lowercase());
    state_dir
        .join(HOST_KEYS_DIR)
        .join(format!("{:016x}.known_hosts", fnv1a(&key)))
}

/// 已经是 SFTP 任务且状态目录里有确认过的 known_hosts 时返回它的路径。
pub fn stored_host_keys(state_dir: &Path, task: &SyncTask) -> Option<PathBuf> {
    if task.backend != SyncBackend::Sftp {
        return None;
    }
    let path = host_keys_path(state_dir, task.host.as_str(), task.port);
    if path.is_file() {
        Some(path)
    } else {
        None
    }
}

/// 取一条内联公钥条目（`"algo base64"`）给 rclone 的 `host_keys` 参数用。
/// 优先 ed25519（与实测指纹一致），没有就退回第一条合法条目。
pub fn confirmed_key_entry(state_dir: &Path, task: &SyncTask) -> Option<String> {
    let path = stored_host_keys(state_dir, task)?;
    let text = std::fs::read_to_string(path).ok()?;
    let mut fallback = None;
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 {
            continue;
        }
        let entry = format!("{} {}", fields[1], fields[2]);
        if fields[1] == "ssh-ed25519" {
            return Some(entry);
        }
        if fallback.is_none() {
            fallback = Some(entry);
        }
    }
    fallback
}

/// 写入确认过的 known_hosts 行；权限 0600，与凭据目录同级的保守权限。
pub fn write_host_keys(
    state_dir: &Path,
    host: &str,
    port: u16,
    keys: &[HostKey],
) -> Result<PathBuf, String> {
    let path = host_keys_path(state_dir, host, port);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("建不了主机密钥目录：{err}"))?;
    }
    let mut text = String::new();
    for key in keys {
        text.push_str(&key.line);
        text.push('\n');
    }
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&tmp)
        .map_err(|err| format!("写不了主机密钥：{err}"))?;
    file.write_all(text.as_bytes())
        .map_err(|err| format!("写不了主机密钥：{err}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        format!("保存主机密钥失败：{err}")
    })?;
    Ok(path)
}

/// 首次连接确认流程：已有确认文件直接复用；没有就先扫指纹、交给确认回调，
/// 确认了才落盘。取消或扫不到都返回错误，绝不在未确认的情况下建立连接。
pub fn ensure_host_keys<S, C>(
    state_dir: &Path,
    task: &SyncTask,
    scan: S,
    confirm: C,
) -> Result<PathBuf, String>
where
    S: FnOnce(&str, u16) -> Result<Vec<HostKey>, String>,
    C: FnOnce(&[HostKey]) -> bool,
{
    if task.backend != SyncBackend::Sftp {
        return Err("只有 SFTP 任务需要确认主机指纹".to_string());
    }
    if let Some(path) = stored_host_keys(state_dir, task) {
        return Ok(path);
    }
    let keys = scan(&task.host, task.port)?;
    if keys.is_empty() {
        return Err("没有取到 SFTP 主机指纹".to_string());
    }
    if !confirm(&keys) {
        return Err("没有确认 SFTP 主机指纹，已取消连接".to_string());
    }
    write_host_keys(state_dir, &task.host, task.port, &keys)
}

/// 首次连接入口：真跑 `ssh-keyscan`，把取到的公钥与指纹交给回调展示并等确认。
pub fn confirm_sftp_host_keys<C>(state_dir: &Path, task: &SyncTask, confirm: C) -> Result<PathBuf, String>
where
    C: FnOnce(&[HostKey]) -> bool,
{
    ensure_host_keys(state_dir, task, scan_host_keys, confirm)
}
