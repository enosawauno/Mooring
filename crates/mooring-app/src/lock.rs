//! 锁屏密码：4 或 6 位数字，只存本机的加盐摘要。
//!
//! 存摘要而不是明文：不是为了抗暴力——四位数只有一万种——是为了打开文件也看不见
//! 用户设的那串数字，它也就不会顺着日志、反馈包裹漏出去。这道锁拦的是「离开座位
//! 被人顺手点开」，**不是本地失陷**：拿到这台机器的人可以直接删掉这个文件。
//!
//! 文件读不懂时按「没设过」处理：宁可有一次不锁，也不要把用户永久关在门外。
//! 这条取舍与凭据文件相反，因为两者的代价不对称——那边丢的是密码，这边丢的是入口。
//!
//! 恢复码是第二把钥匙：16 个 Crockford base32 字符（80 bit），设密码时生成一次，
//! 忘记密码时拿它重设。它同样只存摘要，明文只在生成的那一刻出现一次。
//! 字母表与容错照 Helix（HilthonTT/Helix）：去掉 I L O U，输入时把 O 读成 0、
//! I/L 读成 1，大小写与分隔符都不计较——手抄下来的码还能用。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

/// 文件名。放在状态目录里，与凭据、意图、时间线同一层。
const FILE: &str = "screen-lock.json";
const SALT_LEN: usize = 16;

/// 允许的位数。只认 4 与 6。
pub const LENGTHS: [usize; 2] = [4, 6];

/// 恢复码的字母表。Crockford base32：没有 I、L、O、U（抄写时最容易认错的那几个）。
const RECOVERY_ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 16 个字符 = 80 bit。比 Helix 的 25 位短一半：够抗猜，又能在一行里抄完。
const RECOVERY_LEN: usize = 16;
const RECOVERY_GROUP: usize = 4;

/// 一份锁设置：几位、盐、摘要，以及恢复码的盐与摘要。
///
/// 恢复码是 `Option`：这一版之前的文件没有它，读出来就是「这份密码没有恢复码」，
/// 锁照常能解，只是界面上不显示「忘记密码」。
pub struct Lock {
    pub length: usize,
    salt: Vec<u8>,
    digest: Vec<u8>,
    recovery: Option<(Vec<u8>, Vec<u8>)>,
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

/// 这一次运行里锁是否已经解开。
///
/// 密码在磁盘上，但「解开了」只属于这一次运行。主窗口与菜单栏面板是两个独立的
/// 前端上下文，各自启动时都会问一遍锁设置，谁也不看得到对岸已经解过——少了这一层，
/// 在主窗口里输完密码进了界面，点开菜单栏面板还会再问一遍。
///
/// 单向：进程活着的期间只从「锁着」走到「开着」，没有回到锁着的入口。启动密码拦的
/// 是「离开座位被人顺手点开」，解锁之后关掉面板再开，不该重新拦。
pub struct Session {
    open: AtomicBool,
}

impl Session {
    pub fn new() -> Session {
        Session {
            open: AtomicBool::new(false),
        }
    }

    /// 这一次运行里是否已经解开过。界面据此决定启动时还要不要拦人。
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }

    /// 标记为已解开。返回这一次是否真的从「锁着」变成了「开着」——调用方据此决定
    /// 要不要广播，重复报告只会让已经进界面的窗口再重绘一遍。
    pub fn open(&self) -> bool {
        !self.open.swap(true, Ordering::SeqCst)
    }
}

impl Default for Session {
    fn default() -> Session {
        Session::new()
    }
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
    // 恢复码读不懂不算致命：锁还解得开，只是没有「忘记密码」这条路。
    let recovery = value.get("recovery").and_then(|node| {
        let salt = unhex(node.get("salt")?.as_str()?)?;
        let digest = unhex(node.get("digest")?.as_str()?)?;
        (salt.len() == SALT_LEN && digest.len() == 32).then_some((salt, digest))
    });
    Some(Lock {
        length,
        salt,
        digest,
        recovery,
    })
}

/// 有没有设过锁，设的是几位。`None` 表示没设过。
pub fn length(state_dir: &Path) -> Option<usize> {
    load(state_dir).map(|lock| lock.length)
}

/// 这份密码有没有恢复码。旧文件没有，界面上就不显示「忘记密码」。
pub fn has_recovery(state_dir: &Path) -> bool {
    load(state_dir)
        .map(|lock| lock.recovery.is_some())
        .unwrap_or(false)
}

/// 把 16 个字符按四个一组排开：`XXXX-XXXX-XXXX-XXXX`。
fn format_recovery(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + raw.len() / RECOVERY_GROUP);
    for (index, ch) in raw.chars().enumerate() {
        if index > 0 && index % RECOVERY_GROUP == 0 {
            out.push('-');
        }
        out.push(ch);
    }
    out
}

/// 生成一枚恢复码，返回带连字符的展示形式。
fn random_recovery() -> Result<String, String> {
    let mut bytes = vec![0u8; RECOVERY_LEN];
    getrandom::getrandom(&mut bytes).map_err(|err| format!("取不到随机数：{err}"))?;
    // 32 个字符正好整除 256，逐字节取模没有偏。
    let raw: String = bytes
        .iter()
        .map(|byte| RECOVERY_ALPHABET[*byte as usize % RECOVERY_ALPHABET.len()] as char)
        .collect();
    Ok(format_recovery(&raw))
}

/// 把用户输入的恢复码收成 16 个标准字符。
///
/// 抄写会出错，所以这里比输入框宽容：大小写、空格、连字符都不计较，
/// `O` 读成 `0`、`I` 与 `L` 读成 `1`。位数不对或出现字母表外的字符就判无效——
/// 半对半错的码不该被当成「差一点就对」。
pub fn normalize_recovery(input: &str) -> Option<String> {
    let mut out = String::with_capacity(RECOVERY_LEN);
    for raw in input.chars() {
        if raw == '-' || raw.is_whitespace() {
            continue;
        }
        let ch = match raw.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        };
        // 非 ASCII 一律拒掉：`char as u8` 会截断，撞进字母表就成了「悄悄接受」。
        if !ch.is_ascii() || !RECOVERY_ALPHABET.contains(&(ch as u8)) {
            return None;
        }
        out.push(ch);
    }
    (out.len() == RECOVERY_LEN).then_some(out)
}

/// 设锁。返回位数与**一次性**显示的恢复码明文。
///
/// 每次设锁都换一枚新恢复码：改密码之后旧码自动作废，不会留下第二把没人管的钥匙。
pub fn set(state_dir: &Path, code: &str) -> Result<(usize, String), String> {
    let length = check_shape(code)?;
    let mut salt = vec![0u8; SALT_LEN];
    let mut recovery_salt = vec![0u8; SALT_LEN];
    getrandom::getrandom(&mut salt).map_err(|err| format!("取不到随机数：{err}"))?;
    getrandom::getrandom(&mut recovery_salt).map_err(|err| format!("取不到随机数：{err}"))?;

    let recovery = random_recovery()?;
    let canonical = normalize_recovery(&recovery).expect("刚生成的恢复码必然可规范化");
    let code_digest = digest(&salt, code);
    let recovery_digest = digest(&recovery_salt, &canonical);

    let text = format!(
        "{{\n  \"length\": {length},\n  \"salt\": \"{}\",\n  \"digest\": \"{}\",\n  \"recovery\": {{ \"salt\": \"{}\", \"digest\": \"{}\" }}\n}}\n",
        hex(&salt),
        hex(&code_digest),
        hex(&recovery_salt),
        hex(&recovery_digest)
    );
    std::fs::create_dir_all(state_dir).map_err(|err| format!("建不出状态目录：{err}"))?;
    let file = path(state_dir);
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|err| format!("写不了 {}：{err}", tmp.display()))?;
    std::fs::rename(&tmp, &file).map_err(|err| format!("改名失败：{err}"))?;
    Ok((length, recovery))
}

/// 用恢复码重设密码。校验与写入是同一步：中间不留「已经验过、还没改」的窗口，
/// 否则两个请求可以各走一半。
pub fn reset_with_recovery(
    state_dir: &Path,
    input: &str,
    new_code: &str,
) -> Result<(usize, String), String> {
    if !verify_recovery(state_dir, input) {
        return Err("恢复码不对".to_string());
    }
    set(state_dir, new_code)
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

/// 恢复码校验。没设过锁、旧文件没存恢复码、格式不对，一律 `false`。
pub fn verify_recovery(state_dir: &Path, input: &str) -> bool {
    let Some(canonical) = normalize_recovery(input) else {
        return false;
    };
    let Some(lock) = load(state_dir) else {
        return false;
    };
    let Some((salt, expected)) = lock.recovery else {
        return false;
    };
    // 逐字节异或累加：不因为第几位不同就提前返回，比较耗时与内容无关。
    let actual = digest(&salt, &canonical);
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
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

        let (len, _) = set(&dir, "4821").unwrap();
        assert_eq!(len, 4);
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

    #[test]
    fn a_recovery_code_is_sixteen_characters_in_four_groups() {
        let dir = scratch("recovery-shape");
        let (_, recovery) = set(&dir, "4821").unwrap();

        let groups: Vec<&str> = recovery.split('-').collect();
        assert_eq!(groups.len(), 4, "恢复码应分成四组：{recovery}");
        assert!(groups.iter().all(|group| group.len() == 4));
        assert!(recovery
            .chars()
            .filter(|ch| *ch != '-')
            .all(|ch| RECOVERY_ALPHABET.contains(&(ch as u8))));
        assert!(has_recovery(&dir));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recovery_code_survives_lookalike_typing() {
        let dir = scratch("recovery-typing");
        let (_, recovery) = set(&dir, "4821").unwrap();
        assert!(verify_recovery(&dir, &recovery));

        // 手抄回来常常是这个样子：小写、没连字符、多了空格、0 写成 O、1 写成 I。
        let sloppy = recovery
            .to_lowercase()
            .replace('-', " ")
            .replace('0', "o")
            .replace('1', "i");
        assert!(verify_recovery(&dir, &format!("  {sloppy}  ")));

        assert!(!verify_recovery(&dir, &recovery[..10]));
        assert!(!verify_recovery(&dir, ""));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_holds_no_plain_text_recovery_code() {
        let dir = scratch("recovery-plain");
        let (_, recovery) = set(&dir, "135790").unwrap();
        let canonical = normalize_recovery(&recovery).unwrap();
        let text = std::fs::read_to_string(path(&dir)).unwrap();
        // 两种写法都不该出现：带连字符的展示形式，和 16 个字符连在一起的。
        assert!(!text.contains(&recovery));
        assert!(!text.contains(&canonical));
        assert!(text.contains("\"recovery\""));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resetting_needs_the_right_recovery_code() {
        let dir = scratch("recovery-reset");
        let (_, recovery) = set(&dir, "4821").unwrap();

        assert!(reset_with_recovery(&dir, "0000-0000-0000-0000", "123456").is_err());
        // 拒绝之后旧密码与旧恢复码都还在：失败不该把入口弄坏。
        assert!(verify(&dir, "4821").unwrap());
        assert!(verify_recovery(&dir, &recovery));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reset_issues_a_new_recovery_code_and_retires_the_old_one() {
        let dir = scratch("recovery-rotate");
        let (_, first) = set(&dir, "4821").unwrap();

        let (len, second) = reset_with_recovery(&dir, &first, "246810").unwrap();
        assert_eq!(len, 6);
        assert!(verify(&dir, "246810").unwrap());
        assert!(!verify(&dir, "4821").unwrap());
        // 旧码用完即废：被重设过一次的那串不该还能再开门。
        assert!(!verify_recovery(&dir, &first));
        assert!(verify_recovery(&dir, &second));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_file_without_a_recovery_section_still_unlocks() {
        let dir = scratch("recovery-legacy");
        let salt = hex(&vec![7u8; SALT_LEN]);
        let digest = hex(&digest(&vec![7u8; SALT_LEN], "4821"));
        std::fs::write(
            path(&dir),
            format!("{{\n  \"length\": 4,\n  \"salt\": \"{salt}\",\n  \"digest\": \"{digest}\"\n}}\n"),
        )
        .unwrap();

        assert!(verify(&dir, "4821").unwrap());
        assert!(!has_recovery(&dir));
        assert!(!verify_recovery(&dir, "0000-0000-0000-0000"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

// 「一次运行只解一次」必须被外部测试文件锁住，不能只留内联用例。
#[cfg(test)]
#[path = "lock_tests.rs"]
mod session_tests;
