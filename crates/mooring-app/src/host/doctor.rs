//! 诊断：名字、端口、共享、凭据四步。
//!
//! 与「探测」分开放：这里是用户点出来的一次性检查，探测是后台常驻的。
//! 放在子模块里，是因为宿主本身已经贴着行数上限。
//!
//! 名字解析与端口各有一段硬超时，最坏要等五秒。这段等待不能留在锁里：
//! 界面每秒取一次快照，锁一被占住，整窗跟着发僵，看起来就是点不动。

use crate::dto::DoctorView;
use crate::host_util::lock;

use super::Host;

impl Host {
    /// 前三步现测，第四步用最近一次探测的结论——探测本来就不提交密码，所以「凭据」
    /// 一步只能回答「服务器有没有拒」，不能回答「密码对不对」。这一点必须写清楚，
    /// 否则用户会去改一个本来正确的密码。
    pub fn diagnose(&self, id: &str) -> Result<DoctorView, String> {
        // 锁里只做取值：探测要等网络，持锁等会让每秒一次的快照排在后面。
        let (share, host, last) = {
            let live = lock(&self.live);
            let index = live
                .metas
                .iter()
                .position(|meta| meta.id == id)
                .ok_or_else(|| format!("没有这个共享：{id}"))?;
            let meta = &live.metas[index];
            let last = live
                .engine
                .as_ref()
                .map(|engine| engine.snapshot())
                .and_then(|entries| entries.get(index).and_then(|entry| entry.last));
            (meta.share.clone(), meta.host.clone(), last)
        };

        Ok(crate::diagnose::report(&share, &host, last))
    }
}

// 时序必须被外部测试文件锁住，不能只留内联用例。
#[cfg(test)]
#[path = "doctor_tests.rs"]
mod tests;
