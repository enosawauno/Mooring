//! 这台机器是谁。
//!
//! 凭据文件用它派生密钥：换机器、重装系统之后解不开，这是刻意的行为，不是缺陷。
//! 取不到时返回 `None`，上层必须报「解不开、请重录」——绝不能用空串凑合，
//! 那会让两台不同机器算出同一个密钥。

use std::process::Command;

/// 注册表里那份安装时就生成、克隆系统时会重新生成的标识。
const KEY: &str = r"HKLM\SOFTWARE\Microsoft\Cryptography";

/// 平台序列号。
pub fn machine_id() -> Option<String> {
    let mut command = Command::new("reg");
    command.args(["query", KEY, "/v", "MachineGuid"]);
    crate::process::quiet(&mut command);
    let out = command.output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse(&String::from_utf8_lossy(&out.stdout))
}

/// 从 `reg query` 的输出里取最后一列。
///
/// 输出形如 `    MachineGuid    REG_SZ    4f1c...`，分隔是制表符与空格混排。
pub fn parse(text: &str) -> Option<String> {
    for line in text.lines() {
        if !line.contains("MachineGuid") {
            continue;
        }
        let id = line.split_whitespace().last()?.trim();
        // `REG_SZ` 单独成列时最后一段就是类型名，那不是 id。
        if id.is_empty() || id == "REG_SZ" {
            continue;
        }
        return Some(id.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn picks_the_guid_out_of_the_reg_output() {
        let text = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Cryptography\r\n    MachineGuid    REG_SZ    4f1c9d20-6a3b-4d1e-9f2a-1b2c3d4e5f60\r\n\r\n";
        assert_eq!(
            parse(text).as_deref(),
            Some("4f1c9d20-6a3b-4d1e-9f2a-1b2c3d4e5f60")
        );
    }

    #[test]
    fn a_query_without_the_value_is_not_an_id() {
        assert!(parse("错误: 系统找不到指定的注册表项或值。").is_none());
    }

    #[test]
    fn a_truncated_line_is_rejected() {
        // 只有类型名没有值：不能把 "REG_SZ" 当设备标识。
        assert!(parse("    MachineGuid    REG_SZ").is_none());
    }
}
