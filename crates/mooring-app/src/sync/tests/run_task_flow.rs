//! run_task 的端到端流程测试：重试、鉴权中止、不可达跳过、持久化排除。
//! 从 sync.rs 拆出以压回单文件规模；helper 与 import 沿用父模块，用 super::* 引入。
use super::*;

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
        max_parallel_tasks: 1,
        conflict: &crate::sync::conflict::NO_CONFLICT,
    };
    let mut reach = HostReachability::new();
    let mut sleeps = Vec::new();
    let report = run_task(&client, &request, &mut reach, &mut |delay| sleeps.push(delay))
        .expect("重试后应当成功");
    assert_eq!(report.status, RunStatus::Success);
    assert_eq!(report.attempts, 2);
    assert_eq!(report.bytes, 5);
    assert_eq!(sleeps, vec![Duration::from_secs(1)]);
    handle.join().unwrap();
    let seen = records.lock().unwrap();
    assert_eq!(seen.len(), 6);
    assert_eq!(seen[0].body["_group"], "job/t/8/1");
    assert_eq!(seen[3].body["_group"], "job/t/8/2");
    assert_eq!(seen[2].path, "/core/stats?group=job%2Ft%2F8%2F1");
    assert_eq!(seen[5].path, "/core/stats?group=job%2Ft%2F8%2F2");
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
        max_parallel_tasks: 1,
        conflict: &crate::sync::conflict::NO_CONFLICT,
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
        max_parallel_tasks: 1,
        conflict: &crate::sync::conflict::NO_CONFLICT,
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
fn run_task_applies_persisted_case_exclusions_to_the_filter_rules() {
    let dir = scratch("run-case-exclusions");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    save_case_exclusions(
        &dir,
        "t",
        &CasePlan {
            collisions: vec![vec!["A.txt".into(), "a.txt".into()]],
            dir_exclusions: vec!["A.txt".into(), "a.txt".into()],
            ..CasePlan::default()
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
        max_parallel_tasks: 1,
        conflict: &crate::sync::conflict::NO_CONFLICT,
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

#[test]
fn run_task_flushes_file_events_while_the_job_is_still_running() {
    let dir = scratch("run-file-events");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    let log_path = dir.join("engine-log.jsonl");
    let handler_log = log_path.clone();
    let read_dir = dir.clone();
    let live = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
    let handler_live = Arc::clone(&live);

    let (rport, _records, handle) = fake_rc(3, move |index, _| match index {
        0 => (200, r#"{"jobid":11}"#.to_string()),
        1 => {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&handler_log)
                .expect("追加运行期日志");
            writeln!(file, "{}", r#"{"level":"info","msg":"Copied (new)","object":"a.txt"}"#).unwrap();
            writeln!(file, "{}", r#"{"level":"error","msg":"Failed to copy: errno -1","object":"bad.txt"}"#).unwrap();
            writeln!(file, "{}", r#"{"level":"info","msg":"Deleted","object":"old.txt"}"#).unwrap();
            writeln!(file, "{}", r#"{"level":"info","msg":"Moved (server-side move)","object":"c.txt"}"#).unwrap();
            (200, r#"{"finished":true,"success":true,"error":""}"#.to_string())
        }
        _ => {
            // stats 在 drain 之后请求：此时就应能读到这一轮刚落盘的逐文件事件。
            let rows = read_logs(&read_dir);
            *handler_live.lock().unwrap() = rows.into_iter().map(|row| (row.kind, row.path)).collect();
            (
                200,
                r#"{"bytes":10,"totalBytes":10,"transfers":4,"totalTransfers":4,"errors":0,"elapsedTime":1.0}"#.to_string(),
            )
        }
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
        run_id: 11,
        now_ms: 5500,
        poll_interval: Duration::from_millis(1),
        max_polls: 5,
        engine_log: Some(&log_path),
        max_parallel_tasks: 1,
        conflict: &crate::sync::conflict::NO_CONFLICT,
    };
    let mut reach = HostReachability::new();
    let mut sleeps = Vec::new();
    let report = run_task(&client, &request, &mut reach, &mut |delay| sleeps.push(delay))
        .expect("任务应当完成");
    handle.join().unwrap();
    assert_eq!(report.status, RunStatus::Success);
    assert!(sleeps.is_empty());
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].path, "bad.txt");

    let expected: Vec<(String, Option<String>)> = vec![
        ("copied".to_string(), Some("a.txt".to_string())),
        ("failure".to_string(), Some("bad.txt".to_string())),
        ("deleted".to_string(), Some("old.txt".to_string())),
        ("moved".to_string(), Some("c.txt".to_string())),
    ];
    assert_eq!(
        *live.lock().unwrap(),
        expected,
        "任务尚未收尾时，成功与失败的文件事件就应已经按顺序落盘可读"
    );
    let final_rows: Vec<(String, Option<String>)> = read_logs(&dir)
        .into_iter()
        .map(|row| (row.kind, row.path))
        .collect();
    assert_eq!(final_rows, expected, "收尾后不能重复落盘同一批事件");
    drop(listener);
    let _ = std::fs::remove_dir_all(&dir);
}
