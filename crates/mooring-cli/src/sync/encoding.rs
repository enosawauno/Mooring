//! 后端编码表：显式固定 rclone 的受限字符映射，不依赖版本默认值的变化。

use crate::config::SyncBackend;

/// SMB 用 rclone 默认全量受限字符表。
pub const SMB_ENCODING: &str =
    "Slash,LtGt,DoubleQuote,Colon,Question,Asterisk,Pipe,BackSlash,Ctl,RightSpace,RightPeriod,InvalidUtf8,Dot";
/// SFTP 与 WebDAV 只处理斜杠与点，其余原名保留。
pub const POSIX_ENCODING: &str = "Slash,Dot";

pub fn backend_encoding(backend: SyncBackend) -> &'static str {
    match backend {
        SyncBackend::Smb => SMB_ENCODING,
        SyncBackend::Sftp | SyncBackend::Webdav => POSIX_ENCODING,
    }
}
