//! 同步纯逻辑层的表驱动测试：过滤规则翻译顺序、大小写折叠索引、退出码表、
//! 认证失败模式表（实测样本）、限速时段与后端编码表。

use mooring_cli::SyncBackend;
use mooring_cli::parse;
use mooring_cli::sync::{
    build_filter_rules, backend_encoding, effective_bandwidth_limit_mb, escape_filter_pattern,
    is_auth_failure, is_auth_failure_line, is_free_bandwidth_time, scan_case_collisions, SyncExit,
};

fn task_with_sync(sync_task: &str) -> mooring_cli::SyncTask {
    let text = format!(
        r#"{{"targets":[],"sync":{{"tasks":[{sync_task}]}}}}"#
    );
    let config = parse(&text).expect("测试配置应当解析成功");
    config.sync.tasks.into_iter().next().expect("有一个任务")
}

const FULL_TASK: &str = r#"{
  "id":"t","source":"/src","backend":"smb","host":"nas","path":"share",
  "tree":[
    {"path":"docs","included":true,"dir":true},
    {"path":"docs/cache","included":false,"dir":true},
    {"path":"docs/readme.md","included":true,"dir":false},
    {"path":"photos/2026","included":true,"dir":true}
  ],
  "rules":{"include":["*.md"],"exclude":["*.log"]}
}"#;

#[test]
fn filter_rules_follow_the_eight_layer_golden_order() {
    let task = task_with_sync(FULL_TASK);
    let conflicts = vec!["docs/Photo.JPG".to_string(), "docs/photo.jpg".to_string()];
    let rules = build_filter_rules(&task, &conflicts);
    let expected = vec![
        "- .DS_Store",
        "- Thumbs.db",
        "- desktop.ini",
        "- *.lnk",
        "- node_modules",
        "- .git",
        "- .cache",
        "- *.tmp",
        "- System Volume Information/",
        "- $RECYCLE.BIN/",
        "- /docs/cache/**",
        "- /docs/Photo.JPG",
        "- /docs/photo.jpg",
        "+ /docs/",
        "+ /docs/readme.md",
        "+ /photos/",
        "+ /photos/2026/",
        "- *.log",
        "+ *.md",
        "+ /docs/**",
        "+ /photos/2026/**",
        "- **",
    ];
    assert_eq!(rules, expected);
}

#[test]
fn filter_escaping_keeps_glob_characters_literal() {
    assert_eq!(escape_filter_pattern("a*b?c[d]{e}\\f"), "a\\*b\\?c\\[d\\]\\{e\\}\\\\f");

    let task = task_with_sync(
        r#"{"id":"t","source":"/s","backend":"smb","host":"h","path":"p",
            "tree":[{"path":"a*[b]","included":true,"dir":true}]}"#,
    );
    let rules = build_filter_rules(&task, &[]);
    assert!(rules.contains(&"+ /a\\*\\[b\\]/".to_string()), "{rules:?}");
    assert!(rules.contains(&"+ /a\\*\\[b\\]/**".to_string()), "{rules:?}");
}

#[test]
fn selecting_the_sync_root_includes_everything_below_it() {
    let task = task_with_sync(
        r#"{"id":"t","source":"/s","backend":"smb","host":"h","path":"p",
            "tree":[{"path":"/","included":true,"dir":true}]}"#,
    );
    let rules = build_filter_rules(&task, &[]);
    assert!(rules.contains(&"+ /**".to_string()), "{rules:?}");
    assert_eq!(rules.last().map(String::as_str), Some("- **"));
}

#[test]
fn case_fold_index_reports_groups_per_directory() {
    let scan = scan_case_collisions(
        [
            "Docs/Readme.md",
            "Docs/README.md",
            "Docs/same.txt",
            "Photos/A.jpg",
            "Photos/a.jpg",
            "Other/x",
        ],
        100_000,
    );
    assert_eq!(
        scan.collisions,
        vec![
            vec!["Docs/README.md".to_string(), "Docs/Readme.md".to_string()],
            vec!["Photos/A.jpg".to_string(), "Photos/a.jpg".to_string()],
        ]
    );
    assert!(scan.skipped_dirs.is_empty());
}

#[test]
fn a_directory_over_the_entry_limit_is_skipped_with_a_warning() {
    let scan = scan_case_collisions(
        ["big/a", "big/B", "big/b", "small/X", "small/x"],
        2,
    );
    assert_eq!(scan.skipped_dirs, vec!["big".to_string()]);
    assert_eq!(scan.collisions, vec![vec!["small/X".to_string(), "small/x".to_string()]]);
}

#[test]
fn exit_code_table_only_allows_five_to_retry() {
    let names = [
        "Success",
        "UncategorizedError",
        "UsageError",
        "DirNotFound",
        "FileNotFound",
        "RetryError",
        "NoRetryError",
        "FatalError",
        "TransferExceeded",
        "NoFilesTransferred",
        "DurationExceeded",
    ];
    for (code, name) in names.iter().enumerate() {
        let exit = SyncExit::from_code(code as i32);
        assert_eq!(exit.code(), code as i32);
        assert_eq!(exit.name(), *name, "code {code}");
        assert_eq!(exit.is_retryable(), code == 5, "code {code}");
    }
    let unknown = SyncExit::from_code(11);
    assert_eq!(unknown, SyncExit::Unknown(11));
    assert_eq!(unknown.code(), 11);
    assert!(!unknown.is_retryable());
    assert!(!SyncExit::from_code(255).is_retryable());
}

const SMB_AUTH_LINE: &str = r#"{"level":"critical","msg":"couldn't connect SMB: response error: The attempted logon is invalid. This is either due to a bad username or authentication information."}"#;
const SFTP_AUTH_LINE: &str = r#"{"level":"critical","msg":"NewFs: couldn't connect SSH: ssh: handshake failed: ssh: unable to authenticate, attempted methods [none password], no supported methods remain"}"#;
const WEBDAV_AUTH_LINE: &str = r#"{"level":"error","msg":"error listing: couldn't list files: Not Authorized: 401 Unauthorized"}"#;

#[test]
fn auth_samples_match_their_backend_and_level() {
    assert!(is_auth_failure_line(SyncBackend::Smb, SMB_AUTH_LINE));
    assert!(is_auth_failure_line(SyncBackend::Sftp, SFTP_AUTH_LINE));
    assert!(is_auth_failure_line(SyncBackend::Webdav, WEBDAV_AUTH_LINE));

    // level 不对、后端不对都不算：SMB/SFTP 是 critical，WebDAV 是 error。
    assert!(!is_auth_failure(
        SyncBackend::Smb,
        "error",
        "couldn't connect SMB: response error: The attempted logon is invalid. This is either due to a bad username or authentication information."
    ));
    assert!(!is_auth_failure(
        SyncBackend::Webdav,
        "critical",
        "error listing: couldn't list files: Not Authorized: 401 Unauthorized"
    ));
    assert!(!is_auth_failure_line(SyncBackend::Smb, SFTP_AUTH_LINE));
    assert!(!is_auth_failure_line(SyncBackend::Sftp, "not json at all"));
    assert!(!is_auth_failure_line(
        SyncBackend::Smb,
        r#"{"level":"info","msg":"something else"}"#
    ));
}

#[test]
fn bandwidth_is_unlimited_only_between_one_and_eight() {
    assert!(!is_free_bandwidth_time(59 * 60 + 59), "00:59:59 仍限速");
    assert!(is_free_bandwidth_time(3600), "01:00:00 起不限速");
    assert!(is_free_bandwidth_time(7 * 3600 + 59 * 60 + 59), "07:59:59 仍不限速");
    assert!(!is_free_bandwidth_time(8 * 3600), "08:00:00 恢复限速");
    assert!(!is_free_bandwidth_time(23 * 3600 + 59 * 60 + 59));
    assert!(is_free_bandwidth_time(86_400 + 3600), "次日 01:00 仍不限速");

    assert_eq!(effective_bandwidth_limit_mb(20, 0), 20);
    assert_eq!(effective_bandwidth_limit_mb(20, 3600), 0);
    assert_eq!(effective_bandwidth_limit_mb(20, 8 * 3600), 20);
    assert_eq!(effective_bandwidth_limit_mb(0, 0), 0);
}

#[test]
fn backend_encoding_tables_are_fixed() {
    assert_eq!(
        backend_encoding(SyncBackend::Smb),
        "Slash,LtGt,DoubleQuote,Colon,Question,Asterisk,Pipe,BackSlash,Ctl,RightSpace,RightPeriod,InvalidUtf8,Dot"
    );
    assert_eq!(backend_encoding(SyncBackend::Sftp), "Slash,Dot");
    assert_eq!(backend_encoding(SyncBackend::Webdav), "Slash,Dot");
}
