use std::path::{Path, PathBuf};

/// 主题变量只有一份，在仓库根上。前端要被打包进二进制，所以构建时复制进来。
///
/// 复制而不是另存一份：两份 token 一旦漂移，界面上会出现「同一档灰有两个值」
/// 这种查不出来的问题，而门禁只认根目录那份。
fn sync_theme(manifest: &PathBuf) {
    let source = manifest.join("../../theme.css");
    let target = manifest.join("ui/theme.css");
    let bytes = std::fs::read(&source).expect("读不到 theme.css");
    let stale = std::fs::read(&target).map(|old| old != bytes).unwrap_or(true);
    if stale {
        std::fs::write(&target, bytes).expect("写不进 ui/theme.css");
    }
    println!("cargo:rerun-if-changed=../../theme.css");
}

/// 把 `ui/` 下的每个文件登记成构建输入。
///
/// 前端资源是编译时嵌进二进制的，但 rustc 看不见它们——不登记的话，改 CSS 或 JS
/// 时 cargo 认为无事发生、直接跳过链接，跑起来的还是上一次编进去的那份。
/// 表现是「改了界面没反应」，而开发服务器反倒会打印「Rebuilding application」。
/// 只登记目录本身不够：目录的修改时间只在增删文件时变，改内容不变。
fn watch_ui(manifest: &PathBuf) {
    fn visit(dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                visit(&path);
            } else if path.is_file() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    visit(&manifest.join("ui"));
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("没有 CARGO_MANIFEST_DIR"));
    sync_theme(&manifest);
    watch_ui(&manifest);
    tauri_build::build()
}
