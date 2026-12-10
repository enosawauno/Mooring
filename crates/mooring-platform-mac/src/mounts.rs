//! 挂载表：只读内核里那份缓存，不产生 I/O。
//!
//! 必须走 `getfsstat(MNT_NOWAIT)`：`MNT_NOWAIT` 读的是内核维护的缓存，不会等在无响应的
//! 挂载上；不带这个标志时会去问每个文件系统，那正是死挂载上永久阻塞的那个调用。
//!
//! 这张表只回答「在不在」，不回答「通不通」。看得见挂载点与连接是否还活着是两件事，
//! 混起来就成了「卷还在、实际不通」那种假象。

use std::path::{Path, PathBuf};

use mooring_core::MountEntry;
// 容量只在 `StatFs::to_entry` 里算，那个 impl 是 darwin 专属；另一端不该留着这个导入。
#[cfg(target_os = "macos")]
use mooring_core::Capacity;

/// macOS 的 `MNT_NOWAIT`：读缓存，不触发同步。
#[cfg(target_os = "macos")]
const MNT_NOWAIT: std::os::raw::c_int = 2;

/// `struct statfs`（64 位 inode 版）的布局。
///
/// 手写而不是引 `libc`：这条路径只用到两个函数，为一个结构体加一个运行时依赖不划算。
/// 代价是布局必须与系统头文件逐字段对齐，所以下面用编译期断言锁住总大小——
/// 一旦系统改了布局，宁可编译失败，也不要按错位的偏移去读路径。
#[cfg(target_os = "macos")]
#[repr(C)]
struct StatFs {
    f_bsize: u32,
    f_iosize: i32,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_files: u64,
    f_ffree: u64,
    f_fsid: [i32; 2],
    f_owner: u32,
    f_type: u32,
    f_flags: u32,
    f_fssubtype: u32,
    f_fstypename: [u8; 16],
    f_mntonname: [u8; 1024],
    f_mntfromname: [u8; 1024],
    f_reserved: [u32; 8],
}

#[cfg(target_os = "macos")]
const _: () = assert!(std::mem::size_of::<StatFs>() == 2168);

#[cfg(target_os = "macos")]
impl StatFs {
    fn zeroed() -> Self {
        // 全零是合法的初始值：结构体没有指针字段，内核会整块写回。
        unsafe { std::mem::zeroed() }
    }

    fn to_entry(&self) -> MountEntry {
        // 块数乘以块大小就是字节数。取 `f_bavail` 而不是 `f_bfree`：后者含着 root 预留，
        // 报给用户的可用量会比实际能用到的多。
        let block = u64::from(self.f_bsize);
        let total = self.f_blocks.saturating_mul(block);
        let free = self.f_bavail.saturating_mul(block).min(total);
        MountEntry {
            mountpoint: PathBuf::from(cstr(&self.f_mntonname)),
            source: cstr(&self.f_mntfromname),
            fs_type: cstr(&self.f_fstypename),
            // 块大小为 0 时算不出字节数，宁可报「没有」也不要报一个 0。
            capacity: (total > 0).then_some(Capacity { total, free }),
        }
    }
}

#[cfg(target_os = "macos")]
extern "C" {
    fn getfsstat(
        buf: *mut StatFs,
        bufsize: std::os::raw::c_int,
        flags: std::os::raw::c_int,
    ) -> std::os::raw::c_int;
}

/// 读整张挂载表。读不到返回 `None`。
///
/// `None` 与「空表」必须分开：读不到时返回空表，调用方会以为「全都掉了」，
/// 接着发起一轮重挂，而重挂的目标可能好好挂着。
pub fn read() -> Option<Vec<MountEntry>> {
    #[cfg(target_os = "macos")]
    {
        read_macos()
    }
    #[cfg(not(target_os = "macos"))]
    {
        // 非 macOS 上这条路径没有实现。返回 `None` 而不是空表：没读出来就是没读出来。
        None
    }
}

#[cfg(target_os = "macos")]
fn read_macos() -> Option<Vec<MountEntry>> {
    // 两次调用：先问条数，再取内容。两次之间挂载可能增减，所以缓冲区留余量；
    // 万一还是被填满，说明又新增了，重来一遍——宁可多读一次，也不要交出半张表。
    for _ in 0..3 {
        let count = unsafe { getfsstat(std::ptr::null_mut(), 0, MNT_NOWAIT) };
        if count < 0 {
            return None;
        }
        let want = count as usize + 16;
        let mut buf: Vec<StatFs> = (0..want).map(|_| StatFs::zeroed()).collect();
        let bytes = (buf.len() * std::mem::size_of::<StatFs>()) as std::os::raw::c_int;
        let got = unsafe { getfsstat(buf.as_mut_ptr(), bytes, MNT_NOWAIT) };
        if got < 0 {
            return None;
        }
        let got = got as usize;
        if got < buf.len() {
            buf.truncate(got);
            return Some(buf.iter().map(StatFs::to_entry).collect());
        }
    }
    None
}

/// 按 NUL 截断的定长字符数组。
///
/// 字段可能没有结尾 NUL（名字占满整个数组时），此时整段都是内容；用 `from_utf8_lossy`
/// 是因为内核不保证这一段是合法 UTF-8，而丢一行挂载比丢掉整张表更不值得。
///
/// 导出是为了让「没有结尾 NUL」这种只有系统头文件才知道的边界能被直接测到——
/// 它一旦出错，表现出来是挂载路径后面拖一串垃圾，而不是一个明显的失败。
pub fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// 表里有没有这个挂载点。
///
/// 比较前把查询路径的**父目录**解成真实路径再接上最后一段：内核报的是真实路径
/// （`/private/var/…`），而配置里常写 `/var/…`，两者指的是同一个位置。不解整条路径，
/// 是因为解整条要 `stat` 挂载点本身——那正是死挂载上会卡在不可中断睡眠里的调用。
/// 父目录是普通目录，解它只碰本地元数据。
pub fn mount_present(mounts: &[MountEntry], mountpoint: &Path) -> bool {
    // 规则住在核心层：调度器判「还在不在」用的是同一条，两份实现必然分叉——这一处已经
    // 分叉过一次，代价是挂着的卷被判成没挂，然后去挂一个已经挂着的挂载点。
    mooring_core::platform::mount_present(mounts, mountpoint)
}

/// 从 `//user@host/share` 里拆出主机与共享名，共享名按 URL 规则解码。
///
/// smbfs 的来源串由内核给，用户的账号名在 `@` 前面；没有账号时也允许。
/// 共享名里的空格会被写成 `%20`，不解码就没法和配置里的「SN 640」比。
pub fn smb_source(source: &str) -> Option<(String, String)> {
    let rest = source.strip_prefix("//")?;
    let (authority, share) = rest.split_once('/')?;
    let host = authority.rsplit('@').next().unwrap_or(authority);
    if host.is_empty() || share.is_empty() {
        return None;
    }
    Some((host.to_string(), percent_decode(share)))
}

/// 同一共享是否已经挂在**别的**路径上。
///
/// macOS 对同一个 SMB 共享只保留一条挂载：已经挂在 A 时，要求挂到 B 的调用会复用 A
/// 并返回成功。所以挂载前必须先看这一条，否则程序会以为挂上了，而配置路径一直是空的。
pub fn other_mount_in(
    entries: &[MountEntry],
    host: &str,
    share: &str,
    mountpoint: &Path,
) -> Option<PathBuf> {
    entries.iter().find_map(|entry| {
        if entry.fs_type != "smbfs" {
            return None;
        }
        let (entry_host, entry_share) = smb_source(&entry.source)?;
        if !entry_host.eq_ignore_ascii_case(host) || !entry_share.eq_ignore_ascii_case(share) {
            return None;
        }
        // 已经是配置路径本身就不算「别处」。
        if mooring_core::platform::mount_present(std::slice::from_ref(entry), mountpoint) {
            return None;
        }
        Some(entry.mountpoint.clone())
    })
}

/// 读当前挂载表，找同一共享的异处挂载。
pub fn other_mount(host: &str, share: &str, mountpoint: &Path) -> Option<PathBuf> {
    other_mount_in(&read()?, host, share, mountpoint)
}

pub(crate) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn entry(source: &str, mountpoint: &str) -> MountEntry {
        MountEntry {
            mountpoint: PathBuf::from(mountpoint),
            source: source.to_string(),
            fs_type: "smbfs".to_string(),
            capacity: None,
        }
    }

    /// 块数 × 块大小才是字节；块大小为 0 时算不出数，报「没有」而不是 0。
    #[test]
    fn capacity_comes_from_blocks_times_block_size() {
        let mut fs = StatFs::zeroed();
        fs.f_bsize = 4096;
        fs.f_blocks = 100;
        fs.f_bavail = 25;
        assert_eq!(
            fs.to_entry().capacity,
            Some(Capacity {
                total: 409_600,
                free: 102_400
            })
        );

        let blank = StatFs::zeroed();
        assert_eq!(blank.to_entry().capacity, None);
    }

    #[test]
    fn smb_source_decodes_share_name() {
        let (host, share) = smb_source("//someone@192.0.2.9/SN%20640").unwrap();
        assert_eq!(host, "192.0.2.9");
        assert_eq!(share, "SN 640");
    }

    #[test]
    fn smb_source_without_user_still_parses() {
        let (host, share) = smb_source("//nas.lan/media").unwrap();
        assert_eq!(host, "nas.lan");
        assert_eq!(share, "media");
    }

    #[test]
    fn finds_same_share_elsewhere() {
        let entries = vec![entry("//someone@192.0.2.9/SN%20640", "/Users/me/mountmate/WindowsShare")];
        let found = other_mount_in(
            &entries,
            "192.0.2.9",
            "SN 640",
            Path::new("/Users/me/mountmate/SN 640"),
        );
        assert_eq!(found, Some(PathBuf::from("/Users/me/mountmate/WindowsShare")));
    }

    #[test]
    fn ignores_other_shares_and_same_path() {
        let entries = vec![
            entry("//someone@192.0.2.9/TestRange", "/Users/me/mountmate/TestRange"),
            entry("//someone@192.0.2.9/SN%20640", "/Users/me/mountmate/SN 640"),
        ];
        assert_eq!(
            other_mount_in(&entries, "192.0.2.9", "SN 640", Path::new("/Users/me/mountmate/SN 640")),
            None
        );
    }
}
