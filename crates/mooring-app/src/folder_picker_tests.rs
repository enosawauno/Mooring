use super::{escape_applescript, escape_powershell, parse_mac_path, parse_path};

#[test]
fn a_cancelled_dialog_yields_no_path() {
    assert_eq!(parse_path(""), None);
    assert_eq!(parse_path("  \n"), None);
    assert_eq!(parse_mac_path(""), None);
}

#[test]
fn mac_folder_path_loses_only_the_trailing_slash() {
    assert_eq!(
        parse_mac_path("/Users/me/Documents/\n").as_deref(),
        Some("/Users/me/Documents")
    );
    assert_eq!(parse_mac_path("/\n").as_deref(), Some("/"));
    assert_eq!(
        parse_path("D:\\Data\\Mooring Sync").as_deref(),
        Some("D:\\Data\\Mooring Sync")
    );
}

#[test]
fn quotes_in_an_initial_path_do_not_break_the_scripts() {
    assert_eq!(escape_applescript("/tmp/a\"b"), "/tmp/a\\\"b");
    assert_eq!(escape_applescript("/tmp/a\\b"), "/tmp/a\\\\b");
    assert_eq!(escape_powershell("D:\\it's"), "D:\\it''s");
}
