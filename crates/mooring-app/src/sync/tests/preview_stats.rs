use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mooring-preview-stats-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建不出临时目录");
    dir
}

#[cfg(unix)]
#[test]
fn excluded_files_are_total_minus_the_rule_filtered_listing() {
    use std::os::unix::fs::PermissionsExt;

    use super::preview_stats::count_excluded_files;

    let dir = scratch("count");
    let script = dir.join("rclone");
    let body = r#"#!/bin/sh
case "$*" in
  *--files-only*) ;;
  *) echo "missing --files-only" >&2; exit 6 ;;
esac
case "$*" in
  *--filter*) printf 'a.txt\nb/c.md\n' ;;
  *) printf 'a.txt\nb/c.md\nd.ts\ne.ts\n' ;;
esac
"#;
    std::fs::write(&script, body).expect("写不进假 rclone");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let rules = vec![
        "- *.ts".to_string(),
        "+ /**".to_string(),
        "- **".to_string(),
    ];
    let count = count_excluded_files(&script, &dir, &rules).expect("应当统计成功");
    assert_eq!(count, 2, "5 个源文件被规则挡掉 2 个 TS");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_failing_listing_returns_an_error_instead_of_a_bogus_count() {
    use std::os::unix::fs::PermissionsExt;

    use super::preview_stats::count_excluded_files;

    let dir = scratch("fail");
    let script = dir.join("rclone");
    std::fs::write(&script, "#!/bin/sh\nexit 3\n").expect("写不进假 rclone");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let rules = vec!["- *.ts".to_string()];
    assert!(count_excluded_files(&script, &dir, &rules).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn partial_listing_with_exit_six_still_counts_the_files_it_listed() {
    use std::os::unix::fs::PermissionsExt;

    use std::time::Duration;

    use super::preview_stats::{count_excluded_files, COUNT_TIMEOUT};

    assert!(
        COUNT_TIMEOUT >= Duration::from_secs(60),
        "整盘上百万文件的无过滤列表会超过半分钟，统计超时要留够时间"
    );
    let dir = scratch("partial");
    let script = dir.join("rclone");
    // 无过滤那趟模拟整盘根目录：系统保护目录打不开，rclone 列完其余文件后以 6 退出。
    let body = r#"#!/bin/sh
case "$*" in
  *--filter*) printf 'a.txt\nb/c.md\n'; exit 0 ;;
  *) printf 'a.txt\nb/c.md\nd.ts\ne.ts\n'; exit 6 ;;
esac
"#;
    std::fs::write(&script, body).expect("写不进假 rclone");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let rules = vec!["- *.ts".to_string()];
    let count = count_excluded_files(&script, &dir, &rules).expect("次要错误仍应统计成功");
    assert_eq!(count, 2, "退出码 6 但已列出的文件要照常参与差值");
    let _ = std::fs::remove_dir_all(&dir);
}
