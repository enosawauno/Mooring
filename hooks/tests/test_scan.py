"""依赖扫描类门禁的用例：startup-keychain / hygiene / size / ui-tokens / retired。

它们各自读不同的规则表并扫文件树，夹具在这里按需拼装。
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path

import dev_gate as dg
from _support import ROOT, expect_code, expect_hit, mg, put


def _startup_fixture(base: Path, files: dict, allow: str = "") -> Path:
    for name in ("startup-keychain-entry.tsv", "startup-keychain-api.tsv"):
        target = base / "hooks/lib" / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / "hooks/lib" / name, target)
    put(base, "hooks/lib/startup-keychain-allow.tsv",
        "# 白名单\n" + allow if allow else "# 白名单\n")
    for rel, body in files.items():
        put(base, rel, body)
    return base


def run_startup_keychain(work: Path) -> None:
    print("\n== startup-keychain")

    direct = _startup_fixture(work / "sk-direct", {
        "crates/app/src/main.rs": "fn main() {\n    unsafe { SecItemCopyMatching(ptr, out); }\n}\n",
    })
    out = expect_code("入口直接读凭据即失败", 1, mg.gate_startup_keychain, direct, "all", [])
    expect_hit("命中位置报到行", r"main\.rs:2", out)

    hop = _startup_fixture(work / "sk-hop", {
        "crates/app/src/main.rs": "fn main() {\n    app::init();\n}\n",
        "crates/app/src/app.rs": "pub fn init() {\n    let _ = store::load_secret();\n}\n",
        "crates/app/src/store.rs": "pub fn load_secret() -> String {\n    CredentialStore::get(7)\n}\n",
    })
    out = expect_code("入口两跳之后读到凭据也失败", 1, mg.gate_startup_keychain, hop, "all", [])
    expect_hit("报告里给出调用链", r"main\.rs:1 → app\.rs:1 → store\.rs:1", out)

    unreachable = _startup_fixture(work / "sk-unreach", {
        "crates/app/src/main.rs": "fn main() {\n    let _ = 1;\n}\n",
        "crates/app/src/mount.rs": "pub fn mount() {\n    unsafe { SecItemCopyMatching(ptr, out); }\n}\n",
    })
    expect_code("挂载流程里读凭据不算违规", 0, mg.gate_startup_keychain, unreachable, "all", [])

    allowed = _startup_fixture(work / "sk-allow", {
        "crates/app/src/main.rs": "fn main() {\n    app::init();\n}\n",
        "crates/app/src/app.rs": "pub fn init() {\n    let _ = store::load_secret();\n}\n",
        "crates/app/src/store.rs": "pub fn load_secret() -> String {\n    CredentialStore::get(7)\n}\n",
    }, allow="crates/app/src/store.rs\tload_secret\tsk-wrap-get\t挂在用户点开共享之后才读\n")
    expect_code("白名单按路径与函数精确放行", 0, mg.gate_startup_keychain, allowed, "all", [])

    short_reason = _startup_fixture(work / "sk-allow-short", {
        "crates/app/src/main.rs": "fn main() {\n    app::init();\n}\n",
        "crates/app/src/app.rs": "pub fn init() {\n    let _ = store::load_secret();\n}\n",
        "crates/app/src/store.rs": "pub fn load_secret() -> String {\n    CredentialStore::get(7)\n}\n",
    }, allow="crates/app/src/store.rs\tload_secret\tsk-wrap-get\t临时\n")
    out = expect_code("白名单理由太短也算违规", 1, mg.gate_startup_keychain, short_reason, "all", [])
    expect_hit("白名单问题被点名", r"sk-allow-invalid", out)

    commented = _startup_fixture(work / "sk-comment", {
        "crates/app/src/main.rs":
            "// 启动期不读钥匙串：这里不用 SecItemCopyMatching\nfn main() {\n    let _ = 1;\n}\n",
    })
    expect_code("注释里提到凭据 API 不误报", 0, mg.gate_startup_keychain, commented, "all", [])

    string_call = _startup_fixture(work / "sk-string", {
        "crates/app/src/main.rs":
            'fn main() {\n    Command::new("/usr/bin/security").arg("find-generic-password");\n}\n',
    })
    expect_code("字符串里的命令行路径照样算调用", 1, mg.gate_startup_keychain, string_call, "all", [])

    no_entry = _startup_fixture(work / "sk-noentry", {
        "crates/app/src/mount.rs": "pub fn mount() {\n    unsafe { SecItemCopyMatching(p, o); }\n}\n",
    })
    out = expect_code("没有入口文件命中即失败", 1, mg.gate_startup_keychain, no_entry, "all", [])
    expect_hit("空转被点名", r"sk-no-entry", out)

    no_rust = _startup_fixture(work / "sk-norust", {})
    out = expect_code("没有 Rust 源码时跳过而非假绿", 0, mg.gate_startup_keychain, no_rust, "all", [])
    expect_hit("跳过说了原因", r"跳过：仓库内没有 Rust 源码", out)

    no_rules = work / "sk-norules"
    put(no_rules, "crates/app/src/main.rs", "fn main() {}\n")
    expect_code("缺少规则表时拒绝判定", 2, mg.gate_startup_keychain, no_rules, "all", [])


def _hook_fixture(base: Path, hooks: dict, hookspath: bool) -> Path:
    subprocess.run(["git", "init", "-q", str(base)], check=False)
    if hookspath:
        subprocess.run(["git", "-C", str(base), "config", "core.hooksPath", ".githooks"], check=False)
    for name, mode in hooks.items():
        target = base / ".githooks" / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        if os.name != "nt":
            target.chmod(mode)
    return base


def run_hygiene(work: Path) -> None:
    print("\n== hygiene")

    hooks = {"pre-commit": 0o755, "commit-msg": 0o755, "pre-push": 0o755}
    configured = _hook_fixture(work / "hy-ok", hooks, True)
    expect_code("钩子齐全且已接线时通过", 0, mg.gate_hygiene, configured, "all", [])

    unset = _hook_fixture(work / "hy-unset", hooks, False)
    if os.name == "nt":
        # Windows 上这条路只提醒：本机 git 不执行钩子，拦下来只会遮住真正的错误
        out = expect_code("未接线在 Windows 只提醒", 0, mg.gate_hygiene, unset, "all", [])
        expect_hit("提醒里带出 hooksPath", r"core\.hooksPath", out)
    else:
        out = expect_code("core.hooksPath 未指向 .githooks 即失败", 1, mg.gate_hygiene, unset, "all", [])
        expect_hit("失败原因指向 hooksPath", r"hy-hookspath", out)

    missing = _hook_fixture(work / "hy-missing", {"pre-commit": 0o755}, True)
    out = expect_code("缺钩子文件即失败", 1, mg.gate_hygiene, missing, "all", [])
    expect_hit("缺哪个钩子被点名", r"hy-missing", out)

    if os.name != "nt":
        noexec = _hook_fixture(work / "hy-noexec", dict(hooks, **{"pre-push": 0o644}), True)
        out = expect_code("钩子没有可执行位即失败", 1, mg.gate_hygiene, noexec, "all", [])
        expect_hit("可执行位问题被点名", r"hy-noexec", out)


def _size_fixture(base: Path, rules: str, allow: str = "") -> Path:
    put(base, "hooks/lib/size-rules.tsv", rules)
    put(base, "hooks/lib/size-allow.tsv", "# 白名单\n" + allow if allow else "# 白名单\n")
    return base


SIZE_RULES = "code\t\\.rs$\t10\t5\n"


def run_size(work: Path) -> None:
    print("\n== size")

    small = _size_fixture(work / "sz-ok", SIZE_RULES)
    put(small, "src/a.rs", "fn a() {}\n" * 8)
    expect_code("阈值内通过", 0, mg.gate_size, small, "all", [])

    big = _size_fixture(work / "sz-big", SIZE_RULES)
    put(big, "src/b.rs", "fn b() {}\n" * 14)
    out = expect_code("超过上限即失败", 1, mg.gate_size, big, "all", [])
    expect_hit("超限被点名", r"sz-over", out)

    edge = _size_fixture(work / "sz-edge", SIZE_RULES)
    put(edge, "src/c.rs", "fn c() {}\n" * 10 + "// 注释\n")
    expect_code("容差边界内只提醒", 0, mg.gate_size, edge, "all", [])

    noisy = _size_fixture(work / "sz-noisy", SIZE_RULES)
    put(noisy, "src/d.rs", "// 注释\n\n/* 块注释 */\n" * 10 + "fn d() {}\n")
    expect_code("空行与注释不计数", 0, mg.gate_size, noisy, "all", [])

    exempt = _size_fixture(work / "sz-exempt", SIZE_RULES)
    put(exempt, "src/e.rs", "// file-size-exemption: 20\n" + "fn e() {}\n" * 18)
    expect_code("豁免注释抬高该文件阈值", 0, mg.gate_size, exempt, "all", [])

    allowed = _size_fixture(work / "sz-allow", SIZE_RULES,
                            "src/f.rs\t30\t拆分会打断调用链，下个迭代处理\n")
    put(allowed, "src/f.rs", "fn f() {}\n" * 20)
    expect_code("白名单内放行", 0, mg.gate_size, allowed, "all", [])
    put(allowed, "src/f.rs", "fn f() {}\n" * 31)
    out = expect_code("白名单只减不增", 1, mg.gate_size, allowed, "all", [])
    expect_hit("超白名单被点名", r"sz-over-allow", out)

    stale = _size_fixture(work / "sz-stale", SIZE_RULES,
                          "src/g.rs\t30\t拆分后忘了删这一行\n")
    put(stale, "src/g.rs", "fn g() {}\n" * 5)
    out = expect_code("已降到阈值内必须删白名单", 1, mg.gate_size, stale, "all", [])
    expect_hit("残留白名单被点名", r"sz-allow-stale", out)

    no_rules = work / "sz-norules"
    put(no_rules, "src/h.rs", "fn h() {}\n")
    expect_code("缺阈值表拒绝判定", 2, mg.gate_size, no_rules, "all", [])


def _ui_fixture(base: Path) -> Path:
    put(base, "hooks/lib/ui-token-rules.tsv", "\n".join([
        "T\t^theme\\.css$\t主题变量",
        "S\t\\.css$\t样式文件",
        "D\tui-hex\t#[0-9a-fA-F]{3,8}\\b\t硬编码色值",
        "D\tui-rgb\t\\brgba?\\s*\\(\t硬编码 rgb",
    ]) + "\n")
    return base


def run_ui_tokens(work: Path) -> None:
    print("\n== ui-tokens")

    token = _ui_fixture(work / "ui-token")
    put(token, "theme.css", ":root {\n  --bg: #1a1a1a;\n}\n")
    expect_code("token 文件里写色值放行", 0, mg.gate_ui_tokens, token, "all", [])

    bare = _ui_fixture(work / "ui-bare")
    put(bare, "panel.css", ".card {\n  background: #303030;\n}\n")
    out = expect_code("样式里裸色值即失败", 1, mg.gate_ui_tokens, bare, "all", [])
    expect_hit("裸色值被点名", r"ui-hex", out)

    indirect = _ui_fixture(work / "ui-var")
    put(indirect, "panel.css", ".card {\n  background: var(--surface-card);\n}\n")
    expect_code("引用变量放行", 0, mg.gate_ui_tokens, indirect, "all", [])

    rgb = _ui_fixture(work / "ui-rgb")
    put(rgb, "panel.css", ".dot { color: rgba(255, 0, 0, .5); }\n")
    out = expect_code("rgb 函数同样算硬编码", 1, mg.gate_ui_tokens, rgb, "all", [])
    expect_hit("rgb 被点名", r"ui-rgb", out)

    no_rules = work / "ui-norules"
    put(no_rules, "panel.css", ".x { color: #fff; }\n")
    expect_code("缺规则表拒绝判定", 2, mg.gate_ui_tokens, no_rules, "all", [])


def _retired_fixture(base: Path, rows: str, files: dict) -> Path:
    put(base, "hooks/lib/retired-features.tsv", rows)
    for rel, body in files.items():
        put(base, rel, body)
    return base


def run_retired(work: Path) -> None:
    print("\n== retired")

    empty = _retired_fixture(work / "rt-empty", "T\tREADME.md\t功能列表\n", {"README.md": "# x\n"})
    out = expect_code("登记表为空时跳过", 0, mg.gate_retired, empty, "all", [])
    expect_hit("跳过说了原因", r"跳过：下线登记表为空", out)

    hit = _retired_fixture(
        work / "rt-hit",
        "T\tREADME.md\t功能列表\nK\tunmount-all\t误判一次即丢数据\n",
        {"README.md": "支持 Unmount_All 一键卸载\n"},
    )
    out = expect_code("残留关键词即失败", 1, mg.gate_retired, hit, "all", [])
    expect_hit("残留被点名", r"rt-remnant", out)

    clean = _retired_fixture(
        work / "rt-clean",
        "T\tREADME.md\t功能列表\nK\tunmount-all\t误判一次即丢数据\n",
        {"README.md": "支持逐个卸载\n"},
    )
    expect_code("不出现即通过", 0, mg.gate_retired, clean, "all", [])

    missing = _retired_fixture(
        work / "rt-missing",
        "T\tMANIFEST.md\t打包清单\nK\tunmount-all\t误判一次即丢数据\n",
        {},
    )
    out = expect_code("扫描目标不存在即失败", 1, mg.gate_retired, missing, "all", [])
    expect_hit("目标缺失被点名", r"rt-target-missing", out)


def _dev_fixture(base: Path, files: dict, marker: dict | None = None) -> Path:
    """拼一个能判新鲜度的小树：规则表 + 改动文件 + 可选启动记录。"""
    put(base, "hooks/lib/dev-rules.tsv",
        (ROOT / "hooks/lib/dev-rules.tsv").read_text(encoding="utf-8"))
    for rel, body in files.items():
        put(base, rel, body)
    if marker is not None:
        put(base, "target/tmp/dev-session.json", json.dumps(marker) + "\n")
    return base


def _pids(rows: list[tuple[int, str]]):
    """把进程表替换成夹具：门禁只做「在不在表里」的判定，真起 GUI 才能验的部分不在这里。"""
    original = dg.dev_processes
    dg.dev_processes = lambda binaries: rows
    return original


def run_dev(work: Path) -> None:
    print("\n== dev")

    plain = _dev_fixture(work / "dv-plain", {"README.md": "# x\n"})
    out = expect_code("改动不在范围内时跳过", 0, dg.run_dev, plain, "paths", ["README.md"])
    expect_hit("跳过说了原因", r"跳过：本次没有改动界面或核心源码", out)

    untouched = _dev_fixture(work / "dv-all", {"crates/app/src/main.rs": "fn main() {}\n"})
    out = expect_code("整棵树模式判不了新鲜度就跳过", 0, dg.run_dev, untouched, "all", [])
    expect_hit("跳过说明了理由", r"只在提交时检查", out)

    missing = _dev_fixture(work / "dv-missing", {"crates/app/src/main.rs": "fn main() {}\n"})
    out = expect_code("没有启动记录即失败", 1, dg.run_dev, missing, "paths",
                      ["crates/app/src/main.rs"])
    expect_hit("给出重启命令", r"dev-no-marker", out)

    broken = _dev_fixture(work / "dv-broken", {"crates/app/src/main.rs": "fn main() {}\n"})
    put(broken, "target/tmp/dev-session.json", "not json\n")
    out = expect_code("记录读不出来即失败", 1, dg.run_dev, broken, "paths",
                      ["crates/app/src/main.rs"])
    expect_hit("坏记录被点名", r"dev-bad-marker", out)

    fresh_dir = work / "dv-fresh"
    fresh = _dev_fixture(fresh_dir, {"crates/app/src/main.rs": "fn main() {}\n"})
    stamp = int((fresh / "crates/app/src/main.rs").stat().st_mtime * 1000)
    put(fresh, "target/tmp/dev-session.json",
        json.dumps({"pid": 4242, "at": stamp + 1000, "exe": "target/debug/mooring-app"}) + "\n")
    original = _pids([(4242, "/repo/target/debug/mooring-app")])
    try:
        expect_code("改完重启过、实例唯一时通过", 0, dg.run_dev, fresh, "paths",
                    ["crates/app/src/main.rs"])
        _pids([(4242, "/repo/target/debug/mooring-app"),
               (77, "/repo/target/debug/mooring-app --smb-mount-helper")])
        expect_code("辅助进程不算第二个实例", 0, dg.run_dev, fresh, "paths",
                    ["crates/app/src/main.rs"])
    finally:
        dg.dev_processes = original

    stale = _dev_fixture(work / "dv-stale", {"crates/app/src/main.rs": "fn main() {}\n"},
                         marker={"pid": 4242, "at": 1, "exe": "target/debug/mooring-app"})
    original = _pids([(4242, "/repo/target/debug/mooring-app")])
    try:
        out = expect_code("文件比启动记录新即失败", 1, dg.run_dev, stale, "paths",
                          ["crates/app/src/main.rs"])
        expect_hit("落后被点名", r"dev-stale", out)
    finally:
        dg.dev_processes = original

    gone = _dev_fixture(work / "dv-gone", {"crates/app/src/main.rs": "fn main() {}\n"})
    stamp = int((gone / "crates/app/src/main.rs").stat().st_mtime * 1000)
    put(gone, "target/tmp/dev-session.json",
        json.dumps({"pid": 4242, "at": stamp + 1000, "exe": "x"}) + "\n")
    original = _pids([])
    try:
        out = expect_code("记录里的进程已经退出即失败", 1, dg.run_dev, gone, "paths",
                          ["crates/app/src/main.rs"])
        expect_hit("进程不在被点名", r"dev-not-running", out)
    finally:
        dg.dev_processes = original

    both = _dev_fixture(work / "dv-both", {"crates/app/src/main.rs": "fn main() {}\n"})
    stamp = int((both / "crates/app/src/main.rs").stat().st_mtime * 1000)
    put(both, "target/tmp/dev-session.json",
        json.dumps({"pid": 4242, "at": stamp + 1000, "exe": "x"}) + "\n")
    original = _pids([(4242, "/repo/target/debug/mooring-app"),
                      (9, "/Applications/Mooring.app/Contents/MacOS/mooring-app")])
    try:
        out = expect_code("安装版还开着即失败", 1, dg.run_dev, both, "paths",
                          ["crates/app/src/main.rs"])
        expect_hit("多出来的实例被点名", r"dev-foreign", out)
    finally:
        dg.dev_processes = original

    blind = _dev_fixture(work / "dv-blind", {"crates/app/src/main.rs": "fn main() {}\n"})
    stamp = int((blind / "crates/app/src/main.rs").stat().st_mtime * 1000)
    put(blind, "target/tmp/dev-session.json",
        json.dumps({"pid": 4242, "at": stamp + 1000, "exe": "x"}) + "\n")
    original = _pids(None)
    try:
        out = expect_code("读不到进程表时拒绝判定", 1, dg.run_dev, blind, "paths",
                          ["crates/app/src/main.rs"])
        expect_hit("判不了就说出来", r"dev-no-process-table", out)
    finally:
        dg.dev_processes = original

    norules = work / "dv-norules"
    put(norules, "crates/app/src/main.rs", "fn main() {}\n")
    expect_code("缺规则表拒绝判定", 2, dg.run_dev, norules, "paths", ["crates/app/src/main.rs"])
