//! 时段限速：本机时区 1:00–8:00 不限速，其余时段按配置的 MB/s。
//! 按一天内秒数计算，边界取「含起点、不含终点」。

pub const FREE_WINDOW_START_HOUR: u32 = 1;
pub const FREE_WINDOW_END_HOUR: u32 = 8;
const SECONDS_PER_DAY: u32 = 24 * 60 * 60;

pub fn is_free_bandwidth_time(seconds_of_day: u32) -> bool {
    let hour = (seconds_of_day % SECONDS_PER_DAY) / 3600;
    (FREE_WINDOW_START_HOUR..FREE_WINDOW_END_HOUR).contains(&hour)
}

/// 返回此刻实际下发给引擎的限速值（0 表示不限）。
pub fn effective_bandwidth_limit_mb(configured_mb: u64, seconds_of_day: u32) -> u64 {
    if is_free_bandwidth_time(seconds_of_day) {
        0
    } else {
        configured_mb
    }
}
