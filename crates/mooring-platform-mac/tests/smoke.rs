//! 集成测试：macOS 平台层的标识入口。

#[test]
fn platform_name_is_macos() {
    assert_eq!(mooring_platform_mac::platform_name(), "macos");
}
