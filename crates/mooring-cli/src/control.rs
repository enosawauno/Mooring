//! 控制文件：从外面给正在跑的巡检进程送一个动作。
//!
//! `Engine::user` 只能在进程内调。没有这条通道，真机上就没有任何入口能「点一下重试」——
//! 一个卡在凭据被拒上的目标，除了重启进程没有别的出路，而重启会把用户手动解缆的意图
//! 一起重新播种一遍。
//!
//! 格式：一行一个动作，`<动作> <目标 id>`。`#` 开头与空行忽略。动作是解缆、重试、停用、
//! 启用、挂载、处理完阻塞——与界面上的按钮一一对应。
//!
//! 为什么用文件而不是 socket：两端要跑同一份代码。Unix domain socket 与命名管道是两套 API、
//! 两套断线处理，而这条通道的流量是「一天几次」，多一秒延迟没人感觉得到。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use mooring_core::UserAction;

/// 一条被接受的动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub id: String,
    pub action: UserAction,
}

/// 控制文件的名字。
pub const FILE: &str = "control";

/// 被收走之后改名成这个。先改名再读，就不会和「写入方正在追加」抢同一个文件。
const TAKEN: &str = "control.taken";

/// 解析文本。返回被接受的动作，与每一条被拒绝的原因。
///
/// 拒绝而不是静默跳过：控制文件是手写或脚本写的，一个拼错的动作名如果悄悄消失，用户会
/// 以为「点了没反应」，而真机上的「没反应」和「没生效」看起来一模一样。
pub fn parse(text: &str) -> (Vec<Command>, Vec<String>) {
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    for (number, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(word) = parts.next() else {
            continue;
        };
        let Some(id) = parts.next() else {
            rejected.push(format!("第 {} 行缺目标 id：{line}", number + 1));
            continue;
        };
        if parts.next().is_some() {
            rejected.push(format!("第 {} 行多了一个词：{line}", number + 1));
            continue;
        }
        match action_of(word) {
            Some(action) => accepted.push(Command {
                id: id.to_string(),
                action,
            }),
            None => rejected.push(format!("第 {} 行认不出动作 `{word}`", number + 1)),
        }
    }
    (accepted, rejected)
}

fn action_of(word: &str) -> Option<UserAction> {
    // 词表与界面按钮一一对应。两个近义词都收，因为写控制文件的人多半是照着按钮写的。
    match word {
        "unmount" | "disable" => Some(if word == "disable" {
            UserAction::Disable
        } else {
            UserAction::Unmount
        }),
        "mount" | "enable" => Some(if word == "enable" {
            UserAction::Enable
        } else {
            UserAction::Mount
        }),
        "retry" => Some(UserAction::Retry),
        "resolve" => Some(UserAction::Resolve),
        _ => None,
    }
}

/// 取走控制文件里已经写完的动作。
///
/// 只收**以换行结尾**的文件：写入方写到一半时，最后一行是断的，按断行解析会把 `retry`
/// 读成 `ret`，然后报一条看不懂的拒绝。宁可这一轮什么都不做，等下一轮。
///
/// 顺序是「先读文本、再改名、最后删」：改名成功的一方才处理，所以两个读取者不会各拿一份
/// 各执行一遍。代价是读写之间那几微秒里追加的内容会跟着被收走、被忽略——写入方的约定是
/// **一次写完再落盘**，不在这中间追加。
pub fn take(dir: &Path) -> io::Result<(Vec<Command>, Vec<String>)> {
    let path = dir.join(FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        // 没有控制文件是常态，不是错误。
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), Vec::new())),
        Err(err) => return Err(err),
    };
    if !text.ends_with('\n') {
        // 写入方还在写，留着下一轮。
        return Ok((Vec::new(), Vec::new()));
    }
    let taken: PathBuf = dir.join(TAKEN);
    if fs::rename(&path, &taken).is_err() {
        // 别人抢先收走了。这一轮什么都不做，不是错误。
        return Ok((Vec::new(), Vec::new()));
    }
    let _ = fs::remove_file(&taken);
    Ok(parse(&text))
}

/// 目标 id 对应的序号。找不到就返回 `None`，由调用方报出来。
pub fn index_of(ids: &[String], id: &str) -> Option<usize> {
    ids.iter().position(|known| known == id)
}
