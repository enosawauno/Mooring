//! 反馈：本机打包、台账、尽力上传、下次启动补传。
//!
//! 包是目录而不是压缩文件：里面每一份内容都能直接打开看，上传时再拼 multipart。
//! 这样用户手里那份与发出去那份同源，也不用维护一套压缩格式。
//!
//! 本地先落盘再上传，顺序不能反：上传失败时本地包还在，下次启动还能补传；
//! 反过来先传后存，一旦进程在上传途中退出，这条反馈就谁都没有了。

pub mod base64;
pub mod context;
pub mod package;
pub mod picker;
pub mod upload;

use std::path::{Path, PathBuf};

use serde::Serialize;

pub use context::Context;
pub use package::{Attachment, Draft};

/// 一条反馈最多带几个附件。
pub const MAX_ATTACHMENTS: usize = 8;
/// 单个附件的字节上限。
pub const MAX_ATTACHMENT_BYTES: u64 = 50 * 1024 * 1024;
/// 一次反馈正文的字符上限。
pub const MAX_TEXT_CHARS: usize = 20_000;
/// 所有附件加起来的字节上限，与接收端的整包预算对齐。
pub const MAX_TOTAL_ATTACHMENT_BYTES: u64 = 409 * 1024 * 1024;

/// 允许的附件扩展名。与接收端一致；不一致会在上传时被拒，
/// 这里先挡一道，用户不必等一次网络往返才知道选错了文件。
pub const ALLOWED_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "heic", "txt", "log", "md", "json", "csv", "yaml",
    "yml", "zip", "7z", "rar", "pdf",
];

/// 一次提交的内容。
pub struct Request {
    pub kind: String,
    pub text: String,
    pub include_logs: bool,
    /// 已经落在草稿目录里的附件路径。提交时复制进包里，不移动原件。
    pub attachments: Vec<PathBuf>,
}

/// 一次提交的结果。本地包一定写出来了，上传是否成功另算。
pub struct Outcome {
    pub id: String,
    pub package: PathBuf,
    pub remote_id: Option<String>,
    pub uploaded: bool,
    pub error: Option<String>,
    pub warning: Option<String>,
}

/// 补传一次的结果。
#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recover {
    pub uploaded: usize,
    pub failed: usize,
    pub removed: usize,
    /// 最后一条送出去的包。结果卡拿它把「重新上传」就地变成成功，不用让用户重开一次。
    pub last: Option<Retried>,
}

/// 刚补传成功的那一条：本地编号对上界面上的结果卡，服务端编号填回绿色那行。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Retried {
    pub id: String,
    pub remote_id: Option<String>,
}

/// 检查一条反馈能不能提交。错误直接给用户看，所以要能指出是哪一项。
pub fn validate(request: &Request) -> Result<(), String> {
    if !matches!(request.kind.as_str(), "bug" | "idea" | "other") {
        return Err("反馈类型不对".into());
    }
    let chars = request.text.trim().chars().count();
    if chars > MAX_TEXT_CHARS {
        return Err(format!("正文不能超过 {MAX_TEXT_CHARS} 个字符，现在是 {chars}"));
    }
    if chars == 0 && request.attachments.is_empty() {
        return Err("正文为空，也没有附件".into());
    }
    if request.attachments.len() > MAX_ATTACHMENTS {
        return Err(format!("最多只能带 {MAX_ATTACHMENTS} 个附件"));
    }
    let mut total = 0u64;
    for path in &request.attachments {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("附件");
        let meta = std::fs::metadata(path).map_err(|err| format!("读不到附件 {name}：{err}"))?;
        if !meta.is_file() {
            return Err(format!("{name} 不是文件"));
        }
        if meta.len() == 0 {
            return Err(format!("{name} 是空文件"));
        }
        if meta.len() > MAX_ATTACHMENT_BYTES {
            return Err(format!("{name} 超过单个附件上限"));
        }
        if !package::extension_allowed(path) {
            return Err(format!("{name} 的格式不在允许范围内"));
        }
        total += meta.len();
        if total > MAX_TOTAL_ATTACHMENT_BYTES {
            return Err("附件总大小超过上限".into());
        }
    }
    Ok(())
}

/// 写包、记账、尽力上传。本地失败返回错误；上传失败留在 `Outcome.error`，包不删。
/// 界面粘贴进来的图：base64 解码后落进草稿目录。
///
/// 网页里拿不到粘贴文件的路径，只能把字节交上来。解码放在这一层，
/// 与「按路径导入」共用同一套大小与格式判据。
pub fn import_pasted_attachment(
    state_dir: &Path,
    name: &str,
    data: &str,
) -> Result<Attachment, String> {
    let bytes = base64::decode(data)?;
    package::import_attachment_bytes(state_dir, name, &bytes)
}

/// 写包、记账、尽力上传。本地失败返回错误；上传失败留在 `Outcome.error`，包不删。
pub fn submit(state_dir: &Path, request: &Request, context: Context) -> Result<Outcome, String> {
    validate(request)?;

    let id = package::new_id();
    let dir = package::write(state_dir, &id, request, &context)?;

    let mut warning = None;
    if let Err(err) = package::append_ledger(state_dir, "saved", &id, None, None) {
        warning = Some(format!("反馈已保存，但索引写入失败：{err}"));
    }
    package::clear_draft(state_dir);

    let mut outcome = Outcome {
        id,
        package: dir.clone(),
        remote_id: None,
        uploaded: false,
        error: None,
        warning,
    };

    match upload::send(&dir) {
        Ok(remote) => {
            let _ = package::append_ledger(state_dir, "uploaded", &outcome.id, Some(&remote), None);
            package::purge(&dir);
            outcome.uploaded = true;
            outcome.remote_id = Some(remote);
        }
        Err(err) => {
            let _ = package::append_ledger(state_dir, "upload-failed", &outcome.id, None, Some(&err));
            outcome.error = Some(err);
        }
    }
    Ok(outcome)
}

/// 启动时补传：只动还没送出去的包，已经上传过的只清理。
pub fn recover(state_dir: &Path) -> Recover {
    let mut report = Recover::default();
    let uploaded = package::uploaded_ids(state_dir);
    for dir in package::list_packages(state_dir) {
        let Some(id) = dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if uploaded.contains(id) {
            package::purge(&dir);
            report.removed += 1;
            continue;
        }
        match upload::send(&dir) {
            Ok(remote) => {
                let _ = package::append_ledger(state_dir, "uploaded", id, Some(&remote), None);
                package::purge(&dir);
                report.uploaded += 1;
                report.last = Some(Retried {
                    id: id.to_string(),
                    remote_id: Some(remote),
                });
            }
            Err(err) => {
                let _ = package::append_ledger(state_dir, "upload-failed", id, None, Some(&err));
                report.failed += 1;
            }
        }
    }
    report
}

/// 还没送出去的包有几个。界面用它决定是否显示「同时补传」的入口。
pub fn pending(state_dir: &Path) -> usize {
    let uploaded = package::uploaded_ids(state_dir);
    package::list_packages(state_dir)
        .into_iter()
        .filter(|dir| {
            dir.file_name()
                .and_then(|name| name.to_str())
                .map(|id| !uploaded.contains(id))
                .unwrap_or(false)
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mooring-fb-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        dir
    }

    fn request(text: &str) -> Request {
        Request {
            kind: "bug".into(),
            text: text.into(),
            include_logs: false,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn an_empty_submission_is_refused_before_anything_is_written() {
        assert!(validate(&request("   ")).is_err());
    }

    #[test]
    fn an_unknown_kind_is_refused() {
        let mut bad = request("hello");
        bad.kind = "praise".into();
        assert!(validate(&bad).is_err());
    }

    #[test]
    fn a_submission_with_text_passes_validation() {
        assert!(validate(&request("挂载在一台 NAS 上不通")).is_ok());
    }

    #[test]
    fn a_missing_attachment_is_named_in_the_error() {
        let mut bad = request("x");
        bad.attachments = vec![scratch("missing").join("nope.png")];
        let err = validate(&bad).unwrap_err();
        assert!(err.contains("nope.png"), "{err}");
    }

    #[test]
    fn submitting_locally_writes_a_package_and_clears_the_draft() {
        let dir = scratch("local");
        let context = Context::capture(&dir);
        package::save_draft(
            &dir,
            &Draft {
                kind: "bug".into(),
                text: "draft".into(),
                include_logs: true,
                attachments: Vec::new(),
            },
        )
        .unwrap();

        // 上传关掉：只验本地打包这一段，不碰网络。
        let outcome = submit_local(&dir, &request("本机包"), context).unwrap();
        assert!(outcome.package.exists(), "本地包应当留下来");
        assert!(outcome.package.join("feedback.json").exists());
        assert!(package::load_draft(&dir).is_none(), "提交后草稿应当清掉");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 只走「写包 + 记账」，与 `submit` 的本地部分一致，方便测试不触网。
    fn submit_local(dir: &Path, request: &Request, context: Context) -> Result<Outcome, String> {
        validate(request)?;
        let id = package::new_id();
        let package_dir = package::write(dir, &id, request, &context)?;
        package::append_ledger(dir, "saved", &id, None, None).map_err(|err| err.to_string())?;
        package::clear_draft(dir);
        Ok(Outcome {
            id,
            package: package_dir,
            remote_id: None,
            uploaded: false,
            error: None,
            warning: None,
        })
    }

    /// 会真的把一条反馈发到接收端，所以不进默认测试集。
    ///
    /// 手动跑：`cargo test -p mooring-app feedback::tests::live_submit -- --ignored --nocapture`。
    #[test]
    #[ignore = "会真的上传一条反馈"]
    fn live_submit_reaches_the_receiver() {
        let dir = scratch("live");
        let context = Context::capture(&dir);
        let outcome = submit(
            &dir,
            &Request {
                kind: "bug".into(),
                text: "Mooring 反馈链路自测（可忽略）".into(),
                include_logs: true,
                attachments: Vec::new(),
            },
            context,
        )
        .expect("本地打包应当成功");
        eprintln!("remote id = {:?} package = {}", outcome.remote_id, outcome.package.display());
        assert!(outcome.uploaded, "上传失败：{:?}", outcome.error);
        let id = outcome.remote_id.expect("成功上传应当带回编号");
        assert!(id.starts_with("M-"), "编号格式不对：{id}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
