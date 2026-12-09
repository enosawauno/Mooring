//! 诊断：名字、端口、共享名、凭据四步。
//!
//! 前三步现测，第四步只能回答「服务器有没有拒」——探针不提交密码，问不出「密码对不对」。
//! 这句话必须原样出现在界面上，否则用户会去改一个本来正确的密码。
//!
//! 单独一个模块，是因为它和「巡检」不是一件事：这里是用户点出来的、一次性、可等待的
//! 检查；巡检是后台常驻、每秒都在跑的。混在一起，两条路径的超时与失败处理会互相污染。

use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use mooring_core::{Platform, ProbeOutcome, Target};

use crate::dto::{DoctorView, Step};
use crate::host::HostPlatform;

/// 名字解析最多等多久。DNS 不设上限时能挂几分钟，界面不能跟着等。
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(2);
/// 端口探测的超时。与探针同量级，不另造一个数。
const PORT_TIMEOUT: Duration = Duration::from_secs(3);

/// 按配置里的值与最近一次探针的结论给一份诊断。
pub fn report(share: &str, host: &str, last: Option<ProbeOutcome>) -> DoctorView {
    let mut steps = Vec::new();
    let (resolved, cost) = resolve(host);

    steps.push(match &resolved {
        Some(addrs) => Step {
            name: "名字解析".into(),
            result: "ok".into(),
            detail: format!("{host} → {}", addrs.join(", ")),
            cost,
        },
        None => Step {
            name: "名字解析".into(),
            result: "fail".into(),
            detail: format!("{host} 解析不出地址"),
            cost,
        },
    });

    match &resolved {
        Some(addrs) => {
            let (open, port_cost, why) = port_open(&addrs[0]);
            steps.push(Step {
                name: "端口 445".into(),
                result: if open { "ok".into() } else { "fail".into() },
                detail: why,
                cost: port_cost,
            });
        }
        None => steps.push(Step {
            name: "端口 445".into(),
            result: "skip".into(),
            detail: "名字没解析出来，端口不必试".into(),
            cost: "—".into(),
        }),
    }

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
                name: "共享列表".into(),
                result: result.into(),
                detail,
                cost: "上一次探针".into(),
            });
            steps.push(Step {
                name: "凭据".into(),
                result: if outcome == ProbeOutcome::AuthRejected {
                    "fail".into()
                } else {
                    "skip".into()
                },
                detail: "探针不提交密码，只能回答服务器有没有拒".into(),
                cost: "—".into(),
            });
        }
        None => {
            for name in ["共享列表", "凭据"] {
                steps.push(Step {
                    name: name.into(),
                    result: "skip".into(),
                    detail: "还没有探针结果".into(),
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

/// 用真实探针验一组还没写进配置的值：添加共享时的「测试连接」走这条。
pub fn steps(host: &str, share: &str, username: &str) -> Vec<Step> {
    let mut steps = Vec::new();
    let (resolved, cost) = resolve(host);
    match &resolved {
        Some(addrs) => steps.push(Step {
            name: "名字解析".into(),
            result: "ok".into(),
            detail: format!("{host} → {}", addrs.join(", ")),
            cost,
        }),
        None => {
            steps.push(Step {
                name: "名字解析".into(),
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
            name: "端口 445".into(),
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
        name: "共享列表".into(),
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
        name: "凭据".into(),
        result: if outcome == ProbeOutcome::AuthRejected {
            "fail".into()
        } else {
            "skip".into()
        },
        detail: "探针不提交密码，只能回答服务器有没有拒".into(),
        cost: "—".into(),
    });
    steps
}

fn verdict_of(steps: &[Step]) -> (&'static str, String) {
    if let Some(bad) = steps.iter().find(|step| step.result == "fail") {
        return match bad.name.as_str() {
            "名字解析" => ("bad", "这个名字解析不出来。先确认主机名，或者直接写地址。".into()),
            "端口 445" => ("warn", "名字通了，端口不通。SMB 服务没开，或者中间被挡了。".into()),
            "共享列表" => (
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
    ("ok", "四步都过了。剩下的交给巡检。".into())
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
    fn credentials_are_never_reported_as_verified() {
        // 探针不提交密码，所以除了「服务器拒了」，凭据一步只能是「未验证」。
        let view = report("media", "127.0.0.1", Some(ProbeOutcome::Ok));
        assert_eq!(view.steps[3].name, "凭据");
        assert_eq!(view.steps[3].result, "skip");
    }

    #[test]
    fn four_steps_are_always_present_even_without_a_probe_yet() {
        let view = report("media", "127.0.0.1", None);
        assert_eq!(view.steps.len(), 4);
        assert_eq!(view.steps[2].result, "skip");
    }
}
