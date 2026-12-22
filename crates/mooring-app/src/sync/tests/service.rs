use std::path::PathBuf;
use std::sync::Arc;

use mooring_cli::SyncBackend;

use super::*;
use crate::dto::SyncTaskDraft;
use crate::sync::persist::set_progress;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mooring-sync-svc-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

fn service(dir: &Path) -> Arc<SyncService> {
    let watch: WatchFn = Arc::new(|_| {
        Err(mooring_core::WatchError("测试不启动监听".to_string()))
    });
    let creds: CredentialLookup = Arc::new(|_| None);
    SyncService::new(dir.join("mooring.json"), dir.to_path_buf(), creds, watch)
}

fn draft() -> SyncTaskDraft {
    SyncTaskDraft {
        id: "t1".to_string(),
        name: "文档".to_string(),
        source: "/tmp/src".to_string(),
        backend: "smb".to_string(),
        host: "nas.lan".to_string(),
        port: None,
        path: "docs".to_string(),
        credential_host: String::new(),
        username: String::new(),
        password: String::new(),
        trigger: "manual".to_string(),
        interval: None,
        tree: vec![crate::dto::SyncTreeDraft {
            path: "docs".to_string(),
            included: true,
            dir: None,
        }],
        include: vec!["*.md".to_string(), "  ".to_string()],
        exclude: Vec::new(),
        transfers: None,
        max_parallel_tasks: None,
        bandwidth_limit_mb: None,
    }
}

#[test]
fn draft_fills_defaults_and_rejects_unknown_protocols() {
    let task = task_from_draft(&draft()).expect("应当构造成功");
    assert_eq!(task.backend, SyncBackend::Smb);
    assert_eq!(task.port, 445);
    assert_eq!(task.credential_host, "nas.lan");
    assert_eq!(task.transfers, 4);
    assert_eq!(task.rules.include, vec!["*.md".to_string()]);
    assert!(task.rules.exclude.is_empty());
    assert!(task.tree[0].dir);
    assert_eq!(task.interval, None);

    let mut sftp = draft();
    sftp.backend = "sftp".to_string();
    sftp.port = Some(2222);
    sftp.trigger = "interval".to_string();
    sftp.interval = Some(1800);
    let task = task_from_draft(&sftp).unwrap();
    assert_eq!(task.port, 2222);
    assert_eq!(task.interval, Some(1800));

    let mut bad = draft();
    bad.backend = "ftp".to_string();
    assert!(task_from_draft(&bad).is_err());
    bad.backend = "smb".to_string();
    bad.host = "  ".to_string();
    assert!(task_from_draft(&bad).is_err());
}

#[test]
fn save_task_validates_persists_and_removes() {
    let dir = scratch("save");
    std::fs::write(dir.join("mooring.json"), "{\"targets\":[]}").unwrap();
    let svc = service(&dir);

    let mut bad = draft();
    bad.tree.clear();
    assert!(svc.save_task(&bad).is_err(), "空勾选树必须被解析器拒绝");
    let text = std::fs::read_to_string(dir.join("mooring.json")).unwrap();
    assert!(!text.contains("\"sync\""), "保存失败不能写脏配置：{text}");

    let result = svc.save_task(&draft()).expect("应当保存成功");
    assert_eq!(result.task_id, "t1");
    assert!(result.warning.is_some(), "没有凭据时预检跳过并给出告警");
    let snap = svc.snapshot();
    assert_eq!(snap.tasks.len(), 1);
    assert_eq!(snap.tasks[0].id, "t1");
    assert_eq!(snap.tasks[0].backend, "smb");
    assert!(snap.tasks[0].host_keys_ready);
    assert!(snap.tasks[0].progress.is_none());

    svc.remove_task("t1").expect("应当删得掉");
    assert!(svc.snapshot().tasks.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn snapshot_reports_progress_and_sftp_key_readiness() {
    let dir = scratch("snapshot");
    let config = r#"{"targets":[],"sync":{"tasks":[{
        "id":"rt","source":"/tmp/src","backend":"sftp","host":"nas.lan","port":2222,"path":"p",
        "tree":[{"path":"p","included":true,"dir":true}]
    }]}}"#;
    std::fs::write(dir.join("mooring.json"), config).unwrap();
    let svc = service(&dir);
    let snap = svc.snapshot();
    assert_eq!(snap.tasks.len(), 1);
    assert!(!snap.tasks[0].host_keys_ready, "SFTP 未确认指纹");

    let mut progress = SyncProgress::new("rt", "realtime_unavailable", 9);
    progress.message = "监听已关闭".to_string();
    set_progress(&dir, progress).unwrap();
    let snap = svc.snapshot();
    let task = &snap.tasks[0];
    assert_eq!(task.realtime_unavailable.as_deref(), Some("监听已关闭"));
    assert_eq!(task.progress.as_ref().unwrap().state, "realtime_unavailable");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detail_returns_only_that_tasks_history_logs_and_exclusions() {
    let dir = scratch("detail");
    std::fs::write(dir.join("mooring.json"), "{\"targets\":[]}").unwrap();
    let svc = service(&dir);
    crate::sync::persist::append_history(
        &dir,
        crate::sync::persist::SyncHistoryEntry {
            task_id: "t1".into(),
            run_id: 1,
            at_ms: 10,
            result: "success".into(),
            bytes: 5,
            files: 1,
            failures: 0,
            message: String::new(),
        },
    )
    .unwrap();
    crate::sync::persist::append_history(
        &dir,
        crate::sync::persist::SyncHistoryEntry {
            task_id: "other".into(),
            run_id: 2,
            at_ms: 20,
            result: "failed".into(),
            bytes: 0,
            files: 0,
            failures: 0,
            message: "x".into(),
        },
    )
    .unwrap();
    precheck::save_case_exclusions(
        &dir,
        "t1",
        &precheck::CasePlan {
            collisions: vec![vec!["A".into(), "a".into()]],
            renames: vec![precheck::CaseRename {
                from: "A".into(),
                to: "A_conflict".into(),
            }],
            ..precheck::CasePlan::default()
        },
        30,
    )
    .unwrap();
    let detail = svc.detail("t1");
    assert_eq!(detail.history.len(), 1);
    assert_eq!(detail.history[0].result, "success");
    assert_eq!(detail.conflict_groups, vec![vec!["A".to_string(), "a".to_string()]]);
    assert_eq!(detail.conflict_renames.len(), 1);
    assert_eq!(detail.conflict_renames[0].to, "A_conflict");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn browse_dir_lists_directories_first_and_refuses_escape() {
    let dir = scratch("browse");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    let svc = service(&dir);
    let list = svc.browse_dir(&dir.display().to_string(), "").unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "sub");
    assert!(list[0].dir);
    assert_eq!(list[1].name, "a.txt");
    assert!(svc.browse_dir(&dir.display().to_string(), "../escape").is_err());
    let nested = svc.browse_dir(&dir.display().to_string(), "sub").unwrap();
    assert!(nested.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn manual_trigger_respects_the_shared_concurrency_limit() {
    let dir = scratch("manual-quota");
    let config = r#"{"targets":[],"sync":{"max_parallel_tasks":1,"tasks":[
        {"id":"a","source":"/tmp/a","backend":"smb","host":"nas.lan","path":"p","tree":[{"path":"p","included":true,"dir":true}]},
        {"id":"b","source":"/tmp/b","backend":"smb","host":"nas.lan","path":"q","tree":[{"path":"q","included":true,"dir":true}]}
    ]}}"#;
    std::fs::write(dir.join("mooring.json"), config).unwrap();
    let svc = service(&dir);
    svc.refresh_tasks().unwrap();
    {
        let mut inner = lock(&svc.inner);
        assert!(inner.scheduler.manual("a").is_some());
        inner.running += 1;
    }

    let err = svc.trigger("b", true).expect_err("并发满时应拒绝手动触发其他任务");
    assert!(err.contains("已有 1 个同步任务在运行"), "{err}");
    {
        let inner = lock(&svc.inner);
        assert!(!inner.scheduler.is_running("b"), "被拒不能占任务运行标记");
        assert_eq!(inner.running, 1, "被拒不能占并发额度");
    }

    let err = svc.trigger("a", true).expect_err("同一任务在跑应拒绝");
    assert!(err.contains("这个任务正在运行"), "{err}");

    {
        let mut inner = lock(&svc.inner);
        inner.running -= 1;
        inner.scheduler.finish("a");
    }
    let err = svc.trigger("b", true).expect_err("b 无凭据会失败，但应进入执行");
    assert!(!err.contains("在运行"), "槽位空出后不应再被并发限制拒绝：{err}");
    {
        let inner = lock(&svc.inner);
        assert_eq!(inner.running, 0, "手动执行失败后必须归还并发额度");
        assert!(!inner.scheduler.is_running("b"), "失败后必须释放任务运行标记");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn changing_the_destination_path_resets_policy_and_real_history() {
    use crate::sync::conflict::{load_policy, save_policy, ConflictPolicy};
    use crate::sync::persist::{append_history, has_real_history, SyncHistoryEntry};

    let dir = scratch("route-reset");
    let svc = service(&dir);
    let mut first = draft();
    first.id = "t1".to_string();
    svc.save_task(&first).expect("应当保存成功");
    save_policy(&dir, "t1", ConflictPolicy::Ignore).expect("写入策略");
    append_history(
        &dir,
        SyncHistoryEntry {
            task_id: "t1".to_string(),
            run_id: 1,
            at_ms: 1000,
            result: "success".to_string(),
            bytes: 10,
            files: 1,
            failures: 0,
            message: String::new(),
        },
    )
    .expect("写入历史");
    assert!(has_real_history(&dir, "t1"));

    let mut renamed = first.clone();
    renamed.name = "改了名字".to_string();
    svc.save_task(&renamed).expect("改名但路径没变应保存成功");
    assert_eq!(
        load_policy(&dir, "t1"),
        Some(ConflictPolicy::Ignore),
        "只改名字不能丢策略"
    );
    assert!(has_real_history(&dir, "t1"), "只改名字不能清历史");

    let mut moved = renamed.clone();
    moved.path = "other".to_string();
    svc.save_task(&moved).expect("应当保存成功");
    assert_eq!(load_policy(&dir, "t1"), None, "目标路径变了要清掉旧策略");
    assert!(
        !has_real_history(&dir, "t1"),
        "目标路径变了要清真实历史，下次重新预演并询问"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preview_choice_is_required_only_for_same_name_conflicts_without_policy_or_history() {
    let target_only = conflict::PreviewDiff {
        target_files: 2,
        same_name: 0,
        new_files: 1,
        ..conflict::PreviewDiff::default()
    };
    assert!(
        !preview_choice_required(&target_only, None, false),
        "目标只有独有文件、没有同名文件时不该弹选择"
    );
    let has_conflict = conflict::PreviewDiff {
        target_files: 2,
        same_name: 1,
        ..conflict::PreviewDiff::default()
    };
    assert!(preview_choice_required(&has_conflict, None, false));
    assert!(
        !preview_choice_required(&has_conflict, Some(ConflictPolicy::Compare), false),
        "已经保存过策略就不再询问"
    );
    assert!(
        !preview_choice_required(&has_conflict, None, true),
        "有真实历史后不再当作首次执行"
    );
}

#[test]
fn conflict_choice_maps_saved_policy_and_preview_stays_compare() {
    assert_eq!(
        conflict_choice_for(ConflictPolicy::Compare, false),
        ConflictChoice::Compare
    );
    assert_eq!(
        conflict_choice_for(ConflictPolicy::Ignore, false),
        ConflictChoice::IgnoreExisting
    );
    assert_eq!(
        conflict_choice_for(ConflictPolicy::Cutoff { cutoff_ms: 99 }, false),
        ConflictChoice::Cutoff { cutoff_ms: 99 }
    );
    assert_eq!(
        conflict_choice_for(ConflictPolicy::Ignore, true),
        ConflictChoice::Compare,
        "预演不叠加实际执行策略"
    );
}

#[test]
fn saved_policy_fields_echo_mode_and_cutoff_to_preview_report() {
    assert_eq!(stored_policy_fields(None), (None, None));
    assert_eq!(
        stored_policy_fields(Some(ConflictPolicy::Ignore)),
        (Some("ignore".to_string()), None)
    );
    assert_eq!(
        stored_policy_fields(Some(ConflictPolicy::Cutoff { cutoff_ms: 1234 })),
        (Some("cutoff".to_string()), Some(1234))
    );
}

#[test]
fn confirm_rejects_pause_and_persists_a_valid_choice_before_execution() {
    use crate::sync::conflict::{load_policy, ConflictPolicy};

    let dir = scratch("confirm-policy");
    let svc = service(&dir);
    svc.save_task(&draft()).expect("应当保存成功");
    assert!(svc.confirm("t1", Some("pause"), None).is_err());
    assert_eq!(load_policy(&dir, "t1"), None, "暂不执行不能落盘策略");
    assert!(
        svc.confirm("t1", Some("ignore"), None).is_err(),
        "测试环境没有凭据，执行阶段应失败"
    );
    assert_eq!(
        load_policy(&dir, "t1"),
        Some(ConflictPolicy::Ignore),
        "界面回传的策略要在执行前落盘"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preview_report_carries_diff_and_failure_fields() {
    let diff = conflict::PreviewDiff {
        target_files: 2,
        same_name: 1,
        new_files: 1,
        new_bytes: 5,
        same_files: 0,
        target_only: 1,
        overwrite: vec![conflict::OverwriteEntry {
            modified_ms: 123,
            size: 20,
        }],
    };
    let view: crate::dto::SyncPreviewDiffView = diff.into();
    assert_eq!(view.target_files, 2);
    assert_eq!(view.same_name, 1);
    assert_eq!(view.overwrite.len(), 1);
    assert_eq!(view.overwrite[0].modified_ms, 123);
    assert_eq!(view.overwrite[0].size, 20);
    let report = crate::dto::SyncRunReportView {
        preview_diff: Some(view),
        preview_diff_error: Some("读取目录列表超时".to_string()),
        conflict_policy: Some("ignore".to_string()),
        ..crate::dto::SyncRunReportView::default()
    };
    let json = serde_json::to_value(&report).expect("报告要能序列化");
    assert_eq!(json["preview_diff_error"], "读取目录列表超时");
    assert_eq!(json["preview_diff"]["same_name"], 1);
    assert_eq!(json["conflict_policy"], "ignore");
}

#[test]
fn local_seconds_of_day_is_within_one_day() {
    assert!(local_seconds_of_day() < 86_400);
}

#[test]
fn detail_reads_only_the_latest_run_log_tail_with_its_total() {
    let dir = scratch("detail-log-tail");
    std::fs::write(dir.join("mooring.json"), "{\"targets\":[]}").unwrap();
    let svc = service(&dir);
    let entry = |task_id: &str, run_id: u64, kind: &str, path: String| {
        crate::sync::persist::SyncLogEntry {
            task_id: task_id.to_string(),
            run_id,
            at_ms: 100 + run_id,
            kind: kind.to_string(),
            path: Some(path),
            reason: None,
        }
    };
    crate::sync::persist::append_logs(
        &dir,
        &[
            entry("t1", 1, "failure", "old.txt".into()),
            entry("other", 1, "copied", "other.txt".into()),
        ],
    )
    .unwrap();
    let total = super::DETAIL_LOG_LIMIT + 3;
    let latest: Vec<_> = (0..total)
        .map(|index| entry("t1", 2, "copied", format!("f{index:04}.txt")))
        .collect();
    crate::sync::persist::append_logs(&dir, &latest).unwrap();

    let detail = svc.detail("t1");
    assert_eq!(detail.log_total, total, "总数按本次运行原始条数返回");
    assert_eq!(detail.logs.len(), super::DETAIL_LOG_LIMIT, "只回传末尾一段");
    assert!(detail.logs.iter().all(|row| row.run_id == 2), "只取最近一次运行");
    assert_eq!(detail.logs[0].path.as_deref(), Some(format!("f{:04}.txt", total - 1).as_str()));
    assert_eq!(detail.logs.last().unwrap().path.as_deref(), Some("f0003.txt"));
    let _ = std::fs::remove_dir_all(&dir);
}
