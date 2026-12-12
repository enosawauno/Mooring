//! 扫描共享时要用的密码：界面填了就用填的，没填就去凭据文件里取。
//!
//! 界面只知道「这一行有密码」，拿不到明文；扫描却要真密码去建会话。所以取明文这一步
//! 只发生在调用链内部：明文留在本进程，不回到界面，也不进 argv。

/// 返回本次扫描要用的密码。
///
/// 空串表示「沿用已存的那份」，不是「用空密码」。没有存过就明确拒绝，不要拿空凭据去连——
/// Windows 会把空凭据当成当前登录的本机身份，那不是用户配的账号，失败信息还会指向密码。
pub fn password(entered: &str, stored: Option<String>) -> Result<String, String> {
    if !entered.is_empty() {
        return Ok(entered.to_string());
    }
    stored
        .filter(|secret| !secret.is_empty())
        .ok_or_else(|| "这台服务器还没有存密码，先输入一次".to_string())
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod scan_tests;
