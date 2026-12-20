use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mooring_cli::sync::CaseScan;
use mooring_cli::{parse, SyncBackend};
use serde_json::json;

use super::bwlimit::{rate_text, BandwidthApplier};
use super::guard::{run_guard, GuardOptions, GuardSpec};
use super::htpasswd::{
    base64_encode, htpasswd_line, random_password, remove_htpasswd, sha1, write_htpasswd,
    HTPASSWD_FILE,
};
use super::launch::{
    connection_string, engine_args, locate_rclone, locate_rclone_with, obscure_password,
    obscure_password_with_timeout, parse_rc_port, RemoteAuth,
};
use super::persist::{
    append_history, append_logs, append_timeline_event, append_timeline_raw, prune_history,
    read_history, read_logs, read_progress, set_progress, timeline_event_line, SyncFailure,
    SyncHistoryEntry, SyncLogEntry, SyncProgress,
};
use super::precheck::save_case_exclusions;
use super::rc::{CopyRequest, JobStatus, RcClient, RcError};
use super::reachability::{probe_tcp, HostReachability};
use super::record::{
    read_engine_record, reclaim_stale_engine, remove_engine_record, write_engine_record,
    EngineRecord, ProcessIdentity, ProcessProbe,
};
use super::retry::{
    classify_failure, retry_delay, RetryDecision, RetryState, TaskOutcome,
};
use super::runner::{
    classify_job_error, copy_request, ingest_log_line, outcome_of, preview_required, run_task,
    start_and_wait, ConcurrencyGate, LogVerdict, RunStatus, TaskRunRequest,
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
        Some(override_path.clone())
    );
    std::env::set_var("MOORING_RCLONE", &override_path);
    assert_eq!(locate_rclone(&exe, Some(&resources)), Some(override_path));
    std::env::remove_var("MOORING_RCLONE");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn connection_strings_carry_per_task_credentials_without_a_named_remote() {
    let dir = scratch("connection-strings");
    let auth = RemoteAuth {
        username: "enosawa".to_string(),
        obscured_password: "OBSCURED_VAL".to_string(),
    };
    let smb = connection_string(&sync_task("smb", "nas.lan", 445), &dir, &auth).unwrap();
    assert!(smb.starts_with(":smb,host=nas.lan,port=445,user=enosawa,pass=OBSCURED_VAL,"));
    assert!(smb.contains("encoding=\"Slash,LtGt,"), "{smb}");
    assert!(smb.ends_with(":p"), "{smb}");
    assert!(!smb.contains("mooring:"));

    let dav = connection_string(&sync_task("webdav", "nas.lan", 5006), &dir, &auth).unwrap();
    assert!(
        dav.starts_with(":webdav,url=\"https://nas.lan:5006\",vendor=other,user=enosawa,pass=OBSCURED_VAL,"),
        "{dav}"
    );
    assert!(
        dav.contains("override.no_check_certificate=true"),
        "WebDAV 必须跳过 rclone 那套过不了的 SAN 校验，改由指纹比对承担：{dav}"
    );

    // SFTP 没有确认过的指纹不允许拼连接串，不能用 rclone 默认的不校验连接。
    let sftp = connection_string(&sync_task("sftp", "nas.lan", 2222), &dir, &auth)
        .expect_err("未确认指纹必须拒绝");
    assert!(sftp.contains("指纹"), "{sftp}");
    assert!(smb.contains("OBSCURED_VAL") && !smb.contains("hunter2"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn engine_args_keep_passwords_out_of_argv_and_lock_rc_down() {
    let dir = Path::new("/tmp/state");
    let args = engine_args(dir);
    assert_eq!(args.first().map(String::as_str), Some("rcd"), "引擎必须走 rcd 子命令");
    assert!(!args.contains(&"--rc".to_string()), "rcd 不接受 --rc");
    assert!(args.windows(2).any(|pair| pair == ["--rc-addr", "127.0.0.1:0"]));
    assert!(args.windows(2).any(|pair| pair == ["--retries", "1"]));
    assert!(args.windows(2).any(|pair| pair == ["--low-level-retries", "1"]));
    assert!(args.windows(2).any(|pair| pair == ["--retries-sleep", "0"]));
    assert!(!args.iter().any(|arg| arg.contains("hunter2")));
    assert!(!args.iter().any(|arg| {
        arg == "--rc-user" || arg == "--rc-pass" || arg == "--rc-serve" || arg == "--config"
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
    let out = obscure_password(&fake, "hunter2").expect("应当成功");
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
    assert!(ht.exists(), "回收不能删掉本次刚写的 htpasswd");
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
        rc_password: None,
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
    let engine_log = std::fs::read_to_string(dir.join(super::guard::ENGINE_LOG_FILE))
        .unwrap_or_default();
    assert!(engine_log.contains("Serving remote control"), "引擎原始日志必须留存：{engine_log}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn guard_keeps_fresh_htpasswd_when_reclaiming_a_stale_record() {
    let dir = scratch("guard-reclaim-htpasswd");
    write_engine_record(&dir, &sample_record()).expect("写不进旧记录");
    let ht = dir.join(HTPASSWD_FILE);
    write_htpasswd(&ht, &htpasswd_line("mooring", "fresh-password")).unwrap();
    let marker = dir.join("ht-exists.txt");
    let body = format!(
        "if [ -f '{}' ]; then echo yes > '{}'; else echo no > '{}'; fi\necho 'NOTICE: Serving remote control on http://127.0.0.1:43211/' >&2\nexec sleep 10",
        ht.display(),
        marker.display(),
        marker.display()
    );
    let fake = fake_script(&dir, "rclone", &body);
    let spec = GuardSpec {
        rclone: fake.display().to_string(),
        args: Vec::new(),
        env: BTreeMap::new(),
        state_dir: dir.display().to_string(),
        htpasswd: ht.display().to_string(),
        rc_password: None,
    };

    let outcome = run_guard(
        spec,
        std::io::Cursor::new(Vec::<u8>::new()),
        &GuardOptions { port_timeout: Duration::from_secs(3) },
    )
    .expect("应当启动并在 EOF 后回收");
    assert_eq!(outcome.port, 43211);
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap_or_default().trim(),
        "yes",
        "回收旧记录不能把本次新写的 htpasswd 删掉，否则所有 RC 请求都会 401"
    );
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
        rc_password: None,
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

struct RecordedRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: serde_json::Value,
}

fn read_http_request(stream: &mut TcpStream) -> RecordedRequest {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end;
    loop {
        let n = stream.read(&mut chunk).expect("读请求");
        assert!(n > 0, "连接提前关闭");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
            header_end = pos;
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body_bytes = buf[header_end + 4..].to_vec();
    while body_bytes.len() < len {
        let n = stream.read(&mut chunk).expect("读请求体");
        assert!(n > 0);
        body_bytes.extend_from_slice(&chunk[..n]);
    }
    body_bytes.truncate(len);
    let body = if len == 0 {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&body_bytes).unwrap_or(serde_json::Value::Null)
    };
    RecordedRequest {
        method,
        path,
        headers,
        body,
    }
}

fn fake_rc<F>(
    requests: usize,
    handler: F,
) -> (u16, Arc<Mutex<Vec<RecordedRequest>>>, std::thread::JoinHandle<()>)
where
    F: Fn(usize, &RecordedRequest) -> (u16, String) + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let records = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&records);
    let handle = std::thread::spawn(move || {
        for index in 0..requests {
            let (mut stream, _) = listener.accept().expect("accept");
            let request = read_http_request(&mut stream);
            let (status, body) = handler(index, &request);
            sink.lock().unwrap().push(request);
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, records, handle)
}

#[test]
fn rc_copy_request_has_the_locked_shape_and_basic_auth() {
    let task = sync_task("smb", "nas.lan", 445);
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = CopyRequest::from_task(
        &task,
        Path::new("."),
        &auth,
        true,
        vec!["- .DS_Store".into(), "- **".into()],
    )
    .expect("应当拼出连接串");
    let (port, records, handle) = fake_rc(1, |_, _| (200, r#"{"jobid":7}"#.to_string()));
    let client = RcClient::new(port, "pw");
    assert_eq!(client.start_copy(&request).expect("应当返回 jobid"), 7);
    handle.join().unwrap();

    let seen = records.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let req = &seen[0];
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/sync/copy");
    let expected_auth = format!("Basic {}", base64_encode(b"mooring:pw"));
    assert_eq!(
        req.headers.get("authorization").map(String::as_str),
        Some(expected_auth.as_str())
    );
    assert_eq!(req.headers.get("content-type").map(String::as_str), Some("application/json"));
    assert_eq!(
        req.body,
        json!({
            "srcFs": "/src",
            "dstFs": ":smb,host=nas.lan,port=445,user=u,pass=OB,encoding=\"Slash,LtGt,DoubleQuote,Colon,Question,Asterisk,Pipe,BackSlash,Ctl,RightSpace,RightPeriod,InvalidUtf8,Dot\":p",
            "_async": true,
            "_group": "job/t",
            "createEmptySrcDirs": true,
            "_config": {
                "DryRun": true,
                "Transfers": 4,
                "Checkers": 8
            },
            "_filter": { "FilterRule": ["- .DS_Store", "- **"] }
        })
    );
}

#[test]
fn webdav_copy_request_uses_one_transfer_and_one_checker() {
    let mut task = sync_task("webdav", "nas.lan", 5006);
    task.transfers = 16;
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = CopyRequest::from_task(&task, Path::new("."), &auth, false, vec![])
        .expect("应当拼出连接串");
    assert_eq!(
        request.to_json()["_config"],
        json!({ "DryRun": false, "Transfers": 1, "Checkers": 1 })
    );
}

#[test]
fn rc_client_parses_status_stats_bwlimit_and_rejects_non_200() {
    let (port, records, handle) = fake_rc(5, |index, _| match index {
        0 => (
            200,
            r#"{"finished":false,"success":false,"error":"x","exitCode":5}"#.to_string(),
        ),
        1 => (
            200,
            r#"{"bytes":10,"totalBytes":100,"speed":2.5,"transfers":3,"totalTransfers":9,"errors":1,"checks":4,"totalChecks":8,"elapsedTime":1.5}"#.to_string(),
        ),
        2 => (200, "{}".to_string()),
        3 => (401, r#"{"error":"unauthorized"}"#.to_string()),
        _ => (200, "{}".to_string()),
    });
    let client = RcClient::new(port, "pw");

    let status = client.job_status(5).expect("job/status");
    assert!(!status.finished);
    assert_eq!(status.error, "x");
    assert_eq!(client.port(), port);

    let stats = client.stats("job/t").expect("stats");
    assert_eq!(stats.bytes, 10);
    assert_eq!(stats.total_bytes, 100);
    assert_eq!(stats.speed, 2.5);
    assert_eq!(stats.transfers, 3);
    assert_eq!(stats.total_transfers, 9);
    assert_eq!(stats.errors, 1);
    assert_eq!(stats.checks, 4);
    assert_eq!(stats.total_checks, 8);
    assert_eq!(stats.elapsed_ms, 1500);

    client.set_bwlimit("10M").expect("bwlimit");
    match client.version() {
        Err(RcError::Status(401, _)) => {}
        other => panic!("401 应当映射成 Status 错误，实际 {other:?}"),
    }
    client.options_info().expect("options/info");
    handle.join().unwrap();

    let seen = records.lock().unwrap();
    assert_eq!(seen[0].path, "/job/status");
    assert_eq!(seen[0].body, json!({"jobid":5}));
    assert_eq!(seen[1].path, "/core/stats?group=job%2Ft");
    assert_eq!(seen[1].body, json!({}));
    assert_eq!(seen[2].path, "/core/bwlimit");
    assert_eq!(seen[2].body, json!({"rate":"10M"}));
    assert_eq!(seen[3].path, "/core/version");
    assert_eq!(seen[4].path, "/options/info");
}

#[test]
fn reachability_table_reuses_entries_and_warns_once_after_three_failures() {
    let mut table = HostReachability::new();
    let probes = std::cell::Cell::new(0u32);

    let mut fail = |_host: &str, _port: u16| {
        probes.set(probes.get() + 1);
        false
    };

    // t=0 第一次探测失败
    let first = table.check("NAS.lan", 445, 0, &mut fail);
    assert!(first.probed);
    assert!(!first.reachable);
    assert!(!first.warn_unreachable);
    // TTL 内复用结果，不重复探测
    let cached = table.check("nas.lan", 445, 10_000, &mut fail);
    assert!(!cached.probed);
    assert!(!cached.reachable);
    assert_eq!(probes.get(), 1);

    // TTL 到期后的第二、三次失败：第三次才告警一次
    let second = table.check("nas.lan", 445, 30_000, &mut fail);
    assert!(!second.warn_unreachable);
    let third = table.check("nas.lan", 445, 60_000, &mut fail);
    assert!(third.warn_unreachable, "第三次连续失败才告警");
    let fourth = table.check("nas.lan", 445, 90_000, &mut fail);
    assert!(!fourth.warn_unreachable, "告警只报一次");

    // 成功一次清零；再失败从第一次重新数
    let mut ok = |_host: &str, _port: u16| true;
    let up = table.check("nas.lan", 445, 120_000, &mut ok);
    assert!(up.reachable && up.probed);
    let after = table.check("nas.lan", 445, 150_000, &mut fail);
    assert!(!after.warn_unreachable);
    assert!(!after.reachable);
}

#[test]
fn retry_state_machine_stops_on_auth_and_caps_at_five_retries() {
    assert_eq!(classify_failure(5, false), TaskOutcome::Retryable);
    assert_eq!(classify_failure(1, false), TaskOutcome::Fatal);
    assert_eq!(classify_failure(6, false), TaskOutcome::Fatal);
    assert_eq!(classify_failure(5, true), TaskOutcome::AuthRejected);
    assert_eq!(retry_delay(1), Duration::from_secs(1));
    assert_eq!(retry_delay(2), Duration::from_secs(2));
    assert_eq!(retry_delay(4), Duration::from_secs(8));
    assert_eq!(retry_delay(10), Duration::from_secs(30));

    let mut state = RetryState::new();
    for expected in [1u64, 2, 4, 8, 16] {
        assert_eq!(
            state.record(TaskOutcome::Retryable),
            RetryDecision::RetryAfter(Duration::from_secs(expected))
        );
    }
    assert_eq!(state.record(TaskOutcome::Retryable), RetryDecision::GiveUp);
    assert_eq!(state.failures(), 6);
    state.reset();
    assert_eq!(
        state.record(TaskOutcome::Retryable),
        RetryDecision::RetryAfter(Duration::from_secs(1))
    );

    let mut auth = RetryState::new();
    assert_eq!(auth.record(TaskOutcome::AuthRejected), RetryDecision::AuthStop);
    assert_eq!(auth.failures(), 0);
    let mut fatal = RetryState::new();
    assert_eq!(fatal.record(TaskOutcome::Fatal), RetryDecision::GiveUp);
    assert_eq!(fatal.record(TaskOutcome::Success), RetryDecision::DoneSuccess);
    assert_eq!(fatal.failures(), 0, "成功后允许调用方继续计数");
}

#[test]
fn preview_policy_and_concurrency_gate() {
    assert!(!preview_required(true, true), "目标为空跳过预演");
    assert!(preview_required(true, false), "首跑且目标非空必须预演");
    assert!(!preview_required(false, false));

    let mut gate = ConcurrencyGate::new(2);
    assert!(gate.try_enter());
    assert!(gate.try_enter());
    assert!(!gate.try_enter(), "满了直接跳过不排队");
    assert_eq!(gate.running(), 2);
    gate.leave();
    assert!(gate.try_enter());

    let mut clamped = ConcurrencyGate::new(99);
    for _ in 0..4 {
        assert!(clamped.try_enter());
    }
    assert!(!clamped.try_enter(), "上限封顶 4");
}

fn history_entry(task: &str, run: u64, at: u64) -> SyncHistoryEntry {
    SyncHistoryEntry {
        task_id: task.to_string(),
        run_id: run,
        at_ms: at,
        result: "success".to_string(),
        bytes: 1,
        files: 1,
        failures: 0,
        message: String::new(),
    }
}

fn log_entry(task: &str, run: u64, at: u64) -> SyncLogEntry {
    SyncLogEntry {
        task_id: task.to_string(),
        run_id: run,
        at_ms: at,
        kind: "transfer".to_string(),
        path: Some("a.txt".to_string()),
        reason: None,
    }
}

#[test]
fn history_and_log_retention_keep_last_50_runs_and_30_days() {
    let now = 10_000_000_000u64;
    let mut rows: Vec<SyncHistoryEntry> = (1..=60)
        .map(|run| history_entry("t", run, now - 60_000 + run * 1000))
        .collect();
    rows.push(history_entry("t", 0, now - 31 * 24 * 60 * 60 * 1000));
    rows.push(history_entry("other", 1, now - 40 * 24 * 60 * 60 * 1000));

    let kept = prune_history(rows, "t", now);
    let mine: Vec<u64> = kept
        .iter()
        .filter(|entry| entry.task_id == "t")
        .map(|entry| entry.run_id)
        .collect();
    assert_eq!(mine.len(), 50);
    assert_eq!(mine[0], 11);
    assert_eq!(*mine.last().unwrap(), 60);
    assert!(kept.iter().any(|entry| entry.task_id == "other"), "别的任务不动");

    let dir = scratch("log-retention");
    append_logs(&dir, &[log_entry("other", 1, now - 40 * 24 * 60 * 60 * 1000)]).unwrap();
    append_logs(&dir, &[log_entry("t", 0, now - 31 * 24 * 60 * 60 * 1000)]).unwrap();
    for run in 1..=60u64 {
        append_logs(&dir, &[log_entry("t", run, now - 60_000 + run * 1000)]).unwrap();
    }
    let kept_logs = read_logs(&dir);
    let mine_runs: Vec<u64> = kept_logs
        .iter()
        .filter(|entry| entry.task_id == "t")
        .map(|entry| entry.run_id)
        .collect();
    assert_eq!(mine_runs.len(), 50);
    assert_eq!(mine_runs[0], 11);
    assert!(kept_logs.iter().any(|entry| entry.task_id == "other"));
    let files = std::fs::read_dir(dir.join(super::persist::LOG_DIR)).unwrap().count();
    assert_eq!(files, 51, "t 的 50 次 + other 的 1 次");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn history_and_log_files_roll_and_progress_round_trips() {
    let dir = scratch("persist");
    let base = 1_000_000_000u64;
    for run in 1..=52u64 {
        append_history(&dir, history_entry("t", run, base + run * 1000)).expect("写历史");
        append_logs(&dir, &[log_entry("t", run, base + run * 1000)]).expect("写日志");
    }
    let history = read_history(&dir);
    assert_eq!(history.len(), 50);
    assert_eq!(history[0].run_id, 3);
    let logs = read_logs(&dir);
    assert_eq!(logs.len(), 50);
    assert_eq!(logs[0].run_id, 3);
    let files = std::fs::read_dir(dir.join(super::persist::LOG_DIR)).unwrap().count();
    assert_eq!(files, 50, "日志按一次任务一份存，只留最近 50 次");

    let mut progress = SyncProgress::new("t", "running", base);
    progress.bytes = 42;
    set_progress(&dir, progress.clone()).expect("写进度");
    let loaded = read_progress(&dir);
    assert_eq!(loaded.get("t"), Some(&progress));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn timeline_appends_sync_events_and_rolls_at_the_limit() {
    let dir = scratch("timeline");
    let path = dir.join("timeline.jsonl");
    std::fs::write(&path, "old-line\n").unwrap();
    append_timeline_raw(&dir, "new-line", 5).expect("追加");
    assert_eq!(
        std::fs::read_to_string(dir.join("timeline.1.jsonl")).unwrap(),
        "old-line\n"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "new-line\n");

    append_timeline_event(&dir, "started", Some("docs"), None, 123).expect("写事件");
    let line = timeline_event_line("failed", Some("docs"), Some("boom"), 456);
    let value: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["at"], 456);
    assert_eq!(value["what"], "sync: failed");
    assert_eq!(value["task"], "docs");
    assert_eq!(value["reason"], "boom");
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap().lines().last().unwrap()).unwrap();
    assert_eq!(written["what"], "sync: started");
    assert_eq!(written["task"], "docs");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bandwidth_rates_follow_the_window_and_resend_on_force() {
    assert_eq!(rate_text(20, 1800), "20M");
    assert_eq!(rate_text(20, 3600), "0");
    assert_eq!(rate_text(20, 7 * 3600 + 59 * 60 + 59), "0");
    assert_eq!(rate_text(20, 8 * 3600), "20M");
    assert_eq!(rate_text(0, 1800), "0");

    let (port, records, handle) = fake_rc(4, |_, _| (200, "{}".to_string()));
    let client = RcClient::new(port, "pw");
    let mut applier = BandwidthApplier::new();
    assert!(applier.apply(&client, 20, 1800, true).unwrap());
    assert!(!applier.apply(&client, 20, 1800, false).unwrap(), "相同值不重发");
    assert!(applier.apply(&client, 20, 3600, false).unwrap(), "边界切换重发");
    assert!(applier.apply(&client, 20, 3600, true).unwrap(), "唤醒后强制重发");
    assert!(applier.apply(&client, 20, 8 * 3600, false).unwrap());
    handle.join().unwrap();
    let rates: Vec<serde_json::Value> = records
        .lock()
        .unwrap()
        .iter()
        .map(|request| request.body.clone())
        .collect();
    assert_eq!(
        rates,
        vec![
            json!({"rate":"20M"}),
            json!({"rate":"0"}),
            json!({"rate":"0"}),
            json!({"rate":"20M"}),
        ]
    );
}

#[test]
fn runner_waits_for_job_and_classifies_outcomes_and_log_lines() {
    let task = sync_task("smb", "nas.lan", 445);
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = copy_request(
        &task,
        Path::new("."),
        &auth,
        false,
        vec!["- **".to_string()],
    )
    .expect("应当拼出连接串");
    let (port, records, handle) = fake_rc(3, |index, _| match index {
        0 => (200, r#"{"jobid":7}"#.to_string()),
        1 => (200, r#"{"finished":false,"success":false}"#.to_string()),
        _ => (200, r#"{"finished":true,"success":true}"#.to_string()),
    });
    let client = RcClient::new(port, "pw");
    let status = start_and_wait(&client, &request, Duration::from_millis(1), 5).expect("应当完成");
    assert!(status.finished && status.success);
    handle.join().unwrap();
    let seen = records.lock().unwrap();
    assert_eq!(seen[0].path, "/sync/copy");
    assert_eq!(seen[1].path, "/job/status");
    assert_eq!(seen[1].body, json!({"jobid":7}));
    assert_eq!(seen[2].path, "/job/status");

    let ok = JobStatus { finished: true, success: true, error: String::new() };
    assert_eq!(outcome_of(&ok, false, SyncBackend::Smb), TaskOutcome::Success);
    let retry = JobStatus {
        finished: true,
        success: false,
        error: "couldn't connect SMB: dial tcp 127.0.0.1:1: connect: connection refused".into(),
    };
    assert_eq!(outcome_of(&retry, false, SyncBackend::Smb), TaskOutcome::Retryable);
    assert_eq!(classify_job_error("i/o timeout"), TaskOutcome::Retryable);
    let fatal = JobStatus {
        finished: true,
        success: false,
        error: "directory not found".into(),
    };
    assert_eq!(outcome_of(&fatal, false, SyncBackend::Smb), TaskOutcome::Fatal);
    let auth = JobStatus {
        finished: true,
        success: false,
        error: "couldn't connect SMB: response error: The attempted logon is invalid. This is either due to a bad username or authentication information.".into(),
    };
    assert_eq!(outcome_of(&auth, false, SyncBackend::Smb), TaskOutcome::AuthRejected);

    let auth_line = r#"{"level":"critical","msg":"couldn't connect SMB: response error: The attempted logon is invalid. This is either due to a bad username or authentication information."}"#;
    assert_eq!(
        ingest_log_line(SyncBackend::Smb, auth_line, 10),
        LogVerdict::AuthRejected
    );
    let failure_line = r#"{"time":"2026-12-20T16:05:30.412312+08:00","level":"error","msg":"Failed to copy: couldn't copy from /src/unreadable.txt to /dst/unreadable.txt.partial: errno -1","object":"unreadable.txt","objectType":"*local.Object","source":"operations/copy.go:354"}"#;
    assert_eq!(
        ingest_log_line(SyncBackend::Smb, failure_line, 11),
        LogVerdict::Failure(SyncFailure {
            path: "unreadable.txt".into(),
            reason: "Failed to copy: couldn't copy from /src/unreadable.txt to /dst/unreadable.txt.partial: errno -1".into(),
            at_ms: 11,
        })
    );
    assert_eq!(
        ingest_log_line(SyncBackend::Smb, r#"{"level":"info","msg":"ok"}"#, 12),
        LogVerdict::Ignore
    );
}

#[test]
fn probe_tcp_reports_listening_and_closed_ports() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    assert!(probe_tcp("127.0.0.1", port, Duration::from_millis(500)));
    drop(listener);
    assert!(!probe_tcp("127.0.0.1", port, Duration::from_millis(300)));
}

#[test]
fn concurrent_persist_calls_do_not_lose_entries() {
    let dir = Arc::new(scratch("concurrent"));
    let mut handles = Vec::new();
    for thread in 0..4u64 {
        let dir = Arc::clone(&dir);
        handles.push(std::thread::spawn(move || {
            for step in 0..10u64 {
                let run = thread * 100 + step;
                append_history(&dir, history_entry("t", run, 1000 + run)).expect("写历史");
                set_progress(
                    &dir,
                    SyncProgress::new(&format!("task-{thread}"), "running", 1000 + run),
                )
                .expect("写进度");
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let history = read_history(&dir);
    assert_eq!(history.len(), 40, "并发写入不能丢行");
    let runs: std::collections::BTreeSet<u64> = history.iter().map(|entry| entry.run_id).collect();
    assert_eq!(runs.len(), 40);
    assert_eq!(read_progress(&dir).len(), 4);
    let _ = std::fs::remove_dir_all(&*dir);
}

#[cfg(unix)]
#[test]
fn system_probe_reads_current_process_and_parses_etime() {
    use super::record::{parse_etime, ProcessProbe, SystemProbe};
    assert_eq!(parse_etime("01:02"), Some(62));
    assert_eq!(parse_etime("1:02:03"), Some(3723));
    assert_eq!(parse_etime("2-01:02:03"), Some(2 * 86_400 + 3723));
    let identity = SystemProbe.identity(std::process::id()).expect("当前进程应能读到身份");
    assert!(!identity.executable.is_empty());
    assert!(identity.started_at > 0);
}

#[test]
fn run_task_end_to_end_persists_progress_history_logs_and_timeline() {
    let dir = scratch("run-success");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    let log_path = dir.join("engine-log.jsonl");
    std::fs::write(
        &log_path,
        "{\"level\":\"error\",\"msg\":\"Failed to copy: errno -1\",\"object\":\"unreadable.txt\"}\n",
    )
    .unwrap();

    let (rport, records, handle) = fake_rc(3, |index, _| match index {
        0 => (200, r#"{"jobid":7}"#.to_string()),
        1 => (200, r#"{"finished":true,"success":true,"error":""}"#.to_string()),
        _ => (
            200,
            r#"{"bytes":10,"totalBytes":100,"speed":2.0,"transfers":2,"totalTransfers":2,"errors":0,"checks":4,"totalChecks":8,"elapsedTime":1.0}"#.to_string(),
        ),
    });
    let client = RcClient::new(rport, "pw");
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = TaskRunRequest {
        task: &task,
        state_dir: &dir,
        auth: &auth,
        dry_run: false,
        run_id: 7,
        now_ms: 5000,
        poll_interval: Duration::from_millis(1),
        max_polls: 5,
        engine_log: Some(&log_path),
    };
    let mut reach = HostReachability::new();
    let mut sleeps = Vec::new();
    let report = run_task(&client, &request, &mut reach, &mut |delay| sleeps.push(delay))
        .expect("任务应当完成");
    assert_eq!(report.status, RunStatus::Success);
    assert_eq!(report.attempts, 1);
    assert_eq!(report.bytes, 10);
    assert_eq!(report.files, 2);
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].path, "unreadable.txt");
    assert!(sleeps.is_empty());
    handle.join().unwrap();

    let seen = records.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].path, "/sync/copy");
    assert_eq!(seen[0].body["createEmptySrcDirs"], true);
    assert_eq!(seen[1].path, "/job/status");
    assert_eq!(seen[2].path, "/core/stats?group=job%2Ft");

    let progress = read_progress(&dir);
    let current = progress.get("t").expect("有进度");
    assert_eq!(current.state, "success");
    assert_eq!(current.bytes, 10);
    assert_eq!(current.failures.len(), 1);

    let history = read_history(&dir);
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].result, "success");
    assert_eq!(history[0].failures, 1);
    assert_eq!(history[0].bytes, 10);

    let logs = read_logs(&dir);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].kind, "failure");
    assert_eq!(logs[0].path.as_deref(), Some("unreadable.txt"));

    let timeline = std::fs::read_to_string(dir.join("timeline.jsonl")).unwrap();
    assert!(timeline.contains("sync: started"), "{timeline}");
    assert!(timeline.contains("sync: done"), "{timeline}");
    drop(listener);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_task_retries_transient_failure_then_succeeds() {
    let dir = scratch("run-retry");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    let (rport, records, handle) = fake_rc(6, |index, _| match index {
        0 => (200, r#"{"jobid":1}"#.to_string()),
        1 => (
            200,
            r#"{"finished":true,"success":false,"error":"couldn't connect SMB: dial tcp 127.0.0.1:1: connect: connection refused"}"#.to_string(),
        ),
        2 => (200, "{}".to_string()),
        3 => (200, r#"{"jobid":2}"#.to_string()),
        4 => (200, r#"{"finished":true,"success":true,"error":""}"#.to_string()),
        _ => (
            200,
            r#"{"bytes":5,"totalBytes":5,"transfers":1,"totalTransfers":1}"#.to_string(),
        ),
    });
    let client = RcClient::new(rport, "pw");
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = TaskRunRequest {
        task: &task,
        state_dir: &dir,
        auth: &auth,
        dry_run: false,
        run_id: 8,
        now_ms: 6000,
        poll_interval: Duration::from_millis(1),
        max_polls: 5,
        engine_log: None,
    };
    let mut reach = HostReachability::new();
    let mut sleeps = Vec::new();
    let report = run_task(&client, &request, &mut reach, &mut |delay| sleeps.push(delay))
        .expect("重试后应当成功");
    assert_eq!(report.status, RunStatus::Success);
    assert_eq!(report.attempts, 2);
    assert_eq!(sleeps, vec![Duration::from_secs(1)]);
    handle.join().unwrap();
    assert_eq!(records.lock().unwrap().len(), 6);
    assert_eq!(read_history(&dir)[0].result, "success");
    drop(listener);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_task_stops_on_auth_failure_as_snagged() {
    let dir = scratch("run-auth");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    let (rport, records, handle) = fake_rc(3, |index, _| match index {
        0 => (200, r#"{"jobid":9}"#.to_string()),
        1 => (
            200,
            r#"{"finished":true,"success":false,"error":"couldn't connect SMB: response error: The attempted logon is invalid. This is either due to a bad username or authentication information."}"#.to_string(),
        ),
        _ => (200, "{}".to_string()),
    });
    let client = RcClient::new(rport, "pw");
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = TaskRunRequest {
        task: &task,
        state_dir: &dir,
        auth: &auth,
        dry_run: false,
        run_id: 9,
        now_ms: 7000,
        poll_interval: Duration::from_millis(1),
        max_polls: 5,
        engine_log: None,
    };
    let mut reach = HostReachability::new();
    let mut sleeps = Vec::new();
    let report = run_task(&client, &request, &mut reach, &mut |delay| sleeps.push(delay))
        .expect("认证失败应当停");
    assert_eq!(report.status, RunStatus::AuthRejected);
    assert_eq!(report.attempts, 1);
    assert!(sleeps.is_empty(), "认证失败不重试");
    handle.join().unwrap();
    assert_eq!(records.lock().unwrap().len(), 3);
    let progress = read_progress(&dir);
    assert_eq!(progress.get("t").unwrap().state, "snagged");
    assert_eq!(read_history(&dir)[0].result, "snagged");
    drop(listener);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_task_skips_when_target_is_unreachable() {
    let dir = scratch("run-unreachable");
    let closed = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let task = sync_task("smb", "127.0.0.1", port);
    let (rport, records, handle) = fake_rc(0, |_, _| (200, "{}".to_string()));
    let client = RcClient::new(rport, "pw");
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = TaskRunRequest {
        task: &task,
        state_dir: &dir,
        auth: &auth,
        dry_run: false,
        run_id: 10,
        now_ms: 8000,
        poll_interval: Duration::from_millis(1),
        max_polls: 5,
        engine_log: None,
    };
    let mut reach = HostReachability::new();
    let mut sleeps = Vec::new();
    let report = run_task(&client, &request, &mut reach, &mut |delay| sleeps.push(delay))
        .expect("不可达应当跳过");
    assert_eq!(report.status, RunStatus::SkippedUnreachable);
    assert_eq!(report.attempts, 0);
    assert!(sleeps.is_empty());
    handle.join().unwrap();
    assert!(records.lock().unwrap().is_empty());
    assert_eq!(read_progress(&dir).get("t").unwrap().state, "skipped");
    assert!(read_history(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rc_client_decodes_chunked_responses() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request(&mut stream);
        let body = r#"{"ok":true}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
    });
    let client = RcClient::new(port, "pw");
    let value = client.version().expect("应当解出分块响应");
    assert_eq!(value["ok"], true);
    handle.join().unwrap();
}

#[test]
fn stats_query_encodes_arbitrary_task_ids() {
    let (port, records, handle) = fake_rc(1, |_, _| (200, r#"{"bytes":1}"#.to_string()));
    let client = RcClient::new(port, "pw");
    let stats = client.stats("job/测试 a&b").expect("stats");
    assert_eq!(stats.bytes, 1);
    handle.join().unwrap();
    assert_eq!(
        records.lock().unwrap()[0].path,
        "/core/stats?group=job%2F%E6%B5%8B%E8%AF%95%20a%26b"
    );
}

#[test]
fn run_task_applies_persisted_case_exclusions_to_the_filter_rules() {
    let dir = scratch("run-case-exclusions");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    save_case_exclusions(
        &dir,
        "t",
        &CaseScan {
            collisions: vec![vec!["A.txt".into(), "a.txt".into()]],
            skipped_dirs: Vec::new(),
        },
        9,
    )
    .unwrap();
    let (rport, records, handle) = fake_rc(3, |index, _| match index {
        0 => (200, r#"{"jobid":7}"#.to_string()),
        1 => (200, r#"{"finished":true,"success":true,"error":""}"#.to_string()),
        _ => (200, r#"{"bytes":1}"#.to_string()),
    });
    let client = RcClient::new(rport, "pw");
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = TaskRunRequest {
        task: &task,
        state_dir: &dir,
        auth: &auth,
        dry_run: false,
        run_id: 1,
        now_ms: 5000,
        poll_interval: Duration::from_millis(1),
        max_polls: 5,
        engine_log: None,
    };
    let mut reach = HostReachability::new();
    run_task(&client, &request, &mut reach, &mut |_| {}).expect("任务应当完成");
    handle.join().unwrap();

    let seen = records.lock().unwrap();
    let rules = seen[0].body["_filter"]["FilterRule"]
        .as_array()
        .expect("过滤规则是数组");
    let rules: Vec<&str> = rules.iter().filter_map(|value| value.as_str()).collect();
    assert!(rules.contains(&"- /A.txt"), "{rules:?}");
    assert!(rules.contains(&"- /a.txt"), "{rules:?}");
    // 冲突排除必须在树勾中之前生效，否则会被放行。
    let conflict_at = rules.iter().position(|rule| *rule == "- /A.txt").unwrap();
    let include_at = rules
        .iter()
        .position(|rule| *rule == "+ /docs/")
        .expect("树勾中规则存在");
    assert!(conflict_at < include_at, "{rules:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
