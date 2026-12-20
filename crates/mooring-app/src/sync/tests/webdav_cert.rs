use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::service::{CredentialLookup, SyncService};
use super::trigger::WatchFn;
use super::webdav_cert::{
    add_trusted, cert_covers_host, fingerprint_of_pem, is_trusted, pem_to_der,
    san_text_covers_host, scan_failure_message, scan_webdav_cert, trust_path,
    trusted_fingerprints, verify_webdav_trust, WEBDAV_CERT_DIR,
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
fn trusted_fingerprints_are_global_and_survive_an_ip_change() {
    let dir = scratch("trust");
    assert!(trusted_fingerprints(&dir).is_empty());
    assert!(!is_trusted(&dir, "SHA256:AA:BB"));

    let fp = "SHA256:AA:BB:CC";
    add_trusted(&dir, fp).expect("应当保存指纹");
    add_trusted(&dir, fp).expect("重复确认应当幂等");
    assert!(is_trusted(&dir, fp));
    assert_eq!(trusted_fingerprints(&dir), vec![fp.to_string()]);

    let path = trust_path(&dir);
    assert!(path.starts_with(dir.join(WEBDAV_CERT_DIR)));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_changed_certificate_is_no_longer_trusted() {
    let dir = scratch("changed");
    add_trusted(&dir, "SHA256:AA:BB:CC").expect("应当保存指纹");
    assert!(!is_trusted(&dir, "SHA256:DD:EE:FF"), "证书换了指纹不再命中");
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

#[test]
fn scan_failure_messages_are_readable_and_omit_openssl_dump() {
    let refused = "openssl 执行失败：40E2730902000000:error:8000003D:system library::BIO_connect:Connection refused:crypto/bio/bio_sock2.c:183:calling connect()\n40E2730902000000:error:10000067:BIO routines::BIO_connect:connect error:crypto/bio/bio_sock2.c:185:\nconnect:errno=61";
    let msg = scan_failure_message(refused, "192.0.2.148", 19996);
    assert!(msg.contains("192.0.2.148:19996"), "{msg}");
    assert!(msg.contains("拒绝"), "应说明连接被拒绝：{msg}");
    assert!(!msg.contains("BIO_connect"), "不应透传 openssl 原始错误：{msg}");
    assert!(!msg.contains("x509"), "连接失败不应触发证书确认：{msg}");

    let plain_http = "openssl 执行失败：40E2730902000000:error:0A00010B:SSL routines:tls_validate_record_header:wrong version number:ssl/record/methods/tlsany_meth.c:71:";
    let msg = scan_failure_message(plain_http, "192.0.2.148", 5005);
    assert!(msg.contains("192.0.2.148:5005") && msg.contains("不是 HTTPS 服务"), "{msg}");

    let msg = scan_failure_message("读取服务器证书超时", "192.0.2.148", 19996);
    assert!(msg.contains("192.0.2.148:19996") && msg.contains("超时"), "{msg}");

    let msg = scan_failure_message("起不了 openssl：No such file or directory", "192.0.2.148", 19996);
    assert!(msg.contains("openssl"), "{msg}");
}

#[cfg(unix)]
#[test]
fn scan_of_closed_port_reports_plain_reason_with_target() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let err = scan_webdav_cert("127.0.0.1", port).expect_err("端口未监听应报错");
    assert!(err.contains(&format!("127.0.0.1:{port}")), "{err}");
    assert!(err.contains("拒绝"), "应说明连接被拒绝：{err}");
    assert!(!err.contains("BIO_connect"), "不应透传 openssl 原始错误：{err}");
    assert!(!err.contains("x509"), "连接失败不应触发证书确认：{err}");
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

    // 未确认的指纹不放行，错误文案含 x509 以触发界面的证书确认弹窗。
    let err = verify_webdav_trust(&dir, "127.0.0.1", port).expect_err("未确认应拒绝");
    assert!(err.contains("x509"), "{err}");
    add_trusted(&dir, &scanned.fingerprint).expect("应当保存指纹");
    verify_webdav_trust(&dir, "127.0.0.1", port).expect("确认过的指纹应放行");
    // 换 IP 只是换地址，服务端仍是同一张证书：指纹命中，照样放行。
    add_trusted(&dir, "SHA256:FF:00").expect("额外的信任指纹不应影响命中");
    verify_webdav_trust(&dir, "127.0.0.1", port).expect("信任集合里有多张证书也应放行");

    let _ = server.kill();
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn webdav_browse_skips_tls_verification_in_the_connection_string() {
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    let dir = scratch("browse-override");
    let (cert, key) = make_self_signed(&dir, "browse.local");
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

    let pem = std::fs::read_to_string(&cert).unwrap();
    let fp = fingerprint_of_pem(&pem).unwrap();
    add_trusted(&dir, &fp).expect("写不进指纹");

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

    let view = svc
        .browse_remote(&SyncRemoteBrowseDraft {
            backend: "webdav".to_string(),
            host: "127.0.0.1".to_string(),
            port: Some(port),
            credential_host: String::new(),
            username: "u".to_string(),
            password: TEST_PASSWORD.to_string(),
            path: "/".to_string(),
        })
        .expect("指纹命中的证书应当通过校验并列出 WebDAV 根目录");
    assert_eq!(view.entries[0].path, "/Music");
    let args = std::fs::read_to_string(&args_file).unwrap();
    assert!(!args.contains("--ca-cert"), "不再依赖 ca-cert：{args}");
    assert!(
        args.contains("override.no_check_certificate=true"),
        "连接串必须让 rclone 跳过它那套过不了的 SAN 校验：{args}"
    );
    let _ = server.kill();
    let _ = server.wait();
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
fn confirm_accepts_a_certificate_without_a_matching_san() {
    let dir = scratch("confirm-san");
    let watch: WatchFn = Arc::new(|_| Err(mooring_core::WatchError("测试不启动监听".to_string())));
    let creds: CredentialLookup = Arc::new(|_| None);
    let svc = SyncService::new(dir.join("mooring.json"), dir.clone(), creds, watch);

    // 没有 SAN、只有 CN 的证书过去无法按 IP 确认；现在信任按指纹，SAN 不再拦人。
    let cn_only = make_self_signed(&dir, "fnOS").0;
    let cn_only_pem = std::fs::read_to_string(&cn_only).unwrap();
    let fp = fingerprint_of_pem(&cn_only_pem).unwrap();
    svc.confirm_webdav_cert("192.0.2.10", 443, &cn_only_pem)
        .expect("无 SAN 证书也应按指纹被信任");
    assert!(is_trusted(&dir, &fp));

    let good = make_cert_with_san(&dir, "good", "IP:192.0.2.10");
    let good_pem = std::fs::read_to_string(&good).unwrap();
    let good_fp = fingerprint_of_pem(&good_pem).unwrap();
    svc.confirm_webdav_cert("192.0.2.10", 5006, &good_pem)
        .expect("带 SAN 的证书同样应当保存");
    assert!(is_trusted(&dir, &good_fp));
    let _ = std::fs::remove_dir_all(&dir);
}
