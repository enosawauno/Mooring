//! WebDAV 服务器证书确认：抓取服务器实际出示的证书，展示 SHA256 指纹让用户核对；
//! 确认后只把指纹记进信任集合。连接前重新抓一次证书比对指纹：命中才放行，换了就拒绝。
//! rclone 侧用连接串级 override 跳过它那套过不了的 SAN 校验，校验责任由这里的指纹比对承担；
//! 因此信任与 host/port 无关，换 IP 只要证书没换就不再要求重新确认。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::sftp_keys::base64_decode;

pub const WEBDAV_CERT_DIR: &str = "sync-webdav-certs";
pub const TRUST_FILE_NAME: &str = "trusted-fingerprints.txt";
pub const SCAN_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedCert {
    pub pem: String,
    pub fingerprint: String,
    pub subject: String,
    pub not_after: String,
    /// 证书的 SAN 是否覆盖抓取时用的主机。仅作展示参考，不再作为信任判据。
    pub host_covered: bool,
}

/// 信任指纹清单路径。与旧的按 host:port 存的 PEM 同目录，便于一次性迁移。
pub fn trust_path(state_dir: &Path) -> PathBuf {
    state_dir.join(WEBDAV_CERT_DIR).join(TRUST_FILE_NAME)
}

/// 读取已信任的证书指纹集合。文件缺失或读失败都当作空集合。
pub fn trusted_fingerprints(state_dir: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(trust_path(state_dir)) else {
        return Vec::new();
    };
    let mut out: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

pub fn is_trusted(state_dir: &Path, fingerprint: &str) -> bool {
    let fp = fingerprint.trim();
    trusted_fingerprints(state_dir).iter().any(|item| item == fp)
}

/// 原子写入指纹清单（先写临时文件再改名），权限 0600。
fn write_trusted(state_dir: &Path, fingerprints: &[String]) -> Result<(), String> {
    let path = trust_path(state_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("建不了证书目录：{err}"))?;
    }
    let mut text = fingerprints.join("\n");
    text.push('\n');
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|err| format!("写不了指纹清单：{err}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        format!("保存指纹清单失败：{err}")
    })?;
    Ok(())
}

/// 记下一张被确认信任的证书指纹。重复确认幂等。
pub fn add_trusted(state_dir: &Path, fingerprint: &str) -> Result<(), String> {
    let fp = fingerprint.trim();
    if !fp.starts_with("SHA256:") {
        return Err("指纹格式不对".to_string());
    }
    let mut list = trusted_fingerprints(state_dir);
    if list.iter().any(|item| item == fp) {
        return Ok(());
    }
    migrate_legacy_pems(state_dir, &mut list);
    if list.iter().any(|item| item == fp) {
        return write_trusted(state_dir, &list);
    }
    list.push(fp.to_string());
    write_trusted(state_dir, &list)
}

/// 把旧版本按 host:port 存的 PEM 证书算成指纹并入清单，避免升级后已确认证书失效。
/// 迁移只追加、不删除旧文件；失败时保持原样，不影响本次确认。
fn migrate_legacy_pems(state_dir: &Path, list: &mut Vec<String>) {
    let dir = state_dir.join(WEBDAV_CERT_DIR);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("pem") {
            continue;
        }
        let Ok(pem) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(fp) = fingerprint_of_pem(&pem) {
            if !list.iter().any(|item| item == &fp) {
                list.push(fp);
            }
        }
    }
}

/// 连接前校验：抓一次服务端证书，指纹命中信任集合才放行。
/// 未命中时返回带 `x509` 的错误，让界面复用现有证书确认弹窗。
pub fn verify_webdav_trust(state_dir: &Path, host: &str, port: u16) -> Result<(), String> {
    let scanned = scan_webdav_cert(host, port)?;
    if is_trusted(state_dir, &scanned.fingerprint) {
        Ok(())
    } else {
        Err(format!(
            "x509: WebDAV 服务器证书未获信任（指纹 {}），请核对后确认",
            scanned.fingerprint
        ))
    }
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

/// 证书的 SAN 是否覆盖该主机，仅供界面展示参考；信任判定已改为指纹比对，不再看 SAN。
pub fn cert_covers_host(pem: &str, host: &str) -> Result<bool, String> {
    let host = host.trim();
    if host.is_empty() {
        return Err("缺少主机地址".to_string());
    }
    pem_to_der(pem)?;
    let san = platform_san_text(pem)?;
    Ok(san_text_covers_host(&san, host))
}

/// 把抓证书失败的原始输出收成一句可读原因，并带上目标 `host:port`：
/// OpenSSL 的错误栈（BIO_connect 等）对用户没有信息量，还会把提示框撑爆。
/// 连接失败类文案不得含 `x509`，否则界面会误判成证书不受信任去弹确认框。
pub fn scan_failure_message(raw: &str, host: &str, port: u16) -> String {
    let target = format!("{}:{port}", host.trim());
    let lower = raw.to_ascii_lowercase();
    if lower.contains("connection refused") {
        return format!("无法连接 {target}：连接被拒绝，请检查主机地址与端口");
    }
    if lower.contains("wrong version number")
        || lower.contains("unknown protocol")
        || lower.contains("packet length too long")
        || lower.contains("http request")
    {
        return format!("{target} 不是 HTTPS 服务，请检查协议与端口");
    }
    if raw.contains("读取服务器证书超时")
        || lower.contains("timed out")
        || lower.contains("timeout")
    {
        return format!("连接 {target} 超时，请检查网络与端口");
    }
    if lower.contains("name or service not known")
        || lower.contains("nodename nor servname")
        || lower.contains("failed to lookup address")
        || lower.contains("getaddrinfo")
    {
        return format!("解析不了主机地址 {}", host.trim());
    }
    if raw.contains("起不了 openssl") {
        return "找不到 openssl 命令，无法读取服务器证书".to_string();
    }
    if raw.contains("不支持抓取服务器证书") {
        return raw.trim().to_string();
    }
    format!("读取 {target} 的服务器证书失败，请检查主机、端口与网络")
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
    let (pem, subject, not_after) =
        platform_scan(host, port).map_err(|err| scan_failure_message(&err, host, port))?;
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
