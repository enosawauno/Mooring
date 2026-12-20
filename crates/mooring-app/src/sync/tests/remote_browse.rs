use std::path::PathBuf;
use std::sync::Arc;

use mooring_cli::SyncBackend;

use super::remote_browse::{
    clean_rclone_error, join_path, normalize_current, parent_path, parse_dir_listing,
};
use super::service::{CredentialLookup, SyncService};
use super::trigger::WatchFn;
use crate::dto::SyncRemoteBrowseDraft;

const TEST_PASSWORD: &str = "form-pass";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mooring-sync-remote-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

/// 起一个本地 TLS 服务并把它的指纹写进信任集合；新模型下 WebDAV 连接前必须校验指纹。
#[cfg(unix)]
fn trust_local_tls_server(dir: &PathBuf) -> (std::process::Child, u16) {
    use std::net::{TcpListener, TcpStream};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    let cert = dir.join("cert.pem");
    let key = dir.join("key.pem");
    let status = Command::new("openssl")
        .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj"])
        .arg("/CN=browse.local")
        .arg("-keyout")
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .output()
        .expect("起不了 openssl");
    assert!(status.status.success(), "生成测试证书失败");

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let server = Command::new("openssl")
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
    let addr = format!("127.0.0.1:{port}").parse().unwrap();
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
    let fp = super::webdav_cert::fingerprint_of_pem(&pem).unwrap();
    super::webdav_cert::add_trusted(dir, &fp).expect("写不进指纹");
    (server, port)
}

#[test]
fn remote_paths_follow_each_backend_grammar() {
    assert_eq!(
        normalize_current(SyncBackend::Smb, "/vol1/1000/同步目录"),
        "vol1/1000/同步目录"
    );
    assert_eq!(normalize_current(SyncBackend::Smb, "/"), "");
    assert_eq!(normalize_current(SyncBackend::Webdav, "同步目录/"), "/同步目录");
    assert_eq!(normalize_current(SyncBackend::Sftp, ""), "/");

    assert_eq!(join_path(SyncBackend::Smb, "", "同步目录"), "同步目录");
    assert_eq!(
        join_path(SyncBackend::Smb, "同步目录", "Mooring Sync"),
        "同步目录/Mooring Sync"
    );
    assert_eq!(join_path(SyncBackend::Webdav, "/", "同步目录"), "/同步目录");
    assert_eq!(
        join_path(SyncBackend::Sftp, "/vol1/1000", "同步目录"),
        "/vol1/1000/同步目录"
    );

    assert_eq!(parent_path(SyncBackend::Smb, ""), None);
    assert_eq!(parent_path(SyncBackend::Smb, "同步目录"), Some(String::new()));
    assert_eq!(
        parent_path(SyncBackend::Smb, "同步目录/Mooring Sync"),
        Some("同步目录".to_string())
    );
    assert_eq!(parent_path(SyncBackend::Webdav, "/"), None);
    assert_eq!(parent_path(SyncBackend::Webdav, "/同步目录"), Some("/".to_string()));
    assert_eq!(
        parent_path(SyncBackend::Sftp, "/vol1/1000/同步目录"),
        Some("/vol1/1000".to_string())
    );
}

#[test]
fn rclone_errors_are_cleaned_to_one_readable_reason() {
    let smb = "2026/12/20 18:59:37 NOTICE: Config file \"/Users/me/.config/rclone/rclone.conf\" not found - using defaults\n2026/12/20 18:59:42 CRITICAL: Failed to create file system for \":smb,host=x,port=445,user=u,pass=SECRET,encoding=\"Slash\":vol1/a\": couldn't initialize SMB: response error: {Network Name Not Found} The specified share name cannot be found on the remote server.\n";
    let cleaned = clean_rclone_error(smb, "fallback");
    assert_eq!(cleaned, "远端共享不存在，请检查共享名和账号权限");
    assert!(!cleaned.contains("SECRET"), "错误里不能带连接串与密码：{cleaned}");
    assert!(!cleaned.contains("NOTICE"), "{cleaned}");

    let dav = "2026/12/20 18:59:37 ERROR : error listing: couldn't list files: Not Authorized: 401 Unauthorized\n2026/12/20 18:59:37 NOTICE: Failed to lsf with 2 errors: last error was: 401 Unauthorized\n";
    assert_eq!(
        clean_rclone_error(dav, "fallback"),
        "认证失败：用户名或密码不对，或账号没有访问权限"
    );
    let refused = "2026/12/20 18:59:37 ERROR : error listing: couldn't connect SMB: dial tcp 192.0.2.188:455: connect: connection refused\n";
    let cleaned = clean_rclone_error(refused, "fallback");
    assert_eq!(
        cleaned,
        "无法连接 192.0.2.188:455：目标端口拒绝连接，请检查主机、端口和协议"
    );
    assert!(!cleaned.contains("dial tcp") && !cleaned.contains("error listing"), "不能把内部报错原文给用户：{cleaned}");
    let cert = "2026/12/20 18:59:37 ERROR : x509: certificate signed by unknown authority\n";
    assert!(clean_rclone_error(cert, "fallback").contains("x509"), "证书错误要保留原文供界面识别");
    assert_eq!(clean_rclone_error("nothing useful\n", "fallback"), "fallback");
}

#[cfg(unix)]
#[test]
fn an_smb_absolute_path_starts_from_the_share_root_with_a_notice() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("browse-smb-abs");
    let script = "#!/bin/sh\nif [ \"$1\" = \"obscure\" ]; then cat >/dev/null; echo OBSCURED; exit 0; fi\nprintf '同步目录/\\n'\n";
    let bin = dir.join("rclone");
    std::fs::write(&bin, script).expect("写不进假 rclone");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let watch: WatchFn = Arc::new(|_| Err(mooring_core::WatchError("测试不启动监听".to_string())));
    let creds: CredentialLookup = Arc::new(|_| None);
    let svc = SyncService::new(dir.join("mooring.json"), dir.clone(), creds, watch);
    svc.set_resources(Some(dir.clone()));

    let view = svc
        .browse_remote(&SyncRemoteBrowseDraft {
            backend: "smb".to_string(),
            host: "nas.lan".to_string(),
            port: None,
            credential_host: String::new(),
            username: "u".to_string(),
            password: TEST_PASSWORD.to_string(),
            path: "/vol1/1000/同步目录".to_string(),
        })
        .expect("应当从共享根目录列出");
    assert_eq!(view.path, "");
    assert_eq!(view.parent, None);
    assert_eq!(view.entries[0].path, "同步目录");
    let notice = view.notice.unwrap_or_default();
    assert!(notice.contains("根目录"), "{notice}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lsf_output_is_trimmed_and_deduplicated() {
    let names = parse_dir_listing("Music/\n同步目录/\n同步目录/\n\n./\n../\n  Spaced /\n");
    assert_eq!(names, vec!["Music", "同步目录", "Spaced"]);
}

#[cfg(unix)]
#[test]
fn browse_remote_builds_protocol_paths_with_form_or_stored_credentials() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("browse");
    let args_file = dir.join("args.txt");
    let stdin_file = dir.join("stdin.txt");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"obscure\" ]; then cat > '{}'; echo OBSCURED; exit 0; fi\nprintf '%s\\n' \"$@\" > '{}'\nprintf 'Docs/\\n同步目录/\\n同步目录/\\n'\n",
        stdin_file.display(),
        args_file.display()
    );
    let bin = dir.join("rclone");
    std::fs::write(&bin, script).expect("写不进假 rclone");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let creds: CredentialLookup = Arc::new(|host| {
        if host == "nas.lan" {
            Some(("vault-user".to_string(), "vault-pass".to_string()))
        } else {
            None
        }
    });
    let watch: WatchFn = Arc::new(|_| Err(mooring_core::WatchError("测试不启动监听".to_string())));
    let svc = SyncService::new(dir.join("mooring.json"), dir.clone(), creds, watch);
    svc.set_resources(Some(dir.clone()));

    let view = svc
        .browse_remote(&SyncRemoteBrowseDraft {
            backend: "smb".to_string(),
            host: "nas.lan".to_string(),
            port: None,
            credential_host: String::new(),
            username: "form-user".to_string(),
            password: TEST_PASSWORD.to_string(),
            path: String::new(),
        })
        .expect("应当列出 SMB 根目录");
    assert_eq!(view.path, "");
    assert_eq!(view.parent, None);
    assert_eq!(view.notice, None);
    let paths: Vec<&str> = view.entries.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, vec!["Docs", "同步目录"]);
    assert_eq!(
        std::fs::read_to_string(&stdin_file).unwrap().trim(),
        "form-pass",
        "用于 obscure 的密码应经 stdin 传入"
    );
    let args = std::fs::read_to_string(&args_file).unwrap();
    assert!(args.contains("lsf\n--dirs-only\n--format\np\n"), "{args}");
    assert!(
        args.contains(":smb,host=nas.lan,port=445,user=form-user,pass=OBSCURED,encoding="),
        "{args}"
    );
    assert!(!args.contains("form-pass"), "明文密码不能进 argv：{args}");

    let (mut tls_server, tls_port) = trust_local_tls_server(&dir);
    let view = svc
        .browse_remote(&SyncRemoteBrowseDraft {
            backend: "webdav".to_string(),
            host: "127.0.0.1".to_string(),
            port: Some(tls_port),
            credential_host: "nas.lan".to_string(),
            username: String::new(),
            password: String::new(),
            path: "/".to_string(),
        })
        .expect("指纹命中的证书应当列出 WebDAV 根目录");
    assert_eq!(view.path, "/");
    assert_eq!(view.parent, None);
    assert_eq!(view.entries[0].path, "/Docs");
    let args = std::fs::read_to_string(&args_file).unwrap();
    assert!(
        args.contains(&format!(":webdav,url=\"https://127.0.0.1:{tls_port}\",vendor=other")),
        "{args}"
    );
    assert!(
        args.contains("user=vault-user,pass=OBSCURED"),
        "WebDAV 凭据仍应来自 Vault：{args}"
    );
    assert!(args.contains("override.no_check_certificate=true"), "{args}");
    let _ = tls_server.kill();
    let _ = tls_server.wait();

    let err = svc
        .browse_remote(&SyncRemoteBrowseDraft {
            backend: "sftp".to_string(),
            host: "nas.lan".to_string(),
            port: Some(22),
            credential_host: String::new(),
            username: String::new(),
            password: String::new(),
            path: "/".to_string(),
        })
        .expect_err("未确认指纹时不能浏览");
    assert!(err.contains("指纹"), "{err}");
    assert!(err.contains("确认主机指纹"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn browse_remote_requires_credentials() {
    let dir = scratch("browse-nocred");
    let watch: WatchFn = Arc::new(|_| Err(mooring_core::WatchError("测试不启动监听".to_string())));
    let creds: CredentialLookup = Arc::new(|_| None);
    let svc = SyncService::new(dir.join("mooring.json"), dir.clone(), creds, watch);
    let err = svc
        .browse_remote(&SyncRemoteBrowseDraft {
            backend: "smb".to_string(),
            host: "nas.lan".to_string(),
            port: None,
            credential_host: String::new(),
            username: String::new(),
            password: String::new(),
            path: String::new(),
        })
        .expect_err("没有凭据不能浏览");
    assert!(err.contains("用户名"), "{err}");
    assert!(
        !err.contains("rclone"),
        "缺凭据时应先提示填写用户名和密码，不去报 rclone 定位错误：{err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_browse_timeout_names_the_target_host_and_port() {
    let message = super::remote_browse::browse_timeout_message("192.0.2.148:445", std::time::Duration::from_secs(10));
    assert!(message.contains("192.0.2.148:445"), "超时错误要带目标地址：{message}");
    assert!(message.contains("10 秒"), "超时错误要带超时阈值：{message}");
    assert!(!message.contains("pass="), "错误里不能带连接串或口令：{message}");
}

#[cfg(unix)]
#[test]
fn connectivity_check_connects_at_the_root_and_propagates_failures() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("check-conn");
    let args_file = dir.join("args.txt");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"obscure\" ]; then cat >/dev/null; echo OBSCURED; exit 0; fi\nprintf '%s\\n' \"$@\" > '{}'\necho Docs/\n",
        args_file.display()
    );
    let bin = dir.join("rclone");
    std::fs::write(&bin, script).expect("写不进假 rclone");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let watch: WatchFn = Arc::new(|_| Err(mooring_core::WatchError("测试不启动监听".to_string())));
    let creds: CredentialLookup = Arc::new(|_| None);
    let svc = SyncService::new(dir.join("mooring.json"), dir.clone(), creds, watch);
    svc.set_resources(Some(dir.clone()));
    let draft = SyncRemoteBrowseDraft {
        backend: "smb".to_string(),
        host: "nas.lan".to_string(),
        port: Some(445),
        credential_host: String::new(),
        username: "form-user".to_string(),
        password: TEST_PASSWORD.to_string(),
        path: "ignored/path".to_string(),
    };
    svc.check_connection(&draft).expect("rclone 列出根目录即视为连通");
    let args = std::fs::read_to_string(&args_file).expect("假 rclone 应记下参数");
    assert!(!args.contains("ignored/path"), "连通性检测应连根目录，不带表单里的远端路径：{args}");
    assert!(args.trim_end().ends_with(':'), "连接串应以空的远端路径结尾：{args}");

    std::fs::write(&bin, "#!/bin/sh\nif [ \"$1\" = \"obscure\" ]; then cat >/dev/null; echo OBSCURED; exit 0; fi\necho 'ERROR : error listing: dial tcp 192.0.2.148:455: i/o timeout' >&2\nexit 1\n")
        .expect("改写假 rclone");
    let err = svc.check_connection(&draft).expect_err("rclone 失败要报原因");
    assert!(err.starts_with("连接检测失败："), "{err}");
    assert!(err.contains("连接 192.0.2.148:455 超时"), "{err}");
    assert!(!err.contains("dial tcp") && !err.contains("i/o timeout"), "不能把内部报错原文给用户：{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
