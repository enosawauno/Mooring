"""静态文件类门禁的用例：comment / naming / privacy / repo。

这几道只看文件内容与路径，不需要建 git 仓库。共享夹具从 _support 导入。
"""

from __future__ import annotations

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
