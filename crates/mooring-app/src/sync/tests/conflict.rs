use std::path::{Path, PathBuf};

use super::conflict::{
    clear_policy, load_policy, save_policy, scan_diff, ConflictChoice, ConflictPolicy, CopyPhase,
    OverwriteEntry,
};
use super::launch::RemoteAuth;

fn sync_task(backend: &str, host: &str, port: u16) -> mooring_cli::SyncTask {
    let text = format!(
        r#"{{"targets":[],"sync":{{"tasks":[{{
            "id":"t","source":"/src","backend":"{backend}","host":"{host}","port":{port},"path":"p",
            "tree":[{{"path":"docs","included":true,"dir":true}}]
        }}]}}}}"#
    );
    mooring_cli::parse(&text)
        .expect("应当解析成功")
        .sync
        .tasks
        .into_iter()
        .next()
        .expect("有一个任务")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mooring-conflict-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

fn auth() -> RemoteAuth {
    RemoteAuth {
        username: "u".to_string(),
        obscured_password: "OB".to_string(),
    }
}

#[test]
fn policy_round_trips_per_task_and_clears() {
    let dir = scratch("policy");
    assert_eq!(load_policy(&dir, "a"), None);
    save_policy(&dir, "a", ConflictPolicy::Ignore).expect("应当保存");
    save_policy(&dir, "b", ConflictPolicy::Cutoff { cutoff_ms: 123 }).expect("应当保存");
    assert_eq!(load_policy(&dir, "a"), Some(ConflictPolicy::Ignore));
    assert_eq!(
        load_policy(&dir, "b"),
        Some(ConflictPolicy::Cutoff { cutoff_ms: 123 })
    );
    clear_policy(&dir, "a").expect("应当清除");
    assert_eq!(load_policy(&dir, "a"), None);
    assert_eq!(
        load_policy(&dir, "b"),
        Some(ConflictPolicy::Cutoff { cutoff_ms: 123 }),
        "清一个任务不能动其它任务的策略"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn policy_choice_rejects_pause_and_bad_cutoff() {
    assert_eq!(
        ConflictPolicy::from_choice("compare", None),
        Ok(ConflictPolicy::Compare)
    );
    assert_eq!(
        ConflictPolicy::from_choice("ignore", None),
        Ok(ConflictPolicy::Ignore)
    );
    assert_eq!(
        ConflictPolicy::from_choice("cutoff", Some(42)),
        Ok(ConflictPolicy::Cutoff { cutoff_ms: 42 })
    );
    assert!(ConflictPolicy::from_choice("cutoff", None).is_err());
    assert!(ConflictPolicy::from_choice("cutoff", Some(0)).is_err());
    assert!(ConflictPolicy::from_choice("pause", None).is_err());
    assert!(ConflictPolicy::from_choice("whatever", None).is_err());
}

#[test]
fn cutoff_choice_runs_new_files_first_then_only_recent_files() {
    let cutoff = 1_000_000;
    let phases = ConflictChoice::Cutoff { cutoff_ms: cutoff }.phases_at(cutoff + 5_000);
    assert_eq!(
        phases,
        vec![
            CopyPhase {
                ignore_existing: true,
                cutoff_ms: None
            },
            CopyPhase {
                ignore_existing: false,
                cutoff_ms: Some(cutoff)
            },
        ],
        "先只补新增，再按截止时间只覆盖不早于它的文件"
    );
    assert_eq!(
        ConflictChoice::Cutoff { cutoff_ms: cutoff }.phases_at(cutoff),
        vec![CopyPhase {
            ignore_existing: true,
            cutoff_ms: None
        }],
        "截止时间在未来时所有同名文件都算早于截止时间，不跑第二轮覆盖"
    );
    assert_eq!(
        ConflictChoice::IgnoreExisting.phases_at(0),
        vec![CopyPhase {
            ignore_existing: true,
            cutoff_ms: None
        }]
    );
    assert_eq!(
        ConflictChoice::Compare.phases_at(0),
        vec![CopyPhase {
            ignore_existing: false,
            cutoff_ms: None
        }]
    );
}

#[cfg(unix)]
fn write_script(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let script = dir.join("rclone");
    std::fs::write(&script, body).expect("写不进假 rclone");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[cfg(unix)]
#[test]
fn diff_splits_new_overwrite_same_and_target_only() {
    let dir = scratch("diff");
    let rclone = write_script(
        &dir,
        r#"#!/bin/sh
dir=$(dirname "$0")
case "$*" in
  *"/src"*)
    printf '[{"Path":"same.txt","Size":10,"ModTime":"2026-01-01T00:00:00Z"},{"Path":"new.txt","Size":5,"ModTime":"2026-12-20T00:00:00Z"},{"Path":"old-diff.txt","Size":20,"ModTime":"2026-01-02T00:00:00Z"},{"Path":"new-diff.txt","Size":30,"ModTime":"2026-12-21T10:00:00Z"}]'
    ;;
  *)
    printf '%s\n' "$*" >> "$dir/args.log"
    printf '[{"Path":"same.txt","Size":10,"ModTime":"2026-01-01T00:00:00Z"},{"Path":"old-diff.txt","Size":15,"ModTime":"2025-01-01T00:00:00Z"},{"Path":"new-diff.txt","Size":25,"ModTime":"2026-12-20T00:00:00Z"},{"Path":"target-only.txt","Size":9,"ModTime":"2026-01-01T00:00:00Z"}]'
    ;;
esac
"#,
    );
    let task = sync_task("smb", "nas.lan", 445);
    let rules = vec!["- *.tmp".to_string()];
    let diff = scan_diff(&rclone, &task, &dir, &auth(), &rules).expect("应当对比成功");
    assert_eq!(diff.target_files, 4, "目标共有 4 个文件");
    assert_eq!(diff.same_files, 1, "同名同大小同修改时间算相同");
    assert_eq!(diff.new_files, 1, "只有源有的算新增");
    assert_eq!(diff.new_bytes, 5, "新增字节只算新增文件");
    assert_eq!(diff.target_only, 1, "只有目标有的算目标独有");
    assert_eq!(diff.same_name, 3, "同名 = 相同 + 待覆盖");
    assert_eq!(
        diff.overwrite,
        vec![
            OverwriteEntry {
                modified_ms: 1_797_847_200_000,
                size: 30
            },
            OverwriteEntry {
                modified_ms: 1_767_312_000_000,
                size: 20
            },
        ],
        "覆盖候选按路径排序，带源端修改时间与源端大小"
    );
    let logged = std::fs::read_to_string(dir.join("args.log")).expect("目标侧应当被列一次");
    assert!(
        logged.contains("--filter - *.tmp"),
        "目标侧要套同一套过滤规则，避免被排除的文件干扰统计：{logged}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn diff_treats_a_missing_target_directory_as_empty() {
    let dir = scratch("missing-target");
    let rclone = write_script(
        &dir,
        r#"#!/bin/sh
case "$*" in
  *"/src"*)
    printf '[{"Path":"a.txt","Size":4,"ModTime":"2026-01-01T00:00:00Z"}]'
    ;;
  *)
    printf '[\n'
    printf '2026/12/21 00:00:00 ERROR : error listing: directory not found\n' >&2
    exit 3
    ;;
esac
"#,
    );
    let task = sync_task("smb", "nas.lan", 445);
    let diff =
        scan_diff(&rclone, &task, &dir, &auth(), &[]).expect("目标目录不存在应按空目标继续对比");
    assert_eq!(diff.target_files, 0);
    assert_eq!(diff.new_files, 1, "目标为空时源端文件全部算新增");
    assert_eq!(diff.new_bytes, 4);
    assert_eq!(diff.target_only, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn diff_reports_non_missing_target_listing_failures() {
    let dir = scratch("target-error");
    let rclone = write_script(
        &dir,
        r#"#!/bin/sh
case "$*" in
  *"/src"*)
    printf '[{"Path":"a.txt","Size":4,"ModTime":"2026-01-01T00:00:00Z"}]'
    ;;
  *)
    printf '[\n'
    printf '2026/12/21 00:00:00 ERROR : error listing: permission denied\n' >&2
    exit 3
    ;;
esac
"#,
    );
    let task = sync_task("smb", "nas.lan", 445);
    let err = scan_diff(&rclone, &task, &dir, &auth(), &[]).expect_err("读取失败要报出来");
    assert!(
        err.contains("认证失败"),
        "错误要转成可读原因且不露连接串：{err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn diff_tolerates_timestamp_precision_truncation() {
    let dir = scratch("mtime");
    let rclone = write_script(
        &dir,
        r#"#!/bin/sh
case "$*" in
  *"/src"*)
    printf '[{"Path":"within.txt","Size":7,"ModTime":"2026-01-01T00:00:00.900000000Z"},{"Path":"apart.txt","Size":9,"ModTime":"2026-01-01T00:00:05.000000000Z"}]'
    ;;
  *)
    printf '[{"Path":"within.txt","Size":7,"ModTime":"2026-01-01T00:00:00.100000000Z"},{"Path":"apart.txt","Size":9,"ModTime":"2026-01-01T00:00:00.000000000Z"}]'
    ;;
esac
"#,
    );
    let task = sync_task("smb", "nas.lan", 445);
    let diff = scan_diff(&rclone, &task, &dir, &auth(), &[]).expect("应当对比成功");
    assert_eq!(diff.same_files, 1, "1 秒内的截断差要算相同，不能报成覆盖");
    assert_eq!(diff.overwrite.len(), 1, "相差超过容差的才算覆盖");
    assert_eq!(diff.overwrite[0].size, 9);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn smb_target_matches_case_variant_names() {
    let dir = scratch("casefold");
    let rclone = write_script(
        &dir,
        r#"#!/bin/sh
case "$*" in
  *"/src"*)
    printf '[{"Path":"Photo.jpg","Size":10,"ModTime":"2026-01-01T00:00:00.500000000Z"}]'
    ;;
  *)
    printf '[{"Path":"photo.jpg","Size":10,"ModTime":"2026-01-01T00:00:00.000000000Z"}]'
    ;;
esac
"#,
    );
    let smb = sync_task("smb", "nas.lan", 445);
    let diff = scan_diff(&rclone, &smb, &dir, &auth(), &[]).expect("应当对比成功");
    assert_eq!(
        diff.same_files, 1,
        "SMB 目标大小写不敏感，大小写不同也算同名"
    );
    assert_eq!(diff.new_files, 0);
    assert_eq!(diff.target_only, 0, "不能把同一个文件拆成新增加目标独有");
    assert_eq!(diff.same_name, 1);
    let _ = std::fs::remove_dir_all(&dir);
}
