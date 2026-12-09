use std::path::PathBuf;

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

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("没有 CARGO_MANIFEST_DIR"));
    sync_theme(&manifest);
    tauri_build::build()
}
