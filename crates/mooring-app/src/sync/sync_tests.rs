use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mooring_cli::parse;

use super::guard::{run_guard, GuardOptions, GuardSpec};
use super::htpasswd::{
    base64_encode, htpasswd_line, random_password, remove_htpasswd, sha1, write_htpasswd,
    HTPASSWD_FILE,
};
use super::launch::{
    engine_args, locate_rclone_with, obscure_password_with_timeout, parse_rc_port, remote_env,
};
use super::record::{
    read_engine_record, reclaim_stale_engine, remove_engine_record, write_engine_record,
    EngineRecord, ProcessIdentity, ProcessProbe,
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mooring-sync-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

fn sync_task(backend: &str, host: &str, port: u16) -> mooring_cli::SyncTask {
    let text = format!(
        r#"{{"targets":[],"sync":{{"tasks":[{{
            "id":"t","source":"/src","backend":"{backend}","host":"{host}","port":{port},"path":"p",
            "tree":[{{"path":"docs","included":true,"dir":true}}]
        }}]}}}}"#
    );
    parse(&text).expect("应当解析成功").sync.tasks.into_iter().next().expect("有一个任务")
}

#[test]
fn sha1_and_base64_match_known_vectors() {
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"Man"), "TWFu");
    assert_eq!(base64_encode(b"Ma"), "TWE=");
    assert_eq!(base64_encode(&sha1(b"")), "2jmj7l5rSw0yVb/vlWAYkK/YBwk=");
    assert_eq!(
        htpasswd_line("mooring", "password"),
        "mooring:{SHA}W6ph5Mm5Pz8GgiULbPgzG37mj9g="
    );
}

#[test]
fn random_password_is_32_bytes_hex() {
    let first = random_password().expect("应当生成");
    let second = random_password().expect("应当生成");
    assert_eq!(first.len(), 64);
    assert!(first.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert_ne!(first, second);
}

#[test]
fn htpasswd_file_is_private_and_can_be_removed() {
    let dir = scratch("htpasswd");
    let path = dir.join(HTPASSWD_FILE);
    write_htpasswd(&path, &htpasswd_line("mooring", "pw")).expect("应当写得进去");
    let text = std::fs::read_to_string(&path).expect("读得到");
    assert!(text.starts_with("mooring:{SHA}"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).expect("读元信息").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    remove_htpasswd(&path);
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rc_port_is_parsed_from_the_startup_notice() {
    assert_eq!(
        parse_rc_port("NOTICE: Serving remote control on http://127.0.0.1:43210/"),
        Some(43210)
    );
    assert_eq!(
        parse_rc_port("2026/12/20 15:00:00 NOTICE: Serving remote control on http://127.0.0.1:54321/"),
        Some(54321)
    );
    assert_eq!(parse_rc_port("some other line"), None);
    assert_eq!(parse_rc_port("Serving remote control on http://127.0.0.1:0/"), None);
    assert_eq!(parse_rc_port("Serving remote control on http://127.0.0.1:70000/"), None);
    assert_eq!(parse_rc_port("Serving remote control on http://127.0.0.1:abc/"), None);
}

#[test]
fn rclone_is_located_in_priority_order() {
    let dir = scratch("locate");
    let resources = dir.join("Resources");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&resources).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join(if cfg!(windows) { "mooring.exe" } else { "mooring" });
    let beside = bin.join(super::launch::binary_name());
    let bundled = resources.join(super::launch::binary_name());
    let override_path = dir.join("override-rclone");

    assert!(locate_rclone_with(&exe, Some(&resources), None).is_none());

    std::fs::write(&beside, b"").unwrap();
    assert_eq!(
        locate_rclone_with(&exe, Some(&resources), None),
        Some(beside.clone())
    );

    std::fs::write(&bundled, b"").unwrap();
    assert_eq!(
        locate_rclone_with(&exe, Some(&resources), None),
        Some(bundled.clone())
    );
    assert_eq!(
        locate_rclone_with(&exe, Some(&resources), Some(&override_path)),
        Some(bundled.clone()),
        "不存在的覆盖路径不能盖过随包二进制"
    );

    std::fs::write(&override_path, b"").unwrap();
    assert_eq!(
        locate_rclone_with(&exe, Some(&resources), Some(&override_path)),
        Some(override_path)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn remote_env_injects_obscured_credentials_without_plaintext() {
    let env = remote_env(&sync_task("smb", "nas.lan", 445), "enosawa", "OBSCURED_VAL");
    let map: BTreeMap<_, _> = env.into_iter().collect();
    assert_eq!(map.get("RCLONE_CONFIG_MOORING_TYPE").map(String::as_str), Some("smb"));
    assert_eq!(map.get("RCLONE_CONFIG_MOORING_HOST").map(String::as_str), Some("nas.lan"));
    assert_eq!(map.get("RCLONE_CONFIG_MOORING_PORT").map(String::as_str), Some("445"));
    assert_eq!(map.get("RCLONE_CONFIG_MOORING_USER").map(String::as_str), Some("enosawa"));
    assert_eq!(map.get("RCLONE_CONFIG_MOORING_PASS").map(String::as_str), Some("OBSCURED_VAL"));
    assert!(map.values().all(|value| !value.contains("hunter2")));

    let dav: BTreeMap<_, _> =
        remote_env(&sync_task("webdav", "nas.lan", 5006), "u", "OB").into_iter().collect();
    assert_eq!(
        dav.get("RCLONE_CONFIG_MOORING_URL").map(String::as_str),
        Some("https://nas.lan:5006")
    );
    assert_eq!(dav.get("RCLONE_CONFIG_MOORING_VENDOR").map(String::as_str), Some("other"));

    let sftp: BTreeMap<_, _> =
        remote_env(&sync_task("sftp", "nas.lan", 2222), "u", "OB").into_iter().collect();
    assert_eq!(sftp.get("RCLONE_CONFIG_MOORING_HOST").map(String::as_str), Some("nas.lan"));
    assert_eq!(sftp.get("RCLONE_CONFIG_MOORING_PORT").map(String::as_str), Some("2222"));
}

#[test]
fn engine_args_keep_passwords_out_of_argv_and_lock_rc_down() {
    let dir = Path::new("/tmp/state");
    let args = engine_args(dir);
    assert!(args.contains(&"--rc".to_string()));
    assert!(args.windows(2).any(|pair| pair == ["--rc-addr", "127.0.0.1:0"]));
    assert!(args.windows(2).any(|pair| pair == ["--retries", "1"]));
    assert!(args.windows(2).any(|pair| pair == ["--low-level-retries", "1"]));
    assert!(args.windows(2).any(|pair| pair == ["--retries-sleep", "0"]));
    assert!(!args.iter().any(|arg| arg.contains("hunter2")));
    assert!(!args.iter().any(|arg| {
        arg == "--rc-user" || arg == "--rc-pass" || arg == "--rc-serve"
    }));

    let env = remote_env(&sync_task("smb", "nas", 445), "u", "OBSCURED_VAL");
    assert!(env.iter().all(|(key, value)| {
        !key.contains("hunter2") && !value.contains("hunter2") && value != "hunter2"
    }));
}

#[cfg(unix)]
fn fake_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("写不进假脚本");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("设不了权限");
    path
}

#[cfg(unix)]
#[test]
fn obscure_sends_password_over_stdin() {
    let dir = scratch("obscure");
    let fake = fake_script(&dir, "rclone", "cat");
    let out = obscure_password_with_timeout(&fake, "hunter2", Duration::from_secs(2))
        .expect("应当成功");
    assert_eq!(out, "hunter2");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn obscure_is_killed_after_the_timeout() {
    let dir = scratch("obscure-timeout");
    let fake = fake_script(&dir, "rclone", "exec sleep 10");
    let err = obscure_password_with_timeout(&fake, "hunter2", Duration::from_millis(120))
        .expect_err("应当超时");
    assert!(err.contains("超时"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn sample_record() -> EngineRecord {
    EngineRecord {
        guard_pid: 11,
        engine_pid: 22,
        port: 40000,
        started_at: 1_000_000,
        executable: "/opt/rclone".to_string(),
        guard_executable: "/opt/mooring".to_string(),
    }
}

#[test]
fn engine_record_round_trips_and_checks_identity() {
    let dir = scratch("record");
    let record = sample_record();
    write_engine_record(&dir, &record).expect("应当写得进去");
    assert_eq!(read_engine_record(&dir), Some(record.clone()));

    assert!(record.engine_matches(22, 1_002_000, "/opt/rclone"));
    assert!(!record.engine_matches(22, 1_009_000, "/opt/rclone"), "启动时间超出容差");
    assert!(!record.engine_matches(23, 1_000_000, "/opt/rclone"), "pid 不同");
    assert!(!record.engine_matches(22, 1_000_000, "/other/rclone"), "路径不同");
    assert!(record.guard_matches(11, 999_000, "/opt/mooring"));
    assert!(!record.guard_matches(11, 1_000_000, "/other/mooring"));

    remove_engine_record(&dir);
    assert!(read_engine_record(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

struct FakeProbe(BTreeMap<u32, ProcessIdentity>);

impl ProcessProbe for FakeProbe {
    fn identity(&self, pid: u32) -> Option<ProcessIdentity> {
        self.0.get(&pid).cloned()
    }
}

#[test]
fn reclaim_keeps_a_record_whose_guard_identity_matches() {
    let dir = scratch("reclaim-live");
    let record = sample_record();
    write_engine_record(&dir, &record).unwrap();
    let ht = dir.join(HTPASSWD_FILE);
    std::fs::write(&ht, "x").unwrap();

    let probe = FakeProbe(BTreeMap::from([(
        11,
        ProcessIdentity { started_at: 1_000_000, executable: "/opt/mooring".into() },
    )]));
    let kills = std::cell::RefCell::new(Vec::new());
    let outcome = reclaim_stale_engine(&dir, &probe, &|pid| kills.borrow_mut().push(pid));
    assert_eq!(outcome, Default::default());
    assert!(kills.borrow().is_empty());
    assert!(read_engine_record(&dir).is_some());
    assert!(ht.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reclaim_kills_only_an_engine_with_matching_identity() {
    let dir = scratch("reclaim-stale");
    let record = sample_record();
    write_engine_record(&dir, &record).unwrap();
    let ht = dir.join(HTPASSWD_FILE);
    std::fs::write(&ht, "x").unwrap();

    let probe = FakeProbe(BTreeMap::from([(
        22,
        ProcessIdentity { started_at: 1_001_000, executable: "/opt/rclone".into() },
    )]));
    let kills = std::cell::RefCell::new(Vec::new());
    let outcome = reclaim_stale_engine(&dir, &probe, &|pid| kills.borrow_mut().push(pid));
    assert!(outcome.removed_record);
    assert_eq!(outcome.killed_engine, Some(22));
    assert_eq!(*kills.borrow(), vec![22]);
    assert!(!ht.exists());
    assert!(read_engine_record(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reclaim_does_not_kill_a_reused_pid_with_another_executable() {
    let dir = scratch("reclaim-reused");
    let record = sample_record();
    write_engine_record(&dir, &record).unwrap();
    let probe = FakeProbe(BTreeMap::from([(
        22,
        ProcessIdentity { started_at: 1_000_000, executable: "/unrelated/binary".into() },
    )]));
    let kills = std::cell::RefCell::new(Vec::new());
    let outcome = reclaim_stale_engine(&dir, &probe, &|pid| kills.borrow_mut().push(pid));
    assert!(outcome.removed_record);
    assert_eq!(outcome.killed_engine, None);
    assert!(kills.borrow().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn guard_reaps_engine_and_htpasswd_on_stdin_eof() {
    let dir = scratch("guard-eof");
    let fake = fake_script(
        &dir,
        "rclone",
        "echo 'NOTICE: Serving remote control on http://127.0.0.1:43210/' >&2\nexec sleep 10",
    );
    let ht = dir.join(HTPASSWD_FILE);
    write_htpasswd(&ht, "mooring:{SHA}old").unwrap();
    let spec = GuardSpec {
        rclone: fake.display().to_string(),
        args: Vec::new(),
        env: BTreeMap::new(),
        state_dir: dir.display().to_string(),
        htpasswd: ht.display().to_string(),
    };

    let outcome = run_guard(
        spec,
        std::io::Cursor::new(Vec::<u8>::new()),
        &GuardOptions { port_timeout: Duration::from_secs(3) },
    )
    .expect("应当启动并在 EOF 后回收");
    assert_eq!(outcome.port, 43210);
    assert!(outcome.cleaned);
    assert!(outcome.killed_engine, "还在跑的引擎应当被杀掉");
    assert!(!ht.exists(), "htpasswd 应被删除");
    assert!(read_engine_record(&dir).is_none(), "engine.json 应被删除");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn guard_kills_engine_when_port_never_appears() {
    let dir = scratch("guard-port-timeout");
    let fake = fake_script(&dir, "rclone", "exec sleep 10");
    let ht = dir.join(HTPASSWD_FILE);
    write_htpasswd(&ht, "mooring:{SHA}old").unwrap();
    let spec = GuardSpec {
        rclone: fake.display().to_string(),
        args: Vec::new(),
        env: BTreeMap::new(),
        state_dir: dir.display().to_string(),
        htpasswd: ht.display().to_string(),
    };

    let err = run_guard(
        spec,
        std::io::Cursor::new(Vec::<u8>::new()),
        &GuardOptions { port_timeout: Duration::from_millis(150) },
    )
    .expect_err("端口没出现应当失败");
    assert!(err.contains("端口"), "{err}");
    assert!(!ht.exists(), "失败时也要删 htpasswd");
    assert!(read_engine_record(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
