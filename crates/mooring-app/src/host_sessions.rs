//! 查/断某台服务器上现有的 SMB 连接（Windows 专有）。查询与实现都在平台层，
//! 这里只把结果换成界面用的形状，避免同一条 `Get-SmbConnection` 两处维护。

use crate::dto::HostSession;

#[cfg(windows)]
pub fn list(host: &str) -> Result<Vec<HostSession>, String> {
    mooring_platform_win::sessions::list(host).map(to_dto)
}

#[cfg(windows)]
pub fn disconnect(host: &str) -> Result<Vec<HostSession>, String> {
    mooring_platform_win::sessions::disconnect(host).map(to_dto)
}

#[cfg(windows)]
fn to_dto(rows: Vec<mooring_platform_win::sessions::Session>) -> Vec<HostSession> {
    rows.into_iter()
        .map(|row| HostSession {
            server: row.server,
            share: row.share,
            user: row.user,
        })
        .collect()
}

#[cfg(not(windows))]
pub fn list(_host: &str) -> Result<Vec<HostSession>, String> {
    Err("1219 只会出现在 Windows 上；这里没有可断开的连接".to_string())
}

#[cfg(not(windows))]
pub fn disconnect(_host: &str) -> Result<Vec<HostSession>, String> {
    Err("1219 只会出现在 Windows 上；这里没有可断开的连接".to_string())
}
