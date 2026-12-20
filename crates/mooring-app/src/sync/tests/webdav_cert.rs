use std::path::{Path, PathBuf};
use std::sync::Arc;

use mooring_cli::SyncBackend;

use super::service::{CredentialLookup, SyncService};
use super::trigger::WatchFn;
use super::webdav_cert::{
    all_cert_args, cert_args_for, cert_covers_host, cert_path, fingerprint_of_pem, has_cert,
    pem_to_der, san_text_covers_host, save_cert, scan_webdav_cert, WEBDAV_CERT_DIR,
};
use crate::dto::SyncRemoteBrowseDraft;

const TEST_PASSWORD: &str = "form-pass";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mooring-sync-webdav-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

#[cfg(unix)]
fn make_self_signed(dir: &Path, cn: &str) -> (PathBuf, PathBuf) {
    let cert = dir.join("cert.pem");
    let key = dir.join("key.pem");
    let status = std::process::Command::new("openssl")
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj",
        ])
        .arg(format!("/CN={cn}"))
        .arg("-keyout")
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .output()
        .expect("起不了 openssl");
    assert!(
        status.status.success(),
        "openssl 生成测试证书失败：{}",
        String::from_utf8_lossy(&status.stderr)
    );
    (cert, key)
}

#[test]
fn confirmed_cert_is_saved_privately_and_passed_to_rclone() {
    let dir = scratch("save");
    assert!(!has_cert(&dir, "NAS.Lan", 5006));
    assert!(cert_args_for(&dir, SyncBackend::Webdav, "nas.lan", 5006).is_empty());
    assert!(all_cert_args(&dir).is_empty());

    let pem = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
    let path = save_cert(&dir, "NAS.Lan", 5006, pem).expect("应当保存");
    assert_eq!(path, cert_path(&dir, "nas.lan", 5006));
    assert!(has_cert(&dir, "nas.lan", 5006));
    assert!(path.starts_with(dir.join(WEBDAV_CERT_DIR)));
    assert!(!pem_to_der(pem).unwrap().is_empty());

    assert_eq!(
        cert_args_for(&dir, SyncBackend::Webdav, "nas.lan", 5006),
        vec!["--ca-cert".to_string(), path.display().to_string()]
    );
    assert!(cert_args_for(&dir, SyncBackend::Smb, "nas.lan", 5006).is_empty());
    assert!(
        cert_args_for(&dir, SyncBackend::Webdav, "nas.lan", 5005).is_empty(),
        "证书按 host:port 分开"
    );
    assert_eq!(
        all_cert_args(&dir),
        vec!["--ca-cert".to_string(), path.display().to_string()]
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn fingerprint_matches_openssl_sha256() {
    let dir = scratch("fp");
    let (cert, _key) = make_self_signed(&dir, "test.local");
    let pem = std::fs::read_to_string(&cert).unwrap();
    let fingerprint = fingerprint_of_pem(&pem).expect("应能算指纹");
    let out = std::process::Command::new("openssl")
        .args(["x509", "-in"])
        .arg(&cert)
        .args(["-noout", "-fingerprint", "-sha256"])
        .output()
        .expect("openssl x509");
    let text = String::from_utf8_lossy(&out.stdout);
    let hex = text
        .trim()
        .split_once('=')
        .map(|(_, value)| value.replace(':', "").to_uppercase())
        .unwrap_or_default();
    let expected = format!(
        "SHA256:{}",
        hex.as_bytes()
            .chunks(2)
            .map(|chunk| std::str::from_utf8(chunk).unwrap())
            .collect::<Vec<_>>()
            .join(":")
    );
    assert_eq!(fingerprint, expected);
    assert!(pem_to_der(&pem).unwrap().len() > 100);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn scan_reads_the_server_certificate() {
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    let dir = scratch("scan");
    let (cert, key) = make_self_signed(&dir, "scan.local");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut server = Command::new("openssl")
        .args(["s_server", "-accept", &format!("127.0.0.1:{port}"), "-cert"])
        .arg(&cert)
        .arg("-key")
        .arg(&key)
        .arg("-www")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("起不了 openssl s_server");
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let mut ready = false;
    for _ in 0..80 {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ready, "openssl s_server 没有起来");

    let scanned = scan_webdav_cert("127.0.0.1", port).expect("应抓到证书");
    assert!(scanned.subject.contains("scan.local"), "{}", scanned.subject);
    assert_eq!(scanned.fingerprint, fingerprint_of_pem(&scanned.pem).unwrap());
    assert!(scanned.not_after.contains("GMT"), "{}", scanned.not_after);

    let _ = server.kill();
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn webdav_browse_passes_confirmed_certificate_to_rclone() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("browse-ca");
    let args_file = dir.join("args.txt");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"obscure\" ]; then cat >/dev/null; echo OBSCURED; exit 0; fi\nprintf '%s\\n' \"$@\" > '{}'\nprintf 'Music/\\n'\n",
        args_file.display()
    );
    let bin = dir.join("rclone");
    std::fs::write(&bin, script).expect("写不进假 rclone");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let watch: WatchFn = Arc::new(|_| Err(mooring_core::WatchError("测试不启动监听".to_string())));
    let creds: CredentialLookup = Arc::new(|_| None);
    let svc = SyncService::new(dir.join("mooring.json"), dir.clone(), creds, watch);
    svc.set_resources(Some(dir.clone()));
    let pem = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
    save_cert(&dir, "nas.lan", 5006, pem).expect("写不进证书");

    let view = svc
        .browse_remote(&SyncRemoteBrowseDraft {
            backend: "webdav".to_string(),
            host: "nas.lan".to_string(),
            port: Some(5006),
            credential_host: String::new(),
            username: "u".to_string(),
            password: TEST_PASSWORD.to_string(),
            path: "/".to_string(),
        })
        .expect("应当列出 WebDAV 根目录");
    assert_eq!(view.entries[0].path, "/Music");
    let args = std::fs::read_to_string(&args_file).unwrap();
    assert!(args.contains("--ca-cert\n"), "{args}");
    assert!(
        args.contains(&cert_path(&dir, "nas.lan", 5006).display().to_string()),
        "{args}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
fn make_cert_with_san(dir: &Path, name: &str, san: &str) -> PathBuf {
    let cert = dir.join(format!("{name}.pem"));
    let key = dir.join(format!("{name}.key"));
    let status = std::process::Command::new("openssl")
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj",
        ])
        .arg(format!("/CN={name}"))
        .args(["-addext"])
        .arg(format!("subjectAltName={san}"))
        .arg("-keyout")
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .output()
        .expect("起不了 openssl");
    assert!(
        status.status.success(),
        "openssl 生成带 SAN 的测试证书失败：{}",
        String::from_utf8_lossy(&status.stderr)
    );
    cert
}

#[test]
fn san_text_covers_ip_dns_and_single_level_wildcards() {
    let cn_only = "X509v3 Subject Alternative Name:\n    DNS:fnOS";
    assert!(!san_text_covers_host(cn_only, "192.0.2.10"));
    assert!(san_text_covers_host(cn_only, "fnos"));

    let mixed = "IP Address:192.0.2.10, DNS:nas.local, DNS:*.example.com";
    assert!(san_text_covers_host(mixed, "192.0.2.10"));
    assert!(!san_text_covers_host(mixed, "192.0.2.11"));
    assert!(san_text_covers_host(mixed, "NAS.local"));
    assert!(san_text_covers_host(mixed, "a.example.com"));
    assert!(!san_text_covers_host(mixed, "a.b.example.com"));

    let powershell_style = "IP Address=127.0.0.1, DNS Name=scan.local";
    assert!(san_text_covers_host(powershell_style, "127.0.0.1"));
    assert!(san_text_covers_host(powershell_style, "scan.local"));
    assert!(!san_text_covers_host("", "127.0.0.1"));
}

#[cfg(unix)]
#[test]
fn cert_covers_host_follows_san_not_common_name() {
    let dir = scratch("covers");
    let no_san = make_self_signed(&dir, "192.0.2.10").0;
    let pem = std::fs::read_to_string(&no_san).unwrap();
    assert!(
        !cert_covers_host(&pem, "192.0.2.10").expect("应能读取 SAN"),
        "只有 CN 没有 SAN 的证书无法按 IP 通过校验"
    );

    let with_ip = make_cert_with_san(&dir, "with-ip", "IP:192.0.2.10, DNS:nas.local");
    let pem = std::fs::read_to_string(&with_ip).unwrap();
    assert!(cert_covers_host(&pem, "192.0.2.10").unwrap());
    assert!(cert_covers_host(&pem, "nas.local").unwrap());
    assert!(!cert_covers_host(&pem, "192.0.2.11").unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn confirm_rejects_certificate_that_does_not_cover_host() {
    let dir = scratch("confirm-san");
    let watch: WatchFn = Arc::new(|_| Err(mooring_core::WatchError("测试不启动监听".to_string())));
    let creds: CredentialLookup = Arc::new(|_| None);
    let svc = SyncService::new(dir.join("mooring.json"), dir.clone(), creds, watch);

    let bad = make_self_signed(&dir, "fnOS").0;
    let bad_pem = std::fs::read_to_string(&bad).unwrap();
    let err = svc
        .confirm_webdav_cert("192.0.2.10", 443, &bad_pem)
        .expect_err("不覆盖当前主机的证书不能保存");
    assert!(err.contains("不包含 192.0.2.10"), "{err}");
    assert!(!has_cert(&dir, "192.0.2.10", 443));

    let good = make_cert_with_san(&dir, "good", "IP:192.0.2.10");
    let good_pem = std::fs::read_to_string(&good).unwrap();
    svc.confirm_webdav_cert("192.0.2.10", 5006, &good_pem)
        .expect("覆盖当前地址的证书应当保存");
    assert!(has_cert(&dir, "192.0.2.10", 5006));
    let _ = std::fs::remove_dir_all(&dir);
}
