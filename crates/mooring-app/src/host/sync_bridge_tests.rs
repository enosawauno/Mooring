use std::path::PathBuf;

use super::super::Host;
use crate::dto::SyncTaskDraft;

const SAMPLE_SECRET: &str = "hunter2";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mooring-sync-cred-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    std::fs::write(dir.join("mooring.json"), "{\"targets\":[]}").expect("写不进配置");
    dir
}

fn host_at(name: &str) -> Host {
    let dir = scratch(name);
    Host::open(dir.join("mooring.json"), dir)
}

fn draft(id: &str) -> SyncTaskDraft {
    SyncTaskDraft {
        id: id.to_string(),
        name: String::new(),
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
        include: Vec::new(),
        exclude: Vec::new(),
        transfers: None,
        max_parallel_tasks: None,
        bandwidth_limit_mb: None,
    }
}

#[test]
fn sync_save_stores_credentials_in_vault_not_config() {
    let host = host_at("manual");
    let mut d = draft("t1");
    d.username = "alice".to_string();
    d.password = SAMPLE_SECRET.to_string();
    host.sync_save(&d).expect("应当保存成功");

    let hint = host.sync_credential_hint("nas.lan").expect("应当能回填");
    assert_eq!(hint.user, "alice");
    assert!(hint.has_password);
    let secret = host
        .vault
        .get()
        .unwrap()
        .get("nas.lan")
        .unwrap()
        .expect("凭据库里应当有这条");
    assert_eq!(secret.password, "hunter2");

    let config = std::fs::read_to_string(&host.config_path).unwrap();
    assert!(!config.contains("hunter2"), "密码不能写进配置文件");
    assert!(!config.contains("alice"), "用户名不进配置文件");
    let _ = std::fs::remove_dir_all(&host.state_dir);
}

#[test]
fn blank_password_keeps_saved_password_and_aligns_user() {
    let host = host_at("reuse");
    let mut d = draft("t1");
    d.username = "alice".to_string();
    d.password = SAMPLE_SECRET.to_string();
    host.sync_save(&d).expect("首次保存");

    let mut next = d.clone();
    next.username = "bob".to_string();
    next.password = String::new();
    host.sync_save(&next).expect("已存过密码时留空应当沿用");
    let secret = host
        .vault
        .get()
        .unwrap()
        .get("nas.lan")
        .unwrap()
        .unwrap();
    assert_eq!(secret.user, "bob");
    assert_eq!(secret.password, "hunter2");
    let hint = host.sync_credential_hint("nas.lan").unwrap();
    assert_eq!(hint.user, "bob");
    assert!(hint.has_password);
    let _ = std::fs::remove_dir_all(&host.state_dir);
}

#[test]
fn sync_save_requires_username_and_password_without_saved_credentials() {
    let host = host_at("missing");
    let mut no_pass = draft("t1");
    no_pass.username = "alice".to_string();
    let err = host.sync_save(&no_pass).expect_err("没存过密码又没填应当拒绝");
    assert!(err.contains("密码"), "{err}");
    assert!(host.sync_credential_hint("nas.lan").is_none());

    let mut no_user = draft("t1");
    no_user.username = "  ".to_string();
    no_user.password = SAMPLE_SECRET.to_string();
    let err = host.sync_save(&no_user).expect_err("用户名为空应当拒绝");
    assert!(err.contains("用户名"), "{err}");

    let config = std::fs::read_to_string(&host.config_path).unwrap();
    assert!(!config.contains("\"sync\""), "被拒绝时不能写入配置：{config}");
    let _ = std::fs::remove_dir_all(&host.state_dir);
}

#[test]
fn sync_reorder_changes_task_sequence_and_rejects_mismatch() {
    let host = host_at("reorder");
    let mut first = draft("first");
    first.username = "alice".to_string();
    first.password = SAMPLE_SECRET.to_string();
    let mut second = draft("second");
    second.username = "alice".to_string();
    second.password = SAMPLE_SECRET.to_string();
    host.sync_save(&first).expect("保存第一条");
    host.sync_save(&second).expect("保存第二条");

    host.sync_reorder(&["second".to_string(), "first".to_string()])
        .expect("应当重排成功");
    let ids: Vec<String> = host
        .sync_snapshot()
        .tasks
        .iter()
        .map(|task| task.id.clone())
        .collect();
    assert_eq!(ids, ["second", "first"]);

    let err = host
        .sync_reorder(&["second".to_string()])
        .expect_err("项数不一致应当拒绝");
    assert!(err.contains("不一致"), "{err}");
    let _ = std::fs::remove_dir_all(&host.state_dir);
}
