//! 删除一条挂载：改配置、停掉那条目标、把系统里的卷卸掉。
//!
//! 与状态机动作分开：删除不产生状态迁移，删完这条目标就不存在了。

use std::path::PathBuf;

use mooring_core::platform::timeout::UNMOUNT;
use mooring_core::{Platform, TargetId, UnmountOutcome};

use crate::host_util::lock;

use super::{Host, HostPlatform};

/// 删除之后那条卷还在不在。
///
/// 「目标达成」包含 `AlreadyGone`：命令报 `not currently mounted`、卷本来就没挂，
/// 不能把它说成没卸掉，否则每删一条没挂着的共享都要吓用户一次。
fn removal_warning(outcome: UnmountOutcome) -> Option<&'static str> {
    match outcome {
        UnmountOutcome::Ok | UnmountOutcome::AlreadyGone => None,
        UnmountOutcome::Timeout => Some("timeout"),
        UnmountOutcome::Failed => Some("failed"),
    }
}

impl Host {
    /// 彻底删掉一条目标：配置里那一条、系统里那条挂载，以及这台主机上再没有别的共享时
    /// 存下的密码。
    ///
    /// **只摘这一条，不重建引擎**：其余目标的计时、状态、探测曲线原样留着。换引擎会把
    /// 所有目标重新探一遍、曲线从头开始，删一条却让全表动一遍没有道理。
    /// 卸载失败不撤销删除——删不删由人决定，卷在不在是系统的事实；这里只把
    /// 「卷还没走」如实带回去，不重试、不碰挂载点里的文件。
    pub fn remove(&self, id: &str) -> Result<Option<String>, String> {
        self.remove_with(id, &|mountpoint| {
            HostPlatform::new().unmount(mountpoint, UNMOUNT)
        })
    }

    /// 删除的实际流程。卸载动作从参数进来，测试才能在没有真实挂载的情况下
    /// 验「到底有没有去卸」——这条链路的 bug 就是漏了那一步，不验调用本身等于没锁。
    fn remove_with(
        &self,
        id: &str,
        release: &dyn Fn(&std::path::Path) -> UnmountOutcome,
    ) -> Result<Option<String>, String> {
        let (host, siblings, index, mountpoint) = {
            let live = lock(&self.live);
            let engine = live.engine.as_ref();
            let Some((index, meta)) = live.metas.iter().enumerate().find(|(_, m)| m.id == id) else {
                return Err(format!("列表里没有 {id}"));
            };
            // 同主机还剩几条活的：已经摘掉的残影不算，否则删到最后一条也不会清密码。
            let siblings = live
                .metas
                .iter()
                .enumerate()
                .filter(|(at, m)| {
                    m.host == meta.host && !engine.map_or(false, |e| e.retired(TargetId(*at)))
                })
                .count();
            (meta.host.clone(), siblings, index, PathBuf::from(&meta.mount))
        };
        crate::config_write::remove(&self.config_path, id)?;
        // 只从巡检里摘掉这一条。槽位不压缩：编号就是下标，压缩会让在途结果串到别人身上。
        if let Some(engine) = lock(&self.live).engine.as_ref() {
            engine.retire(TargetId(index));
        }
        let outcome = release(&mountpoint);
        // 这是这台主机上的最后一个共享，密码留着既没用又是个口子。
        // 清不掉也不该让删除失败：配置已经改了，报错会让用户以为没删成。
        if siblings <= 1 {
            let _ = self.forget_password(&host);
        }
        Ok(removal_warning(outcome).map(str::to_string))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use mooring_core::UnmountOutcome;

    use super::Host;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mooring-remove-{}-{name}", std::process::id()));
        cleanup(&dir);
        std::fs::create_dir_all(&dir).expect("建不出临时目录");
        dir
    }

    /// 挂载点放在临时目录里：这里会真调一次 `umount -f`，不能指向任何真实卷。
    fn config_with_mount(dir: &Path, mount: &Path) -> PathBuf {
        // 盘符不在文件系统里：`K:` 不是能 mkdir 的目录。
        if !is_drive(mount) {
            std::fs::create_dir_all(mount).expect("建不出挂载点");
        }
        let path = dir.join("mooring.json");
        // 交给 serde 拼，不手写模板：Windows 路径里的反斜杠在 JSON 里是转义符，
        // 直接塞进 `"{}"` 会写出一份解析不了的文件——目标全丢，后面每条断言都跟着假失败。
        let body = serde_json::json!({
            "targets": [{
                "id": "nas",
                "host": "nas.lan",
                "share": "media",
                "mountpoint": mount.display().to_string(),
                "username": "u",
                "interval": 15,
                "enabled": true,
                "intent": "mounted",
                "auto_mount": false
            }]
        })
        .to_string();
        std::fs::write(&path, body).expect("写不进配置");
        path
    }

    fn host_at(path: PathBuf, dir: &Path) -> Host {
        Host::open(path, dir.to_path_buf())
    }

    /// `K:` 这种两字符写法是盘符，不是目录。
    fn is_drive(path: &Path) -> bool {
        let text = path.to_string_lossy();
        text.len() == 2 && text.ends_with(':')
    }

    /// 该拿什么当挂载点。
    ///
    /// 这一端是目录；Windows 端挂载点就是一个字母。字母不能随手挑：用例会真调一次卸载，
    /// 挑到别人占着的字母就是替用户断一条连接，所以只取没人用的那个。
    fn idle_mountpoint(dir: &Path) -> PathBuf {
        #[cfg(windows)]
        {
            ('K'..='Z')
                .find(|letter| !mooring_platform_win::connect::is_taken(*letter))
                .map(|letter| PathBuf::from(format!("{letter}:")))
                .expect("没有空闲盘符，用例没法在不碰别人连接的前提下验卸载")
        }
        #[cfg(not(windows))]
        {
            dir.join("mount")
        }
    }

    /// SAFETY(测试自建的临时目录：路径由 temp_dir 与进程号拼出，删的只可能是它)
    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_unmount_is_reported_but_a_missing_mount_is_not() {
        // 「卷本来就没挂」和「卸掉了」都是干净结局：前者每删一条未挂载的共享都会落一次，
        // 报成失败就成了狼来了。只有超时与真失败才该告诉用户「卷还在」。
        assert_eq!(super::removal_warning(UnmountOutcome::Ok), None);
        assert_eq!(super::removal_warning(UnmountOutcome::AlreadyGone), None);
        assert_eq!(super::removal_warning(UnmountOutcome::Timeout), Some("timeout"));
        assert_eq!(super::removal_warning(UnmountOutcome::Failed), Some("failed"));
    }

    /// 删除必须真的去卸卷，并且把结果照实带回。
    ///
    /// 卸载动作从参数进来：本机造不出真实挂载，只能验「调用发生、路径对、结果带回」。
    #[test]
    fn removing_a_target_releases_the_mount_and_drops_the_entry() {
        let dir = scratch("release");
        let mount = dir.join("mount");
        let path = config_with_mount(&dir, &mount);
        let host = host_at(path.clone(), &dir);

        let released = std::cell::RefCell::new(Vec::new());
        let warning = host
            .remove_with("nas", &|mountpoint| {
                released.borrow_mut().push(mountpoint.to_path_buf());
                UnmountOutcome::Failed
            })
            .expect("删得掉");

        assert_eq!(released.borrow().len(), 1, "删除必须去卸卷");
        assert_eq!(released.borrow()[0], mount, "卸的该是配置里那个挂载点");
        assert_eq!(warning.as_deref(), Some("failed"), "卸不掉要如实带回");
        let text = std::fs::read_to_string(&path).expect("读不到配置");
        assert!(!text.contains("\"nas\""), "配置里不该再有这条：{text}");
        // 最后一条删完不留降级：配置里是空列表，不是一份坏配置。
        assert!(host.snapshot().degraded.is_none());
        assert!(host.snapshot().targets.is_empty(), "列表里不该再有这条");

        // 删光之后还要能加回一条：空表是界面要接着编辑的状态，不是坏文件。
        host.add_target(crate::config_write::Draft {
            id: "again".into(),
            name: String::new(),
            host: "nas.lan".into(),
            share: "media".into(),
            mountpoint: dir.join("again").display().to_string(),
            username: "u".into(),
            interval_secs: 60,
            auto_mount: false,
        })
        .expect("空表上应当能加回一条");
        host.reload().expect("加回一条后应当能重载");
        assert_eq!(host.snapshot().targets.len(), 1);
        cleanup(&dir);
    }

    #[test]
    fn removing_a_path_that_is_not_mounted_raises_no_warning() {
        let dir = scratch("idle");
        let mount = idle_mountpoint(&dir);
        let path = config_with_mount(&dir, &mount);
        let host = host_at(path, &dir);
        // 真跑一次卸载：临时目录不是挂载、空闲盘符上也没有连接，按「已经不在」算。
        let warning = host.remove("nas").expect("删得掉");
        assert!(warning.is_none(), "没挂着的路径不该报「卷还在」：{warning:?}");
        cleanup(&dir);
    }

    /// 删一条不能惊动别的：剩下的目标编号不错位、探测计数不清零、曲线不断。
    #[test]
    fn removing_one_target_leaves_the_other_running() {
        let dir = scratch("neighbour");
        let first = dir.join("first");
        let second = dir.join("second");
        std::fs::create_dir_all(&first).expect("建不出挂载点");
        std::fs::create_dir_all(&second).expect("建不出挂载点");
        let path = dir.join("mooring.json");
        // 同一处坑：路径进 JSON 必须转义，手写模板在 Windows 上会写出坏文件。
        let body = serde_json::json!({
            "targets": [
                {
                    "id": "a",
                    "host": "nas.lan",
                    "share": "one",
                    "mountpoint": first.display().to_string(),
                    "username": "u",
                    "interval": 3600,
                    "enabled": true,
                    "intent": "mounted",
                    "auto_mount": false
                },
                {
                    "id": "b",
                    "host": "nas.lan",
                    "share": "two",
                    "mountpoint": second.display().to_string(),
                    "username": "u",
                    "interval": 3600,
                    "enabled": true,
                    "intent": "mounted",
                    "auto_mount": false
                }
            ]
        })
        .to_string();
        std::fs::write(&path, body).expect("写不进配置");
        let host = host_at(path, &dir);

        // 等 b 派出过至少一次探针，再记下基线；之后 3600 秒内不会再有新探针。
        let mut before = host.snapshot();
        for _ in 0..100 {
            if before.targets.iter().any(|t| t.id == "b" && t.probes > 0) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            before = host.snapshot();
        }
        let b_before = before
            .targets
            .iter()
            .find(|t| t.id == "b")
            .expect("b 应当在列表里")
            .clone();

        let warning = host
            .remove_with("a", &|_| UnmountOutcome::AlreadyGone)
            .expect("删得掉");
        assert!(warning.is_none());

        let after = host.snapshot();
        assert_eq!(after.targets.len(), 1, "只该少了被删的那条");
        let b_after = &after.targets[0];
        assert_eq!(b_after.id, "b", "剩下的那条不能错位");
        assert_eq!(b_after.probes, b_before.probes, "别的目标的探测计数不该被重置");
        assert!(b_after.series.len() >= b_before.series.len(), "曲线不该被清空");
        cleanup(&dir);
    }

    /// 删光之后磁盘上就是一份空表。启动不该把它当坏配置降级，更不该挡住「再加一条」。
    #[test]
    fn an_empty_config_boots_clean_and_accepts_a_new_target() {
        let dir = scratch("empty");
        let path = dir.join("mooring.json");
        std::fs::write(&path, r#"{"targets":[]}"#).expect("写不进配置");
        let host = host_at(path, &dir);

        let snapshot = host.snapshot();
        assert!(snapshot.targets.is_empty());
        assert!(snapshot.degraded.is_none(), "空表不是坏配置：{:?}", snapshot.degraded);

        host.add_target(crate::config_write::Draft {
            id: "nas".into(),
            name: String::new(),
            host: "nas.lan".into(),
            share: "media".into(),
            mountpoint: dir.join("mount").display().to_string(),
            username: "u".into(),
            interval_secs: 60,
            auto_mount: false,
        })
        .expect("空配置上应当能加第一条");
        host.reload().expect("加完应当能重载");
        assert_eq!(host.snapshot().targets.len(), 1);
        cleanup(&dir);
    }
}
