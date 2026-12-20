//! 改配置。
//!
//! 配置是唯一来源，界面只负责把用户填的几个字段写回去——不保留内存里的副本，
//! 也不猜测配置里有什么：每次改都重新读一遍，读不懂就拒绝写。
//!
//! 写完不重启引擎：重启是「下次启动」的事。界面上必须把这句话说清楚，否则用户会以为
//! 点了保存就已经在按新配置巡检了。

use std::path::Path;

use mooring_cli::config::TargetConfig;
use mooring_cli::parse;
use mooring_core::{Intent, Interval};

/// 表单里填的那几项。
pub struct Draft {
    pub id: String,
    /// 卡片标题；空串表示没填，显示时回落到共享名。
    pub name: String,
    pub host: String,
    pub share: String,
    pub mountpoint: String,
    pub username: String,
    pub interval_secs: u64,
    pub auto_mount: bool,
}

/// Windows 的挂载点是盘符，用户经常只敲 `W`；平台层只认 `W:` / `W:\`。
/// 写配置前补上冒号；macOS 的挂载点是路径，原样保留。
pub(crate) fn normalize_mountpoint(value: &str) -> String {
    let text = value.trim();
    #[cfg(windows)]
    {
        let bytes = text.as_bytes();
        if bytes.len() == 1 && bytes[0].is_ascii_alphabetic() {
            return format!("{}:", (bytes[0] as char).to_ascii_uppercase());
        }
    }
    text.to_string()
}

/// 界面上的写法：盘符只留字母，`W:` / `W:\` / `W:/` 都显示成 `W`。
///
/// 配置里必须保留冒号——平台层靠它把「盘符」与「相对目录」分开。这个函数只给显示用，
/// 不要拿它的结果回写配置，否则下一次挂载会被判成「这不是盘符」。
/// 路径原样返回：macOS 的挂载点是目录，不是盘符。
pub(crate) fn display_mountpoint(value: &str) -> String {
    let text = value.trim();
    let mut chars = text.chars();
    if let (Some(letter), Some(':')) = (chars.next(), chars.next()) {
        if letter.is_ascii_alphabetic() && chars.all(|ch| ch == '\\' || ch == '/') {
            return letter.to_string();
        }
    }
    text.to_string()
}

/// 比较两个挂载点是不是同一个位置。
fn mount_key(value: &str) -> String {
    let normalized = normalize_mountpoint(value);
    #[cfg(windows)]
    {
        normalized
            .trim_end_matches(|ch| ch == '\\' || ch == '/')
            .to_ascii_uppercase()
    }
    #[cfg(not(windows))]
    {
        normalized.trim_end_matches('/').to_string()
    }
}

/// 把整份配置里能归一化的挂载点都补齐。Host 读配置时也走这一遍。
pub(crate) fn normalize_config(config: &mut mooring_cli::Config) {
    for target in &mut config.targets {
        target.name = target.name.trim().to_string();
    }
    #[cfg(windows)]
    for target in &mut config.targets {
        let mount = normalize_mountpoint(&target.mountpoint.display().to_string());
        target.mountpoint = mount.into();
    }
    #[cfg(not(windows))]
    let _ = config;
}

/// 配置里已有的挂载点：`(id, 路径)`。自动分配时据此避开，不改已写下的路径。
pub(crate) fn used_mountpoints(path: &Path) -> Vec<(String, String)> {
    load(path)
        .map(|config| {
            config
                .targets
                .iter()
                .map(|target| {
                    (
                        target.id.clone(),
                        display_mountpoint(&target.mountpoint.display().to_string()),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 当前窗口按钮样式。配置读不出来时按交通灯算——那是默认值。
pub fn window_controls(path: &Path) -> mooring_cli::WindowControls {
    load(path)
        .map(|config| config.window_controls)
        .unwrap_or_default()
}

/// 改窗口按钮样式。只认 traffic / caption，别的一律拒绝，避免写出半截配置。
pub fn set_window_controls(path: &Path, value: &str) -> Result<(), String> {
    let wanted = match value.trim() {
        "traffic" => mooring_cli::WindowControls::Traffic,
        "caption" => mooring_cli::WindowControls::Caption,
        other => return Err(format!("窗口按钮样式只能是 traffic 或 caption，实际是 `{other}`")),
    };
    let mut config = load(path)?;
    if config.window_controls == wanted {
        return Ok(());
    }
    config.window_controls = wanted;
    save(path, &config)
}

/// 加一个共享。id 重复、字段为空、间隔不是两档都直接拒绝。
pub fn add(path: &Path, draft: &Draft) -> Result<(), String> {
    let mut config = load(path)?;

    let id = draft.id.trim();
    if id.is_empty() {
        return Err("id 不能为空".into());
    }
    if config.targets.iter().any(|target| target.id == id) {
        return Err(format!("已经有 id 叫 {id} 的共享了"));
    }
    if draft.host.trim().is_empty() || draft.share.trim().is_empty() {
        return Err("主机与共享名都要填".into());
    }
    let interval = interval_of(draft.interval_secs)?;
    let mountpoint = normalize_mountpoint(&draft.mountpoint);
    if mountpoint.is_empty() {
        return Err("挂载点不能为空".into());
    }
    let key = mount_key(&mountpoint);
    if let Some(other) = config
        .targets
        .iter()
        .find(|target| mount_key(&target.mountpoint.display().to_string()) == key)
    {
        return Err(format!(
            "挂载点 {} 已经被 {} 使用",
            display_mountpoint(&mountpoint),
            other.id
        ));
    }

    config.targets.push(TargetConfig {
        id: id.to_string(),
        name: draft.name.trim().to_string(),
        host: draft.host.trim().to_string(),
        share: draft.share.trim().to_string(),
        mountpoint: mountpoint.into(),
        username: draft.username.trim().to_string(),
        interval,
        enabled: true,
        intent: Intent::Mounted,
        auto_mount: draft.auto_mount,
    });
    save(path, &config)
}

/// 改一条已经存在的共享：id 不动，其余字段按表单覆盖。
///
/// 只改配置里允许用户编辑的项；`enabled`、`intent`、`auto_mount` 保持原样，
/// 免得「编辑连接」把用户手动解缆的意图顺手改回自动挂载。
pub fn update(path: &Path, draft: &Draft) -> Result<(), String> {
    let mut config = load(path)?;

    let id = draft.id.trim();
    if draft.host.trim().is_empty() || draft.share.trim().is_empty() {
        return Err("主机与共享名都要填".into());
    }
    let interval = interval_of(draft.interval_secs)?;
    let mountpoint = normalize_mountpoint(&draft.mountpoint);
    if mountpoint.is_empty() {
        return Err("挂载点不能为空".into());
    }
    let key = mount_key(&mountpoint);
    if let Some(other) = config
        .targets
        .iter()
        .filter(|target| target.id != id)
        .find(|target| mount_key(&target.mountpoint.display().to_string()) == key)
    {
        return Err(format!(
            "挂载点 {} 已经被 {} 使用",
            display_mountpoint(&mountpoint),
            other.id
        ));
    }

    let target = config
        .targets
        .iter_mut()
        .find(|target| target.id == id)
        .ok_or_else(|| format!("配置里没有 {id}"))?;

    target.name = draft.name.trim().to_string();
    target.host = draft.host.trim().to_string();
    target.share = draft.share.trim().to_string();
    target.mountpoint = mountpoint.into();
    target.username = draft.username.trim().to_string();
    target.interval = interval;
    save(path, &config)
}

/// 停用/启用。停用一个正挂着的共享不会去卸它——那是状态机在下次启动时的事。
pub fn set_enabled(path: &Path, id: &str, on: bool) -> Result<(), String> {
    let mut config = load(path)?;
    let target = config
        .targets
        .iter_mut()
        .find(|target| target.id == id)
        .ok_or_else(|| format!("配置里没有 {id}"))?;
    if target.enabled == on {
        return Ok(());
    }
    target.enabled = on;
    save(path, &config)
}

/// 从配置里彻底删掉一条目标。
///
/// 只动配置，不碰挂载：卸载要过网络，删配置是本地动作。混在一起的话，一次卡住的卸载
/// 会把「删掉这条」也一起拖住，而用户要的只是让它在列表里消失。
pub fn remove(path: &Path, id: &str) -> Result<(), String> {
    let mut config = load(path)?;
    let before = config.targets.len();
    config.targets.retain(|target| target.id != id);
    if config.targets.len() == before {
        return Err(format!("配置里没有 {id}"));
    }
    save(path, &config)
}

/// 按界面给的 id 顺序重排 targets，字段一律不动。
///
/// 给的 id 必须与配置里的集合完全一致：这期间有人手改过配置，数量或名字对不上就拒绝。
/// 按一份过时的顺序静默丢弃/追加条目，等于替用户删了他刚加的那一条，而后台看不出来。
pub fn reorder(path: &Path, ids: &[String]) -> Result<(), String> {
    let mut config = load(path)?;
    if ids.len() != config.targets.len() {
        return Err("配置里的共享数量变了，刷新后再拖".to_string());
    }
    let mut remaining = std::mem::take(&mut config.targets);
    let mut ordered = Vec::with_capacity(remaining.len());
    for id in ids {
        let at = remaining
            .iter()
            .position(|target| &target.id == id)
            .ok_or_else(|| format!("配置里没有 {id}"))?;
        ordered.push(remaining.remove(at));
    }
    if !remaining.is_empty() {
        return Err("配置里的共享数量变了，刷新后再拖".to_string());
    }
    config.targets = ordered;
    save(path, &config)
}

/// 打开/关掉状态变化通知。与其它偏好写在同一个文件里：用户手改也认，不必猜程序藏在哪。
pub fn set_notify(path: &Path, on: bool) -> Result<(), String> {
    let mut config = load(path)?;
    if config.notify == on {
        return Ok(());
    }
    config.notify = on;
    save(path, &config)
}

/// 新建或更新一个同步任务，顺带写入两个全局同步设置（任务并发 1–4、全局限速 MB/s）。
/// 先渲染再按完整配置重新解析一遍：范围、必填、规则校验都由解析器统一判定，
/// 不通过就一个字都不落盘；手改过的其它段在这里原样保留。
pub fn sync_upsert(
    path: &Path,
    task: mooring_cli::SyncTask,
    max_parallel_tasks: usize,
    bandwidth_limit_mb: u64,
) -> Result<(), String> {
    let mut config = load(path)?;
    config.sync.max_parallel_tasks = max_parallel_tasks;
    config.sync.bandwidth_limit_mb = bandwidth_limit_mb;
    if let Some(existing) = config.sync.tasks.iter_mut().find(|item| item.id == task.id) {
        *existing = task;
    } else {
        config.sync.tasks.push(task);
    }
    let checked = parse(&render(&config)).map_err(|err| format!("同步任务不合法：{err}"))?;
    save(path, &checked)
}

/// 删除一个同步任务。不存在视为已删（幂等），配置本身读不懂时拒绝写。
pub fn sync_remove(path: &Path, id: &str) -> Result<(), String> {
    let mut config = load(path)?;
    config.sync.tasks.retain(|task| task.id != id);
    let checked = parse(&render(&config)).map_err(|err| format!("同步任务不合法：{err}"))?;
    save(path, &checked)
}

/// 按 id 顺序重排同步任务。id 必须与现有任务一一对应，缺项、重复或多余项都拒绝。
pub fn sync_reorder(path: &Path, ids: &[String]) -> Result<(), String> {
    let mut config = load(path)?;
    if ids.len() != config.sync.tasks.len() {
        return Err(format!(
            "任务顺序与配置不一致：配置里有 {} 个任务，收到 {} 个",
            config.sync.tasks.len(),
            ids.len()
        ));
    }
    let mut ordered = Vec::with_capacity(ids.len());
    for id in ids {
        if ordered.iter().any(|task: &mooring_cli::SyncTask| &task.id == id) {
            return Err(format!("任务顺序里有重复的 id：{id}"));
        }
        let task = config
            .sync
            .tasks
            .iter()
            .find(|task| &task.id == id)
            .ok_or_else(|| format!("任务顺序里有不存在的 id：{id}"))?;
        ordered.push(task.clone());
    }
    config.sync.tasks = ordered;
    let checked = parse(&render(&config)).map_err(|err| format!("同步任务不合法：{err}"))?;
    save(path, &checked)
}

fn interval_of(secs: u64) -> Result<Interval, String> {
    match secs {
        15 => Ok(Interval::Secs15),
        30 => Ok(Interval::Secs30),
        10..=3600 => Ok(Interval::Custom(secs)),
        other => Err(format!("探测间隔要在 10 到 3600 秒之间，收到 {other}")),
    }
}

fn load(path: &Path) -> Result<mooring_cli::Config, String> {
    // 首次安装时没有配置文件。这时不该拒绝「加第一个共享」——那正是空状态上的按钮。
    // 文件存在但读不懂则相反：绝不覆盖，让人先修好自己写的东西。
    if !path.exists() {
        return Ok(mooring_cli::Config {
            targets: Vec::new(),
            notify: true,
            window_controls: mooring_cli::WindowControls::Traffic,
            sync: mooring_cli::SyncConfig::default(),
        });
    }
    let text =
        std::fs::read_to_string(path).map_err(|err| format!("读不到 {}：{err}", path.display()))?;
    let mut config = parse(&text)?;
    normalize_config(&mut config);
    Ok(config)
}

/// 整份重写。先写临时文件再改名：写到一半被打断时，留下的是一份完整旧配置，不是半个文件。
fn save(path: &Path, config: &mooring_cli::Config) -> Result<(), String> {
    let text = render(config);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|err| format!("写不了 {}：{err}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|err| format!("改名失败：{err}"))
}

fn render(config: &mooring_cli::Config) -> String {
    let mut out = String::from("{\n  \"notify\": ");
    out.push_str(if config.notify { "true" } else { "false" });
    out.push_str(&format!(
        ",\n  \"window_controls\": {},\n  \"targets\": [\n",
        quote(config.window_controls.as_str())
    ));
    for (index, target) in config.targets.iter().enumerate() {
        out.push_str("    {\n");
        out.push_str(&format!("      \"id\": {},\n", quote(&target.id)));
        if !target.name.trim().is_empty() {
            out.push_str(&format!("      \"name\": {},\n", quote(target.name.trim())));
        }
        out.push_str(&format!("      \"host\": {},\n", quote(&target.host)));
        out.push_str(&format!("      \"share\": {},\n", quote(&target.share)));
        out.push_str(&format!(
            "      \"mountpoint\": {},\n",
            quote(&normalize_mountpoint(&target.mountpoint.display().to_string()))
        ));
        out.push_str(&format!("      \"username\": {},\n", quote(&target.username)));
        out.push_str(&format!(
            "      \"interval\": {},\n",
            match target.interval {
                Interval::Secs15 => 15,
                Interval::Secs30 => 30,
                Interval::Custom(secs) => secs,
            }
        ));
        out.push_str(&format!("      \"enabled\": {},\n", target.enabled));
        out.push_str(&format!(
            "      \"intent\": {},\n",
            quote(match target.intent {
                Intent::Mounted => "mounted",
                Intent::Unmounted => "unmounted",
            })
        ));
        out.push_str(&format!("      \"auto_mount\": {}\n", target.auto_mount));
        out.push_str("    }");
        if index + 1 < config.targets.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("  ]");
    if !config.sync.is_default() {
        render_sync(&config.sync, &mut out);
    }
    out.push_str("\n}\n");
    out
}

/// 只写非默认的同步段：只做挂载的配置不该凭空多出一段 sync。
fn render_sync(sync: &mooring_cli::SyncConfig, out: &mut String) {
    out.push_str(",\n  \"sync\": {\n");
    out.push_str(&format!(
        "    \"max_parallel_tasks\": {},\n",
        sync.max_parallel_tasks
    ));
    out.push_str(&format!(
        "    \"bandwidth_limit_mb\": {},\n",
        sync.bandwidth_limit_mb
    ));
    out.push_str("    \"tasks\": [\n");
    for (index, task) in sync.tasks.iter().enumerate() {
        out.push_str("      {\n");
        out.push_str(&format!("        \"id\": {},\n", quote(&task.id)));
        if !task.name.trim().is_empty() {
            out.push_str(&format!("        \"name\": {},\n", quote(task.name.trim())));
        }
        out.push_str(&format!(
            "        \"source\": {},\n",
            quote(&task.source.display().to_string())
        ));
        out.push_str(&format!(
            "        \"backend\": {},\n",
            quote(task.backend.as_str())
        ));
        out.push_str(&format!("        \"host\": {},\n", quote(&task.host)));
        out.push_str(&format!("        \"port\": {},\n", task.port));
        out.push_str(&format!("        \"path\": {},\n", quote(&task.path)));
        out.push_str(&format!(
            "        \"credential_host\": {},\n",
            quote(&task.credential_host)
        ));
        out.push_str(&format!(
            "        \"trigger\": {},\n",
            quote(task.trigger.as_str())
        ));
        if let Some(secs) = task.interval {
            out.push_str(&format!("        \"interval\": {secs},\n"));
        }
        out.push_str("        \"tree\": [\n");
        for (tree_index, entry) in task.tree.iter().enumerate() {
            out.push_str(&format!(
                "          {{ \"path\": {}, \"included\": {}, \"dir\": {} }}",
                quote(&entry.path),
                entry.included,
                entry.dir
            ));
            if tree_index + 1 < task.tree.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("        ],\n");
        out.push_str("        \"rules\": {\n");
        out.push_str(&format!(
            "          \"include\": {},\n",
            quote_list(&task.rules.include)
        ));
        out.push_str(&format!(
            "          \"exclude\": {}\n",
            quote_list(&task.rules.exclude)
        ));
        out.push_str("        },\n");
        out.push_str(&format!("        \"transfers\": {},\n", task.transfers));
        out.push_str(&format!(
            "        \"mode\": {}\n",
            quote(task.mode.as_str())
        ));
        out.push_str("      }");
        if index + 1 < sync.tasks.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("    ]\n  }");
}

fn quote_list(items: &[String]) -> String {
    let mut out = String::from("[");
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(&quote(item));
    }
    out.push(']');
    out
}

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mooring-cfg-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        dir
    }

    const SAMPLE: &str = r#"{
      "targets": [
        { "id": "a", "host": "nas.lan", "share": "media", "mountpoint": "/Volumes/media",
          "username": "u", "interval": 15, "enabled": true, "intent": "mounted", "auto_mount": true }
      ]
    }"#;

    fn draft(id: &str) -> Draft {
        Draft {
            id: id.into(),
            name: String::new(),
            host: "192.0.2.9".into(),
            share: "TestRange".into(),
            mountpoint: "/private/tmp/range".into(),
            username: "someone".into(),
            interval_secs: 30,
            auto_mount: true,
        }
    }

    /// 删一条，其余原样留着；删不存在的 id 要报错，不能当成功——界面据此判断删没删掉。
    #[test]
    fn removing_a_target_keeps_the_others() {
        let dir = workspace("remove");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).expect("写不进配置");

        add(&path, &draft("b")).expect("加不进去");
        remove(&path, "a").expect("删不掉 a");

        let config = load(&path).expect("读不回来");
        assert_eq!(config.targets.len(), 1, "应当只剩 b");
        assert_eq!(config.targets[0].id, "b");

        assert!(remove(&path, "a").is_err(), "删不存在的 id 必须报错");
    }

    #[test]
    fn adding_a_target_keeps_the_old_ones_and_round_trips() {
        let dir = workspace("add");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        add(&path, &draft("b")).expect("应当写成功");

        let config = load(&path).expect("写出来的文件必须读得回去");
        assert_eq!(config.targets.len(), 2);
        assert_eq!(config.targets[0].id, "a");
        assert_eq!(config.targets[1].id, "b");
        assert_eq!(config.targets[1].interval, Interval::Secs30);
    }

    #[test]
    fn a_display_name_is_saved_and_can_be_cleared() {
        let dir = workspace("name");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        let mut named = draft("b");
        named.name = "书房 NAS".into();
        add(&path, &named).expect("应当写成功");
        assert_eq!(load(&path).unwrap().targets[1].name, "书房 NAS");
        assert!(
            std::fs::read_to_string(&path).unwrap().contains("\"name\": \"书房 NAS\""),
            "填了名字就要落进配置"
        );

        let mut cleared = draft("b");
        cleared.name = String::new();
        update(&path, &cleared).expect("应当改成功");
        assert_eq!(load(&path).unwrap().targets[1].name, "");
        assert!(
            !std::fs::read_to_string(&path).unwrap().contains("\"name\""),
            "留空不该在文件里留一个空字段"
        );
    }

    #[test]
    fn window_controls_round_trip_and_refuse_unknown_values() {
        let dir = workspace("controls");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        assert_eq!(window_controls(&path), mooring_cli::WindowControls::Traffic);

        set_window_controls(&path, "caption").expect("应当写成功");
        assert_eq!(window_controls(&path), mooring_cli::WindowControls::Caption);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("\"window_controls\": \"caption\""),
            "选择要落进配置，不能只活在内存里"
        );

        assert!(set_window_controls(&path, "native").is_err());
        assert_eq!(window_controls(&path), mooring_cli::WindowControls::Caption);
    }

    #[test]
    fn a_duplicate_id_is_refused_instead_of_written() {
        let dir = workspace("dup");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        let err = add(&path, &draft("a")).unwrap_err();
        assert!(err.contains("已经有"), "{err}");
        // 拒绝时不能动原文件。
        assert_eq!(load(&path).unwrap().targets.len(), 1);
    }

    #[test]
    fn a_custom_interval_round_trips_and_out_of_range_is_refused() {
        let dir = workspace("interval");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        let mut custom = draft("c");
        custom.interval_secs = 45;
        add(&path, &custom).unwrap();
        assert_eq!(load(&path).unwrap().targets[1].interval, Interval::Custom(45));

        let mut too_small = draft("d");
        too_small.interval_secs = 9;
        assert!(add(&path, &too_small).unwrap_err().contains("10 到 3600"));
    }

    #[test]
    fn disabling_flips_only_the_flag() {
        let dir = workspace("disable");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        set_enabled(&path, "a", false).unwrap();
        let config = load(&path).unwrap();
        assert!(!config.targets[0].enabled);
        assert_eq!(config.targets[0].share, "media");
    }

    #[test]
    fn the_first_target_can_be_added_when_no_config_exists_yet() {
        // 空状态上的「添加」就是这条路径：文件还不存在，不该被拒绝。
        let dir = workspace("fresh");
        let path = dir.join("mooring.json");
        assert!(!path.exists());

        add(&path, &draft("first")).expect("首次添加应当成功");
        let config = load(&path).expect("写出来的文件必须读得回去");
        assert_eq!(config.targets.len(), 1);
        assert_eq!(config.targets[0].id, "first");
    }

    #[test]
    fn a_broken_file_is_not_rewritten() {
        // 读不懂就停手：把用户手写的配置覆盖成「解析失败后的空表」是最坏的结果。
        let dir = workspace("broken");
        let path = dir.join("mooring.json");
        std::fs::write(&path, "{ 这不是 JSON").unwrap();

        assert!(add(&path, &draft("x")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ 这不是 JSON");
    }

    #[test]
    fn a_chinese_id_round_trips_as_utf8() {
        let dir = workspace("chinese-id");
        let path = dir.join("mooring.json");
        let mut target = draft("测试目录");
        target.mountpoint = "/private/tmp/range".into();

        add(&path, &target).expect("应当写成功");

        let bytes = std::fs::read(&path).unwrap();
        let needle = "测试目录".as_bytes();
        assert!(
            bytes.windows(needle.len()).any(|window| window == needle),
            "中文 id 必须以 UTF-8 写入"
        );
        assert_eq!(load(&path).unwrap().targets[0].id, "测试目录");
    }

    #[test]
    fn quotes_in_a_share_name_survive_the_round_trip() {
        let dir = workspace("quote");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        let mut tricky = draft("q");
        tricky.share = "SN \"640\"".into();
        add(&path, &tricky).unwrap();

        let config = load(&path).unwrap();
        assert_eq!(config.targets[1].share, "SN \"640\"");
    }

    #[test]
    fn editing_changes_the_form_fields_but_keeps_intent_and_enabled() {
        let dir = workspace("edit");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        let mut before = load(&path).unwrap();
        before.targets[0].intent = Intent::Unmounted;
        before.targets[0].enabled = false;
        save(&path, &before).unwrap();

        let mut next = draft("a");
        next.host = "nas.new".into();
        next.share = "other".into();
        next.mountpoint = "/private/tmp/other".into();
        next.username = "new-user".into();
        next.interval_secs = 15;
        update(&path, &next).expect("应当改成功");

        let config = load(&path).unwrap();
        let target = &config.targets[0];
        assert_eq!(target.host, "nas.new");
        assert_eq!(target.share, "other");
        assert_eq!(target.mountpoint, Path::new("/private/tmp/other"));
        assert_eq!(target.username, "new-user");
        assert_eq!(target.interval, Interval::Secs15);
        // 编辑连接不改「要不要挂」：用户之前的解缆意图与停用状态都保留。
        assert_eq!(target.intent, Intent::Unmounted);
        assert!(!target.enabled);
    }

    #[test]
    fn editing_an_unknown_id_is_refused_without_touching_the_file() {
        let dir = workspace("edit-missing");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        assert!(update(&path, &draft("missing")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SAMPLE);
    }

    #[test]
    fn a_duplicate_mountpoint_is_refused() {
        let dir = workspace("duplicate-mount");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).unwrap();

        let mut duplicate = draft("b");
        duplicate.mountpoint = "/Volumes/media".into();
        let err = add(&path, &duplicate).unwrap_err();
        assert!(err.contains("挂载点"), "实际错误：{err}");

        let mut second = draft("b");
        second.mountpoint = "/private/tmp/second".into();
        add(&path, &second).expect("唯一挂载点应当写成功");

        let mut to_first = draft("b");
        to_first.mountpoint = "/Volumes/media".into();
        let err = update(&path, &to_first).unwrap_err();
        assert!(err.contains("挂载点"), "实际错误：{err}");

        let mut own = draft("b");
        own.mountpoint = "/private/tmp/second".into();
        update(&path, &own).expect("改回自己的挂载点应当允许");
    }

    #[test]
    fn a_drive_letter_is_shown_without_its_colon() {
        assert_eq!(display_mountpoint("W:"), "W");
        assert_eq!(display_mountpoint("w:\\"), "w");
        assert_eq!(display_mountpoint("W:/"), "W");
        // 路径与普通目录原样保留：macOS 的挂载点不是盘符。
        assert_eq!(display_mountpoint("/Volumes/media"), "/Volumes/media");
        assert_eq!(display_mountpoint("/Volumes/example/W:"), "/Volumes/example/W:");
    }

    #[cfg(windows)]
    #[test]
    fn a_bare_drive_letter_is_written_with_a_colon() {
        let dir = workspace("bare-drive");
        let path = dir.join("mooring.json");

        let mut target = draft("w");
        target.mountpoint = "W".into();
        add(&path, &target).expect("应当写成功");

        let config = load(&path).unwrap();
        assert_eq!(
            config.targets[0].mountpoint,
            std::path::PathBuf::from("W:")
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_existing_bare_drive_is_normalized_when_loaded() {
        let dir = workspace("bare-load");
        let path = dir.join("mooring.json");
        std::fs::write(
            &path,
            r#"{"targets":[{"id":"a","host":"nas.lan","share":"media","mountpoint":"W","username":"u","interval":15,"enabled":true,"intent":"mounted","auto_mount":true}]}"#,
        )
        .unwrap();

        let config = load(&path).unwrap();
        assert_eq!(
            config.targets[0].mountpoint,
            std::path::PathBuf::from("W:")
        );
    }

    /// 拖拽只改顺序；字段、条数、内容都得原样。
    #[test]
    fn reordering_only_changes_the_sequence() {
        let dir = workspace("reorder");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).expect("写不进配置");
        let mut b = draft("b");
        b.share = "RangeB".into();
        b.mountpoint = "/private/tmp/range-b".into();
        let mut c = draft("c");
        c.share = "RangeC".into();
        c.mountpoint = "/private/tmp/range-c".into();
        add(&path, &b).expect("加不进去");
        add(&path, &c).expect("加不进去");

        let order = vec!["c".to_string(), "a".to_string(), "b".to_string()];
        reorder(&path, &order).expect("排不动");

        let config = load(&path).expect("读不回来");
        let ids: Vec<_> = config.targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["c", "a", "b"]);
        // 顺带确认字段没被顺手改掉：排在最后的 b 还是它自己的挂载点。
        assert_eq!(
            config.targets[2].mountpoint,
            std::path::PathBuf::from("/private/tmp/range-b")
        );
    }

    /// 配置在拖拽期间被人改过时，宁可不写，也不能按过时的顺序覆盖别人的改动。
    #[test]
    fn an_order_that_does_not_match_the_config_is_refused() {
        let dir = workspace("reorder-mismatch");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).expect("写不进配置");
        add(&path, &draft("b")).expect("加不进去");

        assert!(reorder(&path, &["a".to_string()]).is_err());
        assert!(reorder(&path, &["a".to_string(), "zzz".to_string()]).is_err());

        let ids: Vec<_> = load(&path)
            .unwrap()
            .targets
            .iter()
            .map(|t| t.id.clone())
            .collect();
        assert_eq!(ids, ["a", "b"]);
    }

    const SYNC_SAMPLE: &str = r#"{
      "targets": [],
      "sync": {
        "max_parallel_tasks": 2,
        "bandwidth_limit_mb": 1024,
        "tasks": [
          {
            "id": "docs",
            "name": "文档备份",
            "source": "/Users/me/Documents",
            "backend": "webdav",
            "host": "nas.lan",
            "port": 5006,
            "path": "backup/docs",
            "credential_host": "nas.lan",
            "trigger": "interval",
            "interval": 3600,
            "tree": [
              { "path": "docs", "included": true, "dir": true },
              { "path": "docs/cache", "included": false, "dir": true },
              { "path": "docs/README.md", "included": true, "dir": false }
            ],
            "rules": { "include": ["*.md"], "exclude": ["*.tmp"] },
            "transfers": 8,
            "mode": "copy"
          }
        ]
      }
    }"#;

    /// 改挂载配置时不能把同步段顺手丢掉，写回后必须还能读回来。
    #[test]
    fn a_sync_section_survives_editing_other_settings() {
        let dir = workspace("sync-kept");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SYNC_SAMPLE).expect("写不进配置");

        let before = load(&path).expect("应当读得回来");
        assert_eq!(before.sync.tasks.len(), 1);
        set_notify(&path, false).expect("应当改成功");

        let after = load(&path).expect("写出来的文件必须读得回去");
        assert_eq!(after.sync, before.sync);

        let text = std::fs::read_to_string(&path).expect("读不回文件");
        assert!(text.contains("\"sync\""), "写回不能丢同步段");
        assert!(text.contains("\"backend\": \"webdav\""), "{text}");
    }

    #[test]
    fn a_config_without_sync_does_not_gain_a_sync_block() {
        let dir = workspace("sync-absent");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SAMPLE).expect("写不进配置");

        set_notify(&path, false).expect("应当改成功");
        let text = std::fs::read_to_string(&path).expect("读不回文件");
        assert!(!text.contains("\"sync\""), "老配置不该多出空同步段：\n{text}");
    }

    const SYNC_TWO: &str = r#"{
      "targets": [],
      "sync": {
        "tasks": [
          {"id":"a","source":"/s","backend":"smb","host":"h","path":"p","tree":[{"path":"x","included":true,"dir":true}],"mode":"copy"},
          {"id":"b","source":"/t","backend":"smb","host":"h","path":"q","tree":[{"path":"y","included":true,"dir":true}],"mode":"copy"}
        ]
      }
    }"#;

    #[test]
    fn reordering_sync_tasks_only_changes_their_sequence() {
        let dir = workspace("sync-reorder");
        let path = dir.join("mooring.json");
        std::fs::write(&path, SYNC_TWO).expect("写不进配置");

        sync_reorder(&path, &["b".to_string(), "a".to_string()]).expect("应能重排");
        let after = load(&path).expect("读不回来");
        let ids: Vec<String> = after.sync.tasks.iter().map(|task| task.id.clone()).collect();
        assert_eq!(ids, ["b", "a"]);
        assert!(sync_reorder(&path, &["b".to_string()]).is_err());
        assert!(sync_reorder(&path, &["b".to_string(), "b".to_string()]).is_err());
        assert!(sync_reorder(&path, &["b".to_string(), "c".to_string()]).is_err());
    }
}
