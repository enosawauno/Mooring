use std::time::Duration;

use mooring_cli::parse;

use super::launch::{connection_string, engine_args, RemoteAuth};
use super::sftp_keys::{
    ensure_host_keys, fingerprint_of, parse_keyscan, scan_host_keys_with, stored_host_keys,
    write_host_keys, HostKey,
};

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mooring-sftp-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

fn task(backend: &str, host: &str, port: u16) -> mooring_cli::SyncTask {
    let text = format!(
        r#"{{"targets":[],"sync":{{"tasks":[{{
            "id":"t","source":"/src","backend":"{backend}","host":"{host}","port":{port},"path":"docs",
            "tree":[{{"path":"docs","included":true,"dir":true}}]
        }}]}}}}"#
    );
    parse(&text).expect("配置应当解析成功").sync.tasks.into_iter().next().expect("有一个任务")
}

const NAS_ED25519_KEY: &str =
    "AAAAC3NzaC1lZDI1NTE5AAAAIAHgP0bm3aWOc0G6awvB0kNZ+osFhgyIhBcvFrIGRTky";
const NAS_ED25519_FPR: &str = "SHA256:Re4dXPn5htMnd7PJOxKzXPjSRgmK8qOJrhFwQB7WH/s";

fn nas_key() -> HostKey {
    HostKey {
        key_type: "ssh-ed25519".to_string(),
        key: NAS_ED25519_KEY.to_string(),
        line: format!("nas.lan ssh-ed25519 {NAS_ED25519_KEY}"),
        fingerprint: NAS_ED25519_FPR.to_string(),
    }
}

#[test]
fn fingerprint_matches_the_nas_ed25519_vector() {
    assert_eq!(fingerprint_of(NAS_ED25519_KEY).unwrap(), NAS_ED25519_FPR);
    assert!(fingerprint_of("!!!not-base64!!!").is_err());
}

#[test]
fn keyscan_output_is_parsed_and_bad_lines_are_ignored() {
    let sample = "\
# nas.lan:22 SSH-2.0-OpenSSH_9.2p1 Debian-2+deb12u7
nas.lan ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAHgP0bm3aWOc0G6awvB0kNZ+osFhgyIhBcvFrIGRTky
nas.lan: Connection timed out
nas.lan bogus !!!broken!!!
";
    let keys = parse_keyscan(sample);
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].key_type, "ssh-ed25519");
    assert_eq!(keys[0].fingerprint, NAS_ED25519_FPR);
    assert_eq!(
        keys[0].line,
        format!("nas.lan ssh-ed25519 {NAS_ED25519_KEY}")
    );
}

#[test]
fn ensure_requires_confirmation_and_does_not_rescan_once_stored() {
    let dir = scratch("ensure");
    let sftp = task("sftp", "nas.lan", 2222);
    let mut scans = 0;

    let err = ensure_host_keys(
        &dir,
        &sftp,
        |_, _| {
            scans += 1;
            Ok(vec![nas_key()])
        },
        |_| false,
    )
    .expect_err("没确认必须失败");
    assert!(err.contains("确认"), "{err}");
    assert_eq!(scans, 1);
    assert!(stored_host_keys(&dir, &sftp).is_none(), "取消不能落盘");

    let path = ensure_host_keys(
        &dir,
        &sftp,
        |_, _| {
            scans += 1;
            Ok(vec![nas_key()])
        },
        |keys| {
            assert_eq!(keys[0].fingerprint, NAS_ED25519_FPR);
            true
        },
    )
    .expect("确认后应当落盘");
    assert_eq!(scans, 2);
    assert!(path.is_file());

    let again = ensure_host_keys(
        &dir,
        &sftp,
        |_, _| panic!("已有确认文件不该重新扫描"),
        |_| panic!("已有确认文件不该再问"),
    )
    .expect("应当复用");
    assert_eq!(again, path);

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(NAS_ED25519_KEY));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stored_keys_are_scoped_to_host_and_port() {
    let dir = scratch("scope");
    let one = task("sftp", "nas.lan", 2222);
    let other_port = task("sftp", "nas.lan", 22);
    let smb = task("smb", "nas.lan", 445);
    write_host_keys(&dir, "nas.lan", 2222, &[nas_key()]).unwrap();
    assert!(stored_host_keys(&dir, &one).is_some());
    assert!(stored_host_keys(&dir, &other_port).is_none());
    assert!(stored_host_keys(&dir, &smb).is_none());
    let cross = task("sftp", "other.lan", 2222);
    assert!(stored_host_keys(&dir, &cross).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn connection_strings_embed_obscured_credentials_and_inline_host_keys() {
    let dir = scratch("connection");
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OBSCURED".to_string(),
    };

    let sftp = task("sftp", "nas.lan", 2222);
    let err = connection_string(&sftp, &dir, &auth).expect_err("没确认指纹不能构造连接串");
    assert!(err.contains("指纹"), "{err}");

    let keys_path = write_host_keys(&dir, "nas.lan", 2222, &[nas_key()]).unwrap();
    let text = connection_string(&sftp, &dir, &auth).expect("应当拼出 SFTP 连接串");
    assert_eq!(
        text,
        format!(
            ":sftp,host=nas.lan,port=2222,user=u,pass=OBSCURED,encoding=\"Slash,Dot\",host_keys=\"ssh-ed25519 {NAS_ED25519_KEY}\":docs"
        )
    );
    assert!(!text.contains("known_hosts"), "host_keys 不能是已知文件路径：{text}");
    assert!(!text.contains(&keys_path.display().to_string()));

    let smb = task("smb", "nas.lan", 445);
    assert_eq!(
        connection_string(&smb, &dir, &auth).unwrap(),
        ":smb,host=nas.lan,port=445,user=u,pass=OBSCURED,encoding=\"Slash,LtGt,DoubleQuote,Colon,Question,Asterisk,Pipe,BackSlash,Ctl,RightSpace,RightPeriod,InvalidUtf8,Dot\":docs"
    );
    let webdav = task("webdav", "nas.lan", 5006);
    assert_eq!(
        connection_string(&webdav, &dir, &auth).unwrap(),
        ":webdav,url=\"https://nas.lan:5006\",vendor=other,user=u,pass=OBSCURED,encoding=\"Slash,Dot\",override.no_check_certificate=true:docs"
    );

    // 引擎不再需要 --config 或 remote 环境变量。
    let engine = engine_args(&dir);
    assert_eq!(engine[0], "rcd");
    assert!(!engine.iter().any(|arg| arg == "--config"));
    assert!(!engine.iter().any(|arg| arg.contains("OBSCURED")));

    let bad_auth = RemoteAuth {
        username: "bad\nuser".to_string(),
        obscured_password: "OBSCURED".to_string(),
    };
    assert!(connection_string(&smb, &dir, &bad_auth).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn scan_runs_the_keyscan_binary_and_reports_its_keys() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("keyscan");
    let fake = dir.join("ssh-keyscan");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\necho '# banner'\necho 'nas.lan ssh-ed25519 {NAS_ED25519_KEY}'\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let keys = scan_host_keys_with(&fake, "nas.lan", 2222, Duration::from_secs(2))
        .expect("应当取到指纹");
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].fingerprint, NAS_ED25519_FPR);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn scan_is_killed_after_the_timeout() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("keyscan-timeout");
    let fake = dir.join("ssh-keyscan");
    std::fs::write(&fake, "#!/bin/sh\nexec sleep 10\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let err = scan_host_keys_with(&fake, "nas.lan", 22, Duration::from_millis(120))
        .expect_err("应当超时");
    assert!(err.contains("超时"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
