//! 这台机器是谁。
//!
//! 凭据文件用它派生密钥：换机器、重装系统之后解不开，这是刻意的行为，不是缺陷。
//! 取不到时返回 `None`，上层必须报「解不开、请重录」——绝不能用空串凑合，
//! 那会让两台不同机器算出同一个密钥。

use std::process::Command;
use std::time::Duration;

use crate::proc::{run_with_deadline, RunResult};

/// 绝对路径：PATH 里出现同名程序就会换掉判据。
const IOREG: &str = "/usr/sbin/ioreg";
const TIMEOUT: Duration = Duration::from_secs(2);

/// 平台序列号。`IOPlatformUUID` 在同一台机器上稳定，重装系统也不变。
pub fn machine_id() -> Option<String> {
    let mut cmd = Command::new(IOREG);
    cmd.args(["-rd1", "-c", "IOPlatformExpertDevice"]);
    match run_with_deadline(&mut cmd, TIMEOUT) {
        RunResult::Done { code, stdout, .. } if code == 0 => parse(&stdout),
        _ => None,
    }
}

/// 从 `ioreg` 的输出里抠出 `"IOPlatformUUID" = "..."` 的值。
///
/// 先切到等号右边再找引号：键名自己带着一对引号，直接找第一个引号会落在键名的收尾上，
/// 取出来就是一个 `=` 或者空串。
pub fn parse(text: &str) -> Option<String> {
    for line in text.lines() {
        if !line.contains("IOPlatformUUID") {
            continue;
        }
        let Some(value) = line.split('=').nth(1) else {
            continue;
        };
        let Some(open) = value.find('"') else { continue };
        let rest = &value[open + 1..];
        let Some(close) = rest.find('"') else { continue };
        let id = rest[..close].trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn picks_the_uuid_out_of_the_property_dump() {
        let text = "    \"IOPlatformSerialNumber\" = \"XYZ\"\n    \"IOPlatformUUID\" = \"CE827979-3EC4-5F75-A72F-48F64270C8F3\"\n";
        assert_eq!(
            parse(text).as_deref(),
            Some("CE827979-3EC4-5F75-A72F-48F64270C8F3")
        );
    }

    #[test]
    fn a_dump_without_the_key_is_not_an_id() {
        assert!(parse("\"IOPlatformSerialNumber\" = \"XYZ\"").is_none());
    }

    #[test]
    fn an_empty_value_is_rejected() {
        // 空串会让所有机器的密钥变成同一个，比取不到更糟。
        assert!(parse("\"IOPlatformUUID\" = \"\"").is_none());
    }

    #[test]
    fn the_real_machine_has_one() {
        // 本机必须取得到：取不到时凭据文件就永远写不进去，这条会先红。
        if cfg!(target_os = "macos") {
            assert!(super::machine_id().is_some(), "本机应当取得到 IOPlatformUUID");
        }
    }
}
