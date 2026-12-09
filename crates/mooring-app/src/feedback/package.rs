//! 反馈包的落盘：目录、记录、台账、草稿。
//!
//! 每条反馈是一个目录，里面 `feedback.json` 是机读记录，`feedback.md` 是给人看的摘要，
//! 附件与日志各占一个子目录。上传时按目录内容现拼 multipart，所以盘上这份就是发出去那份。

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{Context, Request, ALLOWED_EXTENSIONS, MAX_ATTACHMENT_BYTES};

/// 反馈根目录名。
pub const ROOT: &str = "feedback";
/// 草稿目录名。
pub const DRAFT_ROOT: &str = "feedback-draft";
/// 台账文件名。
pub const LEDGER: &str = "feedback.jsonl";

/// 包里的记录。字段名稳定，上传与补传都按它读。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub created_at_utc: String,
    pub app_version: String,
    pub platform: String,
    pub arch: String,
    pub include_logs: bool,
    #[serde(default)]
    pub system_info: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentRecord>,
    #[serde(default)]
    pub logs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentRecord {
    pub file_name: String,
    pub original_name: String,
    pub bytes: u64,
}

/// 界面拿到的附件条目。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub file_name: String,
    pub original_name: String,
    pub bytes: u64,
}

/// 草稿。正文与类型随时可能变，附件已经在草稿目录里。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Draft {
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub text: String,
    #[serde(default = "default_true")]
    pub include_logs: bool,
    #[serde(default)]
    pub attachments: Vec<AttachmentRecord>,
}

fn default_kind() -> String {
    "bug".into()
}

fn default_true() -> bool {
    true
}

impl Default for Draft {
    fn default() -> Self {
        Draft {
            kind: default_kind(),
            text: String::new(),
            include_logs: true,
            attachments: Vec::new(),
        }
    }
}

pub fn root(state_dir: &Path) -> PathBuf {
    state_dir.join(ROOT)
}

pub fn draft_root(state_dir: &Path) -> PathBuf {
    state_dir.join(DRAFT_ROOT)
}

fn draft_attachments(state_dir: &Path) -> PathBuf {
    draft_root(state_dir).join("attachments")
}

pub fn draft_attachment_path(state_dir: &Path, file_name: &str) -> PathBuf {
    draft_attachments(state_dir).join(file_name)
}

/// 附件扩展名是否在允许范围内。
pub fn extension_allowed(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    !ext.is_empty() && ALLOWED_EXTENSIONS.contains(&ext.as_str())
}

/// 生成一个本机编号。时间在前、随机串在后：按目录名排序就是按时间排序。
pub fn new_id() -> String {
    let secs = now_secs();
    let mut bytes = [0u8; 3];
    if fill_random(&mut bytes).is_err() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        bytes = (nanos as u32).to_le_bytes()[..3].try_into().unwrap_or([0, 0, 0]);
    }
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("fb-{secs}-{hex}")
}

fn fill_random(buf: &mut [u8]) -> Result<(), ()> {
    // 已经有 getrandom 依赖；这里只取 3 字节做文件名后缀。
    getrandom::getrandom(buf).map_err(|_| ())
}

/// 把一条反馈写成一个目录包，返回包路径。
pub fn write(
    state_dir: &Path,
    id: &str,
    request: &Request,
    context: &Context,
) -> Result<PathBuf, String> {
    let dir = root(state_dir).join(id);
    let attachments = dir.join("attachments");
    let logs = dir.join("logs");
    std::fs::create_dir_all(&attachments).map_err(|err| format!("建不出附件目录：{err}"))?;
    std::fs::create_dir_all(&logs).map_err(|err| format!("建不出日志目录：{err}"))?;

    let mut taken = HashSet::new();
    let mut records = Vec::new();
    for source in &request.attachments {
        let original = source
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("attachment");
        let name = unique(&mut taken, sanitize(original));
        let target = attachments.join(&name);
        std::fs::copy(source, &target).map_err(|err| format!("复制附件 {original} 失败：{err}"))?;
        let bytes = std::fs::metadata(&target).map(|meta| meta.len()).unwrap_or(0);
        records.push(AttachmentRecord {
            file_name: name,
            original_name: original.to_string(),
            bytes,
        });
    }

    let mut log_names = Vec::new();
    for (name, text) in context.logs() {
        let name = unique(&mut taken, sanitize(&name));
        let body = context.redact(&text);
        std::fs::write(logs.join(&name), body).map_err(|err| format!("写日志失败：{err}"))?;
        log_names.push(name);
    }

    let record = Record {
        id: id.to_string(),
        kind: request.kind.clone(),
        text: request.text.trim().to_string(),
        created_at_utc: now_iso(),
        app_version: context.app_version.clone(),
        platform: context.platform.clone(),
        arch: context.arch.clone(),
        include_logs: request.include_logs,
        system_info: if request.include_logs {
            context.system_info()
        } else {
            String::new()
        },
        attachments: records,
        logs: log_names,
    };

    let json = serde_json::to_string_pretty(&record).map_err(|err| format!("记录序列化失败：{err}"))?;
    std::fs::write(dir.join("feedback.json"), json).map_err(|err| format!("写记录失败：{err}"))?;
    std::fs::write(dir.join("feedback.md"), markdown(&record)).map_err(|err| format!("写摘要失败：{err}"))?;
    Ok(dir)
}

pub fn read_record(package: &Path) -> Result<Record, String> {
    let text = std::fs::read_to_string(package.join("feedback.json"))
        .map_err(|err| format!("读不到反馈记录：{err}"))?;
    serde_json::from_str(&text).map_err(|err| format!("反馈记录格式不对：{err}"))
}

fn markdown(record: &Record) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Mooring 反馈 {}\n\n", record.id));
    out.push_str(&format!("- 类型: {}\n", record.kind));
    out.push_str(&format!("- 时间: {}\n", record.created_at_utc));
    out.push_str(&format!("- 程序: {}\n", record.app_version));
    out.push_str(&format!("- 平台: {}/{}\n", record.platform, record.arch));
    if record.attachments.is_empty() {
        out.push_str("- 附件: 无\n");
    } else {
        let names: Vec<String> = record
            .attachments
            .iter()
            .map(|item| format!("{} ({} B)", item.original_name, item.bytes))
            .collect();
        out.push_str(&format!("- 附件: {}\n", names.join(", ")));
    }
    out.push_str(&format!(
        "- 日志: {}\n\n",
        if record.logs.is_empty() {
            "未附带".to_string()
        } else {
            record.logs.join(", ")
        }
    ));
    out.push_str("## 反馈内容\n\n");
    out.push_str(if record.text.is_empty() {
        "（未填写，仅附件）"
    } else {
        record.text.as_str()
    });
    out.push_str("\n\n## 诊断信息\n\n");
    out.push_str(if record.system_info.is_empty() {
        "未勾选诊断信息。"
    } else {
        record.system_info.as_str()
    });
    out.push('\n');
    out
}

/// 追加一行台账。失败不阻断主流程，调用方决定要不要提示。
pub fn append_ledger(
    state_dir: &Path,
    kind: &str,
    id: &str,
    remote: Option<&str>,
    error: Option<&str>,
) -> std::io::Result<()> {
    let root = root(state_dir);
    std::fs::create_dir_all(&root)?;
    let entry = serde_json::json!({
        "type": kind,
        "id": id,
        "remoteId": remote,
        "error": error,
        "atUtc": now_iso(),
    });
    let line = format!("{entry}\n");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join(LEDGER))?;
    file.write_all(line.as_bytes())?;
    file.flush()?;
    let _ = file.sync_all();
    Ok(())
}

/// 最新一条台账说「已上传」的编号集合。台账是追加写，后写的覆盖先写的。
pub fn uploaded_ids(state_dir: &Path) -> HashSet<String> {
    let path = root(state_dir).join(LEDGER);
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashSet::new();
    };
    let mut done = HashSet::new();
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(id) = value.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        match value.get("type").and_then(|v| v.as_str()) {
            Some("uploaded") => {
                done.insert(id.to_string());
            }
            Some("saved") | Some("upload-failed") => {
                done.remove(id);
            }
            _ => {}
        }
    }
    done
}

/// 列出所有完整的包目录，按名字排序。
pub fn list_packages(state_dir: &Path) -> Vec<PathBuf> {
    let root = root(state_dir);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str())?;
            if path.is_dir() && name.starts_with("fb-") && path.join("feedback.json").is_file() {
                Some(path)
            } else {
                None
            }
        })
        .collect();
    dirs.sort();
    dirs
}

/// 删掉一个已完成上传的包。只动自己建的 `fb-` 目录，且必须正好在 feedback 根下。
pub fn purge(package: &Path) {
    let Some(root) = package.parent() else {
        return;
    };
    if root.file_name().and_then(|name| name.to_str()) != Some(ROOT) {
        return;
    }
    let Some(name) = package.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    if !name.starts_with("fb-") {
        return;
    }
    for sub in ["attachments", "logs"] {
        let dir = package.join(sub);
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let _ = std::fs::remove_dir(&dir);
    }
    let _ = std::fs::remove_file(package.join("feedback.json"));
    let _ = std::fs::remove_file(package.join("feedback.md"));
    let _ = std::fs::remove_dir(package);
}

// ---- 草稿 -----------------------------------------------------------------

pub fn load_draft(state_dir: &Path) -> Option<Draft> {
    let path = draft_root(state_dir).join("draft.json");
    let text = std::fs::read_to_string(path).ok()?;
    let mut draft: Draft = serde_json::from_str(&text).ok()?;
    let dir = draft_attachments(state_dir);
    draft
        .attachments
        .retain(|item| dir.join(&item.file_name).is_file());
    Some(draft)
}

pub fn save_draft(state_dir: &Path, draft: &Draft) -> Result<(), String> {
    let root = draft_root(state_dir);
    std::fs::create_dir_all(root.join("attachments"))
        .map_err(|err| format!("建不出草稿目录：{err}"))?;
    let json = serde_json::to_string_pretty(draft).map_err(|err| format!("草稿序列化失败：{err}"))?;
    let tmp = root.join("draft.json.tmp");
    std::fs::write(&tmp, json).map_err(|err| format!("写草稿失败：{err}"))?;
    std::fs::rename(&tmp, root.join("draft.json")).map_err(|err| format!("草稿改名失败：{err}"))
}

pub fn clear_draft(state_dir: &Path) {
    let root = draft_root(state_dir);
    let attachments = root.join("attachments");
    if let Ok(entries) = std::fs::read_dir(&attachments) {
        for entry in entries.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let _ = std::fs::remove_dir(&attachments);
    let _ = std::fs::remove_file(root.join("draft.json"));
    let _ = std::fs::remove_dir(&root);
}

/// 把一个外部文件复制进草稿目录，返回条目。只复制，不动源文件。
pub fn import_attachment(state_dir: &Path, source: &Path) -> Result<Attachment, String> {
    let original = source
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("attachment")
        .to_string();
    let meta = std::fs::metadata(source).map_err(|err| format!("读不到 {original}：{err}"))?;
    if !meta.is_file() {
        return Err(format!("{original} 不是文件"));
    }
    if meta.len() == 0 {
        return Err(format!("{original} 是空文件"));
    }
    if meta.len() > MAX_ATTACHMENT_BYTES {
        return Err(format!("{original} 超过单个附件上限"));
    }
    if !extension_allowed(source) {
        return Err(format!("{original} 的格式不在允许范围内"));
    }

    let dir = draft_attachments(state_dir);
    std::fs::create_dir_all(&dir).map_err(|err| format!("建不出附件目录：{err}"))?;
    let mut taken = taken_names(&dir);
    let name = unique(&mut taken, sanitize(&original));
    std::fs::copy(source, dir.join(&name)).map_err(|err| format!("复制 {original} 失败：{err}"))?;
    Ok(Attachment {
        file_name: name,
        original_name: original,
        bytes: meta.len(),
    })
}

/// 粘贴与拖放给的是字节，没有源路径可复制；校验规则与按路径导入保持一致。
///
/// 文件名由前端给，扩展名就是格式判据。网页里选出来的「截图」通常没有名字，
/// 前端会把时间戳拼进去；这里再走一遍 `sanitize`，防止路径或控制字符混进目录。
pub fn import_attachment_bytes(
    state_dir: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<Attachment, String> {
    let original = sanitize(name);
    let source = Path::new(&original);
    if original.is_empty() || original == "." {
        return Err("附件没有文件名".to_string());
    }
    if bytes.is_empty() {
        return Err(format!("{original} 是空文件"));
    }
    if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
        return Err(format!("{original} 超过单个附件上限"));
    }
    if !extension_allowed(source) {
        return Err(format!("{original} 的格式不在允许范围内"));
    }

    let dir = draft_attachments(state_dir);
    std::fs::create_dir_all(&dir).map_err(|err| format!("建不出附件目录：{err}"))?;
    let mut taken = taken_names(&dir);
    let file_name = unique(&mut taken, original.clone());
    std::fs::write(dir.join(&file_name), bytes).map_err(|err| format!("写入 {original} 失败：{err}"))?;
    Ok(Attachment {
        file_name,
        original_name: original,
        bytes: bytes.len() as u64,
    })
}

/// 草稿目录里已经占用的名字（小写）。新建附件要么沿用、要么加后缀，不能覆盖别人。
fn taken_names(dir: &Path) -> HashSet<String> {
    let mut taken = HashSet::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                taken.insert(name.to_ascii_lowercase());
            }
        }
    }
    taken
}

pub fn remove_attachment(state_dir: &Path, file_name: &str) {
    if file_name.is_empty() || file_name.contains('/') || file_name.contains('\\') {
        return;
    }
    let _ = std::fs::remove_file(draft_attachments(state_dir).join(file_name));
}

/// 草稿目录里的附件条目，顺序按文件名。
pub fn draft_attachments_list(state_dir: &Path) -> Vec<Attachment> {
    let dir = draft_attachments(state_dir);
    let known: std::collections::HashMap<String, String> = load_draft(state_dir)
        .map(|draft| {
            draft
                .attachments
                .into_iter()
                .map(|item| (item.file_name, item.original_name))
                .collect()
        })
        .unwrap_or_default();
    let mut items: Vec<Attachment> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if !path.is_file() {
                    return None;
                }
                let name = path.file_name().and_then(|n| n.to_str())?.to_string();
                let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let original = known.get(&name).cloned().unwrap_or_else(|| name.clone());
                Some(Attachment {
                    file_name: name,
                    original_name: original,
                    bytes,
                })
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    items.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    items
}

// ---- 名字与时间 -------------------------------------------------------------

/// 只留文件名本身，替换掉不能出现在文件名里的字符。
pub fn sanitize(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .trim()
        .trim_matches('.');
    let cleaned: String = base
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() {
        return "attachment".into();
    }
    if cleaned.chars().count() <= 80 {
        return cleaned;
    }
    let ext = cleaned
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_string())
        .filter(|ext| ext.len() <= 8)
        .unwrap_or_default();
    let stem: String = cleaned.chars().take(80 - ext.chars().count().min(8)).collect();
    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

fn unique(taken: &mut HashSet<String>, name: String) -> String {
    let lower = name.to_ascii_lowercase();
    if taken.insert(lower) {
        return name;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !ext.is_empty() => (stem.to_string(), format!(".{ext}")),
        _ => (name.clone(), String::new()),
    };
    let mut n = 2;
    loop {
        let candidate = format!("{stem}-{n}{ext}");
        if taken.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn now_iso() -> String {
    iso_from_unix(now_secs())
}

fn iso_from_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

/// 公历日期换算，避免为一个时间戳引一个日期库。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_round_trips_through_the_package() {
        let dir = std::env::temp_dir().join(format!("mooring-fb-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let context = Context::capture(&dir);
        let request = Request {
            kind: "idea".into(),
            text: "希望支持 WebDAV".into(),
            include_logs: false,
            attachments: Vec::new(),
        };
        let package = write(&dir, "fb-1-abcd", &request, &context).unwrap();
        let record = read_record(&package).unwrap();
        assert_eq!(record.id, "fb-1-abcd");
        assert_eq!(record.kind, "idea");
        assert!(record.text.contains("WebDAV"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_duplicate_attachment_name_gets_a_suffix() {
        let mut taken = HashSet::new();
        assert_eq!(unique(&mut taken, "a.png".into()), "a.png");
        assert_eq!(unique(&mut taken, "a.png".into()), "a-2.png");
        assert_eq!(unique(&mut taken, "a.png".into()), "a-3.png");
    }

    #[test]
    fn pasted_bytes_are_written_into_the_draft_directory() {
        let dir = std::env::temp_dir().join(format!("mooring-fb-bytes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let item = import_attachment_bytes(&dir, "截图-1.png", b"png-bytes").unwrap();
        assert_eq!(item.original_name, "截图-1.png");
        assert_eq!(item.bytes, 9);
        let written = draft_attachment_path(&dir, &item.file_name);
        assert_eq!(std::fs::read(&written).unwrap(), b"png-bytes");

        // 同名再来一张要加后缀，不能覆盖刚贴好的那张。
        let second = import_attachment_bytes(&dir, "截图-1.png", b"other").unwrap();
        assert_ne!(second.file_name, item.file_name);
        assert_eq!(std::fs::read(&written).unwrap(), b"png-bytes");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pasted_payload_outside_the_allowlist_is_rejected() {
        let dir = std::env::temp_dir().join(format!("mooring-fb-bytes-deny-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert!(import_attachment_bytes(&dir, "run.exe", b"x").is_err());
        assert!(import_attachment_bytes(&dir, "empty.png", b"").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_strips_paths_and_control_characters() {
        assert_eq!(sanitize("a/b/c.png"), "c.png");
        assert_eq!(sanitize("a\\b.txt"), "b.txt");
        assert_eq!(sanitize("bad\u{7}name.txt"), "bad_name.txt");
        assert_eq!(sanitize(""), "attachment");
        assert_eq!(sanitize("..."), "attachment");
    }

    #[test]
    fn the_ledger_keeps_the_last_event_per_id() {
        let dir = std::env::temp_dir().join(format!("mooring-fb-ledger-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        append_ledger(&dir, "saved", "fb-1", None, None).unwrap();
        append_ledger(&dir, "uploaded", "fb-1", Some("M-0001"), None).unwrap();
        append_ledger(&dir, "saved", "fb-2", None, None).unwrap();
        append_ledger(&dir, "upload-failed", "fb-2", None, Some("network")).unwrap();
        let done = uploaded_ids(&dir);
        assert!(done.contains("fb-1"));
        assert!(!done.contains("fb-2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn purge_only_touches_its_own_directory() {
        let dir = std::env::temp_dir().join(format!("mooring-fb-purge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let package = root(&dir).join("fb-9-abcd");
        std::fs::create_dir_all(package.join("attachments")).unwrap();
        std::fs::write(package.join("feedback.json"), "{}").unwrap();
        purge(&package);
        assert!(!package.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_draft_survives_a_round_trip_and_drops_missing_attachments() {
        let dir = std::env::temp_dir().join(format!("mooring-fb-draft-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(draft_attachments(&dir)).unwrap();
        std::fs::write(draft_attachment_path(&dir, "gone.png"), b"x").unwrap();
        let draft = Draft {
            kind: "other".into(),
            text: "半截".into(),
            include_logs: false,
            attachments: vec![
                AttachmentRecord {
                    file_name: "gone.png".into(),
                    original_name: "gone.png".into(),
                    bytes: 1,
                },
                AttachmentRecord {
                    file_name: "missing.png".into(),
                    original_name: "missing.png".into(),
                    bytes: 1,
                },
            ],
        };
        save_draft(&dir, &draft).unwrap();
        let loaded = load_draft(&dir).unwrap();
        assert_eq!(loaded.text, "半截");
        assert_eq!(loaded.attachments.len(), 1);
        assert_eq!(loaded.attachments[0].file_name, "gone.png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn iso_time_is_formatted_without_a_date_library() {
        assert_eq!(iso_from_unix(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_from_unix(86_400), "1970-01-02T00:00:00Z");
    }
}
