//! 事件源：快照取哪些行、变化时会不会报、取不到时是否如实关闭。
//!
//! 不在这里改动本机网络——那会动到用户正在用的连接。改成从两个方向验：
//! 给一份「上一次的快照」看它会不会报变化，给一条不存在的命令看它会不会报关闭。
//! 快照提取单独测，因为误取一行就会变成每次都报「网络变了」。

use std::time::{Duration, Instant};

use mooring_core::{EventPoll, EventSource};
#[cfg(target_os = "macos")]
use mooring_core::Platform;
use mooring_platform_mac::watch::{signature, InterfaceWatcher};
#[cfg(target_os = "macos")]
use mooring_platform_mac::MacPlatform;

const SAMPLE: &str = "\
lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384
\tinet 127.0.0.1 netmask 0xff000000
en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tether f0:2f:74:6b:1e:22
\tinet 192.0.2.20 netmask 0xffffff00 broadcast 192.0.2.255
\tmedia: autoselect (1000baseT <full-duplex>)
\tstatus: active
";

#[test]
fn signature_keeps_names_addresses_and_status() {
    let parts = signature(SAMPLE);
    assert!(parts.contains(&"if:en0".to_string()));
    assert!(parts.contains(&"if:lo0".to_string()));
    assert!(parts.iter().any(|part| part.starts_with("inet ")));
    assert!(parts.contains(&"status: active".to_string()));
}

#[test]
fn signature_ignores_what_changes_on_its_own() {
    // 只改 ether、media 与 flags：这些随链路协商与网卡自身行为变化，
    // 算进快照就等于每次都报「网络变了」，每报一次多一轮探针。
    let drifted = SAMPLE
        .replace("f0:2f:74:6b:1e:22", "aa:bb:cc:dd:ee:ff")
        .replace("1000baseT", "100baseTX")
        .replace("8863", "8873");
    assert_eq!(
        signature(SAMPLE),
        signature(&drifted),
        "这几行变了不算网络变化"
    );
}

#[test]
fn signature_reacts_to_an_address_change() {
    let moved = SAMPLE.replace("192.0.2.20", "198.51.100.7");
    assert_ne!(signature(SAMPLE), signature(&moved), "换地址必须算变化");
}

#[cfg(target_os = "macos")]
#[test]
fn an_unchanged_network_reports_something_other_than_closed() {
    let source = InterfaceWatcher::new();
    let first = source.poll(Duration::from_millis(1));
    assert!(
        !matches!(first, EventPoll::Closed),
        "本机有 ifconfig，不该报没有事件源"
    );
    let second = source.poll(Duration::from_millis(60));
    assert!(
        matches!(second, EventPoll::Idle | EventPoll::Event(_)),
        "等一小会儿应报「没事发生」，实际 {second:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_changed_snapshot_raises_network_changed() {
    // 给一份本机绝不会有的上一份快照，等价于「网络刚换过」。
    let source = InterfaceWatcher::new().starting_from(vec!["if:gone0".to_string()]);
    let outcome = source.poll(Duration::from_millis(1));
    assert!(
        matches!(outcome, EventPoll::Event(_)),
        "快照对不上就该报事件，实际 {outcome:?}"
    );
}

#[test]
fn an_unusable_source_reports_closed_instead_of_idle() {
    // 报 Idle 会让调用方以为「事件源还在，只是暂时没事发生」，于是一直等下去；
    // 只有 Closed 才会让它退化为纯轮询。
    let source = InterfaceWatcher::with_command("/nonexistent/ifconfig");
    assert!(matches!(
        source.poll(Duration::from_millis(1)),
        EventPoll::Closed
    ));
    // 已经判定走不通之后，不再反复尝试。
    assert!(matches!(
        source.poll(Duration::from_millis(1)),
        EventPoll::Closed
    ));
}

#[test]
fn poll_returns_within_the_requested_wait() {
    let source = InterfaceWatcher::new();
    let started = Instant::now();
    let _ = source.poll(Duration::from_millis(120));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "poll 必须在给定等待附近返回，不能自己挂住"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn the_platform_hands_out_a_working_source() {
    let platform = MacPlatform::new();
    let source = platform.watch();
    assert!(
        !matches!(source.poll(Duration::from_millis(1)), EventPoll::Closed),
        "本机应当有可用的接口快照"
    );
}
