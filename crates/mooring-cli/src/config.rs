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
            other => return Err(format!("认不出的顶层字段 `{other}`")),
        }
    }
    /* 空表是合法配置：删掉最后一条共享之后文件就是这个样子，而界面还要能在这份文件上
       再加回一条。空表该不该跑巡检是入口的事（见 `mooring run`），不是语法的事。 */
    if let Some(message) = host_user_conflict(&targets) {
        return Err(message);
    }
    Ok(Config { targets, notify, window_controls })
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
