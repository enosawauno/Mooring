//! 主机名反查：只在 Windows 上能真正返回，其它平台编译期就给 `None`。

use mooring_platform_win::connect::reverse_name;

/// 实机用例：本机回环一定能反查出名字（通常是机器名或 localhost）。
/// 反查是「换名字绕开被占的凭据条目」那条路的前提；它失效时，那条路会静默不生效。
#[test]
#[ignore = "要 Windows 与可用的名称解析，手动执行"]
fn the_loopback_address_reverses_to_a_name() {
    let name = reverse_name("127.0.0.1");
    println!("{name:?}");
    assert!(name.is_some(), "回环地址必须能反查出名字");
    assert!(!name.unwrap().trim().is_empty());
}

#[test]
fn a_non_numeric_host_has_no_reverse_name() {
    assert!(reverse_name("nas.invalid").is_none());
    assert!(reverse_name("").is_none());
}
