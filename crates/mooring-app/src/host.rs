//! 界面背后的那一份东西：一个引擎、一份配置、一段探针历史。
//!
//! 这一层不出现窗口、不出现 Tauri：它可以被测试直接调，也能在没有图形界面的情况下
//! 回答「现在是什么状态」。窗口只是它的一个读者。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use mooring_cli::{parse, plan};
use mooring_core::store::FileRecorder;
use mooring_core::{Engine, Entry, Intent, TargetId, Tick, UserAction};

use crate::dto::{target_view, DoctorView, SnapshotView, Step, TargetMeta, TimelineRow};

#[cfg(target_os = "macos")]
pub use mooring_platform_mac::MacPlatform as HostPlatform;
#[cfg(target_os = "macos")]
pub use mooring_platform_mac::platform_name;

#[cfg(windows)]
pub use mooring_platform_win::platform_name;
#[cfg(windows)]
pub use mooring_platform_win::WindowsPlatform as HostPlatform;

/// 探针历史留多少点。界面上的折线只画这么多，多了也看不出差别。
const SERIES_LEN: usize = 12;

pub struct Host {
    engine: Option<Engine<HostPlatform>>,
    metas: Vec<TargetMeta>,
    disabled: Vec<TargetMeta>,
    intents: Vec<Intent>,
    recorder: Option<Arc<FileRecorder>>,
    history: Mutex<Vec<Vec<u64>>>,
    seen: Mutex<Vec<u32>>,
    started: Instant,
    pub degraded: Option<String>,
    pub config_path: PathBuf,
    pub state_dir: PathBuf,
}

impl Host {
    /// 起来：读配置、播种意图、起引擎。
    ///
    /// 配置读不出来也算起来了：界面要能告诉人「为什么没有共享」，而不是一片空白或
    /// 一个崩溃对话框。
    pub fn boot() -> Host {
        // 状态目录可覆盖：真机上用一个临时目录跑一遍，才不会往用户正在用的意图表里
        // 塞测试目标。
        let state_dir = std::env::var_os("MOORING_STATE_DIR")
            .map(PathBuf::from)
            .or_else(mooring_cli::default_state_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let config_path = std::env::var_os("MOORING_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| state_dir.join("mooring.json"));

        let mut host = Host {
            engine: None,
            metas: Vec::new(),
            disabled: Vec::new(),
            intents: Vec::new(),
            recorder: None,
            history: Mutex::new(Vec::new()),
            seen: Mutex::new(Vec::new()),
            started: Instant::now(),
            degraded: None,
            config_path,
            state_dir,
        };

        let text = match std::fs::read_to_string(&host.config_path) {
            Ok(text) => text,
            Err(err) => {
                host.degraded = Some(format!(
                    "读不到配置 {}：{err}",
                    host.config_path.display()
                ));
                return host;
            }
        };
        let config = match parse(&text) {
            Ok(config) => config,
            Err(err) => {
                host.degraded = Some(format!("配置文件有问题：{err}"));
                return host;
            }
        };
        let plan = match plan(&config, &host.state_dir) {
            Ok(plan) => plan,
            Err(err) => {
                host.degraded = Some(format!("配置里没有可用的目标：{err}"));
                return host;
            }
        };

        // 顺序必须与 plan 一致：核心只认序号，界面只认 id，两边靠这个顺序对齐。
        let enabled: Vec<_> = config.targets.iter().filter(|target| target.enabled).collect();
        host.disabled = config
            .targets
            .iter()
            .filter(|target| !target.enabled)
            .map(|target| TargetMeta {
                id: target.id.clone(),
                host: target.host.clone(),
                share: target.share.clone(),
                mount: target.mountpoint.display().to_string(),
                interval: interval_secs(target.interval),
                auto_mount: target.auto_mount,
            })
            .collect();
        host.metas = enabled
            .iter()
            .map(|target| TargetMeta {
                id: target.id.clone(),
                host: target.host.clone(),
                share: target.share.clone(),
                mount: target.mountpoint.display().to_string(),
                interval: interval_secs(target.interval),
                auto_mount: target.auto_mount,
            })
            .collect();
        host.intents = plan
            .goals
            .iter()
            .map(|goal| plan.intents.of(goal))
            .collect();
        host.history = Mutex::new(vec![Vec::new(); plan.goals.len()]);
        host.seen = Mutex::new(vec![0; plan.goals.len()]);

        let recorder = Arc::new(FileRecorder::open(&host.state_dir));
        let engine = Engine::start_with(
            HostPlatform,
            plan.goals,
            plan.policies,
            recorder.clone(),
            &plan.intents,
        );
        host.recorder = Some(recorder);
        host.engine = Some(engine);
        host.started = Instant::now();
        host
    }

    fn now(&self) -> Tick {
        Tick::from_millis(self.started.elapsed().as_millis() as u64)
    }

    pub fn snapshot(&self) -> SnapshotView {
        let entries = self.engine.as_ref().map(|engine| engine.snapshot()).unwrap_or_default();
        let now = self.now();
        self.remember(&entries);

        let history = lock(&self.history);
        let targets = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let meta = self.metas.get(index)?;
                let intent = self.intents.get(index).copied().unwrap_or(Intent::Mounted);
                let series = history.get(index).map(Vec::as_slice).unwrap_or(&[]);
                Some(target_view(entry, meta, series, now, intent))
            })
            .collect();

        SnapshotView {
            version: mooring_core::version().to_string(),
            platform: platform_name().to_string(),
            degraded: self.degraded.clone(),
            config_path: self.config_path.display().to_string(),
            state_dir: self.state_dir.display().to_string(),
            uptime: self.started.elapsed().as_secs(),
            targets,
            disabled: self.disabled.clone(),
        }
    }

    /// 记一条探针耗时。只在「探针次数涨了」的时候记：一秒一次的快照读的是同一份结论，
    /// 每次都记会把折线压成一条直线，看上去像延迟稳定，其实只是我们在重复采样。
    fn remember(&self, entries: &[Entry]) {
        let mut history = lock(&self.history);
        let mut seen = lock(&self.seen);
        for (index, entry) in entries.iter().enumerate() {
            let Some(last_seen) = seen.get(index).copied() else {
                continue;
            };
            if entry.probes == last_seen {
                continue;
            }
            // 探针发出时次数就涨了，结论却还没回来。这时不能推进 `seen`：推进了，
            // 等结果回来时次数没变，这个点就永远记不上，折线一直是空的。
            let Some(ms) = entry.last_ms else { continue };
            seen[index] = entry.probes;
            let slot = &mut history[index];
            slot.push(ms);
            if slot.len() > SERIES_LEN {
                slot.remove(0);
            }
        }
    }

    /// 用户动作。找不到 id 就明确报错：界面点了没反应比报错更难查。
    pub fn act(&self, id: &str, action: &str) -> Result<(), String> {
        let index = self
            .metas
            .iter()
            .position(|meta| meta.id == id)
            .ok_or_else(|| format!("没有这个共享：{id}"))?;
        let action = match action {
            "mount" => UserAction::Mount,
            "unmount" => UserAction::Unmount,
            "retry" => UserAction::Retry,
            "disable" => UserAction::Disable,
            "enable" => UserAction::Enable,
            "resolve" => UserAction::Resolve,
            other => return Err(format!("不认识的动作：{other}")),
        };
        let engine = self.engine.as_ref().ok_or("引擎没有起来")?;
        engine.user(TargetId(index), action);
        Ok(())
    }

    /// 时间线：只读已经落盘的那份。
    ///
    /// 核心只写不读（它拿不到「用户想按什么筛」），界面读一份倒序的最近若干行就够了。
    pub fn timeline(&self, limit: usize) -> Vec<TimelineRow> {
        let path = self.state_dir.join("timeline.jsonl");
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        let mut rows: Vec<TimelineRow> = text.lines().filter_map(parse_line).collect();
        rows.reverse();
        rows.truncate(limit);
        rows
    }

    /// 诊断：名字、端口、共享、凭据四步。
    ///
    /// 前三步现测，第四步用最近一次探针的结论——探针本来就不提交密码，所以「凭据」
    /// 一步只能回答「服务器有没有拒」，不能回答「密码对不对」。这一点必须写清楚，
    /// 否则用户会去改一个本来正确的密码。
    pub fn diagnose(&self, id: &str) -> Result<DoctorView, String> {
        let index = self
            .metas
            .iter()
            .position(|meta| meta.id == id)
            .ok_or_else(|| format!("没有这个共享：{id}"))?;
        let meta = &self.metas[index];
        let last = self
            .engine
            .as_ref()
            .map(|engine| engine.snapshot())
            .and_then(|entries| entries.get(index).and_then(|entry| entry.last));

        Ok(crate::diagnose::report(&meta.share, &meta.host, last))
    }

    /// 用真实探针验一组还没写进配置的值：向导里的「测试连接」走这条。
    pub fn check(&self, host: &str, share: &str, username: &str) -> Vec<Step> {
        crate::diagnose::steps(host, share, username)
    }

    /// 在访达里打开挂载点。路径来自配置，不接受前端传任意路径。
    pub fn open_target(&self, id: &str) -> Result<(), String> {
        let meta = self
            .metas
            .iter()
            .find(|meta| meta.id == id)
            .ok_or_else(|| format!("没有这个共享：{id}"))?;
        let path = Path::new(&meta.mount);
        if !path.exists() {
            return Err(format!("{} 现在不在", meta.mount));
        }
        open_path(path)
    }

    pub fn reveal_state_dir(&self) -> Result<(), String> {
        open_path(&self.state_dir)
    }

    /// 往配置里加一条。不加进正在跑的引擎：重启才生效，界面必须把这句话说出来。
    pub fn add_target(&self, draft: crate::config_write::Draft) -> Result<(), String> {
        crate::config_write::add(&self.config_path, &draft)
    }

    pub fn set_target_enabled(&self, id: &str, on: bool) -> Result<(), String> {
        crate::config_write::set_enabled(&self.config_path, id, on)
    }
}

fn interval_secs(interval: mooring_core::Interval) -> u64 {
    match interval {
        mooring_core::Interval::Secs15 => 15,
        mooring_core::Interval::Secs30 => 30,
    }
}

fn open_path(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg(path);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("explorer");
        command.arg(path);
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("打不开 {}：{err}", path.display()))
}

fn parse_line(line: &str) -> Option<TimelineRow> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let at = value.get("at")?.as_u64()?;
    let what = value.get("what")?.as_str()?.to_string();
    if what != "dropout" && what != "recovered" {
        return None;
    }
    Some(TimelineRow {
        at,
        host: value.get("host")?.as_str()?.to_string(),
        share: value.get("share")?.as_str()?.to_string(),
        what,
    })
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use mooring_core::{Entry, ProbeOutcome, State, TargetId};

    fn entry(state: State, last: Option<ProbeOutcome>, last_ms: Option<u64>) -> Entry {
        Entry {
            id: TargetId(0),
            state,
            fails: 2,
            auths: 0,
            mounted: false,
            next_probe: Some(Tick::from_millis(15_000)),
            busy: false,
            probes: 9,
            last,
            last_ms,
        }
    }

    fn meta() -> TargetMeta {
        TargetMeta {
            id: "nas-media".into(),
            host: "nas.lan".into(),
            share: "media".into(),
            mount: "/Volumes/media".into(),
            interval: 15,
            auto_mount: true,
        }
    }

    #[test]
    fn a_view_carries_the_reason_and_the_seconds_left() {
        let view = target_view(
            &entry(State::Adrift, Some(ProbeOutcome::HostDown), Some(12)),
            &meta(),
            &[3, 4, 12],
            Tick::from_millis(5_000),
            Intent::Mounted,
        );
        assert_eq!(view.state, "adrift");
        assert_eq!(view.last.as_deref(), Some("host"));
        assert_eq!(view.last_ms, Some(12));
        // 15 秒的到点时刻减去已经过的 5 秒。
        assert_eq!(view.next, Some(10));
        assert_eq!(view.series, vec![3, 4, 12]);
        assert_eq!(view.intent, "mounted");
    }

    #[test]
    fn a_snagged_target_does_not_claim_a_countdown() {
        // 停手的目标没有下一次探针：写 0 秒会被读成「马上就好」。
        let mut entry = entry(State::Snagged, Some(ProbeOutcome::AuthRejected), None);
        entry.next_probe = None;
        let view = target_view(&entry, &meta(), &[], Tick::ZERO, Intent::Mounted);
        assert_eq!(view.next, None);
        assert_eq!(view.state, "snagged");
    }

    #[test]
    fn an_unmoored_target_reports_the_intent_it_was_given() {
        let view = target_view(
            &entry(State::Unmoored, None, None),
            &meta(),
            &[],
            Tick::ZERO,
            Intent::Unmounted,
        );
        assert_eq!(view.intent, "unmounted");
        assert_eq!(view.last, None);
    }

    #[test]
    fn a_timeline_line_with_an_unknown_verb_is_dropped() {
        assert!(parse_line(r#"{"at":1,"host":"h","share":"s","what":"mystery"}"#).is_none());
        assert!(parse_line("not json").is_none());
        let row = parse_line(r#"{"at":1,"host":"h","share":"s","what":"dropout"}"#).unwrap();
        assert_eq!(row.what, "dropout");
        assert_eq!(row.at, 1);
    }

    #[test]
    fn a_probe_that_has_not_returned_yet_does_not_swallow_the_sample() {
        // 探针发出时次数已经涨了，结论还没回来。若这时推进记号，等结果回来时次数没变，
        // 这个点就永远进不了折线——界面上会一直显示「还没攒够样本」。
        let host = Host {
            engine: None,
            metas: vec![meta()],
            disabled: Vec::new(),
            intents: vec![],
            recorder: None,
            history: Mutex::new(vec![Vec::new()]),
            seen: Mutex::new(vec![0]),
            started: Instant::now(),
            degraded: None,
            config_path: PathBuf::new(),
            state_dir: PathBuf::new(),
        };

        let mut pending = entry(State::Adrift, None, None);
        pending.probes = 1;
        host.remember(&[pending]);

        let mut settled = entry(State::Adrift, Some(ProbeOutcome::HostDown), Some(12));
        settled.probes = 1;
        host.remember(&[settled]);

        assert_eq!(*lock(&host.history)[0], vec![12]);
    }

    #[test]
    fn the_history_keeps_only_the_last_dozen_samples() {
        let host = Host {
            engine: None,
            metas: vec![meta()],
            disabled: Vec::new(),
            intents: vec![],
            recorder: None,
            history: Mutex::new(vec![Vec::new()]),
            seen: Mutex::new(vec![0]),
            started: Instant::now(),
            degraded: None,
            config_path: PathBuf::new(),
            state_dir: PathBuf::new(),
        };

        for probes in 1..=20u32 {
            let mut sample = entry(State::Moored, Some(ProbeOutcome::Ok), Some(probes as u64));
            sample.probes = probes;
            host.remember(&[sample]);
        }

        let history = lock(&host.history);
        assert_eq!(history[0].len(), SERIES_LEN);
        assert_eq!(history[0].last().copied(), Some(20));
    }

    #[test]
    fn adding_a_target_through_the_host_really_writes_the_file() {
        // 命令层只是把表单转成 Draft，真正落盘在这里。这条锁住那条转接，
        // 顺带锁住首次安装的情形：配置文件还不存在时也要能加第一个共享。
        let dir = std::env::temp_dir().join(format!("mooring-host-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        let path = dir.join("mooring.json");
        let _ = std::fs::remove_file(&path);

        let host = Host {
            engine: None,
            metas: vec![],
            disabled: vec![],
            intents: vec![],
            recorder: None,
            history: Mutex::new(vec![]),
            seen: Mutex::new(vec![]),
            started: Instant::now(),
            degraded: None,
            config_path: path.clone(),
            state_dir: dir.clone(),
        };

        host.add_target(crate::config_write::Draft {
            id: "range".into(),
            host: "192.0.2.9".into(),
            share: "TestRange".into(),
            mountpoint: "/private/tmp/range".into(),
            username: "someone".into(),
            interval_secs: 30,
            auto_mount: true,
        })
        .expect("应当写成功");

        let text = std::fs::read_to_string(&path).expect("读不到写出来的配置");
        assert!(text.contains("\"id\": \"range\""), "{text}");
        assert!(text.contains("\"interval\": 30"), "{text}");
    }

    /// 真的起一个引擎，用一个保留的不可达地址（RFC 5737 的 TEST-NET-1），确认
    /// 「探针 → 状态机 → 快照」这条链在真平台上能走通。
    ///
    /// 手动跑：`cargo test -p mooring-app -- --ignored`。它会真的发一次网络请求，
    /// 所以不进默认测试集；地址是保留段，不会碰到任何真实共享。
    #[test]
    #[ignore = "会真的探一个不可达地址"]
    fn a_real_boot_reports_why_the_probe_failed() {
        let dir = std::env::temp_dir().join(format!("mooring-app-boot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        let config = dir.join("mooring.json");
        std::fs::write(
            &config,
            r#"{"targets":[{"id":"probe","host":"192.0.2.9","share":"demo","mountpoint":"/tmp/mooring-check","username":"tester","interval":15,"enabled":true,"intent":"mounted","auto_mount":true}]}"#,
        )
        .expect("写不进配置");
        std::env::set_var("MOORING_CONFIG", &config);
        std::env::set_var("MOORING_STATE_DIR", &dir);

        let host = Host::boot();
        assert!(host.degraded.is_none(), "不该降级：{:?}", host.degraded);

        let mut last = None;
        for _ in 0..40 {
            last = host
                .snapshot()
                .targets
                .first()
                .and_then(|target| target.last.clone());
            if last.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(last.is_some(), "探针结果没有进快照");
        assert_ne!(last.as_deref(), Some("ok"), "保留地址不该探通");

        // 诊断走的是另一条路：现解析、现连端口，再叠上最近一次探针的结论。
        let doctor = host.diagnose("probe").expect("诊断应当给出结果");
        assert_eq!(doctor.steps.len(), 4);
        assert_eq!(doctor.steps[0].name, "名字解析");
        assert_eq!(doctor.steps[0].result, "ok", "字面地址应当解析得出来");
        assert_ne!(doctor.tone, "ok", "探不通就不该报通过");
    }
}
