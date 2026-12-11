//! 上传：把本地包拼成 multipart，交给系统 curl 发出去。
//!
//! 不用 HTTP 客户端库，是为了不给运行时再加一条依赖链；两端系统都自带 curl，
//! 它负责 TLS 与证书校验。正文与附件都先写进一个临时 body 文件，curl 只需
//! `--data-binary @file`——这样大附件不会在内存里拼成一整块。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::package::{self, Record};

/// 接收端地址。写死在二进制里：老版本不会跟着改，用户也不会为了换地址去重装。
pub const ENDPOINT: &str = "https://mooring.enosawa.uno:8088/api/mooring/feedback";
/// 一次上传最多等多久。大附件在慢链路上要留够时间。
const TIMEOUT_SECS: u64 = 300;

/// 把包发出去，成功时返回接收端编号。
pub fn send(package: &Path) -> Result<String, String> {
    let record = package::read_record(package)?;
    let (body, boundary, length) = build_body(package, &record)?;
    let response = std::env::temp_dir().join(format!(
        "mooring-fb-{}-{}.resp",
        record.id,
        std::process::id()
    ));
    let headers = std::env::temp_dir().join(format!(
        "mooring-fb-{}-{}.hdr",
        record.id,
        std::process::id()
    ));

    let timeout = TIMEOUT_SECS.to_string();
    // `--header` 的值必须是完整的一行（含头名与冒号）；只写值的话 curl 会补上
    // 自己的 `application/x-www-form-urlencoded`，服务端拿到的就不是 multipart。
    let content_type = format!("Content-Type: multipart/form-data; boundary={boundary}");
    let body_arg = format!("@{}", body.display());
    let response_arg = response.display().to_string();
    let headers_arg = headers.display().to_string();
    let mut curl = Command::new("curl");
    // curl 是控制台程序：不压住控制台，点「提交」就会闪一个黑框。
    crate::console::quiet(&mut curl);
    let result = curl
        .args([
            "--silent",
            "--show-error",
            "--max-time",
            timeout.as_str(),
            "--request",
            "POST",
            "--header",
            content_type.as_str(),
            "--data-binary",
            body_arg.as_str(),
            "--output",
            response_arg.as_str(),
            // 429 的等待秒数在响应头里，只取状态码看不到。落一份头文件，
            // 私下解析——不把整段头拼进错误文本，界面上只留一句人能读的话。
            "--dump-header",
            headers_arg.as_str(),
            "--write-out",
            "%{http_code}",
            ENDPOINT,
        ])
        .output();

    let out = match result {
        Ok(out) => out,
        Err(err) => {
            remove_quiet(&body);
            return Err(format!("找不到 curl，无法上传：{err}"));
        }
    };

    let code_text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let reply = std::fs::read_to_string(&response).unwrap_or_default();
    let header_text = std::fs::read_to_string(&headers).unwrap_or_default();
    remove_quiet(&body);
    remove_quiet(&response);
    remove_quiet(&headers);

    let code: u16 = code_text.parse().unwrap_or(0);
    if code == 0 {
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            "连不上反馈接收服务，请检查网络后重试".to_string()
        } else {
            format!("连不上反馈接收服务：{detail}")
        });
    }
    interpret(code, &reply, length, retry_after(&header_text))
}

/// 从响应头里取 `Retry-After` 的秒数。取不到就是 `None`，界面上退回笼统的说法。
fn retry_after(headers: &str) -> Option<u64> {
    headers.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case("retry-after") {
            value.trim().parse().ok()
        } else {
            None
        }
    })
}

/// 秒数翻成人话：等一分钟以上说分钟，不到就说秒。
fn human_wait(seconds: u64) -> String {
    if seconds >= 120 {
        format!("约 {} 分钟", (seconds + 59) / 60)
    } else {
        format!("约 {seconds} 秒")
    }
}

/// 请求体、边界与长度。body 落在临时目录，调用方负责删除。
pub fn build_body(package: &Path, record: &Record) -> Result<(PathBuf, String, u64), String> {
    let boundary = format!(
        "----Mooring{:x}{:x}",
        std::process::id(),
        package::now_secs()
    );
    let path = std::env::temp_dir().join(format!(
        "mooring-fb-{}-{}.body",
        record.id,
        std::process::id()
    ));
    let mut file = std::fs::File::create(&path).map_err(|err| format!("建不出上传体：{err}"))?;
    let mut written = 0u64;

    written += write_part(
        &mut file,
        &boundary,
        "message",
        "text/plain; charset=utf-8",
        record.text.as_bytes(),
    )?;

    let metadata = serde_json::json!({
        "kind": record.kind,
        "appVersion": record.app_version,
        "platform": record.platform,
        "arch": record.arch,
        "includeLogs": record.include_logs,
        "systemInfo": record.system_info,
    });
    written += write_part(
        &mut file,
        &boundary,
        "metadata",
        "application/json; charset=utf-8",
        metadata.to_string().as_bytes(),
    )?;

    for name in &record.logs {
        let file_path = package.join("logs").join(name);
        let bytes = std::fs::read(&file_path).map_err(|err| format!("读不到日志 {name}：{err}"))?;
        written += write_file_part(&mut file, &boundary, "logs", name, &bytes)?;
    }

    let attachments = package.join("attachments");
    if let Ok(entries) = std::fs::read_dir(&attachments) {
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if path.is_file() {
                    path.file_name().and_then(|n| n.to_str()).map(String::from)
                } else {
                    None
                }
            })
            .collect();
        names.sort();
        for name in names {
            let bytes = std::fs::read(attachments.join(&name))
                .map_err(|err| format!("读不到附件 {name}：{err}"))?;
            written += write_file_part(&mut file, &boundary, "attachments", &name, &bytes)?;
        }
    }

    let closing = format!("--{boundary}--\r\n");
    file.write_all(closing.as_bytes())
        .map_err(|err| format!("写上传体失败：{err}"))?;
    written += closing.len() as u64;
    file.flush().map_err(|err| format!("写上传体失败：{err}"))?;
    Ok((path, boundary, written))
}

fn write_part(
    file: &mut std::fs::File,
    boundary: &str,
    name: &str,
    content_type: &str,
    body: &[u8],
) -> Result<u64, String> {
    let header = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\nContent-Type: {content_type}\r\n\r\n"
    );
    file.write_all(header.as_bytes())
        .map_err(|err| format!("写上传体失败：{err}"))?;
    file.write_all(body)
        .map_err(|err| format!("写上传体失败：{err}"))?;
    file.write_all(b"\r\n")
        .map_err(|err| format!("写上传体失败：{err}"))?;
    Ok((header.len() + body.len() + 2) as u64)
}

fn write_file_part(
    file: &mut std::fs::File,
    boundary: &str,
    field: &str,
    name: &str,
    body: &[u8],
) -> Result<u64, String> {
    let safe = ascii_name(name);
    let header = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{safe}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    );
    file.write_all(header.as_bytes())
        .map_err(|err| format!("写上传体失败：{err}"))?;
    file.write_all(body)
        .map_err(|err| format!("写上传体失败：{err}"))?;
    file.write_all(b"\r\n")
        .map_err(|err| format!("写上传体失败：{err}"))?;
    Ok((header.len() + body.len() + 2) as u64)
}

/// 只把 ASCII 字符原样带进 `filename=`；非 ASCII 换成下划线，
/// 真实名字仍在包里的 `feedback.json` 与 `feedback.md` 中。
fn ascii_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii() && ch != '"' && ch != '\\' && !ch.is_control() {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.trim().is_empty() {
        "attachment".into()
    } else {
        cleaned
    }
}

/// 把接收端的答复翻成一句人能看的话。只认短错误码，不把正文原样抛给界面。
pub fn interpret(
    code: u16,
    body: &str,
    _length: u64,
    wait: Option<u64>,
) -> Result<String, String> {
    let payload = serde_json::from_str::<serde_json::Value>(body).ok();
    match code {
        201 => {
            let ok = payload
                .as_ref()
                .and_then(|value| value.get("ok"))
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            let id = payload
                .as_ref()
                .and_then(|value| value.get("id"))
                .and_then(|value| value.as_str())
                .unwrap_or("");
            if ok && id.starts_with("M-") {
                Ok(id.to_string())
            } else {
                Err("接收端返回异常，请稍后重试".into())
            }
        }
        429 => Err(match wait {
            Some(seconds) if seconds > 0 => {
                format!("提交过于频繁，{}后可再试", human_wait(seconds))
            }
            _ => "提交过于频繁，请稍后再试".into(),
        }),
        413 => Err("整包超过接收端上限，请减少附件后重试".into()),
        400..=499 => {
            let code = payload
                .as_ref()
                .and_then(|value| value.get("error"))
                .and_then(|value| value.as_str())
                .unwrap_or("");
            Err(describe(code))
        }
        _ => Err("接收端暂时不可用，请稍后重试".into()),
    }
}

fn describe(code: &str) -> String {
    match code {
        "empty_feedback" => "正文为空，也没有附件".into(),
        "rate_limited" => "提交过于频繁，请稍后再试".into(),
        "too_many_attachments" => "附件数量超过上限".into(),
        "attachment_too_large" => "有附件超过单份上限".into(),
        "unsupported_attachment" => "有附件的格式接收端不支持".into(),
        "invalid_metadata" => "诊断信息过大或格式不对，可关闭「附带诊断日志」后重试".into(),
        "request_too_large" => "整包超过接收端上限".into(),
        _ if code.is_empty() => "反馈未通过接收端校验".into(),
        other => format!("反馈未通过接收端校验（{other}）"),
    }
}

fn remove_quiet(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feedback::package;
    use crate::feedback::{Context, Request};

    #[test]
    fn a_201_with_an_id_is_success() {
        let id = interpret(201, r#"{"ok":true,"id":"M-0007"}"#, 0, None).unwrap();
        assert_eq!(id, "M-0007");
    }

    #[test]
    fn a_201_without_an_id_is_not_success() {
        assert!(interpret(201, r#"{"ok":true}"#, 0, None).is_err());
        assert!(interpret(201, r#"{"ok":true,"id":"X-1"}"#, 0, None).is_err());
    }

    #[test]
    fn short_error_codes_become_readable_sentences() {
        assert!(interpret(400, r#"{"error":"unsupported_attachment"}"#, 0, None)
            .unwrap_err()
            .contains("格式"));
        assert!(interpret(429, "{}", 0, None).unwrap_err().contains("频繁"));
        assert!(interpret(413, "{}", 0, None).unwrap_err().contains("上限"));
    }

    #[test]
    fn a_429_says_how_long_to_wait() {
        // 服务端给的是真实剩余秒数，不再是整个窗口。
        let message = interpret(429, "{}", 0, Some(45)).unwrap_err();
        assert!(message.contains("45 秒"), "{message}");
        let message = interpret(429, "{}", 0, Some(3600)).unwrap_err();
        assert!(message.contains("60 分钟"), "{message}");
        // 头里没有秒数时退回笼统说法，不编一个数字出来。
        assert!(interpret(429, "{}", 0, None).unwrap_err().contains("稍后"));
    }

    #[test]
    fn retry_after_is_read_from_the_header() {
        let headers = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 90\r\nX: y\r\n";
        assert_eq!(retry_after(headers), Some(90));
        assert_eq!(retry_after("HTTP/1.1 201 Created\r\n"), None);
        assert_eq!(retry_after(""), None);
    }

    #[test]
    fn the_body_carries_every_field_the_receiver_expects() {
        let dir = std::env::temp_dir().join(format!("mooring-fb-body-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let context = Context::capture(&dir);
        let request = Request {
            kind: "bug".into(),
            text: "上传体测试".into(),
            include_logs: false,
            attachments: Vec::new(),
        };
        let package_dir = package::write(&dir, "fb-2-body", &request, &context).unwrap();
        let record = package::read_record(&package_dir).unwrap();
        let (body, boundary, length) = build_body(&package_dir, &record).unwrap();
        let bytes = std::fs::read(&body).unwrap();
        assert_eq!(bytes.len() as u64, length);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(&format!("--{boundary}")), "{text}");
        assert!(text.contains("name=\"message\""), "{text}");
        assert!(text.contains("name=\"metadata\""), "{text}");
        assert!(text.contains("上传体测试"), "{text}");
        remove_quiet(&body);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 调试用：把真实上传体留在盘上，打印路径与边界，供手工 curl 复现。
    #[test]
    #[ignore = "只在排查上传体格式时手工跑"]
    fn dump_upload_body() {
        let dir = std::env::temp_dir().join(format!("mooring-fb-dump-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let context = Context::capture(&dir);
        let request = Request {
            kind: "bug".into(),
            text: "Mooring 反馈链路自测（可忽略）".into(),
            include_logs: true,
            attachments: Vec::new(),
        };
        let package_dir = package::write(&dir, "fb-3-dump", &request, &context).unwrap();
        let record = package::read_record(&package_dir).unwrap();
        let (body, boundary, length) = build_body(&package_dir, &record).unwrap();
        eprintln!("BODY={}", body.display());
        eprintln!("BOUNDARY={boundary}");
        eprintln!("LENGTH={length}");
    }
}
