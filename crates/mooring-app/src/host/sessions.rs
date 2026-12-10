//! 某台服务器现有连接的查询与断开。放在子模块里，宿主本身已经贴着行数上限。

use crate::dto::HostSession;
use crate::host_util::lock;

use super::Host;

impl Host {
    /// 读这台服务器上现有的连接。只读，不改任何东西。
    pub fn host_sessions(&self, id: &str) -> Result<Vec<HostSession>, String> {
        let host = self.host_of(id)?;
        crate::host_sessions::list(&host)
    }

    /// 断开这台服务器上的现有连接，然后排一次重试。用户点按钮才会走到这里。
    pub fn clear_host_sessions(&self, id: &str) -> Result<Vec<HostSession>, String> {
        let host = self.host_of(id)?;
        let cleared = crate::host_sessions::disconnect(&host)?;
        let _ = self.act(id, "retry");
        Ok(cleared)
    }

    fn host_of(&self, id: &str) -> Result<String, String> {
        let live = lock(&self.live);
        live.metas
            .iter()
            .chain(live.disabled.iter())
            .find(|meta| meta.id == id)
            .map(|meta| meta.host.clone())
            .ok_or_else(|| format!("没有这个共享：{id}"))
    }
}
