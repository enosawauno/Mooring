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
fn smb_copy_request_disables_multithread_upload_and_caps_connections() {
    let task = sync_task("smb", "nas.lan", 445);
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = CopyRequest::from_task(&task, Path::new("."), &auth, false, vec![])
        .expect("应当拼出连接串");
    let config = &request.to_json()["_config"];
    assert_eq!(
        config["MultiThreadStreams"],
        json!(1),
        "SMB 上传关闭多线程流，避免单个大文件把连接数乘上流数"
    );
    let transfers = config["Transfers"].as_u64().expect("Transfers 是数字");
    let checkers = config["Checkers"].as_u64().expect("Checkers 是数字");
    assert_eq!(transfers, 4, "缺省任务仍是 4 个文件并发");
    assert_eq!(checkers, 4, "SMB 检查并发压到 4，把并发连接总预算留在 8");
    assert!(transfers + checkers <= 8, "并发连接数 {transfers}+{checkers} 超过预算");
}

#[test]
fn smb_copy_request_keeps_connection_budget_when_transfers_is_raised() {
    let mut task = sync_task("smb", "nas.lan", 445);
    task.transfers = 16;
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = CopyRequest::from_task(&task, Path::new("."), &auth, false, vec![])
        .expect("应当拼出连接串");
    let config = &request.to_json()["_config"];
    let transfers = config["Transfers"].as_u64().expect("Transfers 是数字");
    let checkers = config["Checkers"].as_u64().expect("Checkers 是数字");
    assert_eq!(transfers, 7, "任务拉高 transfers 时 SMB 生效并发封顶 7");
    assert_eq!(checkers, 1, "剩余预算留给 1 个检查");
    assert_eq!(transfers + checkers, 8, "总并发恰好守满连接预算");
}

#[test]
fn sftp_copy_request_keeps_its_own_concurrency() {
    let request = CopyRequest {
        task_id: "t".to_string(),
        src_fs: "/src".to_string(),
        dst_fs: ":sftp,host=nas.lan,port=22,user=u,pass=OB:p".to_string(),
        backend: SyncBackend::Sftp,
        dry_run: false,
        transfers: 16,
        smb_budget: 8,
        ignore_existing: false,
        max_age_ns: None,
        filter_rules: vec![],
        group: "job/t".to_string(),
    };
    let config = &request.to_json()["_config"];
    assert_eq!(config["Transfers"], json!(16));
    assert_eq!(config["Checkers"], json!(8));
    assert!(
        config.get("MultiThreadStreams").is_none(),
        "连接预算与多线程流限制只针对 SMB，不波及 SFTP"
    );
}

#[test]
fn smb_budget_is_split_across_parallel_tasks() {
    use super::super::rc::smb_budget_per_task;

    for parallel in 1..=4usize {
        let budget = smb_budget_per_task(parallel);
        assert!(
            budget >= 2,
            "每个任务至少要 1 传输 1 检查：parallel={parallel} budget={budget}"
        );
        assert!(
            parallel * budget as usize <= 8,
            "并行任务把 SMB 连接预算叠爆了：parallel={parallel} budget={budget}"
        );
    }
    assert_eq!(smb_budget_per_task(1), 8, "单任务仍拿满 8 条");
    assert_eq!(smb_budget_per_task(4), 2, "4 个并行任务各 2 条");

    let task = sync_task("smb", "nas.lan", 445);
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let request = CopyRequest::from_task(&task, Path::new("."), &auth, false, vec![])
        .expect("应当拼出连接串")
        .with_smb_budget(smb_budget_per_task(2));
    let config = &request.to_json()["_config"];
    let transfers = config["Transfers"].as_u64().expect("Transfers 是数字");
    let checkers = config["Checkers"].as_u64().expect("Checkers 是数字");
    assert_eq!(
        transfers + checkers,
        4,
        "两个任务并行时单任务只占 4 条，合起来不超 8 条"
    );
    assert_eq!(config["MultiThreadStreams"], json!(1));
}

#[test]
fn run_task_passes_the_parallel_split_to_smb_copy() {
    let dir = scratch("run-parallel-budget");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    let (rport, records, handle) = fake_rc(3, |index, _| match index {
        0 => (200, r#"{"jobid":3}"#.to_string()),
        1 => (200, r#"{"finished":true,"success":true,"error":""}"#.to_string()),
        _ => (
            200,
            r#"{"bytes":0,"totalBytes":0,"speed":0.0,"transfers":0,"totalTransfers":0,"elapsedTime":0.0}"#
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
        dry_run: false,
        run_id: 3,
        now_ms: 5000,
        poll_interval: Duration::from_millis(1),
        max_polls: 5,
        engine_log: None,
        max_parallel_tasks: 4,
        conflict: &crate::sync::conflict::NO_CONFLICT,
    };
    let mut reach = HostReachability::new();
    run_task(&client, &request, &mut reach, &mut |_| {}).expect("任务应当完成");
    handle.join().unwrap();
    let seen = records.lock().unwrap();
    let config = &seen[0].body["_config"];
    assert_eq!(
        config["Transfers"],
        json!(1),
        "4 个并行任务时 SMB 单任务只分到 1 个传输"
    );
    assert_eq!(
        config["Checkers"],
        json!(1),
        "4 个并行任务时 SMB 单任务只分到 1 个检查"
    );
    assert_eq!(config["MultiThreadStreams"], json!(1));
    drop(seen);
    drop(listener);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn conflict_rename_copyfiles_run_one_at_a_time() {
    use super::super::precheck::CaseRename;

    let dir = scratch("run-case-renames-serial");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    save_case_exclusions(
        &dir,
        "t",
        &CasePlan {
            collisions: vec![
                vec!["IMG_001.JPG".into(), "img_001.jpg".into()],
                vec!["IMG_002.JPG".into(), "img_002.jpg".into()],
            ],
            renames: vec![
                CaseRename {
                    from: "img_001.jpg".into(),
                    to: "img_001_conflict.jpg".into(),
                },
                CaseRename {
                    from: "img_002.jpg".into(),
                    to: "img_002_conflict.jpg".into(),
                },
            ],
            ..CasePlan::default()
        },
        9,
    )
    .unwrap();
    let (rport, records, handle) = fake_rc(8, |_, request| {
        if request.path == "/sync/copy" || request.path == "/operations/copyfile" {
            (200, r#"{"jobid":8}"#.to_string())
        } else if request.path == "/job/status" {
            (200, r#"{"finished":true,"success":true,"error":""}"#.to_string())
        } else {
            (
                200,
                json!({"bytes": 0, "speed": 0.0, "elapsedTime": 0.0}).to_string(),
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
        run_id: 1,
        now_ms: 5000,
        poll_interval: Duration::from_millis(1),
        max_polls: 10,
        engine_log: None,
        max_parallel_tasks: 1,
        conflict: &crate::sync::conflict::NO_CONFLICT,
    };
    let mut reach = HostReachability::new();
    let report = run_task(&client, &request, &mut reach, &mut |_| {}).expect("任务应当完成");
    assert_eq!(report.status, RunStatus::Success);

    let seen = records.lock().unwrap();
    let copyfile_positions: Vec<usize> = seen
        .iter()
        .enumerate()
        .filter(|(_, item)| item.path == "/operations/copyfile")
        .map(|(index, _)| index)
        .collect();
    assert_eq!(copyfile_positions.len(), 2, "两条改名都应以 copyfile 发起");
    let between = &seen[copyfile_positions[0] + 1..copyfile_positions[1]];
    assert!(
        between.iter().any(|item| item.path == "/job/status"),
        "第二条改名要等第一条结束再发，不能同时各占一条连接：{:?}",
        seen.iter().map(|item| item.path.as_str()).collect::<Vec<_>>()
    );
    drop(seen);
    handle.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ignore_existing_choice_sets_the_rclone_flag_only_when_asked() {
    let task = sync_task("smb", "nas.lan", 445);
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let keep = CopyRequest::from_task(&task, Path::new("."), &auth, false, vec![])
        .expect("应当拼出连接串")
        .with_ignore_existing(false);
    assert!(
        keep.to_json()["_config"].get("IgnoreExisting").is_none(),
        "默认策略不覆盖时不下发 IgnoreExisting"
    );
    let ignore = CopyRequest::from_task(&task, Path::new("."), &auth, false, vec![])
        .expect("应当拼出连接串")
        .with_ignore_existing(true);
    assert_eq!(
        ignore.to_json()["_config"]["IgnoreExisting"],
        json!(true),
        "仅新增不覆盖同名文件走 rclone 的 IgnoreExisting"
    );
    let recent = CopyRequest::from_task(&task, Path::new("."), &auth, false, vec![])
        .expect("应当拼出连接串")
        .with_max_age_ns(Some(5_000_000_000));
    assert_eq!(
        recent.to_json()["_filter"]["MaxAge"],
        json!(5_000_000_000u64),
        "截止时间策略用 rclone 原生 MaxAge 纳秒值，不再逐文件加排除规则"
    );
    assert!(
        recent.to_json()["_filter"]["FilterRule"].is_array(),
        "带 MaxAge 时过滤规则数组仍要保留"
    );
}

#[test]
fn run_task_cutoff_policy_sends_new_files_first_then_recent_files() {
    let dir = scratch("run-conflict-choice");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    let (rport, records, handle) = fake_rc(6, |_, req| match req.path.as_str() {
        "/sync/copy" => (200, r#"{"jobid":4}"#.to_string()),
        "/job/status" => (
            200,
            r#"{"finished":true,"success":true,"error":""}"#.to_string(),
        ),
        _ => (
            200,
            r#"{"bytes":0,"totalBytes":0,"speed":0.0,"transfers":0,"totalTransfers":0,"elapsedTime":0.0}"#
                .to_string(),
        ),
    });
    let client = RcClient::new(rport, "pw");
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    };
    let cutoff_ms = crate::sync::record::now_ms().saturating_sub(60_000);
    let choice = crate::sync::conflict::ConflictChoice::Cutoff { cutoff_ms };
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
        conflict: &choice,
    };
    let mut reach = HostReachability::new();
    let report = run_task(&client, &request, &mut reach, &mut |_| {}).expect("任务应当完成");
    assert_eq!(report.status, RunStatus::Success);
    handle.join().unwrap();
    let seen = records.lock().unwrap();
    let copies: Vec<_> = seen
        .iter()
        .filter(|item| item.path == "/sync/copy")
        .collect();
    assert_eq!(copies.len(), 2, "截止时间策略要分两轮下发 copy");
    assert_eq!(
        copies[0].body["_config"]["IgnoreExisting"],
        json!(true),
        "第一轮只补目标没有的新增"
    );
    assert!(
        copies[0].body["_filter"].get("MaxAge").is_none(),
        "第一轮不能按时间筛掉早于截止时间的新增文件"
    );
    assert!(
        copies[1].body["_config"].get("IgnoreExisting").is_none(),
        "第二轮按比较语义覆盖近期同名文件"
    );
    let max_age = copies[1].body["_filter"]["MaxAge"]
        .as_u64()
        .expect("第二轮要带 MaxAge 纳秒值");
    assert!(
        max_age >= 50_000 * 1_000_000,
        "MaxAge 约等于当前时间减截止时间：{max_age}"
    );
    assert!(
        max_age < 3_600_000 * 1_000_000,
        "MaxAge 不应离谱地偏大：{max_age}"
    );
    let _ = std::fs::remove_dir_all(&dir);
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
        max_parallel_tasks: 1,
        conflict: &crate::sync::conflict::NO_CONFLICT,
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

#[test]
fn run_task_renames_case_conflict_files_through_copyfile() {
    use super::super::precheck::CaseRename;

    let dir = scratch("run-case-renames");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let task = sync_task("smb", "127.0.0.1", listener.local_addr().unwrap().port());
    save_case_exclusions(
        &dir,
        "t",
        &CasePlan {
            collisions: vec![vec!["IMG_001.JPG".into(), "img_001.jpg".into()]],
            renames: vec![CaseRename {
                from: "img_001.jpg".into(),
                to: "img_001_conflict.jpg".into(),
            }],
            ..CasePlan::default()
        },
        9,
    )
    .unwrap();
    let (rport, records, handle) = fake_rc(5, |index, _| match index {
        0 => (200, r#"{"jobid":7}"#.to_string()),
        1 => (200, r#"{"jobid":8}"#.to_string()),
        2 => (200, r#"{"finished":true,"success":true,"error":""}"#.to_string()),
        3 => (200, r#"{"finished":true,"success":true,"error":""}"#.to_string()),
        _ => (
            200,
            r#"{"bytes":15,"totalBytes":10,"speed":2.0,"transfers":2,"totalTransfers":2,"elapsedTime":1.0}"#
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
    let report = run_task(&client, &request, &mut reach, &mut |_| {}).expect("任务应当完成");
    assert_eq!(report.status, RunStatus::Success);
    assert_eq!(report.bytes, 15);
    assert_eq!(report.files, 2);
    handle.join().unwrap();

    let seen = records.lock().unwrap();
    assert_eq!(seen.len(), 5);
    assert_eq!(seen[0].path, "/sync/copy");
    let rules = seen[0].body["_filter"]["FilterRule"]
        .as_array()
        .expect("过滤规则是数组");
    let rules: Vec<&str> = rules.iter().filter_map(|value| value.as_str()).collect();
    assert!(rules.contains(&"- /img_001.jpg"), "{rules:?}");
    assert_eq!(seen[1].path, "/operations/copyfile");
    assert_eq!(seen[1].body["srcFs"], "/src");
    assert_eq!(seen[1].body["srcRemote"], "img_001.jpg");
    assert_eq!(seen[1].body["dstRemote"], "img_001_conflict.jpg");
    assert_eq!(seen[1].body["_group"], "job/t/1/1");
    assert_eq!(seen[1].body["_async"], true);
    assert_eq!(seen[1].body["_config"]["Inplace"], true);
    assert_eq!(seen[2].path, "/job/status");
    assert_eq!(seen[3].path, "/job/status");
    assert_eq!(seen[4].path, "/core/stats?group=job%2Ft%2F1%2F1");
    drop(seen);
    let _ = std::fs::remove_dir_all(&dir);
}
