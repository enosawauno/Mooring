"""静态文件类门禁的用例：comment / naming / privacy / repo。

这几道只看文件内容与路径，不需要建 git 仓库。共享夹具从 _support 导入。
"""

from __future__ import annotations

import shutil
from pathlib import Path

from _support import ROOT, bad, expect_code, expect_hit, gen_secrets, mg, ok, read_cases, write


def run_comment(work: Path) -> None:
    print("\n== comment")
    pass_file = write(work / "c-pass.rs", read_cases("comment-pass.txt"), "// ")
    expect_code("技术描述与术语放行", 0, mg.gate_comment, ROOT, "paths", [str(pass_file)])

    deny_lines = read_cases("comment-deny.txt")
    deny_file = write(work / "c-deny.rs", deny_lines, "// ")
    out = expect_code("台账式注释整体失败", 1, mg.gate_comment, ROOT, "paths", [str(deny_file)])

    for idx in range(1, len(deny_lines) + 1):
        expect_hit(f"deny 第 {idx} 行被拦", rf"c-deny\.rs:{idx}  ", out)

    hash_file = write(work / "c-deny.sh", deny_lines, "# ")
    expect_code("sh 风格注释同样被拦", 1, mg.gate_comment, ROOT, "paths", [str(hash_file)])

    block = work / "c-block.rs"
    block.write_text("/*\n" + "\n".join(deny_lines) + "\n*/\n", encoding="utf-8")
    expect_code("块注释被拦", 1, mg.gate_comment, ROOT, "paths", [str(block)])

    str_file = work / "c-str.rs"
    str_file.write_text(
        "\n".join(f'fn f() {{ let s = "{l}"; }}' for l in deny_lines) + "\n", encoding="utf-8"
    )
    expect_code("普通字符串字面量不误报", 0, mg.gate_comment, ROOT, "paths", [str(str_file)])

    raw_file = work / "c-raw.rs"
    raw_file.write_text(
        "\n".join(f'fn g() {{ let s = r#"{l}"#; }}' for l in deny_lines) + "\n", encoding="utf-8"
    )
    expect_code("raw string 不误报", 0, mg.gate_comment, ROOT, "paths", [str(raw_file)])

    mix_file = work / "c-mix.rs"
    mix_file.write_text(
        "\n".join(f'fn h() {{ let u = "https://example.com/x"; }} // {l}' for l in deny_lines) + "\n",
        encoding="utf-8",
    )
    expect_code("URL 之后的真注释仍然被拦", 1, mg.gate_comment, ROOT, "paths", [str(mix_file)])


def run_naming(work: Path) -> None:
    print("\n== naming")
    docs = work / "docs"
    docs.mkdir(parents=True, exist_ok=True)
    names = [
        "20261208-good-doc.md",
        "20261208-.md",
        "notes.md",
        "20261308-bad-month.md",
        "20260231-bad-day.md",
        "20991231-future.md",
        "20261208-Upper_Case.md",
        "README.md",
    ]
    for name in names:
        (docs / name).write_text("# x\n", encoding="utf-8")

    cases = [
        ("合法命名通过", 0, "20261208-good-doc.md"),
        ("缺日期前缀失败", 1, "notes.md"),
        ("空主体失败", 1, "20261208-.md"),
        ("13 月失败", 1, "20261308-bad-month.md"),
        ("2 月 31 日失败", 1, "20260231-bad-day.md"),
        ("未来日期失败", 1, "20991231-future.md"),
        ("大写与下划线失败", 1, "20261208-Upper_Case.md"),
        ("豁免锚点文件通过", 0, "README.md"),
    ]
    for label, want, name in cases:
        expect_code(label, want, mg.gate_naming, ROOT, "paths", [str(docs / name)])


def run_privacy(work: Path) -> None:
    print("\n== privacy")
    docs, private = work / "docs", work / "files"
    docs.mkdir(parents=True, exist_ok=True)
    private.mkdir(parents=True, exist_ok=True)

    pp = private / "pp.rs"
    pp.write_text("\n".join(read_cases("privacy-pass.txt")) + "\n", encoding="utf-8")
    expect_code("占位符与保留段放行", 0, mg.gate_privacy, ROOT, "paths", [str(pp)], None)

    pd = private / "pd.rs"
    pd.write_text("\n".join(gen_secrets()) + "\n", encoding="utf-8")
    expect_code("密钥与真实地址被拦", 1, mg.gate_privacy, ROOT, "paths", [str(pd)], None)

    pub = docs / "pub.rs"
    pub.write_text("\n".join(read_cases("privacy-deny-public.txt")) + "\n", encoding="utf-8")
    expect_code("公开面禁真实内网地址", 1, mg.gate_privacy, ROOT, "paths", [str(pub)], None)

    priv_pub = private / "pub.rs"
    priv_pub.write_text("\n".join(read_cases("privacy-deny-public.txt")) + "\n", encoding="utf-8")
    expect_code("私人面允许内网地址", 0, mg.gate_privacy, ROOT, "paths", [str(priv_pub)], None)

    msg = work / "msg.txt"
    msg.write_text("\n".join(gen_secrets()) + "\n", encoding="utf-8")
    expect_code("提交信息同样被扫", 1, mg.gate_privacy, ROOT, "paths", [], str(msg))

    msg_ok = work / "msg-ok.txt"
    msg_ok.write_text("docs: 挂载点示例改成 /Volumes/media\n", encoding="utf-8")
    expect_code("提交信息里的示例卷名不误报", 0, mg.gate_privacy, ROOT, "paths", [], str(msg_ok))

    # git 地址里的用户名长得像邮箱。它是最常见的一类误报：仓库地址写进文档就会被拦，
    # 而唯一的绕法是删掉地址，等于让门禁逼着人写不全。
    vcs = private / "vcs.txt"
    vcs.write_text("origin = ssh://git@ssh.github.com:443/org/repo.git\n", encoding="utf-8")
    expect_code("版本控制服务账号不当作邮箱", 0, mg.gate_privacy, ROOT, "paths", [str(vcs)], None)

    # 但只放过服务账号本身：同一个文件里出现真实个人邮箱仍然要拦。
    vcs_mixed = private / "vcs-mixed.txt"
    # 邮箱在运行时拼出来：写成字面量会让门禁扫到自测文件本身，而给它开例外等于留后门。
    fake_mail = "someone.real" + "@" + "gmail.example"
    vcs_mixed.write_text(
        "origin = ssh://git@ssh.github.com:443/org/repo.git\n" + f"联系 {fake_mail}\n",
        encoding="utf-8",
    )
    expect_code("放行服务账号后仍拦真实邮箱", 1, mg.gate_privacy, ROOT, "paths", [str(vcs_mixed)], None)


def run_repo(work: Path) -> None:
    print("\n== repo")
    build = work / "build"
    build.mkdir(parents=True, exist_ok=True)
    (build / "out.rs").write_text("x\n", encoding="utf-8")
    expect_code("构建产物路径被拦", 1, mg.gate_repo, ROOT, "paths", [str(build / "out.rs")])

    log = work / "tracked.log"
    log.write_text("x\n", encoding="utf-8")
    expect_code("日志文件被拦", 1, mg.gate_repo, ROOT, "paths", [str(log)])

    clean = work / "clean.rs"
    clean.write_text("fn ok() {}\n", encoding="utf-8")
    expect_code("干净源码通过", 0, mg.gate_repo, ROOT, "paths", [str(clean)])

    conflict = work / "conflict.rs"
    conflict.write_text("fn a() {\n<<<<<<< HEAD\n}\n", encoding="utf-8")
    expect_code("冲突标记被拦", 1, mg.gate_repo, ROOT, "paths", [str(conflict)])

    trail = work / "trail.rs"
    trail.write_text("fn a() {} \n", encoding="utf-8")
    expect_code("行尾空白被拦", 1, mg.gate_repo, ROOT, "paths", [str(trail)])

    bom = work / "bom.rs"
    bom.write_bytes(b"\xef\xbb\xbffn a() {}\n")
    expect_code("BOM 被拦", 1, mg.gate_repo, ROOT, "paths", [str(bom)])

    mixed = work / "mixed.rs"
    mixed.write_bytes(b"fn a() {}\r\nfn b() {}\n")
    expect_code("混合换行被拦", 1, mg.gate_repo, ROOT, "paths", [str(mixed)])

    lf = work / "lf.rs"
    lf.write_bytes(b"fn a() {}\n")
    expect_code("纯 LF 通过", 0, mg.gate_repo, ROOT, "paths", [str(lf)])

    # 产物目录整目录不进全仓扫描：里面是几十 MB 的安装包，扫不出问题，只会把 repo 判红。
    # 但这不能变成「强行暂存也放行」——那条由 deny 规则单独管，两条一起才成立。
    skip_root = work / "skipdirs"
    for name in ("release", "build", "target", "out"):
        (skip_root / name).mkdir(parents=True, exist_ok=True)
        (skip_root / name / "artifact.bin").write_bytes(b"x\n")
    (skip_root / "keep.rs").write_text("fn ok() {}\n", encoding="utf-8")
    walked = mg.walk_files(skip_root)
    if walked == ["keep.rs"]:
        ok("产物目录整目录跳过，源码仍在扫描范围")
    else:
        bad("产物目录整目录跳过", f"实际扫到 {walked}")

    staged = skip_root / "release" / "artifact.bin"
    expect_code("强行暂存的产物仍被拦", 1, mg.gate_repo, ROOT, "paths", [str(staged)])


def run_surface(work: Path) -> None:
    print("\n== surface")
    out = expect_code(
        "私有面文件进暂存区即失败", 1, mg.gate_surface, ROOT, "paths", ["files/handoff/note.md"]
    )
    expect_hit("报出 surface-private", r"surface-private", out)

    docs = work / "docs"
    docs.mkdir(parents=True, exist_ok=True)
    (docs / "clean.md").write_text("# 使用说明\n\n只讲怎么用。\n", encoding="utf-8")
    expect_code("干净的对外文档放行", 0, mg.gate_surface, work, "paths", ["docs/clean.md"])

    # 内网地址在运行时拼出来：写死在源码里会被隐私门禁拦下，而这条用例要验的
    # 是公开面规则，不是隐私规则。
    lan = "192." + "168.1.20"
    (docs / "leaky.md").write_text(
        f"# 说明\n\n连 {lan}，路径 /Users/alice/x，2026-12-11，MOOR-1234。\n",
        encoding="utf-8",
    )
    out = expect_code(
        "对外文档里的本机痕迹被拦", 1, mg.gate_surface, work, "paths", ["docs/leaky.md"]
    )
    for rule in ("surface-ipv4-private", "surface-home-path", "surface-date", "surface-task-id"):
        expect_hit(f"{rule} 命中", rule, out)

    src = work / "src"
    src.mkdir(exist_ok=True)
    (src / "a.py").write_text(f"HOST = '{lan}'\n", encoding="utf-8")
    expect_code("源码里的地址不归这道管", 0, mg.gate_surface, work, "paths", ["src/a.py"])


def run_deps(work: Path) -> None:
    print("\n== deps")
    crate = work / "crates" / "mooring-core"
    crate.mkdir(parents=True, exist_ok=True)
    manifest = crate / "Cargo.toml"

    manifest.write_text('[package]\nname = "mooring-core"\n\n[dependencies]\nserde = "1"\n', encoding="utf-8")
    expect_code("纯数据依赖放行", 0, mg.gate_deps, work, "paths", [str(manifest)])

    manifest.write_text(
        '[dependencies]\nmooring-platform-mac = { path = "../mooring-platform-mac" }\n', encoding="utf-8"
    )
    out = expect_code("核心依赖平台层被拦", 1, mg.gate_deps, work, "paths", [str(manifest)])
    expect_hit("报出 deps-platform", "deps-platform", out)

    manifest.write_text('[target.\'cfg(unix)\'.dependencies]\nlibc = "0.2"\n', encoding="utf-8")
    out = expect_code("cfg 门控的绑定依赖同样被拦", 1, mg.gate_deps, work, "paths", [str(manifest)])
    expect_hit("报出 deps-libc", "deps-libc", out)

    manifest.unlink()
    expect_code("没有核心层清单时不算失败", 0, mg.gate_deps, work, "paths", [])


def run_danger(work: Path) -> None:
    print("\n== danger")
    src = work / "src"
    src.mkdir(parents=True, exist_ok=True)

    (src / "a.rs").write_text(
        "fn f(dir: &std::path::Path) {\n    let _ = std::fs::remove_dir_all(dir);\n}\n", encoding="utf-8"
    )
    out = expect_code("裸的递归删除被拦", 1, mg.gate_danger, work, "paths", ["src/a.rs"])
    expect_hit("报出 danger-remove-dir-all", "danger-remove-dir-all", out)

    (src / "b.rs").write_text(
        "fn g(dir: &std::path::Path) {\n"
        "    // SAFETY(只删自己刚建出来的临时目录)\n"
        "    let _ = std::fs::remove_dir_all(dir);\n}\n",
        encoding="utf-8",
    )
    expect_code("写了 SAFETY 就放行", 0, mg.gate_danger, work, "paths", ["src/b.rs"])

    (src / "c.rs").write_text(
        "#[cfg(test)]\nmod tests {\n    fn h(d: &std::path::Path) { let _ = std::fs::remove_dir_all(d); }\n}\n",
        encoding="utf-8",
    )
    expect_code("测试块里删临时目录放行", 0, mg.gate_danger, work, "paths", ["src/c.rs"])

    (src / "d.py").write_text("import shutil\ndef wipe(p):\n    shutil.rmtree(p)\n", encoding="utf-8")
    expect_code("Python 的 rmtree 同样被拦", 1, mg.gate_danger, work, "paths", ["src/d.py"])

    (work / "tmp_tests.rs").write_text(
        "fn f(dir: &std::path::Path) { let _ = std::fs::remove_dir_all(dir); }\n", encoding="utf-8"
    )
    expect_code("测试文件名走放行清单", 0, mg.gate_danger, work, "paths", ["tmp_tests.rs"])


def run_release(work: Path) -> None:
    print("\n== release")
    import base64
    import hashlib
    import json
    import os
    import subprocess

    empty_root = work / "no-release"
    empty_root.mkdir(parents=True, exist_ok=True)
    expect_code("没有 release 目录时跳过", 0, mg.gate_release, empty_root, "all", [])

    idle = work / "release-idle"
    (idle / "release").mkdir(parents=True, exist_ok=True)
    (idle / "release" / "notes.txt").write_text("x\n", encoding="utf-8")
    expect_code("release/ 里没有安装包时跳过", 0, mg.gate_release, idle, "all", [])

    bare = work / "release-bare"
    pkg = bare / "release" / "Mooring-0.1.0-arm64.dmg"
    pkg.parent.mkdir(parents=True, exist_ok=True)
    pkg.write_bytes(b"dmg-bytes")
    out = expect_code("有包没清单即失败", 1, mg.gate_release, bare, "all", [])
    expect_hit("报出 rel-no-manifest", "rel-no-manifest", out)

    digest = hashlib.sha256(b"dmg-bytes").hexdigest()
    good = work / "release-good"
    (good / "release").mkdir(parents=True, exist_ok=True)
    (good / "release" / "Mooring-0.1.0-arm64.dmg").write_bytes(b"dmg-bytes")
    manifest = {
        "schema": 1,
        "assets": [
            {"platform": "macos", "arch": "arm64", "url": "Mooring-0.1.0-arm64.dmg",
             "sha256": digest, "bytes": len(b"dmg-bytes")}
        ],
    }
    (good / "release" / "latest.json").write_text(json.dumps(manifest), encoding="utf-8")

    # 清单没签名就必须拦：缺签名等于客户端无从确认这份清单是谁发的。
    out = expect_code("清单没有签名即失败", 1, mg.gate_release, good, "all", [])
    expect_hit("报出 rel-unsigned", "rel-unsigned", out)

    if not shutil.which("openssl"):
        # 另一台机器没有 openssl：验签在这里判不了，明确跳过而不是假装通过。
        print("  [skip] 这一端没有 openssl，签名相关用例跳过")
        return

    key = work / "manifest-key.pem"
    pub = work / "manifest-key.pub.pem"
    subprocess.run(["openssl", "genpkey", "-algorithm", "ed25519", "-out", str(key)],
                   check=True, capture_output=True)
    subprocess.run(["openssl", "pkey", "-in", str(key), "-pubout", "-out", str(pub)],
                   check=True, capture_output=True)

    def sign(release_dir: Path) -> None:
        done = subprocess.run(
            ["openssl", "pkeyutl", "-sign", "-inkey", str(key), "-rawin",
             "-in", str(release_dir / "latest.json")],
            check=True, capture_output=True,
        )
        (release_dir / "latest.json.sig").write_bytes(base64.b64encode(done.stdout) + b"\n")

    previous = os.environ.get("MOORING_RELEASE_PUBKEY")
    os.environ["MOORING_RELEASE_PUBKEY"] = str(pub)
    try:
        sign(good / "release")
        expect_code("签名与公钥对得上时通过", 0, mg.gate_release, good, "all", [])

        # 签完再改内容：签名必须失效，这正是「清单被替换」的场景。
        tampered = json.loads((good / "release" / "latest.json").read_text(encoding="utf-8"))
        tampered["notes"] = ["改过的说明"]
        (good / "release" / "latest.json").write_text(json.dumps(tampered), encoding="utf-8")
        out = expect_code("清单被改过时验签失败", 1, mg.gate_release, good, "all", [])
        expect_hit("报出 rel-sig-bad", "rel-sig-bad", out)
    finally:
        if previous is None:
            os.environ.pop("MOORING_RELEASE_PUBKEY", None)
        else:
            os.environ["MOORING_RELEASE_PUBKEY"] = previous

    # 公钥入库：镜像树与另一台机器都用仓库里那份验签，私钥不出本机。

    signed = work / "release-repo-pubkey"
    (signed / "release").mkdir(parents=True, exist_ok=True)
    (signed / "hooks" / "lib").mkdir(parents=True, exist_ok=True)
    for name in ("Mooring-0.1.0-arm64.dmg", "latest.json"):
        shutil.copy(good / "release" / name, signed / "release" / name)
    shutil.copy(pub, signed / "hooks" / "lib" / "manifest-pubkey.pem")
    sign(signed / "release")
    expect_code("仓库里的公钥也能验签", 0, mg.gate_release, signed, "all", [])

    broken = work / "release-sha"
    (broken / "release").mkdir(parents=True, exist_ok=True)
    (broken / "release" / "Mooring-0.1.0-arm64.dmg").write_bytes(b"dmg-bytes")
    bad = dict(manifest)
    bad["assets"] = [dict(manifest["assets"][0], sha256="0" * 64)]
    (broken / "release" / "latest.json").write_text(json.dumps(bad), encoding="utf-8")
    out = expect_code("sha256 对不上即失败", 1, mg.gate_release, broken, "all", [])
    expect_hit("报出 rel-asset-sha", "rel-asset-sha", out)

    absent = work / "release-absent"
    (absent / "release").mkdir(parents=True, exist_ok=True)
    (absent / "release" / "Mooring-0.1.0-arm64.dmg").write_bytes(b"dmg-bytes")
    gone = dict(manifest)
    gone["assets"] = [dict(manifest["assets"][0], url="Mooring-9.9.9-arm64.dmg")]
    (absent / "release" / "latest.json").write_text(json.dumps(gone), encoding="utf-8")
    out = expect_code("清单点了名的包不存在即失败", 1, mg.gate_release, absent, "all", [])
    expect_hit("报出 rel-asset-missing", "rel-asset-missing", out)

    leaky = work / "release-leaky"
    (leaky / "release").mkdir(parents=True, exist_ok=True)
    (leaky / "release" / "Mooring-0.1.0-arm64.dmg").write_bytes(b"dmg-bytes")
    wrong = dict(manifest)
    wrong["assets"] = [dict(manifest["assets"][0], url="/Users/someone/release/Mooring-0.1.0-arm64.dmg")]
    (leaky / "release" / "latest.json").write_text(json.dumps(wrong), encoding="utf-8")
    out = expect_code("清单里写本机路径即失败", 1, mg.gate_release, leaky, "all", [])
    expect_hit("报出 rel-asset-name", "rel-asset-name", out)
