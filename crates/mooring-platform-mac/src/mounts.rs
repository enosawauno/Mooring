//! 挂载表：只读内核里那份缓存，不产生 I/O。
//!
//! 必须走 `getfsstat(MNT_NOWAIT)`：`MNT_NOWAIT` 读的是内核维护的缓存，不会等在无响应的
//! 挂载上；不带这个标志时会去问每个文件系统，那正是死挂载上永久阻塞的那个调用。
//!
//! 这张表只回答「在不在」，不回答「通不通」。看得见挂载点与连接是否还活着是两件事，
//! 混起来就成了「卷还在、实际不通」那种假象。

use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;

use mooring_core::MountEntry;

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
        MountEntry {
            mountpoint: PathBuf::from(cstr(&self.f_mntonname)),
            source: cstr(&self.f_mntfromname),
            fs_type: cstr(&self.f_fstypename),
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
    let want = normalize(mountpoint);
    let want: Vec<_> = want.components().collect();
    mounts
        .iter()
        .any(|entry| entry.mountpoint.components().eq(want.iter().copied()))
}

fn normalize(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => match parent.canonicalize() {
            Ok(parent) => parent.join(name),
            // 解不开就按原样比：宁可判「没挂」也不要凭空造一条路径出来。
            Err(_) => path.to_path_buf(),
        },
        // 根目录，或以 `..` 结尾这类没有最后一段的路径。
        _ => path.to_path_buf(),
    }
}
