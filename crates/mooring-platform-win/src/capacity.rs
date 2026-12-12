//! 盘符容量：读一次 `GetDiskFreeSpaceEx`，按盘符缓存。
//!
//! 为什么不放在读挂载表那条路径上：这个调用要问服务器，也没有取消接口。挂在死映射上
//! 它会一直等在 redirector 自己收尾，而读表是每秒一次、结果直接喂给状态机——把不可取消
//! 的网络调用塞进去，等于让「盘还在不在」跟着服务器一起停摆。
//!
//! 所以只在挂载成功那一刻读一次（连接刚建好、服务器刚答过），之后读表只取缓存。
//! 代价写在明处：数值停在上一次挂载；不是本程序挂的盘没有值，界面因此不画容量环。
//! 两者都不参与状态判定。

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use mooring_core::Capacity;

/// 查询上限。到点先返回，那条线程留在原地等系统收尾——这条 API 没有取消接口，
/// 掐线程只会让连接表停在一个谁都不知道的状态里。
pub const TIMEOUT: Duration = Duration::from_secs(2);

fn cache() -> &'static Mutex<HashMap<char, Capacity>> {
    static CACHE: OnceLock<Mutex<HashMap<char, Capacity>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn attempts() -> &'static Mutex<HashSet<char>> {
    static ATTEMPTS: OnceLock<Mutex<HashSet<char>>> = OnceLock::new();
    ATTEMPTS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 这个盘符本次进程里还该不该补读一次。
///
/// 补读只针对「已经挂着、但本程序没挂过」的盘（升级前就存在的映射）。这类盘没有
/// 挂载动作可依附，只能在读表时补一次；每盘每进程一次是它的上限——失败就等下一次
/// 真挂载，不能让每秒一次的读表反复去问一台可能是僵尸的服务器。
pub fn claim_attempt(letter: char) -> bool {
    attempts()
        .lock()
        .map(|mut seen| seen.insert(letter))
        .unwrap_or(false)
}

/// 已缓存的容量。读表走这里，不发起任何 I/O。
pub fn cached(letter: char) -> Option<Capacity> {
    cache().lock().ok().and_then(|map| map.get(&letter).copied())
}

/// 丢掉某个盘符的缓存：卸载之后，那个字母上的数字不再属于任何人。
pub fn forget(letter: char) {
    if let Ok(mut map) = cache().lock() {
        map.remove(&letter);
    }
}

/// 读一次并写入缓存。读不到就清掉旧值——留上一次的数字比没有更误导。
pub fn refresh(letter: char, timeout: Duration) -> Option<Capacity> {
    let read = crate::connect::within(timeout, move || sys::query(letter)).flatten();
    match read {
        Some(capacity) => {
            if let Ok(mut map) = cache().lock() {
                map.insert(letter, capacity);
            }
            Some(capacity)
        }
        None => {
            forget(letter);
            None
        }
    }
}

#[cfg(test)]
pub(crate) fn remember(letter: char, capacity: Option<Capacity>) {
    if let Ok(mut map) = cache().lock() {
        match capacity {
            Some(value) => map.insert(letter, value),
            None => map.remove(&letter),
        };
    }
}

#[cfg(windows)]
mod sys {
    use mooring_core::Capacity;

    #[link(name = "kernel32")]
    extern "system" {
        /// 三个 `ULARGE_INTEGER` 出参：调用者可用量、总量、总空闲量。
        /// `ULARGE_INTEGER` 与 `u64` 同宽同对齐，按指针传不会错位；写窄一格就是越界写。
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }

    pub fn query(letter: char) -> Option<Capacity> {
        // 必须以分隔符结尾：不带尾巴时系统按当前目录解析，问到的可能是别的卷。
        let root: Vec<u16> = format!("{letter}:\\")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut free = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, &mut total_free)
        } != 0;
        // 总量为 0 当成读不到：界面会把 0 画成一个空环，看起来像盘是空的。
        if !ok || total == 0 {
            return None;
        }
        Some(Capacity { total, free })
    }
}

#[cfg(not(windows))]
mod sys {
    use mooring_core::Capacity;

    /// 这一端没有盘符，永远读不到。
    pub fn query(_letter: char) -> Option<Capacity> {
        None
    }
}
