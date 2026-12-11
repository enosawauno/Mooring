//! 落盘：用户意图与时间线。
//!
//! 两份文件，两种性格：
//!
//! **意图**是一份小状态，读错会直接改变产品行为——读成「挂载」就等于把用户刚弹出的卷
//! 挂回去。所以它整份重写、临时文件加改名，宁可丢掉最后一次修改，也不留半截。
//!
//! **时间线**是追加流水，量很小（只记掉线与恢复两种），所以用 JSONL：一行一条，崩溃最多
//! 丢最后一行，`grep` 与 `jq` 都读得动。不为它引一个数据库——单写者、只追加、低频，
//! 事务与索引在这里没有场景。
//!
//! **挂载清单**是给别的程序读的：一份 `(host, share) → 挂载点、在不在挂载表里` 的快照。
//! 它不参与判定，只把已经判定过的事实摊开——外部脚本不必再猜路径，也不能拿目录存在当判据。
//!
//! 都不引第三方 crate。JSON 只写不读，转义自己做；读侧是 TSV，按 TAB 切。

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::engine::Recorder;
use crate::scheduler::{Goal, MountFact};
use crate::state::{Intent, Timeline};

/// 意图文件名。
const INTENT_FILE: &str = "intent.tsv";
/// 时间线文件名，以及滚动后的旧文件。
const TIMELINE_FILE: &str = "timeline.jsonl";
/// 给外部程序读的挂载清单。原子整份重写，变化即写，没变化最多三十秒心跳一次。
const MOUNTS_FILE: &str = "mounts.json";
const MOUNTS_HEARTBEAT: Duration = Duration::from_secs(30);
const TIMELINE_PREV: &str = "timeline.1.jsonl";
/// 超过这么大就滚动。只留一代：这东西是排查用的，不是账本。
const TIMELINE_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// 一个目标的身份，用于给意图做键。
///
/// 不用序号：配置顺序一变，A 的意图会落到 B 头上。不用挂载点：Windows 上盘符从 `Z:`
/// 改到 `Y:` 就丢了。用主机加共享名，并且只折叠大小写——UNC 名字本身不区分大小写。
fn key(goal: &Goal) -> (String, String) {
    (
        goal.host.trim().to_ascii_lowercase(),
        goal.share.trim().to_ascii_lowercase(),
    )
}

/// 用户意图表。
#[derive(Debug, Clone, Default)]
pub struct Intents {
    map: HashMap<(String, String), Intent>,
    /// 文件存在但读不出来。此时全部按「已解缆」处理：宁可不动，也不替用户把卷挂回去。
    damaged: bool,
}

impl Intents {
    /// 读意图表。文件不存在算第一次运行，不是错误。
    pub fn load(dir: &Path) -> Intents {
        let path = dir.join(INTENT_FILE);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            // 没有这份文件：第一次运行，按「都要挂」处理。
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Intents::default(),
            // 有文件但读不出来：不猜，全部按解缆。
            Err(_) => {
                return Intents {
                    map: HashMap::new(),
                    damaged: true,
                }
            }
        };
        let mut map = HashMap::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let (Some(host), Some(share), Some(verb)) =
                (fields.next(), fields.next(), fields.next())
            else {
                // 行不成形就跳过：一条坏行不该让整张表失效，那会把所有目标一起挂回去。
                continue;
            };
            // 认不出的动词也跳过：写给未来的自己，旧版本读到新值时不至于猜。
            let intent = match verb.trim() {
                "mounted" => Intent::Mounted,
                "unmounted" => Intent::Unmounted,
                _ => continue,
            };
            map.insert((host.to_string(), share.to_string()), intent);
        }
        Intents { map, damaged: false }
    }

    /// 表里有没有这个目标的记录。用来分辨「没写过」与「写的是挂载」。
    pub fn find(&self, goal: &Goal) -> Option<Intent> {
        if self.damaged {
            return Some(Intent::Unmounted);
        }
        self.map.get(&key(goal)).copied()
    }

    /// 这个目标的意图。查不到就是「挂载」：配置里写了它，就按它挂着。
    pub fn of(&self, goal: &Goal) -> Intent {
        if self.damaged {
            return Intent::Unmounted;
        }
        self.map
            .get(&key(goal))
            .copied()
            .unwrap_or(Intent::Mounted)
    }

    /// 记下意图。只改内存，落盘由调用方决定何时做。
    pub fn set(&mut self, goal: &Goal, intent: Intent) {
        self.map.insert(key(goal), intent);
        self.damaged = false;
    }

    pub fn is_damaged(&self) -> bool {
        self.damaged
    }

    /// 整份重写。原子：先写临时文件并落盘，再改名覆盖。
    ///
    /// 不追加：意图是一份状态而不是流水，追加会让同一个目标出现两条相反的记录，
    /// 再要靠「最后一条」去解释。
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let mut body = String::from("# 主机\t共享\t意图（mounted / unmounted）。键与配置顺序无关。\n");
        // 排序只为让文件稳定可 diff，与语义无关。
        let mut rows: Vec<_> = self.map.iter().collect();
        rows.sort_by(|left, right| left.0.cmp(right.0));
        for ((host, share), intent) in rows {
            let verb = match intent {
                Intent::Mounted => "mounted",
                Intent::Unmounted => "unmounted",
            };
            body.push_str(&format!("{host}\t{share}\t{verb}\n"));
        }
        write_atomic(&dir.join(INTENT_FILE), &body)
    }
}

/// 写文件：临时文件 + 改名。
///
/// 直接覆写时断电会留下半截，而半截意图表等于「全部挂回去」——这个功能恰好在最需要它的
/// 时候失效。改名是原子的，最坏结果是没有更新，而不是更新成一半。
fn write_atomic(path: &Path, body: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(body.as_bytes())?;
        // 先落盘再改名：顺序反过来，改名成功了而内容还在缓存里，断电后文件名对、内容是空的。
        file.sync_all()?;
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Windows 上目标文件被杀毒或索引服务短暂占用时，改名会失败一次。
            // 立刻重试一次能过，过不了再报错。
            std::thread::sleep(std::time::Duration::from_millis(30));
            match fs::rename(&tmp, path) {
                Ok(()) => Ok(()),
                Err(_) => {
                    let _ = fs::remove_file(&tmp);
                    Err(first)
                }
            }
        }
    }
}

/// 落盘记账：意图即时写入，时间线追加。
pub struct FileRecorder {
    dir: PathBuf,
    intents: Mutex<Intents>,
    /// 上一次写意图失败的原因，供上层取一次就知道「记下来了没有」。
    last_error: Mutex<Option<String>>,
    /// 上一次挂载清单的内容（不含心跳时间）与写入时刻。内容没变就不重写，
    /// 否则每轮一次小文件写入，白白磨 SSD。
    mounts_last: Mutex<Option<(String, Instant)>>,
    /// 每个目标上一条告警的原文。同一条原因反复重试只在第一次落盘，
    /// 否则退避期间时间线会被同一句话刷满，真正的新原因反而被淹掉。
    last_warn: Mutex<HashMap<(String, String), String>>,
}

impl FileRecorder {
    /// 打开一个目录。目录不存在就建。
    ///
    /// 建不出来也照常返回：巡检不该因为写不了日志就停下。后续写入会失败，而失败是可见的
    /// （`last_error`），不是静默的。
    pub fn open(dir: impl Into<PathBuf>) -> FileRecorder {
        let dir = dir.into();
        let _ = fs::create_dir_all(&dir);
        FileRecorder {
            intents: Mutex::new(Intents::load(&dir)),
            dir,
            last_error: Mutex::new(None),
            mounts_last: Mutex::new(None),
            last_warn: Mutex::new(HashMap::new()),
        }
    }

    /// 启动时用：这个目标上次是挂着的还是解缆的。
    pub fn intent_of(&self, goal: &Goal) -> Intent {
        lock(&self.intents).of(goal)
    }

    /// 取一次上次的写入错误。取走即清空。
    pub fn take_error(&self) -> Option<String> {
        lock(&self.last_error).take()
    }

    fn append(&self, line: &str) {
        let path = self.dir.join(TIMELINE_FILE);
        if fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0) > TIMELINE_MAX_BYTES {
            let _ = fs::rename(&path, self.dir.join(TIMELINE_PREV));
        }
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(mut file) => {
                let _ = writeln!(file, "{line}");
            }
            Err(err) => *lock(&self.last_error) = Some(format!("时间线写入失败：{err}")),
        }
    }

    /// 写挂载清单。原子整份重写；内容没变就只在心跳到点时刷新一次时间戳，
    /// 让外部能分辨「还是这个状态」与「程序已经不写了」。
    fn publish_mounts(&self, facts: &[MountFact], table_ok: bool) {
        let mut rows: Vec<&MountFact> = facts.iter().collect();
        rows.sort_by(|a, b| {
            let left = (a.host.to_ascii_lowercase(), a.share.to_ascii_lowercase());
            let right = (b.host.to_ascii_lowercase(), b.share.to_ascii_lowercase());
            left.cmp(&right)
        });

        let mut items = String::new();
        for (index, fact) in rows.iter().enumerate() {
            if index > 0 {
                items.push(',');
            }
            items.push_str(&format!(
                "\n  {{\"host\":\"{}\",\"share\":\"{}\",\"mountpoint\":\"{}\",\"mounted\":{}}}",
                escape(&fact.host),
                escape(&fact.share),
                escape(&fact.mountpoint.display().to_string()),
                fact.mounted
            ));
        }
        let signature = format!("\"table_ok\":{table_ok},\"mounts\":[{}]", items);

        let mut last = lock(&self.mounts_last);
        let now = Instant::now();
        if let Some((previous, at)) = last.as_ref() {
            if *previous == signature && now.duration_since(*at) < MOUNTS_HEARTBEAT {
                return;
            }
        }

        let body = format!(
            "{{\"version\":1,\"at\":{},\"table_ok\":{table_ok},\"mounts\":[{}]}}\n",
            now_millis(),
            items
        );
        match write_atomic(&self.dir.join(MOUNTS_FILE), &body) {
            Ok(()) => *last = Some((signature, now)),
            Err(err) => *lock(&self.last_error) = Some(format!("挂载清单写入失败：{err}")),
        }
    }

    fn line(&self, goal: &Goal, what: &str) -> String {
        format!(
            "{{\"at\":{},\"host\":\"{}\",\"share\":\"{}\",\"what\":\"{}\"}}",
            now_millis(),
            escape(&goal.host),
            escape(&goal.share),
            what
        )
    }
}

impl Recorder for FileRecorder {
    fn timeline(&self, goal: &Goal, what: Timeline) {
        let name = match what {
            Timeline::Dropout => "dropout",
            Timeline::Recovered => "recovered",
            Timeline::Connected => "connected",
        };
        // 连上了就把「上一次告警」清掉：之后再失败一次，原因必须重新可见。
        if !matches!(what, Timeline::Dropout) {
            if let Ok(mut seen) = self.last_warn.lock() {
                seen.remove(&(goal.host.clone(), goal.share.clone()));
            }
        }
        self.append(&self.line(goal, name));
    }

    fn warn(&self, goal: &Goal, reason: &str) {
        let key = (goal.host.clone(), goal.share.clone());
        if let Ok(mut seen) = self.last_warn.lock() {
            if seen.get(&key).map(String::as_str) == Some(reason) {
                return;
            }
            seen.insert(key, reason.to_string());
        }
        self.append(&self.line(goal, &format!("warn: {}", escape(reason))));
    }

    fn mounts(&self, facts: &[MountFact], table_ok: bool) {
        self.publish_mounts(facts, table_ok);
    }

    fn intent(&self, goal: &Goal, intent: Intent) {
        {
            let mut intents = lock(&self.intents);
            intents.set(goal, intent);
            if let Err(err) = intents.save(&self.dir) {
                // 只告警，不回滚：用户已经点了，界面不能因为磁盘满就把它翻回去。
                *lock(&self.last_error) = Some(format!("意图写入失败：{err}"));
            }
        }
        let verb = match intent {
            Intent::Mounted => "mounted",
            Intent::Unmounted => "unmounted",
        };
        self.append(&self.line(goal, &format!("intent: {verb}")));
    }
}

/// 毫秒时间戳。日志要的是墙钟，不是单调钟——排查时人对的是「昨晚三点」。
fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|span| span.as_millis())
        .unwrap_or(0)
}

/// 最小 JSON 字符串转义。只转义会让 JSON 失效的那几个，不做美化。
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
