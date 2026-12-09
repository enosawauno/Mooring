//! 锁屏密码：4 或 6 位数字，只存本机的加盐摘要。
//!
//! 存摘要而不是明文：不是为了抗暴力——四位数只有一万种——是为了打开文件也看不见
//! 用户设的那串数字，它也就不会顺着日志、反馈包裹漏出去。这道锁拦的是「离开座位
//! 被人顺手点开」，**不是本地失陷**：拿到这台机器的人可以直接删掉这个文件。
//!
//! 文件读不懂时按「没设过」处理：宁可有一次不锁，也不要把用户永久关在门外。
//! 这条取舍与凭据文件相反，因为两者的代价不对称——那边丢的是密码，这边丢的是入口。

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// 文件名。放在状态目录里，与凭据、意图、时间线同一层。
const FILE: &str = "screen-lock.json";
const SALT_LEN: usize = 16;

/// 允许的位数。只认 4 与 6。
pub const LENGTHS: [usize; 2] = [4, 6];

/// 一份锁设置：几位、盐、摘要。
pub struct Lock {
    pub length: usize,
    salt: Vec<u8>,
    digest: Vec<u8>,
}

fn path(state_dir: &Path) -> PathBuf {
    state_dir.join(FILE)
}

/// 校验一串输入：只允许 4 或 6 个 ASCII 数字。返回位数。
pub fn check_shape(code: &str) -> Result<usize, String> {
    let chars: Vec<char> = code.chars().collect();
    if !LENGTHS.contains(&chars.len()) {
        return Err(format!("锁屏密码只能是 4 或 6 位，现在是 {} 位", chars.len()));
    }
    if !chars.iter().all(|ch| ch.is_ascii_digit()) {
        return Err("锁屏密码只能由数字组成".to_string());
    }
    Ok(chars.len())
}

fn digest(salt: &[u8], code: &str) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(salt);
    hasher.update(code.as_bytes());
    hasher.finalize().to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while index < bytes.len() {
        let high = (bytes[index] as char).to_digit(16)?;
        let low = (bytes[index + 1] as char).to_digit(16)?;
        out.push((high * 16 + low) as u8);
        index += 2;
    }
    Some(out)
}

/// 读设置；没有文件或文件读不懂时返回 `None`。
pub fn load(state_dir: &Path) -> Option<Lock> {
    let text = std::fs::read_to_string(path(state_dir)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let length = value.get("length")?.as_u64()? as usize;
    if !LENGTHS.contains(&length) {
        return None;
    }
    let salt = unhex(value.get("salt")?.as_str()?)?;
    let digest = unhex(value.get("digest")?.as_str()?)?;
    if salt.len() != SALT_LEN || digest.len() != 32 {
        return None;
    }
    Some(Lock {
        length,
        salt,
        digest,
    })
}

/// 有没有设过锁，设的是几位。`None` 表示没设过。
pub fn length(state_dir: &Path) -> Option<usize> {
    load(state_dir).map(|lock| lock.length)
}

/// 设锁。返回位数，界面据此画格子的数量。
pub fn set(state_dir: &Path, code: &str) -> Result<usize, String> {
    let length = check_shape(code)?;
    let mut salt = vec![0u8; SALT_LEN];
    getrandom::getrandom(&mut salt).map_err(|err| format!("取不到随机数：{err}"))?;
    let digest = digest(&salt, code);
    let text = format!(
        "{{\n  \"length\": {length},\n  \"salt\": \"{}\",\n  \"digest\": \"{}\"\n}}\n",
        hex(&salt),
        hex(&digest)
    );
    std::fs::create_dir_all(state_dir).map_err(|err| format!("建不出状态目录：{err}"))?;
    let file = path(state_dir);
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|err| format!("写不了 {}：{err}", tmp.display()))?;
    std::fs::rename(&tmp, &file).map_err(|err| format!("改名失败：{err}"))?;
    Ok(length)
}

/// 关掉锁屏：删掉摘要文件，下次启动直接进。
///
/// 文件本来就不在也算成功——用户点「关闭」要的是「以后别再问」，
/// 而不是「这个文件必须存在过」。其它失败要报出来：静默失败会让他以为关掉了，
/// 下次启动却还停在锁屏上，那比报一个错更难解释。
pub fn clear(state_dir: &Path) -> Result<(), String> {
    let file = path(state_dir);
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("删不掉 {}：{err}", file.display())),
    }
}

/// 校验。没设过锁一律返回 `false`，由上层决定怎么拦住入口。
pub fn verify(state_dir: &Path, code: &str) -> Result<bool, String> {
    let Some(lock) = load(state_dir) else {
        return Ok(false);
    };
    if check_shape(code).is_err() {
        return Ok(false);
    }
    Ok(digest(&lock.salt, code) == lock.digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mooring-lock-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_four_and_six_digits_are_accepted() {
        assert_eq!(check_shape("1234").unwrap(), 4);
        assert_eq!(check_shape("123456").unwrap(), 6);
        assert!(check_shape("12345").is_err());
        assert!(check_shape("123").is_err());
        assert!(check_shape("12a4").is_err());
    }

    #[test]
    fn a_set_code_verifies_and_a_wrong_one_does_not() {
        let dir = scratch("verify");
        assert_eq!(length(&dir), None);

        assert_eq!(set(&dir, "4821").unwrap(), 4);
        assert_eq!(length(&dir), Some(4));
        assert!(verify(&dir, "4821").unwrap());
        assert!(!verify(&dir, "4822").unwrap());
        // 位数不同也算错，不能因为格式不对就放过去。
        assert!(!verify(&dir, "482100").unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_holds_no_plain_text_code() {
        let dir = scratch("plain");
        set(&dir, "135790").unwrap();
        let text = std::fs::read_to_string(path(&dir)).unwrap();
        assert!(!text.contains("135790"));
        assert!(text.contains("\"length\": 6"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_reads_as_not_set() {
        let dir = scratch("broken");
        std::fs::write(path(&dir), "not json").unwrap();
        assert_eq!(length(&dir), None);
        assert!(!verify(&dir, "1234").unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_removes_the_lock_and_is_safe_to_repeat() {
        let dir = scratch("clear");
        set(&dir, "4821").unwrap();
        assert_eq!(length(&dir), Some(4));

        clear(&dir).unwrap();
        assert_eq!(length(&dir), None);
        // 再关一次不该报错：界面上那个按钮没有「已经关了」这个状态。
        clear(&dir).unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn setting_again_replaces_the_old_code() {
        let dir = scratch("replace");
        set(&dir, "1111").unwrap();
        set(&dir, "222222").unwrap();
        assert_eq!(length(&dir), Some(6));
        assert!(!verify(&dir, "1111").unwrap());
        assert!(verify(&dir, "222222").unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
