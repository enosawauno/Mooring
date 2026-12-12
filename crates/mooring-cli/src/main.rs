//! 参数解析与进程装配。这里没有判断，逻辑都在 lib 里。
//!
//! 手写而不是引 clap：一共三个可选参数，引一棵依赖树换不来什么。参数错了就打印用法并退 2，
//! 与「跑起来了但配置有问题」的退 1 分开——脚本要能分辨这两种。

use std::io;
use std::process::ExitCode;
use std::time::Duration;

use mooring_cli::{default_state_dir, plan, parse, serve, DEFAULT_LOG_EVERY};

const USAGE: &str = "\
用法：mooring run --config <文件> [--state-dir <目录>] [--seconds <秒>] [--log-every <秒>]

  --config     配置 JSON，必填
  --state-dir  意图表与时间线的目录，默认按平台给
  --seconds    跑够这么久就退出，不给则一直跑
  --log-every  打点间隔，默认 60 秒
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(message)) => {
            eprintln!("{message}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Run(message)) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}

enum Failure {
    /// 参数不对：连试都不用试。
    Usage(String),
    /// 参数对但跑不起来：配置读不了、目录写不了。
    Run(String),
}

fn run(args: &[String]) -> Result<(), Failure> {
    let mut command = None;
    let mut config_path = None;
    let mut state_dir = None;
    let mut seconds = None;
    let mut log_every = DEFAULT_LOG_EVERY;

    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "run" => command = Some("run"),
            "--config" => config_path = Some(take(args, &mut index)?),
            "--state-dir" => state_dir = Some(take(args, &mut index)?),
            "--seconds" => {
                let text = take(args, &mut index)?;
                let value: u64 = text
                    .parse()
                    .map_err(|_| Failure::Usage(format!("`--seconds {text}` 不是秒数")))?;
                if value == 0 {
                    return Err(Failure::Usage("`--seconds 0` 没有意义".to_string()));
                }
                seconds = Some(Duration::from_secs(value));
            }
            "--log-every" => {
                let text = take(args, &mut index)?;
                let value: u64 = text
                    .parse()
                    .map_err(|_| Failure::Usage(format!("`--log-every {text}` 不是秒数")))?;
                if value == 0 {
                    return Err(Failure::Usage("`--log-every 0` 会让输出停不下来".to_string()));
                }
                log_every = Duration::from_secs(value);
            }
            other => return Err(Failure::Usage(format!("认不出的参数 `{other}`"))),
        }
        index += 1;
    }

    if command.is_none() {
        return Err(Failure::Usage("缺子命令".to_string()));
    }
    let config_path =
        config_path.ok_or_else(|| Failure::Usage("缺 `--config`".to_string()))?;
    let text = std::fs::read_to_string(&config_path)
        .map_err(|err| Failure::Run(format!("读不了配置 {config_path}：{err}")))?;
    let config = parse(&text).map_err(|err| Failure::Run(format!("配置有问题：{err}")))?;
    // 空表不拦语法，但拦「跑巡检」：没有任何目标时这个进程只会空转。
    if config.targets.is_empty() {
        return Err(Failure::Run(
            "配置里没有目标：没有可巡检的东西".to_string(),
        ));
    }
    if !config.targets.iter().any(|target| target.enabled) {
        return Err(Failure::Run("没有启用的目标".to_string()));
    }

    let state_dir = match state_dir {
        Some(dir) => std::path::PathBuf::from(dir),
        None => default_state_dir()
            .ok_or_else(|| Failure::Run("取不到状态目录，请用 --state-dir 指定".to_string()))?,
    };
    let plan = plan(&config, &state_dir)
        .map_err(|err| Failure::Run(format!("准备失败：{err}")))?;

    let stdout = io::stdout();
    let mut out = stdout.lock();
    serve(platform(), plan, seconds, log_every, &mut out)
        .map_err(|err| Failure::Run(format!("跑不起来：{err}")))
}

fn take(args: &[String], index: &mut usize) -> Result<String, Failure> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| Failure::Usage(format!("`{}` 后面缺一个值", args[*index - 1])))
}

/// 按平台挑实现。两台之外的平台没有实现，连编都编不过——这比运行时给一个「不支持」更早暴露。
#[cfg(target_os = "macos")]
fn platform() -> mooring_platform_mac::MacPlatform {
    mooring_platform_mac::MacPlatform::new()
}

#[cfg(windows)]
fn platform() -> mooring_platform_win::WindowsPlatform {
    mooring_platform_win::WindowsPlatform::new()
}
