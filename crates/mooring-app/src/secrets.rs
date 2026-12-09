//! 凭据：本机加密文件，按主机存。
//!
//! 文件是 `magic + salt + nonce + 密文`，密钥由**这台机器的标识**派生。
//! 换机器、重装系统就解不开——这是刻意的：解不开要说出来，不能让上层当成"没录过"，
//! 否则用户会以为密码丢了，其实只是换了台机器。
//!
//! 这里只负责存与取。什么时候读、读到之后怎么用，由挂载路径决定：启动路径不碰这个文件。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// 文件头。既做格式识别，也做 AEAD 的附加数据：换掉头就解不开。
const MAGIC: &[u8; 8] = b"MOORSEC1";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
/// 派生密钥时用的标签。将来换算法要换标签，免得新旧文件互相解成乱码。
const INFO: &[u8] = b"mooring-credentials-v1";

/// 一条凭据。按主机存，不按共享：同一台服务器换共享不该重录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Secret {
    pub user: String,
    pub password: String,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct Plain {
    v: u32,
    entries: BTreeMap<String, Entry>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct Entry {
    user: String,
    password: String,
}

/// 一个位置的凭据集合。
pub struct Vault {
    path: PathBuf,
    machine: String,
}

impl Vault {
    /// 打开状态目录里的凭据文件。不读盘、不报错：真正的失败要等到取用那一刻。
    pub fn open(state_dir: &Path, machine: Option<String>) -> Result<Vault, String> {
        let machine = match machine {
            Some(id) => id,
            None => machine_id().ok_or_else(|| {
                "取不到这台机器的标识，凭据没法加密保存".to_string()
            })?,
        };
        Ok(Vault {
            path: state_dir.join("credentials.bin"),
            machine,
        })
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    fn with_machine(state_dir: &Path, machine: &str) -> Vault {
        Vault {
            path: state_dir.join("credentials.bin"),
            machine: machine.to_string(),
        }
    }

    /// 取某台服务器的凭据。没录过返回 `Ok(None)`；文件在但解不开返回 `Err`。
    ///
    /// 这两种必须分开：把解不开当成没录过，用户重录一次就等于把其它服务器的密码一起抹了。
    pub fn get(&self, host: &str) -> Result<Option<Secret>, String> {
        let plain = self.load()?;
        Ok(plain.entries.get(&key_of(host)).map(|entry| Secret {
            user: entry.user.clone(),
            password: entry.password.clone(),
        }))
    }

    /// 记一条。同一台服务器重复录入就是覆盖。
    pub fn put(&self, host: &str, user: &str, password: &str) -> Result<(), String> {
        let mut plain = self.load()?;
        plain.v = 1;
        plain.entries.insert(
            key_of(host),
            Entry {
                user: user.trim().to_string(),
                password: password.to_string(),
            },
        );
        self.store(&plain)
    }

    /// 删掉某台服务器的凭据。没有也算成功。
    pub fn remove(&self, host: &str) -> Result<(), String> {
        let mut plain = self.load()?;
        if plain.entries.remove(&key_of(host)).is_none() {
            return Ok(());
        }
        self.store(&plain)
    }

    /// 存过密码的主机。界面用它决定每一行显示「密码已存」还是「未存密码」。
    pub fn hosts(&self) -> Result<Vec<String>, String> {
        Ok(self.load()?.entries.keys().cloned().collect())
    }

    fn load(&self) -> Result<Plain, String> {
        let raw = match std::fs::read(&self.path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Plain::default()),
            Err(err) => return Err(format!("读不到 {}：{err}", self.path.display())),
        };
        if raw.len() < MAGIC.len() + SALT_LEN + NONCE_LEN {
            return Err("凭据文件不完整，可能被截断".to_string());
        }
        if &raw[..MAGIC.len()] != MAGIC {
            return Err("凭据文件不是本程序写的（文件头对不上）".to_string());
        }

        let mut at = MAGIC.len();
        let salt = &raw[at..at + SALT_LEN];
        at += SALT_LEN;
        let nonce = &raw[at..at + NONCE_LEN];
        at += NONCE_LEN;
        let body = &raw[at..];

        let key = derive(salt, &self.machine);
        let cipher = ChaCha20Poly1305::new(key.as_ref().into());
        let opened = cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: body,
                    aad: MAGIC,
                },
            )
            .map_err(|_| {
                "凭据解不开：多半是换了机器或重装过系统，请重新输入密码".to_string()
            })?;

        serde_json::from_slice::<Plain>(&opened).map_err(|err| format!("凭据内容读不懂：{err}"))
    }

    fn store(&self, plain: &Plain) -> Result<(), String> {
        let body = serde_json::to_vec(plain).map_err(|err| format!("凭据序列化失败：{err}"))?;

        let mut salt = [0u8; SALT_LEN];
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::getrandom(&mut salt)
            .map_err(|err| format!("取不到随机数：{err}"))?;
        getrandom::getrandom(&mut nonce)
            .map_err(|err| format!("取不到随机数：{err}"))?;

        let key = derive(&salt, &self.machine);
        let cipher = ChaCha20Poly1305::new(key.as_ref().into());
        let sealed = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &body,
                    aad: MAGIC,
                },
            )
            .map_err(|_| "加密失败".to_string())?;

        let mut out = Vec::with_capacity(MAGIC.len() + SALT_LEN + NONCE_LEN + sealed.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&salt);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);

        // 先写临时文件再改名：写到一半被打断时留下的是完整旧文件，不是半个新文件。
        let tmp = self.path.with_extension("bin.tmp");
        write_private(&tmp, &out)?;
        std::fs::rename(&tmp, &self.path).map_err(|err| format!("改名失败：{err}"))
    }
}

/// 主机名归一：只折叠大小写与首尾空白，不解析别名。
fn key_of(host: &str) -> String {
    host.trim().to_ascii_lowercase()
}

fn derive(salt: &[u8], machine: &str) -> [u8; 32] {
    let hk = hkdf::Hkdf::<Sha256>::new(Some(salt), machine.as_bytes());
    let mut key = [0u8; 32];
    hk.expand(INFO, &mut key)
        .expect("32 字节的密钥长度永远合法");
    key
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|err| format!("写不了 {}：{err}", path.display()))?;
    file.write_all(bytes)
        .map_err(|err| format!("写不了 {}：{err}", path.display()))?;
    // 目标文件已存在时 mode 不生效，显式再设一次。
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|err| format!("写不了 {}：{err}", path.display()))
}

#[cfg(target_os = "macos")]
fn machine_id() -> Option<String> {
    mooring_platform_mac::identity::machine_id()
}

#[cfg(windows)]
fn machine_id() -> Option<String> {
    mooring_platform_win::identity::machine_id()
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore]
    fn probe_smb_with_stored_password() {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let dir = std::env::var("MOORING_TEST_VAULT").expect("需要 MOORING_TEST_VAULT");
        let host = std::env::var("MOORING_TEST_HOST").expect("需要 MOORING_TEST_HOST");
        let vault = Vault::open(std::path::Path::new(&dir), None).expect("打开凭据");
        let secret = vault.get(&host).expect("读取").expect("有凭据");

        let script = format!(
            "set timeout 12\nset pw [gets stdin]\nlog_user 1\nspawn /usr/bin/smbutil view //{}@{}\nexpect {{\n  \"Password:\" {{ send \"$pw\\r\"; exp_continue }}\n  eof\n}}\n",
            secret.user, host
        );
        let mut child = Command::new("/usr/bin/expect")
            .arg("-c")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("起 expect");
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(format!("{}\n", secret.password).as_bytes())
            .expect("喂密码");
        let out = child.wait_with_output().expect("等 expect");
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        for line in text.lines() {
            let line = line.trim();
            if line.contains("Password") || line.contains("Share") || line.to_ascii_lowercase().contains("authentication") {
                eprintln!("probe line: {line}");
            }
        }
        let verdict = if text.contains("Share") {
            "shares-listed"
        } else if text.to_ascii_lowercase().contains("authentication") {
            "auth-rejected"
        } else {
            "unknown"
        };
        eprintln!("probe verdict: {verdict}");
    }

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mooring-vault-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        dir
    }

    #[test]
    fn a_recorded_secret_comes_back() {
        let dir = scratch("roundtrip");
        let vault = Vault::with_machine(&dir, "machine-a");
        vault.put("nas.lan", "someone", "hunter2").expect("应当写得进去");

        let got = vault.get("nas.lan").expect("应当读得出来").expect("应当有");
        assert_eq!(got.user, "someone");
        assert_eq!(got.password, "hunter2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_holds_no_plaintext() {
        // 这条是这个模块存在的理由：磁盘上不该出现密码原文。
        let dir = scratch("plaintext");
        let vault = Vault::with_machine(&dir, "machine-a");
        vault.put("nas.lan", "someone", "hunter2").expect("写得进去");

        let raw = std::fs::read(vault.path()).expect("读得到");
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("hunter2"), "文件里出现了明文密码");
        assert!(!text.contains("nas.lan"), "文件里出现了主机名");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn another_machine_cannot_open_it() {
        let dir = scratch("othermachine");
        Vault::with_machine(&dir, "machine-a")
            .put("nas.lan", "someone", "hunter2")
            .expect("写得进去");

        // 换台机器：必须报错，不能当成"没录过"——那会让上层直接去重录，把其它条目冲掉。
        let other = Vault::with_machine(&dir, "machine-b");
        let err = other.get("nas.lan").expect_err("应当解不开");
        assert!(err.contains("解不开"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tampered_byte_is_noticed() {
        let dir = scratch("tamper");
        let vault = Vault::with_machine(&dir, "machine-a");
        vault.put("nas.lan", "someone", "hunter2").expect("写得进去");

        let mut raw = std::fs::read(vault.path()).expect("读得到");
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        std::fs::write(vault.path(), &raw).expect("写得回去");

        assert!(vault.get("nas.lan").is_err(), "改了一个字节还解得开，说明没有完整性校验");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_is_simply_empty() {
        let dir = scratch("missing");
        let vault = Vault::with_machine(&dir, "machine-a");
        assert!(vault.get("nas.lan").expect("不该报错").is_none());
        assert!(vault.hosts().expect("读得到").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hosts_are_matched_without_case() {
        // 配置里写 NAS.LAN、探针里报 nas.lan，是同一台机器。
        let dir = scratch("case");
        let vault = Vault::with_machine(&dir, "machine-a");
        vault.put("NAS.LAN", "someone", "hunter2").expect("写得进去");
        assert!(vault.get(" nas.lan ").expect("读得到").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_record_does_not_clobber_another() {
        let dir = scratch("multi");
        let vault = Vault::with_machine(&dir, "machine-a");
        vault.put("nas.lan", "a", "1").expect("写得进去");
        vault.put("other.lan", "b", "2").expect("写得进去");
        assert_eq!(vault.get("nas.lan").expect("读得到").unwrap().user, "a");
        assert_eq!(vault.get("other.lan").expect("读得到").unwrap().user, "b");

        vault.remove("nas.lan").expect("删得掉");
        assert!(vault.get("nas.lan").expect("读得到").is_none());
        assert!(vault.get("other.lan").expect("读得到").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        let vault = Vault::with_machine(&dir, "machine-a");
        vault.put("nas.lan", "someone", "hunter2").expect("写得进去");

        let mode = std::fs::metadata(vault.path()).expect("读得到元信息").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "权限是 {:o}", mode & 0o777);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
