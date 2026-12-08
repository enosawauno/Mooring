//! 集成测试：Windows 平台层的标识入口。

#[test]
fn platform_name_is_windows() {
    assert_eq!(mooring_platform_win::platform_name(), "windows");
}
