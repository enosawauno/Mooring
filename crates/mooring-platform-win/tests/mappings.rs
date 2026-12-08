//! 映射表解析：一行一条，`本地|远程|状态`。
//!
//! 解析单独测，是因为它取代了 `net use` 的文本解析——后者的表头与状态词都是本地化的，
//! 换台中文系统就全变。这里锁住的是「不依赖任何自然语言」：字段位置固定，只认分隔符。

use std::path::Path;

use mooring_platform_win::mappings::parse;

#[test]
fn parses_one_line_per_mapping() {
    let text = "M:|\\\\nas\\media|OK\r\nN:|\\\\nas\\backup|Unavailable\r\n";
    let mounts = parse(text);
    assert_eq!(mounts.len(), 2);
    assert_eq!(mounts[0].mountpoint, Path::new("M:"));
    assert_eq!(mounts[0].source, "\\\\nas\\media");
    assert_eq!(mounts[0].fs_type, "smb");
    assert_eq!(mounts[1].mountpoint, Path::new("N:"));
}

#[test]
fn keeps_share_names_that_contain_spaces_and_chinese() {
    // 按空格切会把这两个都切碎；按 `|` 切才留得住。
    let text = "V:|\\\\nas\\macOS External|Unavailable\nX:|\\\\nas\\固态存储池|OK\n";
    let mounts = parse(text);
    assert_eq!(mounts.len(), 2);
    assert_eq!(mounts[0].source, "\\\\nas\\macOS External");
    assert_eq!(mounts[1].source, "\\\\nas\\固态存储池");
}

#[test]
fn skips_lines_that_are_not_mappings() {
    // 字段不足、空字段、完全空的行都不该造出条目：一条路径为空的假条目会让
    // 「这个挂载还在吗」永远判假。
    let text = "M:|\\\\nas\\media|OK\n\nnoise\nN:||OK\n:||Bad\n";
    let mounts = parse(text);
    assert_eq!(mounts.len(), 1, "只有第一行是有效映射");
    assert_eq!(mounts[0].mountpoint, Path::new("M:"));
}

#[test]
fn an_empty_table_is_an_empty_result_not_a_failure() {
    // 「表读出来了，里面没有」与「表没读出来」是两件事，后者在 `read()` 里表现为 `None`。
    assert!(parse("").is_empty());
}

/// 在真机上读一次：应当读得出来，且每条都像盘符或 UNC 路径。
///
/// 这条只在 Windows 上有意义；它顺带验 PowerShell 的路径与 UTF-8 输出是否成立。
#[cfg(windows)]
#[test]
fn reads_the_real_table_on_this_machine() {
    let mounts = mooring_platform_win::mappings::read().expect("本机映射表应当读得出来");
    for item in &mounts {
        let local = item.mountpoint.to_string_lossy();
        assert!(
            local.len() == 2 && local.ends_with(':'),
            "本地路径应当是盘符，读到的是 {local:?}"
        );
        assert!(
            item.source.starts_with("\\\\"),
            "远程路径应当是 UNC，读到的是 {:?}",
            item.source
        );
    }
}
