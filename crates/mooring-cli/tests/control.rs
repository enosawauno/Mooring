//! 控制文件的解析与消费。
//!
//! 这一层没有真机依赖，跑得快，所以把边界全测掉：写入方是手或脚本，出错方式是「写了个
//! 看不懂的东西」和「写到一半」。

use std::fs;
use std::path::PathBuf;

use mooring_cli::control::{index_of, parse, take};
use mooring_core::UserAction;

fn scratch(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("mooring-control-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("建临时目录");
    path
}

// ── 解析 ──────────────────────────────────────────────────────────────

#[test]
fn every_button_on_the_interface_has_a_word() {
    let text = "\
unmount a
mount a
retry a
disable a
enable a
resolve a
";
    let (commands, rejected) = parse(text);
    assert!(rejected.is_empty(), "不该有拒绝：{rejected:?}");
    let actions: Vec<UserAction> = commands.iter().map(|c| c.action).collect();
    assert_eq!(
        actions,
        vec![
            UserAction::Unmount,
            UserAction::Mount,
            UserAction::Retry,
            UserAction::Disable,
            UserAction::Enable,
            UserAction::Resolve,
        ],
        "界面上的每个按钮都要有对应的词，否则那条路只能靠重启进程"
    );
}

#[test]
fn comments_and_blank_lines_are_ignored() {
    let text = "# 这一行是说明\n\n   \nretry nas-media\n";
    let (commands, rejected) = parse(text);
    assert_eq!(
        commands,
        vec![mooring_cli::control::Command {
            id: "nas-media".to_string(),
            action: UserAction::Retry,
        }]
    );
    assert!(rejected.is_empty());
}

#[test]
fn an_unknown_word_is_reported_not_swallowed() {
    let (commands, rejected) = parse("retry-please nas\n");
    assert!(commands.is_empty());
    assert_eq!(rejected.len(), 1, "认不出的动作必须报出来");
    assert!(
        rejected[0].contains("retry-please"),
        "理由里要带上是哪个词：{rejected:?}"
    );
}

#[test]
fn a_line_without_an_action_is_reported() {
    let (commands, rejected) = parse("nas\n");
    assert!(commands.is_empty());
    assert_eq!(rejected.len(), 1);
    assert!(rejected[0].contains("缺目标"), "{rejected:?}");
}

#[test]
fn an_extra_word_is_reported() {
    // 多一个词多半是想写「对哪个目标」，而 id 已经在前面了——静默取前两个会执行一个
    // 用户没打算执行的动作。
    let (commands, rejected) = parse("retry nas now\n");
    assert!(commands.is_empty());
    assert_eq!(rejected.len(), 1, "{rejected:?}");
}

// ── 消费 ──────────────────────────────────────────────────────────────

#[test]
fn no_control_file_is_not_an_error() {
    let dir = scratch("absent");
    let (commands, rejected) = take(&dir).expect("没有文件不是错误");
    assert!(commands.is_empty() && rejected.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_half_written_file_is_left_alone() {
    // 没有结尾换行 = 写入方还在写。按断行解析会把 `retry` 读成 `ret`，然后报一条
    // 看不懂的拒绝，而真正的动作被吃掉。
    let dir = scratch("partial");
    fs::write(dir.join("control"), "retry nas").expect("写文件");
    let (commands, _) = take(&dir).expect("读得到");
    assert!(commands.is_empty(), "半行不该被执行");
    assert!(
        dir.join("control").exists(),
        "半行的文件要留着，等写入方写完"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_complete_file_is_consumed_once() {
    let dir = scratch("once");
    fs::write(dir.join("control"), "retry nas\n").expect("写文件");

    let (first, _) = take(&dir).expect("读得到");
    assert_eq!(first.len(), 1);
    assert!(!dir.join("control").exists(), "收走之后就不该还在");

    let (second, _) = take(&dir).expect("第二次读得到");
    assert!(second.is_empty(), "同一个动作不能执行两遍");
    assert!(
        !dir.join("control.taken").exists(),
        "中间文件要清掉，否则下一次会把它当成控制文件"
    );
    let _ = fs::remove_dir_all(&dir);
}

// ── 目标定位 ──────────────────────────────────────────────────────────

#[test]
fn a_target_is_found_by_its_configured_id() {
    let ids = vec!["nas-media".to_string(), "nas-docs".to_string()];
    assert_eq!(index_of(&ids, "nas-docs"), Some(1));
    assert_eq!(index_of(&ids, "nas"), None, "前缀不算匹配");
}
