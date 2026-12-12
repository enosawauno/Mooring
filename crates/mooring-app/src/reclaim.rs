//! 把同一共享的旧挂载挪到托管路径。
//!
//! macOS 对同一个 SMB 共享（同主机、同账号、同共享名）只保留一条挂载。共享已经挂在
//! `~/MooringMount/WindowsShare` 时，要求挂到 `~/MooringMount/SN 640` 的 NetFS 调用会复用旧
//! 挂载并返回成功，配置路径永远空着。只有用户显式点「重试 / 挂载」才走到这里，自动探测
//! 与退避重试永远不会卸载任何东西。

use std::path::Path;

/// 卸载同一共享的异处挂载，为挂到配置路径让路。
///
/// 用普通卸载而不是 `-f`：这是用户还在用的卷，卸不掉就返回错误、什么都不动，
/// 让人先关掉占用它的窗口，不替他打断写入。
#[cfg(target_os = "macos")]
pub fn clear_other(host: &str, share: &str, mountpoint: &Path) -> Result<(), String> {
    let Some(other) = mooring_platform_mac::mounts::other_mount(host, share, mountpoint) else {
        return Ok(());
    };
    let outcome =
        mooring_platform_mac::mount::unmount_soft(&other, std::time::Duration::from_secs(8));
    if outcome.is_success() {
        return Ok(());
    }
    Err(format!(
        "同一共享还挂在 {}，没卸掉；先关掉占用它的窗口再重试",
        other.display()
    ))
}

#[cfg(not(target_os = "macos"))]
pub fn clear_other(_host: &str, _share: &str, _mountpoint: &Path) -> Result<(), String> {
    Ok(())
}
