//! WebDAV 服务器证书确认：首次遇到不受系统信任的证书时，抓取服务器实际出示的证书，
//! 展示 SHA256 指纹让用户核对；确认后保存到状态目录，之后该 host:port 的 rclone 调用
//! 带上 `--ca-cert`。不是跳过校验——固定信任的是这一张具体证书，证书换掉就仍需重新确认。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mooring_cli::SyncBackend;
use sha2::{Digest, Sha256};

use super::sftp_keys::base64_decode;

pub const WEBDAV_CERT_DIR: &str = "sync-webdav-certs";
pub const SCAN_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedCert {
    pub pem: String,
    pub fingerprint: String,
    pub subject: String,
    pub not_after: String,
    /// 证书的 SAN 是否覆盖抓取时用的主机；不覆盖时 rclone 仍会拒绝该连接，不能信任。
    pub host_covered: bool,
}

fn fnv1a(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 某个 `host:port` 的已确认证书路径。按 host+port 分开，不同端口不同证书。
pub fn cert_path(state_dir: &Path, host: &str, port: u16) -> PathBuf {
    let key = format!("{}:{port}", host.trim().to_ascii_lowercase());
    state_dir
        .join(WEBDAV_CERT_DIR)
        .join(format!("{:016x}.pem", fnv1a(&key)))
}

pub fn has_cert(state_dir: &Path, host: &str, port: u16) -> bool {
    cert_path(state_dir, host, port).is_file()
}

/// 把确认过的证书写入状态目录；权限 0600。
pub fn save_cert(state_dir: &Path, host: &str, port: u16, pem: &str) -> Result<PathBuf, String> {
    let der = pem_to_der(pem)?;
    if der.is_empty() {
        return Err("证书内容为空".to_string());
    }
    let path = cert_path(state_dir, host, port);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("建不了证书目录：{err}"))?;
    }
    let tmp = path.with_extension("tmp");
    let text = if pem.ends_with('\n') {
        pem.to_string()
    } else {
        format!("{pem}\n")
    };
    std::fs::write(&tmp, text).map_err(|err| format!("写不了证书：{err}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        format!("保存证书失败：{err}")
    })?;
    Ok(path)
}

/// 该 WebDAV 任务的 rclone 调用需要加的全局参数（无已确认证书时为空）。
pub fn cert_args_for(
    state_dir: &Path,
    backend: SyncBackend,
    host: &str,
    port: u16,
) -> Vec<String> {
    if backend != SyncBackend::Webdav {
        return Vec::new();
    }
    let path = cert_path(state_dir, host, port);
    if path.is_file() {
        vec!["--ca-cert".to_string(), path.display().to_string()]
    } else {
        Vec::new()
    }
}

/// 共享引擎启动时信任状态目录里所有已确认的 WebDAV 证书。
pub fn all_cert_args(state_dir: &Path) -> Vec<String> {
    let dir = state_dir.join(WEBDAV_CERT_DIR);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("pem"))
        .collect();
    files.sort();
    let mut args = Vec::new();
    for path in files {
        args.push("--ca-cert".to_string());
        args.push(path.display().to_string());
    }
    args
}

/// 把 PEM 证书解出 DER（检查 BEGIN/END 与 base64 合法性）。
pub fn pem_to_der(pem: &str) -> Result<Vec<u8>, String> {
    let mut body = String::new();
    let mut inside = false;
    for line in pem.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("-----BEGIN CERTIFICATE-----") {
            inside = true;
            continue;
        }
        if trimmed.starts_with("-----END CERTIFICATE-----") {
            break;
        }
        if inside {
            body.push_str(trimmed);
        }
    }
    if body.is_empty() {
        return Err("证书不是 PEM 格式".to_string());
    }
    base64_decode(&body).map_err(|_| "证书 base64 不合法".to_string())
}

/// 证书指纹：`SHA256:AA:BB:...`（对 DER 取 SHA256）。
pub fn fingerprint_of_pem(pem: &str) -> Result<String, String> {
    let der = pem_to_der(pem)?;
    let digest = Sha256::digest(&der);
    let hex: Vec<String> = digest.iter().map(|byte| format!("{byte:02X}")).collect();
    Ok(format!("SHA256:{}", hex.join(":")))
}

fn extract_first_pem(text: &str) -> Option<String> {
    let start = text.find("-----BEGIN CERTIFICATE-----")?;
    let end_marker = "-----END CERTIFICATE-----";
    let end = text[start..].find(end_marker)? + start + end_marker.len();
    Some(text[start..end].to_string())
}

fn field_value(text: &str, key: &str) -> String {
    text.lines()
        .find_map(|line| line.trim().strip_prefix(key))
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

struct CmdOutput {
    stdout: String,
    stderr: String,
}

fn run_command_timeout(
    program: &str,
    args: &[&str],
    stdin_data: Option<&[u8]>,
    timeout: Duration,
) -> Result<CmdOutput, String> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};

    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|err| format!("起不了 {program}：{err}"))?;
    if let Some(data) = stdin_data {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(data);
            let _ = stdin.flush();
        }
    }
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
                let stdout = stdout_reader.join().unwrap_or_default();
                let stderr = stderr_reader.join().unwrap_or_default();
                if !status.success() {
                    return Err(format!("{program} 执行失败：{}", stderr.trim()));
                }
                return Ok(CmdOutput { stdout, stderr });
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(40));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err("读取服务器证书超时".to_string());
            }
        }
    }
}

#[cfg(unix)]
fn platform_scan(host: &str, port: u16) -> Result<(String, String, String), String> {
    let target = format!("{host}:{port}");
    let output = run_command_timeout(
        "openssl",
        &["s_client", "-connect", &target, "-servername", host, "-showcerts"],
        None,
        SCAN_TIMEOUT,
    )?;
    let combined = format!("{}\n{}", output.stdout, output.stderr);
    let pem = extract_first_pem(&combined)
        .ok_or_else(|| "服务器没有返回可用的证书".to_string())?;
    let info = run_command_timeout(
        "openssl",
        &["x509", "-noout", "-subject", "-enddate"],
        Some(pem.as_bytes()),
        SCAN_TIMEOUT,
    )?;
    let subject = field_value(&info.stdout, "subject=");
    let not_after = field_value(&info.stdout, "notAfter=");
    Ok((pem, subject, not_after))
}

#[cfg(windows)]
fn platform_scan(host: &str, port: u16) -> Result<(String, String, String), String> {
    let script = format!(
        "$ErrorActionPreference='Stop'; try {{ $c=New-Object System.Net.Sockets.TcpClient; $r=$c.BeginConnect('{host}',{port},$null,$null); if(-not $r.AsyncWaitHandle.WaitOne(5000)){{throw 'connect timeout'}}; $c.EndConnect($r); $s=New-Object System.Net.Security.SslStream($c.GetStream(),$false,({{$true}})); $s.AuthenticateAsClient('{host}'); $cert=New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($s.RemoteCertificate); Write-Output ('PEM='+[Convert]::ToBase64String($cert.RawData)); Write-Output ('SUBJECT='+$cert.Subject); Write-Output ('NOTAFTER='+$cert.NotAfter.ToUniversalTime().ToString('yyyy-MM-dd HH:mm:ss')+' UTC'); $s.Dispose(); $c.Close() }} catch {{ Write-Output ('ERROR='+$_.Exception.Message); exit 1 }}"
    );
    let output = run_command_timeout(
        "powershell",
        &["-NoProfile", "-Command", &script],
        None,
        SCAN_TIMEOUT,
    )?;
    let der_b64 = field_value(&output.stdout, "PEM=");
    if der_b64.is_empty() {
        return Err("服务器没有返回可用的证书".to_string());
    }
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in der_b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----");
    let subject = field_value(&output.stdout, "SUBJECT=");
    let not_after = field_value(&output.stdout, "NOTAFTER=");
    Ok((pem, subject, not_after))
}

#[cfg(not(any(unix, windows)))]
fn platform_scan(_host: &str, _port: u16) -> Result<(String, String, String), String> {
    Err("这一端不支持抓取服务器证书".to_string())
}

#[cfg(unix)]
fn platform_san_text(pem: &str) -> Result<String, String> {
    let output = run_command_timeout(
        "openssl",
        &["x509", "-noout", "-ext", "subjectAltName"],
        Some(pem.as_bytes()),
        SCAN_TIMEOUT,
    )?;
    Ok(output.stdout)
}

#[cfg(windows)]
fn platform_san_text(pem: &str) -> Result<String, String> {
    let der = pem_to_der(pem)?;
    let b64 = super::htpasswd::base64_encode(&der);
    let script = format!(
        "$ErrorActionPreference='Stop'; $b=[Convert]::FromBase64String('{b64}'); $c=New-Object System.Security.Cryptography.X509Certificates.X509Certificate2(,$b); foreach($e in $c.Extensions){{ if($e.Oid.Value -eq '2.5.29.17'){{ $e.Format($false) }} }}"
    );
    let output = run_command_timeout(
        "powershell",
        &["-NoProfile", "-Command", &script],
        None,
        SCAN_TIMEOUT,
    )?;
    Ok(output.stdout)
}

#[cfg(not(any(unix, windows)))]
fn platform_san_text(_pem: &str) -> Result<String, String> {
    Err("这一端不支持读取证书扩展".to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SanKind {
    Dns,
    Ip,
}

fn parse_san_entries(text: &str) -> Vec<(SanKind, String)> {
    let mut entries = Vec::new();
    for raw in text.split(|ch| ch == ',' || ch == '\n' || ch == ';') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let lower = token.to_ascii_lowercase();
        let found = [
            ("dns name=", SanKind::Dns),
            ("dns name:", SanKind::Dns),
            ("dns=", SanKind::Dns),
            ("dns:", SanKind::Dns),
            ("ip address=", SanKind::Ip),
            ("ip address:", SanKind::Ip),
            ("ipaddress=", SanKind::Ip),
            ("ipaddress:", SanKind::Ip),
        ]
        .iter()
        .find_map(|(prefix, kind)| lower.starts_with(prefix).then_some((*kind, prefix.len())));
        let Some((kind, len)) = found else {
            continue;
        };
        let value = token[len..].trim().trim_matches('"').trim();
        if !value.is_empty() {
            entries.push((kind, value.to_string()));
        }
    }
    entries
}

fn dns_pattern_matches(host: &str, pattern: &str) -> bool {
    if let Some(suffix) = pattern.strip_prefix("*.") {
        let Some(label_part) = host.strip_suffix(suffix) else {
            return false;
        };
        let Some(label) = label_part.strip_suffix('.') else {
            return false;
        };
        return !label.is_empty() && !label.contains('.');
    }
    host == pattern
}

/// SAN 文本是否覆盖 `host`：IP 按 IP SAN 精确比较，域名按 DNS SAN 比较（支持单级 `*.` 通配）。
pub fn san_text_covers_host(san_text: &str, host: &str) -> bool {
    let host = host
        .trim()
        .trim_matches(|ch| ch == '[' || ch == ']')
        .trim_end_matches('.');
    if host.is_empty() {
        return false;
    }
    let entries = parse_san_entries(san_text);
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return entries.iter().any(|(kind, value)| {
            *kind == SanKind::Ip
                && value
                    .parse::<std::net::IpAddr>()
                    .map(|other| other == ip)
                    .unwrap_or(false)
        });
    }
    let host_lower = host.to_ascii_lowercase();
    entries.iter().any(|(kind, value)| {
        *kind == SanKind::Dns && dns_pattern_matches(&host_lower, &value.to_ascii_lowercase())
    })
}

/// 用证书自身作为信任锚时，rclone 仍会按主机名/IP 校验 SAN；不覆盖当前 host 的证书无法完成连接。
pub fn cert_covers_host(pem: &str, host: &str) -> Result<bool, String> {
    let host = host.trim();
    if host.is_empty() {
        return Err("缺少主机地址".to_string());
    }
    pem_to_der(pem)?;
    let san = platform_san_text(pem)?;
    Ok(san_text_covers_host(&san, host))
}

/// 抓取 `host:port` 的 WebDAV 服务器证书并计算 SHA256 指纹。
pub fn scan_webdav_cert(host: &str, port: u16) -> Result<ScannedCert, String> {
    let host = host.trim();
    if host.is_empty() {
        return Err("缺少主机地址".to_string());
    }
    if port == 0 {
        return Err("缺少端口".to_string());
    }
    let (pem, subject, not_after) = platform_scan(host, port)?;
    let fingerprint = fingerprint_of_pem(&pem)?;
    let host_covered = cert_covers_host(&pem, host).unwrap_or(false);
    Ok(ScannedCert {
        pem,
        fingerprint,
        subject,
        not_after,
        host_covered,
    })
}
