//! 集成测试：核心层对外的版本入口。

#[test]
fn version_is_not_empty() {
    assert!(!mooring_core::version().is_empty());
}
