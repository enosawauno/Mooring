//! 凭据文件 → 平台层查表函数。放在子模块里是因为宿主本身已经贴着行数上限。

use std::sync::Arc;

use super::{HostPlatform, VaultRef};

/// 把凭据文件包成平台层要的那个查表函数。
///
/// 解不开时返回 `None`（当作没录过），同时把原因打到终端：挂载会失败成 `AuthRejected`，
/// 界面据此提示「重新输入密码」，与「从来没录过」走同一条路。
pub(super) fn platform_with(vault: Arc<VaultRef>) -> HostPlatform {
    HostPlatform::with_credentials(Arc::new(move |host: &str| match vault.get() {
        Some(vault) => match vault.get(host) {
            Ok(secret) => secret.map(|s| (s.user, s.password)),
            Err(reason) => {
                eprintln!("凭据取不出来：{reason}");
                None
            }
        },
        None => None,
    }))
}
