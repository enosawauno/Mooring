//! 界面背后的那一份东西：一个引擎、一份配置、一段探测历史。
//!
//! 这一层不出现窗口、不出现 Tauri：它可以被测试直接调，也能在没有图形界面的情况下
//! 回答「现在是什么状态」。窗口只是它的一个读者。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use mooring_cli::{parse, plan};
use mooring_core::store::FileRecorder;
use mooring_core::{Engine, Entry, Goal, Intent, Policy, State, TargetId, Tick, UserAction};

use crate::host_util::{interval_secs, lock, open_path};
mod doctor;
mod log;
mod platform;
mod remove;
mod retarget;
mod scan;
mod sessions;
mod sync_bridge;

use crate::secrets::Vault;
use crate::dto::{target_view, SnapshotView, Step, TargetMeta, TimelineView};
use platform::platform_with;

#[cfg(target_os = "macos")]
pub use mooring_platform_mac::MacPlatform as HostPlatform;
#[cfg(target_os = "macos")]
pub use mooring_platform_mac::platform_name;

#[cfg(windows)]
pub use mooring_platform_win::platform_name;
#[cfg(windows)]
pub use mooring_platform_win::WindowsPlatform as HostPlatform;

/// 探测历史留多少点。界面上的折线只画这么多，多了也看不出差别。
const SERIES_LEN: usize = 12;

/// 发布页。清单与安装包都在这里最后一次 Release 的资产里，名字固定、不带版本号。
const RELEASE_PAGE: &str = "https://github.com/enosawauno/Mooring/releases/latest";

/// 会被热重载整体替换的那一组状态。
///
/// 一次配置变更要让引擎、目标表、意图、探测历史一起换。只换一半会出现「界面里有这个
/// 共享、引擎里没有」这种对不上的状态，比不热重载更难查。
/// 凭据文件的懒句柄。
///
/// 启动时只记住路径，第一次真正要用（挂载、记密码、打开设置页）才打开。
/// 打开会跑一次 `ioreg`/`reg` 取机器标识——那是子进程，不该留在启动路径上。
struct VaultRef {
    dir: PathBuf,
    opened: OnceLock<Option<Arc<Vault>>>,
}

impl VaultRef {
    fn new(dir: PathBuf) -> Arc<VaultRef> {
        Arc::new(VaultRef {
            dir,
            opened: OnceLock::new(),
        })
    }

    fn get(&self) -> Option<Arc<Vault>> {
        self.opened
            .get_or_init(|| match Vault::open(&self.dir, None) {
                Ok(vault) => Some(Arc::new(vault)),
                Err(reason) => {
                    eprintln!("凭据没法加密保存：{reason}");
                    None
                }
            })
            .clone()
    }
}

struct Live {
    engine: Option<Engine<HostPlatform>>,
    metas: Vec<TargetMeta>,
    disabled: Vec<TargetMeta>,
    intents: Vec<Intent>,
    history: Vec<Vec<u64>>,
    seen: Vec<u32>,
    /// 最近一次真正读到的一行行快照。换引擎的几毫秒里旧引擎已摘下、新引擎未接上，
    /// 没有它界面会闪成「还没添加任何挂载」——删一条却整页空一下。
    shown: Vec<Entry>,
    degraded: Option<String>,
    /// 配置里那一项：状态变化时要不要弹系统通知。跟着热重载一起换。
    notify: bool,
}

impl Live {
    fn empty(reason: Option<String>) -> Live {
        Live {
            engine: None,
            metas: Vec::new(),
            disabled: Vec::new(),
            intents: Vec::new(),
            history: Vec::new(),
            seen: Vec::new(),
            shown: Vec::new(),
            degraded: reason,
            // 配置读不出来时按"开"算：掉线没人知道，比多弹一次更糟。
            notify: true,
        }
    }
}

/// 从配置算出来、还没起引擎的那一半。拆开是为了热重载：先把配置读通再动旧引擎，
/// 配置写坏了就保持原样继续跑，而不是把正在探测的引擎先停掉再失败。
struct Prepared {
    metas: Vec<TargetMeta>,
    disabled: Vec<TargetMeta>,
    /// 播种给引擎的意图表（沿用上次落盘的选择）。
    seeded: mooring_core::store::Intents,
    /// 界面要显示的那一列意图，顺序与 `metas` 一致。
    marks: Vec<Intent>,
    goals: Vec<Goal>,
    policies: Vec<Policy>,
    notify: bool,
}

/// 读配置、算目标表与意图，不起引擎。
///
/// 拆成两步是为了热重载：配置没读通之前不要碰正在跑的引擎，否则改错一个逗号就会
/// 让探测停摆，而界面上只会看到一片空白。
fn prepare(config_path: &Path, state_dir: &Path) -> Result<Prepared, String> {
    let text = std::fs::read_to_string(config_path)
        .map_err(|err| format!("读不到配置 {}：{err}", config_path.display()))?;
    let mut config = parse(&text).map_err(|err| format!("配置文件有问题：{err}"))?;
    crate::config_write::normalize_config(&mut config);
    let plan = plan(&config, state_dir).map_err(|err| format!("配置里没有可用的目标：{err}"))?;

    let meta_of = |target: &mooring_cli::TargetConfig| TargetMeta {
        id: target.id.clone(),
        name: target.name.clone(),
        host: target.host.clone(),
        share: target.share.clone(),
        mount: target.mountpoint.display().to_string(),
        user: target.username.clone(),
        interval: interval_secs(target.interval),
        auto_mount: target.auto_mount,
    };

    // 顺序必须与 plan 一致：核心只认序号，界面只认 id，两边靠这个顺序对齐。
    let metas: Vec<TargetMeta> = config
        .targets
        .iter()
        .filter(|target| target.enabled)
        .map(meta_of)
        .collect();
    let disabled: Vec<TargetMeta> = config
        .targets
        .iter()
        .filter(|target| !target.enabled)
        .map(meta_of)
        .collect();
    let marks: Vec<Intent> = plan.goals.iter().map(|goal| plan.intents.of(goal)).collect();

    Ok(Prepared {
        metas,
        disabled,
        seeded: plan.intents,
        marks,
        goals: plan.goals,
        policies: plan.policies,
        notify: config.notify,
    })
}

/// 照 `Prepared` 起一个引擎，包成一整份可替换的状态。`previous` 是上一个引擎里各目标停在
/// 哪儿：重建的原因是配置变了，不是它们掉线了。
fn start(
    prepared: Prepared,
    recorder: Arc<FileRecorder>,
    vault: Arc<VaultRef>,
    previous: &[(String, String, State)],
) -> Live {
    let count = prepared.goals.len();
    let engine = Engine::start_with_prev(
        platform_with(vault),
        prepared.goals,
        prepared.policies,
        recorder,
        &prepared.seeded,
        |goal| previous.iter().find(|(h, s, _)| *h == goal.host && *s == goal.share).map(|(_, _, st)| *st),
    );

    Live {
        engine: Some(engine),
        metas: prepared.metas,
        disabled: prepared.disabled,
        intents: prepared.marks,
        // 换了引擎就是新的一轮：折线与探测计数从头开始，别把上一个引擎的点接在后头。
        history: vec![Vec::new(); count],
        seen: vec![0; count],
        shown: Vec::new(),
        degraded: None,
        notify: prepared.notify,
    }
}

/// 记一条探测耗时。只在「探测次数涨了」的时候记：一秒一次的快照读的是同一份结论，
/// 每次都记会把折线压成一条直线，看上去像延迟稳定，其实只是我们在重复采样。
fn remember(live: &mut Live, entries: &[Entry]) {
    for entry in entries.iter() {
        // 按下标对回配置，不按遍历位置：删掉一条之后，快照里中间的槽位是空的，
        // 用位置会把后面每个目标的采样记到前一个身上。
        let index = entry.id.0;
        let Some(last_seen) = live.seen.get(index).copied() else {
            continue;
        };
        if entry.probes == last_seen {
            continue;
        }
        // 探测发出时次数就涨了，结论却还没回来。这时不能推进 `seen`：推进了，
        // 等结果回来时次数没变，这个点就永远记不上，折线一直是空的。
        let Some(ms) = entry.last_ms else { continue };
        live.seen[index] = entry.probes;
        let slot = &mut live.history[index];
        slot.push(ms);
        if slot.len() > SERIES_LEN {
            slot.remove(0);
        }
    }
}

pub struct Host {
    live: Mutex<Live>,
    recorder: Arc<FileRecorder>,
    /// 凭据文件。启动时只是个句柄，第一次要用才打开。
    vault: Arc<VaultRef>,
    started: Instant,
    sync: Arc<crate::sync::service::SyncService>,
    pub config_path: PathBuf,
    pub state_dir: PathBuf,
}

impl Host {
    /// 起来：读配置、播种意图、起引擎。
    ///
    /// 配置读不出来也算起来了：界面要能告诉人「为什么没有共享」，而不是一片空白或
    /// 一个崩溃对话框。
    pub fn boot() -> Host {
        // 状态目录可覆盖，但指到没有配置的目录时不会被认（见 `mooring_cli::state_dir`）：
        // 照着隔离规则填个临时路径，看到的会是一份空配置，而不是自己的共享。
        let state_dir =
            mooring_cli::state_dir().unwrap_or_else(|| PathBuf::from("."));
        let config_path = std::env::var_os("MOORING_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| state_dir.join("mooring.json"));
        Host::open(config_path, state_dir)
    }

    /// 打开窗口的一次全面重检；引擎按十秒合并连着的几次触发。
    /// 路径由调用方给：测试里同一进程跑多条用例，环境变量会互相踩。
    pub fn open(config_path: PathBuf, state_dir: PathBuf) -> Host {
        let recorder = Arc::new(FileRecorder::open(&state_dir));
        let vault = VaultRef::new(state_dir.clone());
        let live = match prepare(&config_path, &state_dir) {
            Ok(prepared) => start(prepared, recorder.clone(), vault.clone(), &[]),
            Err(reason) => Live::empty(Some(reason)),
        };
        let sync = sync_bridge::build_service(&config_path, &state_dir, &vault);

        Host {
            live: Mutex::new(live),
            recorder,
            vault,
            started: Instant::now(),
            sync,
            config_path,
            state_dir,
        }
    }

    /// 打开/关掉通知。先写回配置，再让新配置生效——写失败就不改内存里的值，
    /// 否则界面显示的开关状态会与文件对不上。
    pub fn set_notify(&self, on: bool) -> Result<(), String> {
        crate::config_write::set_notify(&self.config_path, on)?;
        self.reload()
    }

    /// 记一条凭据。按主机存：同一台服务器换共享不用重录。
    pub fn save_password(&self, host: &str, user: &str, password: &str) -> Result<(), String> {
        let vault = self
            .vault
            .get()
            .ok_or("这台机器上取不到标识，密码没法加密保存")?;
        vault.put(host, user, password)
    }

    /// 删掉某台服务器的凭据。界面上的「清除密码」走这里。
    pub fn forget_password(&self, host: &str) -> Result<(), String> {
        let Some(vault) = self.vault.get() else {
            return Ok(());
        };
        vault.remove(host)
    }

    /// 改连接时只改了用户名、没重输密码：把凭据里的用户名对齐过来，密码原样保留。
    ///
    /// 凭据按主机存，里面带着保存时的用户名；挂载用的是那一份，而不是配置里的
    /// `username`。不对齐就会出现「界面写 enosawa、实际拿旧账号登录」——密码没错也被拒。
    pub fn align_credential_user(&self, host: &str, user: &str) -> Result<(), String> {
        let Some(vault) = self.vault.get() else {
            return Ok(());
        };
        let Some(secret) = vault.get(host)? else {
            return Ok(());
        };
        if secret.user == user {
            return Ok(());
        }
        vault.put(host, user, &secret.password)
    }

    /// 存过密码的主机。**不在快照里**：快照每秒读一次，而打开凭据文件要解密；
    /// 更重要的是启动路径不该碰凭据——只在用户打开设置或密码页时才问一次。
    pub fn password_hosts(&self) -> Vec<String> {
        self.vault
            .get()
            .and_then(|vault| vault.hosts().ok())
            .unwrap_or_default()
    }

    /// 列出某个账号在服务器上可见的共享。
    ///
    /// 这是用户点出来的一次性动作，密码只在这条调用里走，不落盘、不进 argv。
    /// 两端各自建一条临时会话：macOS 走 PTY 辅助进程，Windows 走 deviceless 的 IPC$。
    /// 用完都只拆自己建的那条，不碰用户已有的连接。
    pub fn scan_shares(
        &self,
        host: &str,
        username: &str,
        password: &str,
    ) -> Result<Vec<String>, String> {
        // 界面里存过密码时只知道「有密码」，拿不到明文。扫描要真密码，这里就地取一次：
        // 明文只留在本进程，不经过界面，也不进 argv。
        let stored = if password.is_empty() {
            self.vault
                .get()
                .and_then(|vault| vault.get(host).ok().flatten())
                .map(|secret| secret.password)
        } else {
            None
        };
        let password = scan::password(password, stored)?;

        #[cfg(target_os = "macos")]
        {
            use mooring_platform_mac::shares::{self, ShareError};

            shares::list(host, username, &password, shares::SCAN_TIMEOUT).map_err(|err| match err {
                ShareError::AuthRejected => "凭据被拒，检查用户名或密码".to_string(),
                ShareError::HostDown => "主机不可达".to_string(),
                ShareError::Timeout => "扫描超时".to_string(),
                ShareError::Other => "扫描失败".to_string(),
            })
        }
        #[cfg(windows)]
        {
            use mooring_platform_win::shares;

            shares::list(host, username, &password, shares::SCAN_TIMEOUT)
                .map_err(|err| err.message().to_string())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (host, username, password);
            Err("当前平台暂不支持扫描共享".to_string())
        }
    }

    /// 配置改完之后重来一遍，不重启进程。顺序是刻意的：先把新配置读通，通了才动旧引擎；
    /// 配置写坏了就保留原来那个继续探测——热重载不该成为「改错一个逗号，探测全停」的入口。
    pub fn reload(&self) -> Result<(), String> {
        let prepared = match prepare(&self.config_path, &self.state_dir) {
            Ok(prepared) => prepared,
            Err(reason) => {
                lock(&self.live).degraded = Some(reason.clone());
                return Err(reason);
            }
        };

        // 摘掉旧引擎之前先记下每个目标停在哪：换引擎的原因是配置变了，不是它们掉线了。
        let previous = lock(&self.live).engine.as_ref().map(|e| e.states()).unwrap_or_default();

        // 旧引擎先摘下来，在锁外 join：它的探测可能正卡在几秒超时里，抱着锁等会把
        // 每秒一次的界面快照一起冻住。只摘引擎，目标表与上一次快照留着——
        // 新引擎接上之前，界面继续画旧的那一屏，不闪空态。
        let old_engine = lock(&self.live).engine.take();
        drop(old_engine);

        let fresh = start(prepared, Arc::clone(&self.recorder), self.vault.clone(), &previous);
        *lock(&self.live) = fresh;
        Ok(())
    }

    pub fn snapshot(&self) -> SnapshotView {
        let mut live = lock(&self.live);
        let entries = match live.engine.as_ref().map(|engine| engine.snapshot()) {
            Some(rows) => {
                // 引擎在：这是唯一真相，缓存跟着更新（目标删光时它就是空的）。
                live.shown = rows.clone();
                rows
            }
            // 引擎正被换下：手上这份是上一次读到的，继续画它，别闪空列表。
            None if !live.shown.is_empty() => live.shown.clone(),
            None => Vec::new(),
        };
        let now = self.now();
        remember(&mut live, &entries);

        let mut targets = Vec::with_capacity(entries.len());
        for entry in entries.iter() {
            let index = entry.id.0;
            let Some(meta) = live.metas.get(index) else {
                continue;
            };
            let intent = live.intents.get(index).copied().unwrap_or(Intent::Mounted);
            let series = live.history.get(index).map(Vec::as_slice).unwrap_or(&[]);
            targets.push(target_view(entry, meta, series, now, intent));
        }

        SnapshotView {
            version: mooring_core::version().to_string(),
            platform: platform_name().to_string(),
            degraded: live.degraded.clone(),
            config_path: self.config_path.display().to_string(),
            state_dir: self.state_dir.display().to_string(),
            uptime: self.started.elapsed().as_secs(),
            targets,
            disabled: live.disabled.clone(),
            notify: live.notify,
        }
    }

    /// 用户动作。找不到 id 就明确报错：界面点了没反应比报错更难查。
    pub fn act(&self, id: &str, action: &str) -> Result<(), String> {
        let action = match action {
            "mount" => UserAction::Mount,
            "unmount" => UserAction::Unmount,
            "retry" => UserAction::Retry,
            "disable" => UserAction::Disable,
            "enable" => UserAction::Enable,
            "resolve" => UserAction::Resolve,
            other => return Err(format!("不认识的动作：{other}")),
        };

        // 显式「重试 / 挂载」才允许挪走同一共享的旧挂载：macOS 对同一 SMB 共享只保留
        // 一条挂载，已经挂在别处时不会按配置路径再挂一份。自动探测与退避重试不走这里。
        if matches!(action, UserAction::Mount | UserAction::Retry) {
            let meta = {
                let live = lock(&self.live);
                live.metas
                    .iter()
                    .find(|meta| meta.id == id)
                    .map(|meta| (meta.host.clone(), meta.share.clone(), PathBuf::from(&meta.mount)))
            };
            if let Some((host, share, mountpoint)) = meta {
                crate::reclaim::clear_other(&host, &share, &mountpoint)?;
            }
        }

        let live = lock(&self.live);
        let index = live
            .metas
            .iter()
            .position(|meta| meta.id == id)
            .ok_or_else(|| format!("没有这个共享：{id}"))?;
        let engine = live.engine.as_ref().ok_or("引擎没有起来")?;
        // 列表里已经没有这条了。配置表在下一次重载之前还留着它的残影，不能让它接动作。
        if engine.retired(TargetId(index)) {
            return Err(format!("没有这个共享：{id}"));
        }
        engine.user(TargetId(index), action);
        Ok(())
    }

    /// 时间线：只读已经落盘的那份。
    ///
    /// 核心只写不读（它拿不到「用户想按什么筛」），界面读一份倒序的最近若干行就够了。
    pub fn timeline(&self, id: Option<&str>, limit: usize) -> TimelineView {
        let target = id.and_then(|id| {
            let live = lock(&self.live);
            live.metas
                .iter()
                .chain(live.disabled.iter())
                .find(|meta| meta.id == id)
                .map(|meta| (meta.host.clone(), meta.share.clone()))
        });

        match target {
            Some((host, share)) => {
                crate::host_util::timeline_page(&self.state_dir, Some((&host, &share)), limit)
            }
            None => crate::host_util::timeline_page(&self.state_dir, None, limit),
        }
    }

    /// 用真实探测验一组还没写进配置的值：向导里的「测试连接」走这条。
    pub fn check(&self, host: &str, share: &str, username: &str) -> Vec<Step> {
        crate::diagnose::steps(host, share, username)
    }

    /// 把发布页交给系统浏览器。
    ///
    /// 只做「送人去下载」，不做「替你判断有没有新版」：检查要先验清单签名，那需要一个
    /// 签名库；在没有它之前给出「有新版本」的结论，等于让任何人都能改掉这个结论。
    pub fn open_release(&self) -> Result<(), String> {
        open_path(Path::new(RELEASE_PAGE))
    }

    /// 在访达里打开挂载点。路径来自配置，不接受前端传任意路径。
    pub fn open_target(&self, id: &str) -> Result<(), String> {
        let mount = {
            let live = lock(&self.live);
            let meta = live
                .metas
                .iter()
                .find(|meta| meta.id == id)
                .ok_or_else(|| format!("没有这个共享：{id}"))?;
            meta.mount.clone()
        };
        let path = Path::new(&mount);
        if !path.exists() {
            return Err(format!("{mount} 现在不在"));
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

    /// 改一条已有的共享。id 不变，其余字段按表单覆盖。
    ///
    /// 挂载点变了要先拆旧的那条，顺序与告警口径见 `host::retarget`。
    pub fn update_target(&self, draft: crate::config_write::Draft) -> Result<(), String> {
        retarget::update(self, draft)
    }

    pub fn set_target_enabled(&self, id: &str, on: bool) -> Result<(), String> {
        crate::config_write::set_enabled(&self.config_path, id, on)
    }

    /// 反馈要带的诊断信息。目标状态取自快照，时间线由上下文自己读。
    pub fn feedback_context(&self, _include_logs: bool) -> crate::feedback::Context {
        let snapshot = self.snapshot();
        let mut context = crate::feedback::Context::capture(&self.state_dir);
        context.targets_enabled = snapshot.targets.len();
        context.targets_disabled = snapshot.disabled.len();
        context.targets_total = context.targets_enabled + context.targets_disabled;
        context.interval_secs = snapshot
            .targets
            .first()
            .map(|target| target.interval)
            .unwrap_or(15);
        context.target_lines = snapshot
            .targets
            .iter()
            .map(|target| {
                format!(
                    "{} {} -> {} · {} · 失败 {} · 探测 {}",
                    target.host, target.share, target.mount, target.state, target.fails, target.probes
                )
            })
            .collect();
        context
    }

    /// 提交一条反馈：先落本地包，再尽力上传。上传失败时包留在盘上，下次启动补传。
    pub fn feedback_submit(
        &self,
        kind: &str,
        text: &str,
        include_logs: bool,
    ) -> Result<crate::feedback::Outcome, String> {
        // 以草稿目录里的实际文件为准：草稿记录可能还没跟上刚复制进来的那一份。
        let attachments = crate::feedback::package::draft_attachments_list(&self.state_dir)
            .into_iter()
            .map(|item| {
                crate::feedback::package::draft_attachment_path(
                    &self.state_dir,
                    &item.file_name,
                )
            })
            .collect();
        let request = crate::feedback::Request {
            kind: kind.to_string(),
            text: text.to_string(),
            include_logs,
            attachments,
        };
        let context = self.feedback_context(include_logs);
        crate::feedback::submit(&self.state_dir, &request, context)
    }

    pub fn feedback_add_attachment(
        &self,
        path: &str,
    ) -> Result<crate::feedback::Attachment, String> {
        crate::feedback::package::import_attachment(&self.state_dir, Path::new(path))
    }

    pub fn feedback_remove_attachment(&self, file_name: &str) {
        crate::feedback::package::remove_attachment(&self.state_dir, file_name);
    }

    pub fn feedback_draft(&self) -> Option<crate::feedback::Draft> {
        crate::feedback::package::load_draft(&self.state_dir)
    }

    /// 只存正文与开关；附件以草稿目录里的实际文件为准。
    ///
    /// 不能从旧 `draft.json` 里取附件：刚复制进来、还没落进草稿记录的那一个会被漏掉，
    /// 提交时就会少传一张截图，而界面上明明列着它。
    pub fn feedback_save_draft(
        &self,
        kind: &str,
        text: &str,
        include_logs: bool,
    ) -> Result<(), String> {
        let attachments: Vec<crate::feedback::package::AttachmentRecord> =
            crate::feedback::package::draft_attachments_list(&self.state_dir)
                .into_iter()
                .map(|item| crate::feedback::package::AttachmentRecord {
                    file_name: item.file_name,
                    original_name: item.original_name,
                    bytes: item.bytes,
                })
                .collect();
        // 空白且没有附件就是没有草稿：留一个空文件只会让下次打开时以为有东西要恢复。
        if text.trim().is_empty() && attachments.is_empty() {
            self.feedback_clear();
            return Ok(());
        }
        let draft = crate::feedback::Draft {
            kind: kind.to_string(),
            text: text.to_string(),
            include_logs,
            attachments,
        };
        crate::feedback::package::save_draft(&self.state_dir, &draft)
    }

    pub fn feedback_clear(&self) {
        crate::feedback::package::clear_draft(&self.state_dir);
    }

    pub fn feedback_pending(&self) -> usize {
        crate::feedback::pending(&self.state_dir)
    }

    pub fn feedback_recover(&self) -> crate::feedback::Recover {
        crate::feedback::recover(&self.state_dir)
    }

    pub fn feedback_reveal(&self) -> Result<(), String> {
        let root = crate::feedback::package::root(&self.state_dir);
        std::fs::create_dir_all(&root).map_err(|err| format!("建不出反馈目录：{err}"))?;
        open_path(&root)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::host_util::parse_line;
    use mooring_core::{Entry, ProbeOutcome, State, TargetId};

    fn entry(state: State, last: Option<ProbeOutcome>, last_ms: Option<u64>) -> Entry {
        Entry {
            id: TargetId(0),
            state,
            fails: 2,
            auths: 0,
            mounted: false,
            capacity: None,
            next_probe: Some(Tick::from_millis(15_000)),
            busy: false,
            probes: 9,
            last,
            last_ms,
            last_mount: None,
        }
    }

    fn meta() -> TargetMeta {
        TargetMeta {
            id: "nas-media".into(),
            name: String::new(),
            host: "nas.lan".into(),
            share: "media".into(),
            mount: "/Volumes/media".into(),
            user: "someone".into(),
            interval: 15,
            auto_mount: true,
        }
    }

    /// 只带目标表、不起引擎的宿主：探测历史这类纯记账行为不需要真引擎。
    fn scratch_host(metas: Vec<TargetMeta>) -> Host {
        let dir = std::env::temp_dir().join(format!("mooring-host-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let count = metas.len();
        Host {
            live: Mutex::new(Live {
                engine: None,
                metas,
                disabled: Vec::new(),
                intents: Vec::new(),
                history: vec![Vec::new(); count],
                seen: vec![0; count],
                shown: Vec::new(),
                degraded: None,
                notify: true,
            }),
            recorder: Arc::new(FileRecorder::open(&dir)),
            vault: VaultRef::new(dir.clone()),
            started: Instant::now(),
            sync: sync_bridge::test_service(dir.clone()),
            config_path: dir.join("mooring.json"),
            state_dir: dir,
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
    fn a_drive_letter_reaches_the_panel_without_its_colon() {
        // 配置里必须写 `W:`，平台层才认得出这是盘符；界面只该显示用户敲的那个字母。
        let mut meta = meta();
        meta.mount = "W:".into();
        let view = target_view(
            &entry(State::Moored, Some(ProbeOutcome::Ok), None),
            &meta,
            &[],
            Tick::ZERO,
            Intent::Mounted,
        );
        assert_eq!(view.mount, "W");
    }

    #[test]
    fn a_snagged_target_does_not_claim_a_countdown() {
        // 停手的目标没有下一次探测：写 0 秒会被读成「马上就好」。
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
        // 探测发出时次数已经涨了，结论还没回来。若这时推进记号，等结果回来时次数没变，
        // 这个点就永远进不了折线——界面上会一直显示「还没攒够样本」。
        let host = scratch_host(vec![meta()]);

        let mut pending = entry(State::Adrift, None, None);
        pending.probes = 1;
        remember(&mut lock(&host.live), &[pending]);

        let mut settled = entry(State::Adrift, Some(ProbeOutcome::HostDown), Some(12));
        settled.probes = 1;
        remember(&mut lock(&host.live), &[settled]);

        assert_eq!(lock(&host.live).history[0], vec![12]);
    }

    #[test]
    fn the_history_keeps_only_the_last_dozen_samples() {
        let host = scratch_host(vec![meta()]);

        for probes in 1..=20u32 {
            let mut sample = entry(State::Moored, Some(ProbeOutcome::Ok), Some(probes as u64));
            sample.probes = probes;
            remember(&mut lock(&host.live), &[sample]);
        }

        let history = lock(&host.live);
        assert_eq!(history.history[0].len(), SERIES_LEN);
        assert_eq!(history.history[0].last().copied(), Some(20));
    }

    #[test]
    fn adding_a_target_through_the_host_really_writes_the_file() {        // 命令层只是把表单转成 Draft，真正落盘在这里。这条锁住那条转接，
        // 顺带锁住首次安装的情形：配置文件还不存在时也要能加第一个共享。
        let dir = std::env::temp_dir().join(format!("mooring-host-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        let path = dir.join("mooring.json");
        let _ = std::fs::remove_file(&path);

        let host = Host {
            live: Mutex::new(Live {
                engine: None,
                metas: Vec::new(),
                disabled: Vec::new(),
                intents: Vec::new(),
                history: Vec::new(),
                seen: Vec::new(),
                shown: Vec::new(),
                degraded: None,
                notify: true,
            }),
            recorder: Arc::new(FileRecorder::open(&dir)),
            vault: VaultRef::new(dir.clone()),
            started: Instant::now(),
            sync: sync_bridge::test_service(dir.clone()),
            config_path: path.clone(),
            state_dir: dir.clone(),
        };

        host.add_target(crate::config_write::Draft {
            id: "range".into(),
            name: String::new(),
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
    /// 「探测 → 状态机 → 快照」这条链在真平台上能走通。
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
        let degraded = host.snapshot().degraded;
        assert!(degraded.is_none(), "不该降级：{degraded:?}");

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
        assert!(last.is_some(), "探测结果没有进快照");
        assert_ne!(last.as_deref(), Some("ok"), "保留地址不该探通");

        // 诊断走的是另一条路：现解析、现连端口，再叠上最近一次探测的结论。
        let doctor = host.diagnose("probe").expect("诊断应当给出结果");
        assert_eq!(doctor.steps.len(), 4);
        assert_eq!(doctor.steps[0].name, "名字解析");
        assert_eq!(doctor.steps[0].result, "ok", "字面地址应当解析得出来");
        assert_ne!(doctor.tone, "ok", "探不通就不该报通过");
    }
}

#[cfg(test)]
mod reload_tests {
    use std::path::PathBuf;

    use super::Host;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mooring-reload-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        dir
    }

    fn write_config(dir: &std::path::Path, body: &str) -> PathBuf {
        let path = dir.join("mooring.json");
        std::fs::write(&path, body).expect("写不进配置");
        path
    }

    fn target(id: &str, share: &str) -> String {
        format!(
            r#"{{"id":"{id}","host":"nas.lan","share":"{share}","mountpoint":"/Volumes/{share}","username":"u","interval":15,"enabled":true,"intent":"mounted","auto_mount":false}}"#
        )
    }

    /// 起宿主时不走环境变量：同一进程里跑多条用例，环境变量会互相踩。
    fn host_at(path: PathBuf, dir: &std::path::Path) -> Host {
        Host::open(path, dir.to_path_buf())
    }

    #[test]
    fn reloading_picks_up_a_target_added_to_the_file() {
        let dir = scratch("add");
        let path = write_config(&dir, &format!(r#"{{"targets":[{}]}}"#, target("nas", "media")));
        let host = host_at(path.clone(), &dir);
        assert_eq!(host.snapshot().targets.len(), 1);

        // 用户在设置页加了一个共享，落盘后调 reload——界面不必重启进程就能看到它。
        write_config(
            &dir,
            &format!(
                r#"{{"targets":[{},{}]}}"#,
                target("nas", "media"),
                target("bk", "backup")
            ),
        );
        host.reload().expect("改完的配置应当能重载");
        assert_eq!(host.snapshot().targets.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_config_keeps_the_running_targets() {
        let dir = scratch("broken");
        let path = write_config(&dir, &format!(r#"{{"targets":[{}]}}"#, target("nas", "media")));
        let host = host_at(path, &dir);
        assert_eq!(host.snapshot().targets.len(), 1);

        // 手写配置少了一个括号：不能因为一次改错就把探测停掉。
        write_config(&dir, r#"{"targets":[{"id":"nas""#);
        assert!(host.reload().is_err(), "坏配置应当报错");
        let snapshot = host.snapshot();
        assert_eq!(snapshot.targets.len(), 1, "旧引擎该继续跑");
        assert!(snapshot.degraded.is_some(), "要让界面知道配置有问题");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reloading_resets_the_probe_history() {
        let dir = scratch("history");
        let path = write_config(&dir, &format!(r#"{{"targets":[{}]}}"#, target("nas", "media")));
        let host = host_at(path, &dir);
        // 换引擎就是新的一轮：折线不该把上一个引擎的采样接在后头。
        let before = host.snapshot();
        assert_eq!(before.targets.len(), 1);
        host.reload().expect("重载应当成功");
        assert!(host.snapshot().targets[0].series.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 换引擎的几毫秒里不能闪成「还没添加任何挂载」。
    ///
    /// 真相在引擎里，但旧引擎要先摘下来 join、新的才接上；这段窗口里快照必须
    /// 继续画上一次那一屏，否则删一条共享整页会空一下，看上去像配置被清空了。
    #[test]
    fn a_snapshot_taken_while_the_engine_is_swapped_out_keeps_the_last_rows() {
        let dir = scratch("gap");
        let path = write_config(&dir, &format!(r#"{{"targets":[{}]}}"#, target("nas", "media")));
        let host = host_at(path, &dir);
        assert_eq!(host.snapshot().targets.len(), 1, "先让缓存里有一行");

        // 模拟重载的中间态：引擎已摘下，新引擎还没装进来。
        let engine = host.live.lock().expect("锁坏了").engine.take();
        assert!(engine.is_some());
        let during = host.snapshot();
        assert_eq!(during.targets.len(), 1, "换引擎期间不能闪成空列表");
        drop(engine);
        // SAFETY(测试自建的临时目录：路径由 temp_dir 与进程号拼出，删的只可能是它)
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod feedback_tests {
    use std::path::PathBuf;

    use super::Host;

    fn host_at(name: &str) -> Host {
        let dir = std::env::temp_dir().join(format!("mooring-host-fb-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        Host::open(dir.join("mooring.json"), dir)
    }

    fn scratch_file(host: &Host, name: &str) -> PathBuf {
        let path = host.state_dir.join(name);
        std::fs::write(&path, b"image-bytes").expect("写不出样例文件");
        path
    }

    #[test]
    fn saving_a_draft_records_attachments_that_just_arrived() {
        // 附件先复制进草稿目录，紧接着存正文：从旧 draft.json 取附件会把它漏掉，
        // 提交时就少传一张截图，而界面上明明列着它。
        let host = host_at("draft");
        let source = scratch_file(&host, "shot.png");
        host.feedback_add_attachment(source.to_str().unwrap())
            .expect("附件应当能复制进来");

        host.feedback_save_draft("bug", "看一下这张图", true)
            .expect("草稿应当能保存");

        let draft = host.feedback_draft().expect("草稿应当读得回来");
        assert_eq!(draft.attachments.len(), 1, "刚加的附件必须进草稿");
        assert_eq!(draft.attachments[0].original_name, "shot.png");
        let _ = std::fs::remove_dir_all(&host.state_dir);
    }

    #[test]
    fn an_empty_draft_is_cleared_instead_of_left_behind() {
        let host = host_at("empty");
        host.feedback_save_draft("bug", "   ", true).unwrap();
        assert!(host.feedback_draft().is_none(), "空白草稿不该留下");
        let _ = std::fs::remove_dir_all(&host.state_dir);
    }
}

