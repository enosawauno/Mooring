//! 改一条已有的共享：写回配置，必要时先拆掉旧挂载。
//!
//! 拆在子模块里只为让 `host.rs` 不掉进行数上限——判定与顺序都跟原来一样。
//! 挂载点变了（Windows 上就是换盘符）必须先把旧那条断开：配置写完旧盘符还挂在
//! 系统里，用户会看到同一台服务器占了两个盘，还得自己去资源管理器删。
//!
//! 卸载失败只告警：配置已经落盘，报错会让人以为没保存。

use std::path::Path;

use mooring_core::platform::timeout::UNMOUNT;
use mooring_core::Platform;

use super::{lock, platform_with, Host};

pub(super) fn update(host: &Host, draft: crate::config_write::Draft) -> Result<(), String> {
    let old_mount = {
        let live = lock(&host.live);
        live.metas
            .iter()
            .find(|meta| meta.id == draft.id)
            .map(|meta| meta.mount.clone())
    };
    let new_mount = crate::config_write::normalize_mountpoint(&draft.mountpoint);
    crate::config_write::update(&host.config_path, &draft)?;
    if let Some(old) = mount_to_release(old_mount.as_deref(), &new_mount) {
        let platform = platform_with(host.vault.clone());
        let outcome = platform.unmount(Path::new(&old), UNMOUNT);
        if !outcome.is_success() {
            eprintln!("旧挂载 {old} 没拆掉：{outcome:?}");
        }
    }
    host.reload()
}

/// 改挂载点时要先拆掉的那条旧挂载。
///
/// 只在新旧不同、旧值非空时返回：值没变就没东西要拆；空值表示这条从来没挂过，
/// 拿空路径去调卸载只会喂给平台层一个没有意义的参数。
pub(super) fn mount_to_release(old: Option<&str>, new: &str) -> Option<String> {
    old.filter(|old| !old.is_empty() && *old != new)
        .map(str::to_string)
}

#[cfg(test)]
#[path = "../host_tests.rs"]
mod extra_tests;
