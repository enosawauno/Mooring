//! 诊断的时序：它可以在网络里等，但不许在锁里等。
//!
//! 判定靠并发：诊断在后台等一台不可达主机，这期间快照必须立刻返回。
//! 锁被占住时，快照会跟着等满诊断那一段超时。

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::Host;

/// 一台文档保留地址的共享：正常路由下包会被丢弃，连接就停在那里等超时。
fn host_with_one_unreachable_target(tag: &str) -> (Arc<Host>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("mooring-doctor-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("建临时状态目录");
    let mountpoint = dir.join("mount").display().to_string();
    let config = serde_json::json!({
        "notify": false,
        "targets": [{
            "id": "remote",
            "host": "192.0.2.1",
            "share": "media",
            "mountpoint": mountpoint,
            "username": "probe-user",
            "interval": 3600,
            "enabled": true,
            "intent": "mounted",
            "auto_mount": false
        }]
    });
    let path = dir.join("mooring.json");
    std::fs::write(&path, config.to_string()).expect("写临时配置");
    (Arc::new(Host::open(path, dir.clone())), dir)
}

#[test]
fn a_diagnose_waiting_on_the_network_does_not_hold_the_shared_lock() {
    let (host, dir) = host_with_one_unreachable_target("lock");
    // 夹具本身先自证：目标没读进来时，下面那条并发断言会变成空过。
    assert_eq!(host.snapshot().targets.len(), 1, "临时配置没被读进来");
    let worker = {
        let host = host.clone();
        std::thread::spawn(move || host.diagnose("remote"))
    };
    std::thread::sleep(Duration::from_millis(150));

    let started = Instant::now();
    let ran_concurrently = !worker.is_finished();
    let _ = host.snapshot();
    let waited = started.elapsed();
    let outcome = worker.join();

    // 这台主机是文档保留地址，正常路由下连接会挂到端口超时。它若在这里立刻返回，
    // 说明这条用例已经失去检验力——宁可报出来，也不要让「没验到」长成绿。
    assert!(
        ran_concurrently,
        "诊断 150 毫秒内就返回了，这条用例没验到并发（线程出错={}）",
        outcome.is_err()
    );
    assert!(
        waited < Duration::from_secs(1),
        "诊断在等网络时把快照挡住了：等了 {waited:?}"
    );
    assert!(
        outcome.expect("诊断线程没能正常收尾").is_ok(),
        "诊断本身失败了，这条用例的前提不成立"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn diagnosing_an_unknown_share_is_an_error_not_a_probe() {
    let (host, dir) = host_with_one_unreachable_target("unknown");
    let started = Instant::now();
    let result = host.diagnose("no-such-share");
    assert!(result.is_err());
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "未知目标不该走网络"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// 四步自检必须是一条链：前一步没通过，后面的步骤不能拿旧探测结果冒充「通过」或继续「探测中」。
mod four_step_chain {
    use mooring_core::ProbeOutcome;

    use crate::diagnose::report;

    #[test]
    fn a_failed_port_does_not_leave_later_steps_passing_or_probing() {
        // 127.0.0.2 在本机 loopback 上但 445 没有人监听：端口检测必失败。
        let view = report("media", "127.0.0.2", Some(ProbeOutcome::Ok));
        assert_eq!(view.steps[1].result, "fail");
        assert_eq!(view.steps[2].result, "skip", "端口没通时不能把旧探测的「通过」挂出来");
        assert_eq!(view.steps[3].result, "skip", "前一步失败后不能还显示探测中");
        assert_eq!(view.tone, "warn");
    }

    #[test]
    fn an_unresolvable_host_marks_every_later_step_as_not_checked() {
        let view = report("media", "256.256.256.256", Some(ProbeOutcome::Ok));
        assert_eq!(view.steps[0].result, "fail");
        for step in &view.steps[1..] {
            assert_eq!(step.result, "skip", "{} 应当是未检：{:?}", step.name, step.result);
        }
        assert_eq!(view.tone, "bad");
    }

    #[test]
    fn a_failed_connection_check_does_not_show_probing_after_it() {
        let view = report("media", "127.0.0.1", Some(ProbeOutcome::ShareMissing));
        if view.steps[1].result == "ok" {
            assert_eq!(view.steps[2].result, "fail");
        } else {
            assert_eq!(view.steps[2].result, "skip");
        }
        assert_eq!(view.steps[3].result, "skip");
    }
}
