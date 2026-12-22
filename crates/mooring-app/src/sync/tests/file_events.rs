//! 逐文件传输事件：从 rclone JSON 日志里读出成功/失败的文件级明细。
//!
//! 详情页只显示汇总（成功/失败、传了多少文件），文件级明细要进独立的传输日志。
//! 失败事件此前已从 JSON 日志取；这里补上成功事件（Copied/Deleted/Moved），
//! 让成功与失败按文件顺序排在同一份日志里。

use super::persist::{file_event_from_log_line, FileEventKind, SyncLogEntry};

#[test]
fn copied_and_deleted_info_events_become_file_events_in_order() {
    let copied = r#"{"time":"2026-12-21T09:51:30.412312+08:00","level":"info","msg":"a.txt: Copied (new)","object":"a.txt","source":"operations/copy.go:354"}"#;
    let replaced = r#"{"time":"2026-12-21T09:51:31.100000+08:00","level":"info","msg":"b.txt: Copied (replaced existing)","object":"b.txt","source":"operations/copy.go:354"}"#;
    let deleted = r#"{"time":"2026-12-21T09:51:32.100000+08:00","level":"info","msg":"old.txt: Deleted","object":"old.txt","source":"operations/delete.go:44"}"#;
    let moved = r#"{"time":"2026-12-21T09:51:33.100000+08:00","level":"info","msg":"c.txt: Moved (renamed)","object":"c.txt","source":"operations/move.go:80"}"#;

    let events = [copied, replaced, deleted, moved]
        .iter()
        .map(|line| file_event_from_log_line(line, 100).expect("这四条都是文件事件"))
        .collect::<Vec<_>>();

    assert_eq!(events.len(), 4, "成功事件各占一条，按日志顺序");
    assert_eq!(events[0].path, "a.txt");
    assert_eq!(events[0].kind, FileEventKind::Copied);
    assert_eq!(events[1].kind, FileEventKind::Copied);
    assert_eq!(events[2].path, "old.txt");
    assert_eq!(events[2].kind, FileEventKind::Deleted);
    assert_eq!(events[3].path, "c.txt");
    assert_eq!(events[3].kind, FileEventKind::Moved);
    assert_eq!(events[0].reason, "a.txt: Copied (new)");
    assert_eq!(events[2].reason, "old.txt: Deleted");
    assert!(events.iter().all(|event| event.reason.contains(':')), "原因里保留动作原文");
}

#[test]
fn non_file_info_and_errors_are_not_mistaken_for_success_events() {
    // 汇总、Notice、非文件 INFO 一律不算；错误行由失败解析器处理，不能重复进成功列表。
    let noise = [
        r#"{"level":"info","msg":"Starting sync"}"#,
        r#"{"level":"notice","msg":"Config file not found"}"#,
        r#"{"level":"info","msg":"Transferred: 1.2 GB"}"#,
        r#"{"level":"error","msg":"Failed to copy: a.txt: permission denied","object":"a.txt"}"#,
        r#"not json at all"#,
        r#"{"level":"info","msg":"Copied (new)"}"#,
    ];
    for line in noise {
        assert!(
            file_event_from_log_line(line, 200).is_none(),
            "这条不是成功的文件事件：{line}"
        );
    }
}

#[test]
fn file_events_are_written_as_structured_log_entries() {
    // 成功事件落盘后能与失败同处一份日志、按文件顺序读出。
    let dir = std::env::temp_dir().join(format!(
        "mooring-file-events-{}-{}",
        std::process::id(),
        "write"
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let mut entries = Vec::new();
    for (kind, path) in [
        (FileEventKind::Copied, "a.txt"),
        (FileEventKind::Deleted, "old.txt"),
        (FileEventKind::Moved, "c.txt"),
    ] {
        entries.push(SyncLogEntry {
            task_id: "t".into(),
            run_id: 7,
            at_ms: 300,
            kind: kind.as_str().to_string(),
            path: Some(path.into()),
            reason: Some(format!("{path}: done")),
        });
    }
    super::persist::append_logs(&dir, &entries).expect("写日志");
    let logs = super::persist::read_logs(&dir);
    assert_eq!(logs.len(), 3);
    assert_eq!(logs[0].kind, "copied");
    assert_eq!(logs[1].kind, "deleted");
    assert_eq!(logs[2].kind, "moved");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn engine_args_ask_rclone_for_info_level_json_logs() {
    let args = super::launch::engine_args(std::path::Path::new("/tmp/state"));
    assert!(args.contains(&"--use-json-log".to_string()), "引擎日志必须是 JSON 行");
    assert!(
        args.windows(2).any(|pair| pair == ["--log-level", "INFO"]),
        "逐文件成功事件在 INFO 级，默认 NOTICE 收不到：{args:?}"
    );
}
