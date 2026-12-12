//! 无人值守跑起来：读配置、起引擎、按秒打点。
//!
//! 这一层没有判断，只有计时与输出。它存在是为了让「跑两小时」这件事可执行——引擎本身是库，
//! 库不会自己活两小时。
//!
//! 打点分两种：状态一变就立刻打一行（带 `*`），另外每分钟把每个目标都打一遍。前者是给
//! 「什么时候掉的」用的，后者是给「还活着吗」用的，缺一个都不好排查。

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mooring_core::store::{FileRecorder, Intents};
use mooring_core::{Engine, Entry, Goal, Intent, Platform, Policy, State, TargetId};

use crate::config::Config;

/// 打点间隔。一分钟一次，两小时就是一百二十行，够密也不吵。
pub const DEFAULT_LOG_EVERY: Duration = Duration::from_secs(60);

/// 旧语义迁移只做一次：旧版把「登录不自动挂」播种成解缆，目标连巡检都停了。
/// 标记写在状态目录，之后用户再手动解缆不会被下一次启动改回去。
const MANUAL_MIGRATION: &str = "manual-intent-v1";

/// 一次运行要用的全部东西，从配置与状态目录算出来。
#[derive(Debug)]
pub struct Plan {
    pub goals: Vec<Goal>,
    pub policies: Vec<Policy>,
    pub ids: Vec<String>,
    pub intents: Intents,
    pub state_dir: PathBuf,
}

/// 把配置变成计划：过滤掉停用的，把意图播种进状态目录。
///
/// 播种只在状态文件里没有记录时做。反过来的话，每一次启动都会把配置里那个可能被 Git
/// 回滚的旧值覆盖到人刚点出来的「解缆」上。
pub fn plan(config: &Config, state_dir: &Path) -> io::Result<Plan> {
    // 先建目录：状态目录在首次运行时还不存在，而写意图是准备阶段的一部分。
    std::fs::create_dir_all(state_dir).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("建不出状态目录 {}：{err}", state_dir.display()),
        )
    })?;
    let mut goals = Vec::new();
    let mut policies = Vec::new();
    let mut ids = Vec::new();
    let mut intents = Intents::load(state_dir);
    let migrating = !state_dir.join(MANUAL_MIGRATION).exists();

    for target in config.targets.iter().filter(|target| target.enabled) {
        let goal = Goal {
            host: target.host.clone(),
            share: target.share.clone(),
            username: target.username.clone(),
            mountpoint: target.mountpoint.clone(),
        };
        if migrating && !target.auto_mount && intents.of(&goal) == Intent::Unmounted {
            // 旧版把「登录不自动挂」播种成解缆：目标既不巡检，也回答不了在不在线。
            // 新语义是手动闸门——意图仍是「想挂」，只是程序不许自己挂。
            intents.set(&goal, Intent::Mounted);
        }
        if intents.find(&goal).is_none() {
            // 意图照配置播种。「登录后不自动挂」不写进意图——那是挂载闸门，
            // 写进意图会把它变成「用户解缆」：既不再巡检，也没法回答在不在线。
            intents.set(&goal, target.intent);
        }
        ids.push(target.id.clone());
        let policy = if target.auto_mount {
            Policy::new(target.interval)
        } else {
            Policy::new(target.interval).manual()
        };
        policies.push(policy);
        goals.push(goal);
    }

    if goals.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "没有启用的目标",
        ));
    }

    // 第一轮就把播种结果写下去：下次启动读的是它，而不是再算一遍。
    intents.save(state_dir)?;
    if migrating {
        // 写不出标记也不拦启动：最坏是下次再迁移一遍，只影响仍停在解缆的目标。
        let _ = std::fs::write(state_dir.join(MANUAL_MIGRATION), b"migrated\n");
    }

    Ok(Plan {
        goals,
        policies,
        ids,
        intents,
        state_dir: state_dir.to_path_buf(),
    })
}

/// 跑起来。`seconds` 给了就跑到点自行退出，没给就跑到被结束。
pub fn serve<P: Platform + 'static>(
    platform: P,
    plan: Plan,
    seconds: Option<Duration>,
    log_every: Duration,
    out: &mut impl Write,
) -> io::Result<()> {
    let recorder = Arc::new(FileRecorder::open(&plan.state_dir));
    let mut goals = Vec::new();
    let mut policies = Vec::new();
    for (goal, policy) in plan.goals.into_iter().zip(plan.policies) {
        goals.push(goal);
        policies.push(policy);
    }
    let ids = plan.ids;
    let state_dir = plan.state_dir.clone();

    let engine = Engine::start_with(platform, goals, policies, recorder.clone(), &plan.intents);

    writeln!(
        out,
        "启动：{} 个目标，状态目录 {}",
        ids.len(),
        plan.state_dir.display()
    )?;
    out.flush()?;

    let start = Instant::now();
    let mut last_seen: Vec<Option<State>> = vec![None; ids.len()];
    let mut next_beat = log_every;
    // 控制文件一秒看一次。与打点分开算：打点间隔是给人读的，控制通道的延迟是给人等的。
    let mut next_control = Duration::ZERO;

    loop {
        let elapsed = start.elapsed();

        if elapsed >= next_control {
            next_control = elapsed + Duration::from_secs(1);
            let (commands, rejected) = crate::control::take(&state_dir)?;
            for reason in rejected {
                writeln!(out, "! 控制文件：{reason}")?;
            }
            for command in commands {
                match crate::control::index_of(&ids, &command.id) {
                    Some(index) => {
                        writeln!(out, "* 动作 {:?} → {}", command.action, command.id)?;
                        engine.user(TargetId(index), command.action);
                    }
                    // 打错 id 不能静默：控制文件是手写的，静默等于「点了没反应」。
                    None => writeln!(out, "! 控制文件：没有目标 `{}`", command.id)?,
                }
            }
            out.flush()?;
        }

        let entries = engine.snapshot();

        for (index, entry) in entries.iter().enumerate() {
            let changed = last_seen.get(index).copied().flatten() != Some(entry.state);
            if changed {
                last_seen[index] = Some(entry.state);
                writeln!(out, "* {}", line(&ids, &entries, index, elapsed))?;
            }
        }

        if elapsed >= next_beat {
            next_beat += log_every;
            for index in 0..entries.len() {
                writeln!(out, "  {}", line(&ids, &entries, index, elapsed))?;
            }
            out.flush()?;
        }

        if let Some(limit) = seconds {
            if elapsed >= limit {
                writeln!(out, "到点：跑了 {} 秒", elapsed.as_secs())?;
                for index in 0..entries.len() {
                    writeln!(out, "  {}", line(&ids, &entries, index, elapsed))?;
                }
                out.flush()?;
                return Ok(());
            }
            // 最后一秒不再睡满：到点就该停，不许多跑。
            let left = limit.saturating_sub(elapsed);
            std::thread::sleep(left.min(Duration::from_millis(500)));
        } else {
            std::thread::sleep(Duration::from_millis(500));
        }

        let _ = recorder.take_error();
    }
}

fn line(ids: &[String], entries: &[Entry], index: usize, elapsed: Duration) -> String {
    let entry = &entries[index];
    let name = ids.get(index).map(String::as_str).unwrap_or("?");
    format!(
        "[{:>8}] {:<10} {:<8} fails={} auths={} probes={} mounted={} busy={}",
        clock(elapsed),
        name,
        state_name(entry.state),
        entry.fails,
        entry.auths,
        entry.probes,
        entry.mounted,
        entry.busy
    )
}

fn clock(elapsed: Duration) -> String {
    let total = elapsed.as_secs();
    format!("{:02}:{:02}:{:02}", total / 3600, total % 3600 / 60, total % 60)
}

fn state_name(state: State) -> &'static str {
    match state {
        State::Moored => "Moored",
        State::Adrift => "Adrift",
        State::Hauling => "Hauling",
        State::Snagged => "Snagged",
        State::Unmoored => "Unmoored",
    }
}

/// 状态目录：macOS 在 Application Support，Windows 在 AppData\Roaming。
///
/// 不放家目录根下，也不放 /tmp：意图表要活过重启，而 /tmp 会被系统清掉。
pub fn default_state_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        return Some(PathBuf::from(home).join("Library/Application Support/Mooring"));
    }
    #[cfg(windows)]
    {
        let base = std::env::var_os("APPDATA")?;
        return Some(PathBuf::from(base).join("Mooring"));
    }
    #[allow(unreachable_code)]
    None
}

/// 真正生效的状态目录。
///
/// `MOORING_STATE_DIR` 指到一个**没有配置**的已存在目录时不认它：那条路只会读到一份空配置，
/// 界面上就是「还没有共享」，而这多半是照着隔离规则填的临时路径，不是想看的那个。
/// 显式给了 `MOORING_CONFIG` 时不动——那是明确的指定；目录不存在时也照用，便于新建隔离环境。
pub fn state_dir() -> Option<PathBuf> {
    let given = std::env::var_os("MOORING_STATE_DIR").map(PathBuf::from);
    let has_config = given
        .as_ref()
        .is_some_and(|dir| dir.join("mooring.json").is_file());
    let exists = given.as_ref().is_some_and(|dir| dir.exists());
    let explicit_config = std::env::var_os("MOORING_CONFIG").is_some();
    choose_state_dir(given, has_config, exists, explicit_config, default_state_dir())
}

/// `state_dir` 的取舍规则，单独拿出来是为了能测。
pub fn choose_state_dir(
    given: Option<PathBuf>,
    has_config: bool,
    exists: bool,
    explicit_config: bool,
    default: Option<PathBuf>,
) -> Option<PathBuf> {
    match given {
        Some(dir) if has_config || explicit_config => Some(dir),
        Some(dir) if !exists => Some(dir),
        Some(_) => default,
        None => default,
    }
}

/// 目标序号与名字的对照，供上层做诊断输出。
pub fn describe(ids: &[String], id: TargetId) -> String {
    ids.get(id.0).cloned().unwrap_or_else(|| format!("#{}", id.0))
}
