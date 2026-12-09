//! 事件源的测试。
//!
//! 两端能验的东西不一样：注册能不能成、`poll` 会不会按给定等待上限回来，这两件随时能验
//! （注册失败时实现会固定报 `Closed`，所以「不是 `Closed`」就等于「系统接受了这次注册」）。
//!
//! 回调到底会不会被调用，只能真改一次网络。所以那一条默认忽略，由环境变量指定一张
//! **不承载默认路由**的网卡，手动执行。

#[cfg(windows)]
#[test]
fn registration_succeeds_and_poll_returns_within_the_wait() {
    use std::time::{Duration, Instant};

    use mooring_core::{EventPoll, EventSource};
    use mooring_platform_win::watch::InterfaceWatcher;

    let source = InterfaceWatcher::new();
    let started = Instant::now();
    let polled = source.poll(Duration::from_millis(200));
    let waited = started.elapsed();

    assert_ne!(
        polled,
        EventPoll::Closed,
        "注册失败会让这个实现报关闭；那样上层就只能退化为纯轮询"
    );
    assert!(
        waited < Duration::from_secs(5),
        "poll 必须按等待上限回来，否则关闭时会把整个进程拖住，实际 {waited:?}"
    );
}

/// 真关一次网卡，看通知会不会到。
///
/// ```text
/// MOORING_TOGGLE_NIC=19 cargo test -p mooring-platform-win --test watch -- --ignored
/// ```
///
/// 索引必须是**不承载默认路由**的那张网卡。动错一张，正在用的远程会话当场断开，而且
/// 这一侧看不到任何失败——只看到自己不再是应答的一方。
///
/// 为什么值得跑：这一层最容易「编译通过、运行时什么也不发生」。注册返回 0 只说明系统收下了
/// 回调地址，收到之后永不调用，代码看起来完全正常。
#[cfg(windows)]
#[ignore = "要关掉再打开一张网卡，手动执行"]
#[test]
fn a_real_interface_change_reaches_the_callback() {
    use std::time::Duration;

    use mooring_core::{EventPoll, EventSource};
    use mooring_platform_win::watch::InterfaceWatcher;

    let index: u32 = std::env::var("MOORING_TOGGLE_NIC")
        .expect("需要 MOORING_TOGGLE_NIC：一张不承载默认路由的网卡索引")
        .trim()
        .parse()
        .expect("网卡索引应当是数字");

    let source = InterfaceWatcher::new();
    assert_ne!(
        source.poll(Duration::from_millis(100)),
        EventPoll::Closed,
        "注册没成就测不到回调，先把注册修好"
    );

    // 关掉再打开。`Drop` 保证即使断言失败也会打开——一张被留在关闭状态的网卡，
    // 会成为下一次排查网络问题的新谜。
    let nic = NicSwitch { index };
    nic.disable();

    let mut seen = false;
    for _ in 0..5 {
        if let EventPoll::Event(_) = source.poll(Duration::from_secs(2)) {
            seen = true;
            break;
        }
    }
    assert!(
        seen,
        "网卡已经关掉了，回调一次都没到——注册成功不等于通知会来"
    );
}

/// 关掉再打开一张网卡，`Drop` 时无论如何都打开。
#[cfg(windows)]
struct NicSwitch {
    index: u32,
}

#[cfg(windows)]
impl NicSwitch {
    fn disable(&self) {
        let ok = self.run("Disable-NetAdapter");
        assert!(ok, "关不掉网卡 {}，测试的前提就不成立", self.index);
    }

    /// 失败不断言：`Drop` 里断言失败会在展开过程中再次展开，直接中止进程。
    ///
    /// 这两个 cmdlet 不接受 `-InterfaceIndex`，只能从管道喂。用索引而不是名字：这台机器上
    /// 网卡名是本地化的，从命令行传中文要另加一层编码约定，索引是纯数字，没有这个问题。
    fn run(&self, verb: &str) -> bool {
        std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!(
                    "Get-NetAdapter -InterfaceIndex {} | {verb} -Confirm:$false",
                    self.index
                ),
            ])
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

#[cfg(windows)]
impl Drop for NicSwitch {
    fn drop(&mut self) {
        let ok = self.run("Enable-NetAdapter");
        if !ok {
            eprintln!("网卡 {} 没能重新打开，需要手动处理", self.index);
        }
    }
}
