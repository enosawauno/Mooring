//! 拆出的 RC 请求配置与进度采样测试：主测试文件继续留在规模门限以内。

use super::*;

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
fn smb_copy_request_writes_in_place_only_for_real_runs() {
    let task = sync_task("smb", "nas.lan", 445);
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let live = CopyRequest::from_task(&task, Path::new("."), &auth, false, vec![])
        .expect("应当拼出连接串");
    assert_eq!(
        live.to_json()["_config"]["Inplace"],
        json!(true),
        "SMB 实传直写正式文件名，不再走 .partial 改名"
    );
    let dry = CopyRequest::from_task(&task, Path::new("."), &auth, true, vec![])
        .expect("应当拼出连接串");
    assert!(
        dry.to_json()["_config"].get("Inplace").is_none(),
        "预演不写目标，不添加 Inplace"
    );
}

#[test]
fn stats_groups_are_isolated_per_run_and_attempt() {
    assert_eq!(stats_group("t", 7, 1), "job/t/7/1");
    assert_ne!(stats_group("t", 7, 1), stats_group("t", 7, 2));
    assert_ne!(stats_group("t", 7, 1), stats_group("t", 8, 1));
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
fn speed_samples_are_capped_and_sanitized() {
    let mut samples = Vec::new();
    for index in 1..=65u64 {
        push_speed_sample(&mut samples, index as f64);
    }
    assert_eq!(samples.len(), SPEED_SAMPLES_MAX);
    assert_eq!(samples[0], 6);
    assert_eq!(samples[59], 65);
    push_speed_sample(&mut samples, f64::NAN);
    assert_eq!(*samples.last().expect("最后一个采样"), 0);
    push_speed_sample(&mut samples, -10.0);
    assert_eq!(*samples.last().expect("最后一个采样"), 0);
    push_speed_sample(&mut samples, 12.6);
    assert_eq!(*samples.last().expect("最后一个采样"), 13);
    assert_eq!(samples.len(), SPEED_SAMPLES_MAX);
}

#[test]
fn dry_run_does_not_record_copy_speed_samples() {
    let dir = scratch("run-dry-samples");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    let (rport, records, handle) = fake_rc(3, |index, _| match index {
        0 => (200, r#"{"jobid":3}"#.to_string()),
        1 => (200, r#"{"finished":true,"success":true,"error":""}"#.to_string()),
        _ => (
            200,
            r#"{"bytes":10,"totalBytes":100,"speed":2.0,"transfers":2,"totalTransfers":2,"elapsedTime":1.0}"#
                .to_string(),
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
        dry_run: true,
        run_id: 11,
        now_ms: 9000,
        poll_interval: Duration::from_millis(1),
        max_polls: 5,
        engine_log: None,
    };
    let mut reach = HostReachability::new();
    let report = run_task(&client, &request, &mut reach, &mut |_| {})
        .expect("预演应当完成");
    assert_eq!(report.status, RunStatus::Previewed);
    handle.join().unwrap();
    assert_eq!(records.lock().unwrap().len(), 3);
    let progress = read_progress(&dir);
    let current = progress.get("t").expect("有进度");
    assert_eq!(current.state, "dry_run");
    assert!(current.speed_samples.is_empty(), "预演不算拷贝速度，不记曲线采样");
    drop(listener);
    let _ = std::fs::remove_dir_all(&dir);
}
