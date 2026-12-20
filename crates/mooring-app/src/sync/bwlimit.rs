//! 全局限速下发：1:00–8:00 不限速，其余按配置 MB/s；设置变更、任务启动、
//! 边界切换与唤醒后强制重下发。

use mooring_cli::sync::effective_bandwidth_limit_mb;

use super::rc::{RcClient, RcError};

/// 换算成 `core/bwlimit` 的 rate 文本：0 表示不限。
pub fn rate_text(configured_mb: u64, seconds_of_day: u32) -> String {
    let effective = effective_bandwidth_limit_mb(configured_mb, seconds_of_day);
    if effective == 0 {
        "0".to_string()
    } else {
        format!("{effective}M")
    }
}

#[derive(Debug, Default)]
pub struct BandwidthApplier {
    last_sent: Option<String>,
}

impl BandwidthApplier {
    pub fn new() -> Self {
        BandwidthApplier::default()
    }

    pub fn last_sent(&self) -> Option<&str> {
        self.last_sent.as_deref()
    }

    /// 相同速率默认不重发；`force`（设置变更、任务启动、唤醒后）强制下发。
    pub fn apply(
        &mut self,
        client: &RcClient,
        configured_mb: u64,
        seconds_of_day: u32,
        force: bool,
    ) -> Result<bool, RcError> {
        let rate = rate_text(configured_mb, seconds_of_day);
        if !force && self.last_sent.as_deref() == Some(rate.as_str()) {
            return Ok(false);
        }
        client.set_bwlimit(&rate)?;
        self.last_sent = Some(rate);
        Ok(true)
    }
}
