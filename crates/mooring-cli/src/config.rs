//! 配置：一份 JSON，字段见架构文档。
//!
//! 解析是**严格**的：认不出的键直接报错。理由是这份文件由本程序读、由人手改，字段名写错
//! 一个字母（`mount_point`）如果被静默忽略，程序会拿一个空挂载点去跑，而人以为自己写对了。
//! 多写一个字段会被拒绝，比少读一个字段安全。

use std::path::PathBuf;

use mooring_core::{Intent, Interval};

use crate::json::{self, Value};

/// 一份配置。
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub targets: Vec<TargetConfig>,
    /// 状态变化时是否弹系统通知。
    ///
    /// 缺省为真：老配置文件里没有这一项，不该因为少写一个键就把提醒关掉——
    /// 掉线没人知道，比多弹一次更糟。
    pub notify: bool,
    /// 标题栏按钮的样式：`traffic` 是左上角交通灯，`caption` 是把
    /// 最小化/关闭画到右上角（Windows 习惯）。macOS 始终用交通灯。
    pub window_controls: WindowControls,
    /// 同步任务与引擎级设置。缺省为空表，不影响只做挂载的旧配置。
    pub sync: SyncConfig,
}

/// 同步段的引擎级设置与任务表。
#[derive(Debug, Clone, PartialEq)]
pub struct SyncConfig {
    /// 同时运行的同步任务数，1–4，缺省 1。
    pub max_parallel_tasks: usize,
    /// 非限速时段的全局总限速，单位 MB/s；0 表示不限。
    pub bandwidth_limit_mb: u64,
    pub tasks: Vec<SyncTask>,
}

impl Default for SyncConfig {
    fn default() -> Self {
        SyncConfig {
            max_parallel_tasks: 1,
            bandwidth_limit_mb: 0,
            tasks: Vec::new(),
        }
    }
}

impl SyncConfig {
    /// 全默认时不写进文件：只做挂载的配置不需要凭空多出一段 sync。
    pub fn is_default(&self) -> bool {
        self.max_parallel_tasks == 1 && self.bandwidth_limit_mb == 0 && self.tasks.is_empty()
    }
}

/// 同步任务的一条定义。v1 只做单向 copy，方向经 `mode` 留出扩展位。
#[derive(Debug, Clone, PartialEq)]
pub struct SyncTask {
    pub id: String,
    /// 卡片上显示的名字。空串表示没填，界面回落到 id。
    pub name: String,
    /// 本地源目录。
    pub source: PathBuf,
    pub backend: SyncBackend,
    pub host: String,
    pub port: u16,
    /// 目标端路径。
    pub path: String,
    /// 凭据库里的主机引用。缺省与 `host` 相同。
    pub credential_host: String,
    pub trigger: SyncTrigger,
    /// 仅在定时触发时需要，单位秒。
    pub interval: Option<u64>,
    /// 勾选树：白名单语义，未勾中的不同步。
    pub tree: Vec<TreeEntry>,
    pub rules: SyncRules,
    /// 任务内文件并发数，1–16，缺省 4。
    pub transfers: u8,
    pub mode: SyncMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncBackend {
    Smb,
    Webdav,
    Sftp,
}

impl SyncBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            SyncBackend::Smb => "smb",
            SyncBackend::Webdav => "webdav",
            SyncBackend::Sftp => "sftp",
        }
    }

    /// 配置省略端口时按后端的默认端口。
    pub fn default_port(self) -> u16 {
        match self {
            SyncBackend::Smb => 445,
            SyncBackend::Webdav => 5006,
            SyncBackend::Sftp => 21,
        }
    }

    /// 默认端口不可达时按协议回退的端口；没有回退约定的后端返回 `None`。
    pub fn fallback_port(self) -> Option<u16> {
        match self {
            SyncBackend::Smb => None,
            SyncBackend::Webdav => Some(443),
            SyncBackend::Sftp => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncTrigger {
    Manual,
    Interval,
    Realtime,
}

impl SyncTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            SyncTrigger::Manual => "manual",
            SyncTrigger::Interval => "interval",
            SyncTrigger::Realtime => "realtime",
        }
    }
}

/// 同步方向。v1 只实现 Copy，Sync / Bisync 先占位，后续补实现不改配置结构。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMode {
    Copy,
    Sync,
    Bisync,
}

impl SyncMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SyncMode::Copy => "copy",
            SyncMode::Sync => "sync",
            SyncMode::Bisync => "bisync",
        }
    }
}

/// 勾选树的一项。`included = false` 表示显式取消勾中。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    pub path: String,
    pub included: bool,
    /// 勾中的是目录还是单个文件：目录的勾中会继承包含其内容，文件不会。
    pub dir: bool,
}

/// 自定义过滤规则，预设排除清单是硬底线，不在配置里。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncRules {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

/// 标题栏按钮样式。配置里存字符串，读进来后只留这两个值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowControls {
    Traffic,
    Caption,
}

impl WindowControls {
    pub fn as_str(self) -> &'static str {
        match self {
            WindowControls::Traffic => "traffic",
            WindowControls::Caption => "caption",
        }
    }
}

impl Default for WindowControls {
    fn default() -> Self {
        WindowControls::Traffic
    }
}

/// 一个目标。
#[derive(Debug, Clone, PartialEq)]
pub struct TargetConfig {
    /// 稳定标识，用于时间线与命令行。改地址不变。
    pub id: String,
    /// 卡片上显示的名字。空串表示没填，界面回落到共享名。
    pub name: String,
    pub host: String,
    pub share: String,
    pub mountpoint: PathBuf,
    pub username: String,
    pub interval: Interval,
    pub enabled: bool,
    /// 初始意图。状态文件里有记录时以状态文件为准——人点出来的「此刻不要」不该被
    /// 一份可能被 Git 回滚的配置覆盖。
    pub intent: Intent,
    pub auto_mount: bool,
}

/// 读一份配置文本。错误消息带字节偏移，手改时按位置找。
pub fn parse(text: &str) -> Result<Config, String> {
    let root = json::parse(text).map_err(|err| err.to_string())?;
    let fields = root
        .as_obj()
        .ok_or_else(|| format!("顶层应该是对象，实际是{}", root.kind()))?;

    let mut targets = Vec::new();
    let mut notify = true;
    let mut window_controls = WindowControls::default();
    let mut sync = SyncConfig::default();
    let mut seen_ids: Vec<String> = Vec::new();
    for (name, value) in fields {
        match name.as_str() {
            "notify" => notify = flag(value, "notify")?,
            "window_controls" => window_controls = window_controls_of(value)?,
            "targets" => {
                let items = value
                    .as_arr()
                    .ok_or_else(|| format!("`targets` 应该是数组，实际是{}", value.kind()))?;
                for (index, item) in items.iter().enumerate() {
                    let target = target(item).map_err(|err| format!("第 {index} 个目标：{err}"))?;
                    if seen_ids.contains(&target.id) {
                        return Err(format!("`id` 重复了：{}", target.id));
                    }
                    seen_ids.push(target.id.clone());
                    targets.push(target);
                }
            }
            "sync" => sync = sync_section_of(value)?,
            other => return Err(format!("认不出的顶层字段 `{other}`")),
        }
    }
    /* 空表是合法配置：删掉最后一条共享之后文件就是这个样子，而界面还要能在这份文件上
       再加回一条。空表该不该跑巡检是入口的事（见 `mooring run`），不是语法的事。 */
    if let Some(message) = host_user_conflict(&targets) {
        return Err(message);
    }
    Ok(Config { targets, notify, window_controls, sync })
}

/// 同一台服务器只允许一个用户名。Windows 的 SMB 客户端每个登录会话对一台服务器
/// 只保留一套凭据；配置里出现两套，第二条一定 1219，而且报错会指向密码。
fn window_controls_of(value: &Value) -> Result<WindowControls, String> {
    let text = text(value, "window_controls")?;
    match text.trim() {
        "traffic" => Ok(WindowControls::Traffic),
        "caption" => Ok(WindowControls::Caption),
        other => Err(format!(
            "`window_controls` 只能是 traffic 或 caption，实际是 `{other}`"
        )),
    }
}

fn host_user_conflict(targets: &[TargetConfig]) -> Option<String> {
    let mut seen: Vec<(String, String, String)> = Vec::new();
    for target in targets.iter().filter(|target| target.enabled) {
        let host = target.host.trim().to_ascii_lowercase();
        let user = target.username.trim().to_string();
        match seen.iter().find(|(seen_host, _, _)| *seen_host == host) {
            Some((_, seen_user, seen_share)) if *seen_user != user => {
                return Some(format!(
                    "同一台服务器只能用一个账号：`{}` 上「{}」用「{}」，而「{}」用「{}」。\
                     Windows 每个登录会话对同一服务器只保留一套凭据，第二条会直接 1219。",
                    target.host,
                    seen_share,
                    display_user(seen_user),
                    target.share,
                    display_user(&user)
                ));
            }
            Some(_) => {}
            None => seen.push((host, user, target.share.clone())),
        }
    }
    None
}

fn display_user(user: &str) -> &str {
    if user.is_empty() {
        "本机身份"
    } else {
        user
    }
}

fn target(value: &Value) -> Result<TargetConfig, String> {
    let fields = value
        .as_obj()
        .ok_or_else(|| format!("应该是对象，实际是{}", value.kind()))?;

    let mut id = None;
    let mut name = Some(String::new());
    let mut host = None;
    let mut share = None;
    let mut mountpoint = None;
    let mut username = Some(String::new());
    let mut interval = Some(Interval::Secs15);
    let mut enabled = Some(true);
    let mut intent = Some(Intent::Mounted);
    let mut auto_mount = Some(true);

    for (field, value) in fields {
        match field.as_str() {
            "id" => id = Some(text(value, "id")?),
            "name" => name = Some(text(value, "name")?),
            "host" => host = Some(text(value, "host")?),
            "share" => share = Some(text(value, "share")?),
            "mountpoint" => mountpoint = Some(PathBuf::from(text(value, "mountpoint")?)),
            "username" => username = Some(text(value, "username")?),
            "interval" => interval = Some(interval_of(value)?),
            "enabled" => enabled = Some(flag(value, "enabled")?),
            "intent" => intent = Some(intent_of(value)?),
            "auto_mount" => auto_mount = Some(flag(value, "auto_mount")?),
            other => return Err(format!("认不出的字段 `{other}`")),
        }
    }

    let id = id.ok_or("缺 `id`")?;
    let host = host.ok_or("缺 `host`")?;
    let share = share.ok_or("缺 `share`")?;
    let mountpoint = mountpoint.ok_or("缺 `mountpoint`")?;
    if id.trim().is_empty() {
        return Err("`id` 是空的".to_string());
    }
    if host.trim().is_empty() {
        return Err(format!("`{id}` 的 `host` 是空的"));
    }
    if share.trim().is_empty() {
        return Err(format!("`{id}` 的 `share` 是空的"));
    }
    if mountpoint.as_os_str().is_empty() {
        return Err(format!("`{id}` 的 `mountpoint` 是空的"));
    }

    Ok(TargetConfig {
        id,
        name: name.unwrap_or_default(),
        host,
        share,
        mountpoint,
        username: username.unwrap_or_default(),
        interval: interval.unwrap_or(Interval::Secs15),
        enabled: enabled.unwrap_or(true),
        intent: intent.unwrap_or(Intent::Mounted),
        auto_mount: auto_mount.unwrap_or(true),
    })
}

fn text(value: &Value, name: &str) -> Result<String, String> {
    value
        .as_str()
        .map(|text| text.to_string())
        .ok_or_else(|| format!("`{name}` 应该是字符串，实际是{}", value.kind()))
}

fn flag(value: &Value, name: &str) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("`{name}` 应该是 true 或 false，实际是{}", value.kind()))
}

/// 间隔按秒数读。15/30 仍是具名档位，其余正整数走自定义。
fn interval_of(value: &Value) -> Result<Interval, String> {
    match value.as_num() {
        Some(15.0) => Ok(Interval::Secs15),
        Some(30.0) => Ok(Interval::Secs30),
        Some(n) if n >= 1.0 && n.fract() == 0.0 => Ok(Interval::Custom(n as u64)),
        Some(other) => Err(format!("`interval` 应该是正整数秒数，实际是 {other}")),
        None => Err(format!(
            "`interval` 应该是正整数秒数，实际是{}",
            value.kind()
        )),
    }
}

fn intent_of(value: &Value) -> Result<Intent, String> {
    match value.as_str() {
        Some("mounted") => Ok(Intent::Mounted),
        Some("unmounted") => Ok(Intent::Unmounted),
        Some(other) => Err(format!(
            "`intent` 只能是 mounted 或 unmounted，实际是 `{other}`"
        )),
        None => Err(format!(
            "`intent` 应该是字符串，实际是{}",
            value.kind()
        )),
    }
}

fn uint(value: &Value, name: &str, min: u64, max: u64) -> Result<u64, String> {
    match value.as_num() {
        Some(n) if n.fract() == 0.0 && n >= min as f64 && n <= max as f64 => Ok(n as u64),
        Some(other) => Err(format!(
            "`{name}` 应该是 {min} 到 {max} 之间的整数，实际是 {other}"
        )),
        None => Err(format!("`{name}` 应该是整数，实际是{}", value.kind())),
    }
}

fn sync_section_of(value: &Value) -> Result<SyncConfig, String> {
    let fields = value
        .as_obj()
        .ok_or_else(|| format!("`sync` 应该是对象，实际是{}", value.kind()))?;
    let mut config = SyncConfig::default();
    let mut seen_ids: Vec<String> = Vec::new();
    for (field, value) in fields {
        match field.as_str() {
            "max_parallel_tasks" => {
                config.max_parallel_tasks = uint(value, "max_parallel_tasks", 1, 4)? as usize
            }
            "bandwidth_limit_mb" => {
                config.bandwidth_limit_mb = uint(value, "bandwidth_limit_mb", 0, 1_000_000_000)?
            }
            "tasks" => {
                let items = value
                    .as_arr()
                    .ok_or_else(|| format!("`tasks` 应该是数组，实际是{}", value.kind()))?;
                for (index, item) in items.iter().enumerate() {
                    let task =
                        sync_task(item).map_err(|err| format!("第 {index} 个同步任务：{err}"))?;
                    if seen_ids.contains(&task.id) {
                        return Err(format!("同步任务的 `id` 重复了：{}", task.id));
                    }
                    seen_ids.push(task.id.clone());
                    config.tasks.push(task);
                }
            }
            other => return Err(format!("`sync` 里认不出的字段 `{other}`")),
        }
    }
    Ok(config)
}

fn sync_task(value: &Value) -> Result<SyncTask, String> {
    let fields = value
        .as_obj()
        .ok_or_else(|| format!("应该是对象，实际是{}", value.kind()))?;

    let mut id = None;
    let mut name = Some(String::new());
    let mut source = None;
    let mut backend = None;
    let mut host = None;
    let mut port = None;
    let mut path = None;
    let mut credential_host = None;
    let mut trigger = Some(SyncTrigger::Manual);
    let mut interval = None;
    let mut tree = None;
    let mut rules = SyncRules::default();
    let mut transfers = Some(4);
    let mut mode = Some(SyncMode::Copy);

    for (field, value) in fields {
        match field.as_str() {
            "id" => id = Some(text(value, "id")?),
            "name" => name = Some(text(value, "name")?),
            "source" => source = Some(PathBuf::from(text(value, "source")?)),
            "backend" => backend = Some(sync_backend_of(value)?),
            "host" => host = Some(text(value, "host")?),
            "port" => port = Some(port_of(value)?),
            "path" => path = Some(text(value, "path")?),
            "credential_host" => credential_host = Some(text(value, "credential_host")?),
            "trigger" => trigger = Some(sync_trigger_of(value)?),
            "interval" => interval = Some(uint(value, "interval", 1, 1_000_000_000)?),
            "tree" => tree = Some(sync_tree_of(value)?),
            "rules" => rules = sync_rules_of(value)?,
            "transfers" => transfers = Some(uint(value, "transfers", 1, 16)? as u8),
            "mode" => mode = Some(sync_mode_of(value)?),
            other => return Err(format!("认不出的字段 `{other}`")),
        }
    }

    let id = id.ok_or("缺 `id`")?;
    if id.trim().is_empty() {
        return Err("`id` 是空的".to_string());
    }
    let source = source.ok_or("缺 `source`")?;
    if source.to_string_lossy().trim().is_empty() {
        return Err(format!("`{id}` 的 `source` 是空的"));
    }
    let backend = backend.ok_or("缺 `backend`")?;
    let host = host.ok_or("缺 `host`")?;
    if host.trim().is_empty() {
        return Err(format!("`{id}` 的 `host` 是空的"));
    }
    let path = path.ok_or("缺 `path`")?;
    if path.trim().is_empty() {
        return Err(format!("`{id}` 的 `path` 是空的"));
    }
    let trigger = trigger.unwrap_or(SyncTrigger::Manual);
    if trigger == SyncTrigger::Interval && interval.is_none() {
        return Err(format!("`{id}` 是定时触发，必须给 `interval`"));
    }
    let credential_host = credential_host.unwrap_or_else(|| host.clone());
    if credential_host.trim().is_empty() {
        return Err(format!("`{id}` 的 `credential_host` 是空的"));
    }
    let tree = tree.unwrap_or_default();
    if !tree.iter().any(|entry| entry.included) {
        return Err(format!("`{id}` 的勾选树至少要选中一项"));
    }
    crate::sync::filter::validate_custom_rules(&rules)
        .map_err(|err| format!("`{id}` 的规则非法：{err}"))?;

    Ok(SyncTask {
        id,
        name: name.unwrap_or_default(),
        source,
        backend,
        host,
        port: port.unwrap_or_else(|| backend.default_port()),
        path,
        credential_host,
        trigger,
        interval,
        tree,
        rules,
        transfers: transfers.unwrap_or(4),
        mode: mode.unwrap_or(SyncMode::Copy),
    })
}

fn sync_backend_of(value: &Value) -> Result<SyncBackend, String> {
    match value.as_str().map(str::trim) {
        Some("smb") => Ok(SyncBackend::Smb),
        Some("webdav") => Ok(SyncBackend::Webdav),
        Some("sftp") => Ok(SyncBackend::Sftp),
        Some(other) => Err(format!(
            "`backend` 只能是 smb、webdav 或 sftp，实际是 `{other}`"
        )),
        None => Err(format!(
            "`backend` 应该是字符串，实际是{}",
            value.kind()
        )),
    }
}

fn sync_trigger_of(value: &Value) -> Result<SyncTrigger, String> {
    match value.as_str().map(str::trim) {
        Some("manual") => Ok(SyncTrigger::Manual),
        Some("interval") => Ok(SyncTrigger::Interval),
        Some("realtime") => Ok(SyncTrigger::Realtime),
        Some(other) => Err(format!(
            "`trigger` 只能是 manual、interval 或 realtime，实际是 `{other}`"
        )),
        None => Err(format!(
            "`trigger` 应该是字符串，实际是{}",
            value.kind()
        )),
    }
}

fn sync_mode_of(value: &Value) -> Result<SyncMode, String> {
    match value.as_str().map(str::trim) {
        Some("copy") => Ok(SyncMode::Copy),
        Some(other) => Err(format!(
            "`mode` 只能是 copy；`{other}` 暂不支持"
        )),
        None => Err(format!("`mode` 应该是字符串，实际是{}", value.kind())),
    }
}

fn port_of(value: &Value) -> Result<u16, String> {
    match value.as_num() {
        Some(n) if n.fract() == 0.0 && n >= 1.0 && n <= 65535.0 => Ok(n as u16),
        Some(other) => Err(format!(
            "`port` 应该是 1 到 65535 之间的整数，实际是 {other}（非法端口）"
        )),
        None => Err(format!(
            "`port` 应该是整数，实际是{}（非法端口）",
            value.kind()
        )),
    }
}

fn sync_tree_of(value: &Value) -> Result<Vec<TreeEntry>, String> {
    let items = value
        .as_arr()
        .ok_or_else(|| format!("`tree` 应该是数组，实际是{}", value.kind()))?;
    let mut entries = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let fields = item
            .as_obj()
            .ok_or_else(|| format!("第 {index} 项应该是对象，实际是{}", item.kind()))?;
        let mut path = None;
        let mut included = None;
        let mut dir = None;
        for (field, value) in fields {
            match field.as_str() {
                "path" => path = Some(text(value, "path")?),
                "included" => included = Some(flag(value, "included")?),
                "dir" => dir = Some(flag(value, "dir")?),
                other => return Err(format!("第 {index} 项认不出的字段 `{other}`")),
            }
        }
        let path = path.ok_or_else(|| format!("第 {index} 项缺 `path`"))?;
        if path.trim().is_empty() {
            return Err(format!("第 {index} 项的 `path` 是空的"));
        }
        let included = included.ok_or_else(|| format!("第 {index} 项缺 `included`"))?;
        let dir = dir.ok_or_else(|| format!("第 {index} 项缺 `dir`"))?;
        entries.push(TreeEntry { path, included, dir });
    }
    Ok(entries)
}

fn sync_rules_of(value: &Value) -> Result<SyncRules, String> {
    let fields = value
        .as_obj()
        .ok_or_else(|| format!("`rules` 应该是对象，实际是{}", value.kind()))?;
    let mut rules = SyncRules::default();
    for (field, value) in fields {
        match field.as_str() {
            "include" => rules.include = text_list_of(value, "include")?,
            "exclude" => rules.exclude = text_list_of(value, "exclude")?,
            other => return Err(format!("`rules` 里认不出的字段 `{other}`")),
        }
    }
    Ok(rules)
}

fn text_list_of(value: &Value, name: &str) -> Result<Vec<String>, String> {
    let items = value
        .as_arr()
        .ok_or_else(|| format!("`{name}` 应该是数组，实际是{}", value.kind()))?;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let entry = text(item, name).map_err(|err| format!("{name}[{index}]：{err}"))?;
        if entry.trim().is_empty() {
            return Err(format!("`{name}[{index}]` 是空的"));
        }
        out.push(entry);
    }
    Ok(out)
}
