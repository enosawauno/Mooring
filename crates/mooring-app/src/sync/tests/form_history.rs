use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::form_history::{read, record_connection, record_success, record_task};
use super::service::{CredentialLookup, SyncService};
use super::trigger::WatchFn;
use crate::dto::SyncTaskDraft;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mooring-form-history-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

fn service(dir: &PathBuf) -> Arc<SyncService> {
    let watch: WatchFn = Arc::new(|_| Err(mooring_core::WatchError("测试不启动监听".to_string())));
    let creds: CredentialLookup = Arc::new(|_| None);
    SyncService::new(dir.join("mooring.json"), dir.clone(), creds, watch)
}

fn draft(id: &str, backend: &str, host: &str, port: u16) -> SyncTaskDraft {
    SyncTaskDraft {
        id: id.to_string(),
        name: String::new(),
        source: "/tmp/src".to_string(),
        backend: backend.to_string(),
        host: host.to_string(),
        port: Some(port),
        path: "/Sync".to_string(),
        credential_host: String::new(),
        username: String::new(),
        password: String::new(),
        trigger: "manual".to_string(),
        interval: None,
        tree: vec![crate::dto::SyncTreeDraft {
            path: "/Sync".to_string(),
            included: true,
            dir: None,
        }],
        include: Vec::new(),
        exclude: Vec::new(),
        transfers: None,
        max_parallel_tasks: None,
        bandwidth_limit_mb: None,
    }
}

#[test]
fn saved_tasks_and_successful_runs_are_remembered_after_restart() {
    let dir = scratch("restart");
    std::fs::write(dir.join("mooring.json"), "{\"targets\":[]}").unwrap();

    let svc = service(&dir);
    svc.save_task(&draft("a", "webdav", "192.0.2.129", 5006))
        .expect("保存成功");
    svc.save_task(&draft("b", "webdav", "192.0.2.148", 19966))
        .expect("保存成功");

    // 新实例模拟应用重启：历史只从状态目录读回。
    let restarted = service(&dir);
    let view = restarted.form_history();
    assert_eq!(view.hosts, vec!["192.0.2.148", "192.0.2.129"]);
    assert_eq!(view.ports.get("webdav").unwrap(), &vec![19966, 5006]);
    assert!(
        view.last_success_ports.get("webdav").is_none(),
        "只保存过任务不算执行成功，不能自动带出端口"
    );

    record_success(&dir, mooring_cli::SyncBackend::Webdav, "192.0.2.148", 19966)
        .expect("记录成功");
    let view = service(&dir).form_history();
    assert_eq!(view.last_success_ports.get("webdav"), Some(&19966));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn history_keeps_most_recent_first_and_dedupes() {
    let dir = scratch("order");
    let mut task = mooring_cli::SyncTask {
        id: "a".into(),
        name: String::new(),
        source: PathBuf::from("/tmp/src"),
        backend: mooring_cli::SyncBackend::Smb,
        host: "192.0.2.11".into(),
        port: 445,
        path: "/p".into(),
        credential_host: "192.0.2.11".into(),
        trigger: mooring_cli::SyncTrigger::Manual,
        interval: None,
        tree: Vec::new(),
        rules: mooring_cli::SyncRules::default(),
        transfers: 4,
        mode: mooring_cli::SyncMode::Copy,
    };
    record_task(&dir, &task).unwrap();
    task.host = "192.0.2.129".into();
    task.credential_host = "192.0.2.129".into();
    task.backend = mooring_cli::SyncBackend::Webdav;
    task.port = 5006;
    record_task(&dir, &task).unwrap();
    task.host = "192.0.2.11".into();
    task.credential_host = "192.0.2.11".into();
    task.backend = mooring_cli::SyncBackend::Smb;
    task.port = 445;
    record_task(&dir, &task).unwrap();

    let history = read(&dir);
    assert_eq!(
        history.hosts,
        vec!["192.0.2.11", "192.0.2.129"],
        "最近用过的排前，重复项不能重复出现"
    );
    assert_eq!(history.ports.get("smb").unwrap(), &vec![445]);
    assert_eq!(history.ports.get("webdav").unwrap(), &vec![5006]);

    record_connection(&dir, mooring_cli::SyncBackend::Webdav, "nas.example", 5006).unwrap();
    let history = read(&dir);
    assert_eq!(history.hosts.first().map(String::as_str), Some("nas.example"));
    assert!(
        history.last_success_ports.is_empty(),
        "浏览连接不算执行成功"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_history_file_falls_back_to_empty_and_config_tasks_still_suggested() {
    let dir = scratch("corrupt");
    std::fs::write(
        dir.join("mooring.json"),
        r#"{"targets":[],"sync":{"tasks":[{"id":"old","source":"/tmp/src","backend":"webdav","host":"192.0.2.148","port":19966,"path":"/Sync","tree":[{"path":"/Sync","included":true,"dir":true}]}]}}"#,
    )
    .unwrap();
    std::fs::write(dir.join("sync-form-history.json"), "{not json").unwrap();
    let view = service(&dir).form_history();
    assert!(view.hosts.contains(&"192.0.2.148".to_string()));
    assert!(view.ports.get("webdav").unwrap().contains(&19966));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn successful_history_row_seeds_last_success_port_for_old_tasks() {
    let dir = scratch("seed");
    std::fs::write(
        dir.join("mooring.json"),
        r#"{"targets":[],"sync":{"tasks":[{"id":"old","source":"/tmp/src","backend":"webdav","host":"192.0.2.148","port":19966,"path":"/Sync","tree":[{"path":"/Sync","included":true,"dir":true}]}]}}"#,
    )
    .unwrap();
    let entry = crate::sync::persist::SyncHistoryEntry {
        task_id: "old".into(),
        run_id: 1,
        at_ms: 100,
        result: "success".into(),
        bytes: 1,
        files: 1,
        failures: 0,
        message: String::new(),
    };
    crate::sync::persist::append_history(&dir, entry).unwrap();
    let view = service(&dir).form_history();
    let mut expected = BTreeMap::new();
    expected.insert("webdav".to_string(), 19966u16);
    assert_eq!(view.last_success_ports, expected);
    let _ = std::fs::remove_dir_all(&dir);
}
