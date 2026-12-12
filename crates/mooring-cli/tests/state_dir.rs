//! 状态目录的取舍：指到空目录时回落到默认目录。

use std::path::PathBuf;

use mooring_cli::run::choose_state_dir;

fn path(s: &str) -> Option<PathBuf> {
    Some(PathBuf::from(s))
}

#[test]
fn a_given_dir_with_config_is_used() {
    assert_eq!(
        choose_state_dir(path("/tmp/state"), true, true, false, path("/home/u/state")),
        path("/tmp/state")
    );
}

#[test]
fn an_existing_dir_without_config_falls_back_to_default() {
    // 这是最常见的误用：照着隔离规则指了个临时目录，里面没有配置。
    assert_eq!(
        choose_state_dir(path("/tmp/state"), false, true, false, path("/home/u/state")),
        path("/home/u/state")
    );
}

#[test]
fn an_explicit_config_path_keeps_the_given_dir() {
    assert_eq!(
        choose_state_dir(path("/tmp/state"), false, true, true, path("/home/u/state")),
        path("/tmp/state")
    );
}

#[test]
fn a_missing_dir_is_created_and_used() {
    assert_eq!(
        choose_state_dir(path("/tmp/fresh"), false, false, false, path("/home/u/state")),
        path("/tmp/fresh")
    );
}

#[test]
fn no_override_means_default() {
    assert_eq!(
        choose_state_dir(None, false, false, false, path("/home/u/state")),
        path("/home/u/state")
    );
}
