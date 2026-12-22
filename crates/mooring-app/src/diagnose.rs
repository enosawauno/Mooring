//! 诊断：地址、端口、连接、探测进程四步。
//!
//! 前三步现测，第四步只表示后台探测进程仍在运行，不拿它推断密码对不对。
//!
//! 单独一个模块，是因为它和「探测」不是一件事：这里是用户点出来的、一次性、可等待的
//! 检查；探测是后台常驻、每秒都在跑的。混在一起，两条路径的超时与失败处理会互相污染。

use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use mooring_core::{Platform, ProbeOutcome, Target};

use crate::dto::{DoctorView, Step};
use crate::host::HostPlatform;

/// 地址解析最多等多久。DNS 不设上限时能挂几分钟，界面不能跟着等。
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(2);
/// 端口探测的超时。与探测同量级，不另造一个数。
const PORT_TIMEOUT: Duration = Duration::from_secs(3);

/// 按配置里的值与最近一次探测的结论给一份诊断。
pub fn report(share: &str, host: &str, last: Option<ProbeOutcome>) -> DoctorView {
    let mut steps = Vec::new();
    let (resolved, cost) = resolve(host);

    steps.push(match &resolved {
        Some(addrs) => Step {
            name: "地址解析".into(),
            result: "ok".into(),
            detail: format!("{host} → {}", addrs.join(", ")),
            cost,
        },
        None => Step {
            name: "地址解析".into(),
            result: "fail".into(),
            detail: format!("{host} 解析不出地址"),
            cost,
        },
    });

    let port_ok = match &resolved {
        Some(addrs) => {
            let (open, port_cost, why) = port_open(&addrs[0]);
            steps.push(Step {
                name: "端口检测".into(),
                result: if open { "ok".into() } else { "fail".into() },
                detail: why,
                cost: port_cost,
            });
            open
        }
        None => {
            steps.push(Step {
                name: "端口检测".into(),
                result: "skip".into(),
                detail: "名字没解析出来，端口不必试".into(),
                cost: "—".into(),
            });
            false
        }
    };

    if resolved.is_none() || !port_ok {
        // 四步是一条链：前一步没通过，后面的步骤不能拿旧结果冒充「通过」，
        // 也不能继续显示「探测中」；否则一屏里同时出现失败和成功，天然自相矛盾。
        let (conn_detail, probe_detail) = if resolved.is_none() {
            ("地址没解析出来，这一步不做", "地址没解析出来，不再判定")
        } else {
            ("端口没通，这一步不做", "端口没通，不再判定")
        };
        steps.push(Step {
            name: "连接成功".into(),
            result: "skip".into(),
            detail: conn_detail.into(),
            cost: "—".into(),
        });
        steps.push(Step {
            name: "探测进程".into(),
            result: "skip".into(),
            detail: probe_detail.into(),
            cost: "—".into(),
        });
    } else {
        match last {
            Some(outcome) => {
                let (result, detail) = match outcome {
                    ProbeOutcome::Ok => ("ok", format!("共享 {share} 在列表里")),
                    ProbeOutcome::ShareMissing => ("fail", format!("服务器可达，列表里没有 {share}")),
                    ProbeOutcome::AuthRejected => ("fail", "服务器明确拒绝了认证".to_string()),
                    ProbeOutcome::HostDown => ("fail", "连接被拒".to_string()),
                    ProbeOutcome::Hung => ("hang", "3 秒没有返回".to_string()),
                };
                steps.push(Step {
                    name: "连接成功".into(),
                    result: result.into(),
                    detail,
                    cost: "上一次探测".into(),
                });
                let connected = result == "ok";
                steps.push(Step {
                    name: "探测进程".into(),
                    result: if connected { "probing".into() } else { "skip".into() },
                    detail: if connected {
                        "后台探测持续运行中".into()
                    } else {
                        "连接没通过，不再判定".into()
                    },
                    cost: "—".into(),
                });
            }
            None => {
                steps.push(Step {
                    name: "连接成功".into(),
                    result: "skip".into(),
                    detail: "还没有探测结果".into(),
                    cost: "—".into(),
                });
                steps.push(Step {
                    name: "探测进程".into(),
                    result: "probing".into(),
                    detail: "后台探测持续运行中".into(),
                    cost: "—".into(),
                });
            }
        }
    }

    let (tone, verdict) = verdict_of(&steps);
    DoctorView {
        target: share.to_string(),
        host: host.to_string(),
        steps,
        verdict,
        tone: tone.into(),
    }
}

/// 用真实探测验一组还没写进配置的值：添加共享时的「测试连接」走这条。
pub fn steps(host: &str, share: &str, username: &str) -> Vec<Step> {
    let mut steps = Vec::new();
    let (resolved, cost) = resolve(host);
    match &resolved {
        Some(addrs) => steps.push(Step {
            name: "地址解析".into(),
            result: "ok".into(),
            detail: format!("{host} → {}", addrs.join(", ")),
            cost,
        }),
        None => {
            steps.push(Step {
                name: "地址解析".into(),
                result: "fail".into(),
                detail: format!("{host} 解析不出地址"),
                cost,
            });
            return steps;
        }
    }

    if let Some(addr) = resolved.as_ref().and_then(|addrs| addrs.first()) {
        let (open, port_cost, why) = port_open(addr);
        steps.push(Step {
            name: "端口检测".into(),
            result: if open { "ok".into() } else { "fail".into() },
            detail: why,
            cost: port_cost,
        });
    }

    let mountpoint = PathBuf::from("/Volumes/.mooring-check");
    let target = Target {
        host,
        share,
        username,
        mountpoint: &mountpoint,
    };
    let started = Instant::now();
    let outcome = HostPlatform::new().probe(&target, mooring_core::platform::timeout::PROBE);
    let ms = started.elapsed().as_millis();

    steps.push(Step {
        name: "连接成功".into(),
        result: match outcome {
            ProbeOutcome::Ok => "ok".into(),
            ProbeOutcome::Hung => "hang".into(),
            _ => "fail".into(),
        },
        detail: match outcome {
            ProbeOutcome::Ok => format!("{share} 在列表里"),
            ProbeOutcome::ShareMissing => format!("服务器可达，列表里没有 {share}"),
            ProbeOutcome::AuthRejected => "服务器明确拒绝了认证".into(),
            ProbeOutcome::HostDown => "连接被拒".into(),
            ProbeOutcome::Hung => "3 秒没有返回".into(),
        },
        cost: format!("{ms} ms"),
    });
    steps.push(Step {
        name: "探测进程".into(),
        result: "probing".into(),
        detail: "后台探测持续运行中".into(),
        cost: "—".into(),
    });
    steps
}

fn verdict_of(steps: &[Step]) -> (&'static str, String) {
    if let Some(bad) = steps.iter().find(|step| step.result == "fail") {
        return match bad.name.as_str() {
            "地址解析" => ("bad", "这个地址解析不出来。先确认主机名，或者直接写地址。".into()),
            "端口检测" => ("warn", "地址通了，端口不通。SMB 服务没开，或者中间被挡了。".into()),
            "连接成功" => (
                "warn",
                "服务器在，但共享名对不上。端口能连只说明门开着，不说明屋里有人。".into(),
            ),
            _ => ("warn", "有一项没通过，按上面的顺序往下看。".into()),
        };
    }
    if let Some(hung) = steps.iter().find(|step| step.result == "hang") {
        return (
            "bad",
            format!("{} 没有返回。这一项超过时限，不能当作「没问题」。", hung.name),
        );
    }
    ("ok", "四步都过了。剩下的交给探测。".into())
}

fn resolve(host: &str) -> (Option<Vec<String>>, String) {
    let name = host.to_string();
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    thread::spawn(move || {
        let addrs: Vec<String> = (name.as_str(), 445u16)
            .to_socket_addrs()
            .map(|iter| iter.map(|addr| addr.ip().to_string()).collect())
            .unwrap_or_default();
        let _ = tx.send(addrs);
    });
    match rx.recv_timeout(RESOLVE_TIMEOUT) {
        Ok(addrs) if !addrs.is_empty() => {
            let mut unique = addrs;
            unique.dedup();
            (Some(unique), format!("{} ms", started.elapsed().as_millis()))
        }
        Ok(_) => (None, format!("{} ms", started.elapsed().as_millis())),
        Err(_) => (None, "超时".to_string()),
    }
}

fn port_open(ip: &str) -> (bool, String, String) {
    let started = Instant::now();
    let Ok(addr) = format!("{ip}:445").parse::<std::net::SocketAddr>() else {
        return (false, "—".into(), format!("{ip} 不是可用的地址"));
    };
    match TcpStream::connect_timeout(&addr, PORT_TIMEOUT) {
        Ok(_) => {
            let ms = started.elapsed().as_millis();
            (true, format!("{ms} ms"), format!("TCP 已连通（{ms} ms）"))
        }
        Err(err) => (
            false,
            format!("{} ms", started.elapsed().as_millis()),
            format!("连不上：{err}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_reports_a_local_name_without_hanging() {
        let (addrs, _cost) = resolve("localhost");
        assert!(addrs.is_some(), "localhost 应当解析得出来");
    }

    #[test]
    fn a_failed_share_name_is_blamed_on_the_list_not_the_port() {
        // 端口通了但共享名对不上时，结论要指向「共享名」，不然用户会去查网络。
        let view = report("media", "127.0.0.1", Some(ProbeOutcome::ShareMissing));
        assert_eq!(view.tone, "warn");
        assert!(view.verdict.contains("共享名"), "{}", view.verdict);
    }

    #[test]
    fn a_hung_probe_is_not_reported_as_a_pass() {
        let view = report("media", "127.0.0.1", Some(ProbeOutcome::Hung));
        assert_ne!(view.tone, "ok");
        assert_eq!(view.steps[2].result, "hang");
    }

    #[test]
    fn diagnosis_step_labels_match_the_checks() {
        let view = report("media", "127.0.0.1", None);
        let names: Vec<&str> = view.steps.iter().map(|step| step.name.as_str()).collect();
        assert_eq!(names, ["地址解析", "端口检测", "连接成功", "探测进程"]);
        assert_eq!(view.steps[3].result, "probing");
    }

    #[test]
    fn credentials_are_never_reported_as_verified() {
        // 探测不提交密码，第四步只表示进程仍在运行，不冒充密码校验结果。
        let view = report("media", "127.0.0.1", Some(ProbeOutcome::Ok));
        assert_eq!(view.steps[3].name, "探测进程");
        assert_eq!(view.steps[3].result, "probing");
    }

    #[test]
    fn four_steps_are_always_present_even_without_a_probe_yet() {
        let view = report("media", "127.0.0.1", None);
        assert_eq!(view.steps.len(), 4);
        assert_eq!(view.steps[2].result, "skip");
    }
}
