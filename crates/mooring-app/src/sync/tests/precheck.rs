use mooring_cli::sync::CaseScan;
use mooring_cli::{parse, SyncBackend, SyncTask};

use super::precheck::{
    clear_case_exclusions, detect_case_conflicts, detect_case_plan, excluded_paths,
    precheck_warning, preview_excluded_paths, read_case_exclusions, run_precheck,
    save_case_exclusions, task_case_exclusions, CasePlan, CaseRename,
};
use super::sftp_keys::{write_host_keys, HostKey};

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mooring-precheck-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

fn lines(items: &[&str]) -> std::vec::IntoIter<String> {
    items.iter().map(|item| item.to_string()).collect::<Vec<_>>().into_iter()
}

fn has_group(scan: &CaseScan, group: &[&str]) -> bool {
    let wanted: Vec<String> = group.iter().map(|item| item.to_string()).collect();
    scan.collisions.contains(&wanted)
}

#[test]
fn conflicts_are_found_within_and_across_both_sides_by_directory() {
    let mut source = lines(&[
        "A.txt",
        "a.txt",
        "Docs/",
        "docs/",
        "sub/",
        "Docs/a.md",
        "docs/b.md",
        "sub/File.TXT",
        "sub/file.txt",
    ]);
    let mut target = lines(&["A.txt", "Docs/", "docs/", "Only/", "Only/x.txt", "docs/b.md"]);
    let scan = detect_case_conflicts(&mut source, &mut target, 100_000);

    assert!(has_group(&scan, &["A.txt", "a.txt"]), "{:?}", scan.collisions);
    assert!(has_group(&scan, &["Docs", "docs"]), "{:?}", scan.collisions);
    assert!(
        has_group(&scan, &["sub/File.TXT", "sub/file.txt"]),
        "{:?}",
        scan.collisions
    );
    assert!(scan.skipped_dirs.is_empty());
    assert_eq!(scan.collisions.len(), 3, "{:?}", scan.collisions);
}

#[test]
fn a_name_only_on_one_side_versus_the_other_still_collides() {
    let mut source = lines(&["Readme.md"]);
    let mut target = lines(&["readme.md"]);
    let scan = detect_case_conflicts(&mut source, &mut target, 100_000);
    assert!(has_group(&scan, &["Readme.md", "readme.md"]), "{:?}", scan.collisions);
}

#[test]
fn identical_names_on_both_sides_are_not_a_conflict() {
    let mut source = lines(&["same.txt", "Docs/", "Docs/x.md"]);
    let mut target = lines(&["same.txt", "Docs/", "Docs/x.md"]);
    let scan = detect_case_conflicts(&mut source, &mut target, 100_000);
    assert!(scan.collisions.is_empty(), "{:?}", scan.collisions);
}

#[test]
fn a_directory_over_the_entry_limit_is_skipped_and_reported() {
    let mut source = lines(&["big/", "big/a", "big/b", "big/c", "small/", "small/x"]);
    let mut target = lines(&[]);
    let scan = detect_case_conflicts(&mut source, &mut target, 2);
    assert!(scan.collisions.is_empty());
    assert_eq!(scan.skipped_dirs, vec!["big".to_string()]);
}

#[test]
fn directory_entries_with_trailing_slashes_keep_their_names() {
    let mut source = lines(&["Foo/", "foo/"]);
    let mut target = lines(&[]);
    let scan = detect_case_conflicts(&mut source, &mut target, 100_000);
    assert!(has_group(&scan, &["Foo", "foo"]), "{:?}", scan.collisions);
}

#[test]
fn file_conflicts_rename_the_new_side_with_conflict_suffix() {
    // 目标已有小写，源新增大写：改写新增的大写文件，保留扩展名和原大小写。
    let mut source = lines(&["IMG_001.JPG", "notes.txt"]);
    let mut target = lines(&["img_001.jpg"]);
    let plan = detect_case_plan(&mut source, &mut target, 100_000);
    assert_eq!(
        plan.renames,
        vec![CaseRename {
            from: "IMG_001.JPG".into(),
            to: "IMG_001_conflict.JPG".into()
        }]
    );
    assert!(plan.dir_exclusions.is_empty());

    // 目标没有同名项：源的两个大小写变体保留排序靠前的一个，另一个加后缀。
    let mut source = lines(&["IMG_001.JPG", "img_001.jpg"]);
    let mut target = lines(&[]);
    let plan = detect_case_plan(&mut source, &mut target, 100_000);
    assert_eq!(
        plan.renames,
        vec![CaseRename {
            from: "img_001.jpg".into(),
            to: "img_001_conflict.jpg".into()
        }]
    );
}

#[test]
fn conflict_suffix_skips_taken_names_and_keeps_incrementing() {
    let mut source = lines(&[
        "P.JPG",
        "p.jpg",
        "p_conflict.jpg",
        "p_conflict-2.jpg",
    ]);
    let mut target = lines(&[]);
    let plan = detect_case_plan(&mut source, &mut target, 100_000);
    assert_eq!(
        plan.renames,
        vec![CaseRename {
            from: "p.jpg".into(),
            to: "p_conflict-3.jpg".into()
        }]
    );

    // 同一个目录里再新增一个不同名冲突也按已占用情况继续往后排。
    let mut source = lines(&["A_1.txt", "a_1.txt", "A_2.txt", "a_2.txt"]);
    let mut target = lines(&[]);
    let plan = detect_case_plan(&mut source, &mut target, 100_000);
    assert_eq!(
        plan.renames,
        vec![
            CaseRename {
                from: "a_1.txt".into(),
                to: "a_1_conflict.txt".into()
            },
            CaseRename {
                from: "a_2.txt".into(),
                to: "a_2_conflict.txt".into()
            }
        ]
    );
}

#[test]
fn directory_conflicts_are_still_excluded_as_a_whole() {
    let mut source = lines(&["Docs/", "Docs/a.md"]);
    let mut target = lines(&["docs/", "docs/b.md"]);
    let plan = detect_case_plan(&mut source, &mut target, 100_000);
    assert!(plan.renames.is_empty(), "{:?}", plan.renames);
    assert_eq!(plan.dir_exclusions, vec!["Docs".to_string(), "docs".to_string()]);
}

#[test]
fn precheck_failures_are_summarized_without_raw_rclone_stderr() {
    let warning = precheck_warning(
        "rclone lsf 退出码 1：ERROR : System Volume Information: open: permission denied",
    );
    assert!(warning.contains("大小写冲突检测未完成"));
    assert!(warning.contains("无权限读取"));
    assert!(warning.contains("不影响同步"));
    assert!(!warning.contains("rclone"));
    assert!(!warning.contains("permission denied"));
}

#[test]
fn partial_lsf_permission_stderr_is_reduced_to_one_short_sentence() {
    // M-0054 现场：整盘根目录下 .TemporaryItems / .Trashes 等系统目录无权限，
    // rclone lsf 以 6 退出并把大段 NOTICE/ERROR 原文写进 stderr；弹窗只能显示一句人话。
    let raw = "rclone lsf 退出码 6: 2026/12/21 00:15:34 NOTICE: Config file \"/Users/demo/.config/rclone/rclone.conf\" not found - using defaults 2026/12/21 00:15:34 ERROR : .TemporaryItems: failed to open directory \"TemporaryItems\": open /mnt/disk/TemporaryItems: permission denied 2026/12/21 00:15:34 ERROR : .Trashes: failed to open directory \"Trashes\": open /mnt/disk/Trashes: permission denied 2026/12/21 00:15:34 NOTICE: .fseventsd: Can't follow symlink without -L/--copy-links";
    let warning = precheck_warning(raw);
    assert_eq!(
        warning, "大小写冲突检测未完成：源或目标里有文件夹无权限读取（不影响同步）",
        "整段 rclone 原文只能总结成一句"
    );
    assert!(!warning.contains("退出码") && !warning.contains("/mnt/"));
}

#[test]
fn exclusions_round_trip_and_flatten_to_paths() {
    let dir = scratch("persist");
    let plan = CasePlan {
        collisions: vec![
            vec!["A.txt".into(), "a.txt".into()],
            vec!["sub/Foo".into(), "sub/foo".into()],
        ],
        skipped_dirs: vec!["big".into()],
        renames: vec![CaseRename {
            from: "A.txt".into(),
            to: "A_conflict.txt".into(),
        }],
        dir_exclusions: vec!["sub/Foo".into(), "sub/foo".into()],
    };
    save_case_exclusions(&dir, "t", &plan, 1234).expect("应当存得进");
    let task = task_case_exclusions(&dir, "t");
    assert_eq!(task.groups, plan.collisions);
    assert_eq!(task.renames, plan.renames);
    assert_eq!(task.skipped_dirs, vec!["big".to_string()]);
    assert_eq!(task.at_ms, 1234);
    assert_eq!(
        excluded_paths(&dir, "t"),
        vec!["A.txt".to_string(), "sub/Foo".to_string(), "sub/foo".to_string()]
    );
    assert_eq!(
        preview_excluded_paths(&dir, "t"),
        vec!["sub/Foo".to_string(), "sub/foo".to_string()]
    );

    // 新结果整体替换旧排除表（用户改名后重检解除）。
    let empty = CasePlan::default();
    save_case_exclusions(&dir, "t", &empty, 2000).expect("应当存得进");
    assert!(read_case_exclusions(&dir)["t"].groups.is_empty());
    assert!(excluded_paths(&dir, "t").is_empty());
    assert!(preview_excluded_paths(&dir, "t").is_empty());

    clear_case_exclusions(&dir, "t").expect("应当清得掉");
    assert!(!read_case_exclusions(&dir).contains_key("t"));
    let _ = std::fs::remove_dir_all(&dir);
}

fn sftp_task(host: &str, port: u16) -> SyncTask {
    let text = format!(
        r#"{{"targets":[],"sync":{{"tasks":[{{
            "id":"t","source":"/src","backend":"sftp","host":"{host}","port":{port},"path":"docs",
            "tree":[{{"path":"docs","included":true,"dir":true}}]
        }}]}}}}"#
    );
    parse(&text).expect("配置应当解析成功").sync.tasks.into_iter().next().expect("有一个任务")
}

fn sample_key() -> HostKey {
    HostKey {
        key_type: "ssh-ed25519".to_string(),
        key: "AAAAC3NzaC1lZDI1NTE5AAAAIAHgP0bm3aWOc0G6awvB0kNZ+osFhgyIhBcvFrIGRTky".to_string(),
        line: "nas ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAHgP0bm3aWOc0G6awvB0kNZ+osFhgyIhBcvFrIGRTky"
            .to_string(),
        fingerprint: "SHA256:Re4dXPn5htMnd7PJOxKzXPjSRgmK8qOJrhFwQB7WH/s".to_string(),
    }
}

#[cfg(unix)]
#[test]
fn run_precheck_streams_lists_through_rclone_with_inline_host_keys_and_persists() {
    use std::os::unix::fs::PermissionsExt;

    use super::launch::RemoteAuth;

    let dir = scratch("e2e");
    let task = sftp_task("nas.lan", 2222);
    assert_eq!(task.backend, SyncBackend::Sftp);
    write_host_keys(&dir, "nas.lan", 2222, &[sample_key()]).expect("写不进主机密钥");

    let script = dir.join("rclone");
    let body = r#"#!/bin/sh
args="$*"
case "$args" in
  *--config*) echo "unexpected --config" >&2; exit 6 ;;
esac
case "$args" in
  *"System Volume Information/"*) ;;
  *) echo "missing system exclude" >&2; exit 10 ;;
esac
if [ -n "$RCLONE_CONFIG_MOORING_HOST_KEYS" ]; then echo "env host_keys leaked" >&2; exit 9; fi
target=""
for a in "$@"; do target="$a"; done
case "$target" in
  :sftp,*)
    case "$target" in
      *'host_keys="ssh-ed25519 AAAAC3'*) ;;
      *) echo "missing inline host_keys: $target" >&2; exit 7 ;;
    esac
    case "$target" in
      *known_hosts*) echo "host_keys path leaked: $target" >&2; exit 8 ;;
    esac
    printf 'A.txt\n' ;;
  *) printf 'A.txt\na.txt\nDocs/\ndocs/\n' ;;
esac
"#;
    std::fs::write(&script, body).expect("写不进假 rclone");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OBSCURED".to_string(),
    };
    let plan = run_precheck(&task, &dir, &auth, &script, 777).expect("预检应当通过");
    let scan = plan.scan();
    assert!(has_group(&scan, &["A.txt", "a.txt"]), "{:?}", scan.collisions);
    assert!(has_group(&scan, &["Docs", "docs"]), "{:?}", scan.collisions);
    assert_eq!(
        plan.renames,
        vec![CaseRename {
            from: "a.txt".into(),
            to: "a_conflict.txt".into()
        }]
    );
    assert_eq!(task_case_exclusions(&dir, "t").at_ms, 777);
    assert_eq!(
        excluded_paths(&dir, "t"),
        vec!["Docs".to_string(), "a.txt".to_string(), "docs".to_string()]
    );
    assert_eq!(
        preview_excluded_paths(&dir, "t"),
        vec!["Docs".to_string(), "docs".to_string()]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn run_precheck_reports_a_failing_lsf_process() {
    use std::os::unix::fs::PermissionsExt;

    use super::launch::RemoteAuth;

    let dir = scratch("e2e-fail");
    let script = dir.join("rclone");
    std::fs::write(
        &script,
        "#!/bin/sh\necho 'connection refused' >&2\nexit 3\n",
    )
    .expect("写不进假 rclone");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let task = sftp_task("nas.lan", 22);
    write_host_keys(&dir, "nas.lan", 22, &[sample_key()]).unwrap();
    let auth = RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OBSCURED".to_string(),
    };
    let err = match run_precheck(&task, &dir, &auth, &script, 1) {
        Ok(_) => panic!("lsf 失败应当报错"),
        Err(err) => err,
    };
    assert!(err.contains("rclone lsf"), "{err}");
    assert!(read_case_exclusions(&dir).get("t").is_none(), "失败不应该写排除表");
    let _ = std::fs::remove_dir_all(&dir);
}
