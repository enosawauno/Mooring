//! 带凭据的挂载，走 NetFS 而不是 `mount_smbfs`。
//!
//! `mount_smbfs` 只能通过 `//user:password@host/share` 收密码，那等于把密码写进 argv，
//! `ps` 和进程审计日志里都看得见。NetFS 的入参是内存里的字符串，不经过命令行。
//!
//! **这个调用会一直等**：服务器不回话时 `NetFSMountURLSync` 不返回，而它没法从外面打断。
//! 所以它只应该在可被 kill 的辅助进程里跑——`mooring-app --smb-mount-helper` 就是那个进程。

use std::ffi::c_void;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFStringRef = *const c_void;
type CFURLRef = *const c_void;

/// UTF-8 的编码常量（`CFStringEncodings` 里 kCFStringEncodingUTF8 的值）。
const UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        external: u8,
    ) -> CFStringRef;
    fn CFURLCreateWithString(
        alloc: CFAllocatorRef,
        string: CFStringRef,
        base: CFURLRef,
    ) -> CFURLRef;
    fn CFURLCreateFromFileSystemRepresentation(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        len: isize,
        is_directory: u8,
    ) -> CFURLRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFDictionaryCreateMutable(
        allocator: CFAllocatorRef,
        capacity: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFDictionarySetValue(dict: CFTypeRef, key: *const c_void, value: *const c_void);
    static kCFBooleanTrue: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
}

#[link(name = "NetFS", kind = "framework")]
extern "C" {
    /// 返回 0 表示挂上了，否则是一个 errno 之类的错误码。
    fn NetFSMountURLSync(
        url: CFURLRef,
        mountpath: CFURLRef,
        user: CFStringRef,
        passwd: CFStringRef,
        open_options: CFTypeRef,
        mount_options: CFTypeRef,
        mountpoints: *mut CFTypeRef,
    ) -> i32;
}

/// 一次挂载的结果。错误码原样带出去，交给上层分类。
#[derive(Debug, PartialEq, Eq)]
pub enum Mounted {
    Ok,
    /// 服务器明确拒绝了这个账号或密码。
    AuthRejected,
    Failed(i32),
}

/// 用给定的凭据把共享挂到 `mountpoint`。
///
/// `url` 形如 `smb://host/share`：**不带用户名密码**，凭据单独传。
pub fn mount_with_credentials(url: &str, mountpoint: &Path, user: &str, password: &str) -> Mounted {
    let code = call_netfs(url, mountpoint, user, password, true);

    // 有的服务器（实测飞牛）不接受 `MountAtMountDir`，回 1/EPERM，而访达用默认方式能挂。
    // 退一步：把父目录交给 NetFS 且不带这个选项，它会把共享挂到 `<父目录>/<共享名>`；
    // 只有这个落点正好等于配置路径时才试，避免挂到别处。
    if code == 1 {
        if let Some(share) = share_of(url) {
            let same_name = mountpoint
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .as_deref()
                == Some(share.as_str());
            if same_name {
                if let Some(parent) = mountpoint.parent() {
                    let retry = call_netfs(url, parent, user, password, false);
                    if retry == 0 {
                        return Mounted::Ok;
                    }
                    eprintln!("NetFS 回退到父目录挂载也失败：{retry}");
                }
            }
        }
    }

    if code != 0 {
        // 只记错误码，不碰账号密码。认证被拒到底是不是密码问题，靠这个码区分：
        // 1/13 也可能是共享权限，80 才是明确的认证失败。
        eprintln!("NetFS 挂载返回 {code}");
    }
    classify(code)
}

/// 调一次 NetFS。`at_dir` 为真时要求挂到 `mountpoint` 本身，否则挂到它下面。
fn call_netfs(
    url: &str,
    mountpoint: &Path,
    user: &str,
    password: &str,
    at_dir: bool,
) -> i32 {
    let Some(cf_url_text) = cfstring(url) else {
        return -1;
    };
    let cf_url = unsafe { CFURLCreateWithString(std::ptr::null(), cf_url_text, std::ptr::null()) };
    let cf_user = cfstring(user);
    let cf_pass = cfstring(password);
    let cf_path = url_of_path(mountpoint);
    let open_options = no_ui_options();
    let mount_options = if at_dir {
        mount_at_mount_dir_options()
    } else {
        std::ptr::null()
    };

    let code = match (nonzero(cf_url), cf_user, cf_pass, cf_path) {
        (Some(target), Some(name), Some(secret), Some(path)) => unsafe {
            NetFSMountURLSync(
                target,
                path,
                name,
                secret,
                open_options,
                mount_options,
                std::ptr::null_mut(),
            )
        },
        _ => -1,
    };

    if !open_options.is_null() {
        unsafe { CFRelease(open_options) };
    }
    if !mount_options.is_null() {
        unsafe { CFRelease(mount_options) };
    }
    unsafe { CFRelease(cf_url_text) };
    if !cf_url.is_null() {
        unsafe { CFRelease(cf_url) };
    }
    for optional in [cf_user, cf_pass, cf_path] {
        if let Some(cf) = optional {
            unsafe { CFRelease(cf) };
        }
    }

    code
}

/// 从 `smb://host/share` 取共享名并解码。
fn share_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("smb://")?;
    let (_, share) = rest.split_once('/')?;
    if share.is_empty() {
        return None;
    }
    Some(crate::mounts::percent_decode(share))
}

/// NetFS 的错误码里只有这几种算「凭据不对」，其余是网络与配置问题。
pub fn classify(code: i32) -> Mounted {
    match code {
        0 => Mounted::Ok,
        // EACCES / EPERM / EAUTH：服务器拒了这个账号。
        1 | 13 | 80 => Mounted::AuthRejected,
        other => Mounted::Failed(other),
    }
}

/// `{"MountAtMountDir": true}`。NetFS 默认把共享挂到指定路径之下，加这个才挂到路径本身。
fn mount_at_mount_dir_options() -> CFTypeRef {
    let Some(key) = cfstring("MountAtMountDir") else {
        return std::ptr::null();
    };
    let value = unsafe { kCFBooleanTrue };
    let dict = unsafe {
        CFDictionaryCreateMutable(
            std::ptr::null(),
            1,
            &kCFTypeDictionaryKeyCallBacks as *const u8 as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const u8 as *const c_void,
        )
    };
    if !dict.is_null() {
        unsafe { CFDictionarySetValue(dict, key, value) };
    }
    unsafe { CFRelease(key) };
    dict
}

/// 禁止交互。
///
/// 凭据不对、或者服务器要一句额外确认时，NetFS 会去等一个对话框；调用方是
/// 没有界面的子进程，等不到任何人来点，于是永远挂着——实测带凭据的挂载全部
/// 在时限内不返回，把密码故意写错也一样。加上这一档，同样的调用会直接回错误码。
fn no_ui_options() -> CFTypeRef {
    let Some(key) = cfstring("NoUI") else {
        return std::ptr::null();
    };
    let dict = unsafe {
        CFDictionaryCreateMutable(
            std::ptr::null(),
            1,
            &kCFTypeDictionaryKeyCallBacks as *const u8 as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const u8 as *const c_void,
        )
    };
    if !dict.is_null() {
        unsafe { CFDictionarySetValue(dict, key, unsafe { kCFBooleanTrue }) };
    }
    unsafe { CFRelease(key) };
    dict
}

fn nonzero(ptr: *const c_void) -> Option<*const c_void> {
    if ptr.is_null() {
        None
    } else {
        Some(ptr)
    }
}

fn cfstring(text: &str) -> Option<CFStringRef> {
    let bytes = text.as_bytes();
    let cf = unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            UTF8,
            0,
        )
    };
    nonzero(cf)
}

fn url_of_path(path: &Path) -> Option<CFURLRef> {
    let bytes = path.as_os_str().as_bytes();
    let cf = unsafe {
        CFURLCreateFromFileSystemRepresentation(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            1,
        )
    };
    nonzero(cf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_is_zero() {
        assert_eq!(classify(0), Mounted::Ok);
    }

    #[test]
    fn permission_errors_count_as_rejected_credentials() {
        // 服务器拒账号时 NetFS 报的就是这几个；判成「网络问题」会一直重试，把账号锁掉。
        for code in [1, 13, 80] {
            assert_eq!(classify(code), Mounted::AuthRejected, "code {code}");
        }
    }

    #[test]
    fn other_errors_stay_other() {
        assert_eq!(classify(2), Mounted::Failed(2));
        assert_eq!(classify(60), Mounted::Failed(60));
    }
}
