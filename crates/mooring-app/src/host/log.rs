//! 单个共享的事件日志查询。放在子模块里，宿主本身已经贴着行数上限。

use crate::dto::ShareLogRow;
use crate::host_util::{lock, read_share_log};

use super::Host;

impl Host {
    /// 单个共享的事件日志，给详情页的「最近事件」用。
    pub fn share_log(&self, id: &str, limit: usize) -> Result<Vec<ShareLogRow>, String> {
        let live = lock(&self.live);
        let meta = live
            .metas
            .iter()
            .chain(live.disabled.iter())
            .find(|meta| meta.id == id)
            .ok_or_else(|| format!("没有这个共享：{id}"))?;
        let host = meta.host.clone();
        let share = meta.share.clone();
        drop(live);
        Ok(read_share_log(&self.state_dir, &host, &share, limit))
    }
}
