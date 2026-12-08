#!/usr/bin/env python3
"""Mooring 门禁反向测试。

每道门禁至少要有一条「违规输入确实失败」的用例，否则这道门禁等于没有。
用例正文在 hooks/selftest/*.txt，自动枚举时被跳过（否则每次提交都会自己拦自己）。

    python3 hooks/selftest.py            测全部
    python3 hooks/selftest.py comment    只测一道
"""

from __future__ import annotations

import contextlib
import io
import os
import shutil
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import mooring_gate as mg  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
CASES = ROOT / "hooks" / "selftest"

PASS = 0
FAIL = 0


def ok(name: str) -> None:
    global PASS
    PASS += 1
    print(f"  [PASS] {name}")


def bad(name: str, detail: str) -> None:
    global FAIL
    FAIL += 1
    print(f"  [FAIL] {name} -- {detail}")


def run(fn, *args):
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        code = fn(*args)
    return code, buf.getvalue()


def expect_code(name: str, want: int, fn, *args) -> str:
    code, out = run(fn, *args)
    if code == want:
        ok(name)
    else:
        bad(name, f"期望退出码 {want} / 实际 {code}")
        for line in out.strip().splitlines()[:5]:
            print(f"         {line}")
    return out


def expect_hit(name: str, pattern: str, out: str) -> None:
    import re

    if re.search(pattern, out):
        ok(name)
    else:
        bad(name, f"报告里没有匹配 {pattern} 的行")


def read_cases(name: str) -> list[str]:
    return [l for l in (CASES / name).read_text(encoding="utf-8").splitlines() if l.strip()]


def write(path: Path, lines: list[str], prefix: str) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(prefix + l for l in lines) + "\n", encoding="utf-8")
    return path


def gen_secrets() -> list[str]:
    """凭据样例现场拼出来，不落成文件。

    一是仓库里不该躺着看起来像真密钥的字符串（它自己就得过这道门禁），
    二是宿主机可能对这类内容有读取限制，用例只能现拼。
    """
    return [
        "AKIA" + "IOSFODNN7EXAMPLE",
        "sk-" + "abcdefghijklmnopqrstuvwx",
        "ghp_" + "abcdefghijklmnopqrstuvwxyz0123456789",
        "Bearer " + "abcdefghijklmnopqrstuvwxyz",
        'password = "' + "hunter2hunter2" + '"',
        "real.user" + "@" + "corp.internal",
        "C:\\Users\\" + "someone\\AppData\\Local",
        "-----BEGIN RSA " + "PRIVATE KEY-----",
    ]


# ── comment ──────────────────────────────────────────────────────────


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


# ── naming ───────────────────────────────────────────────────────────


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


# ── privacy ──────────────────────────────────────────────────────────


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


# ── repo ─────────────────────────────────────────────────────────────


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


# ── testlock / oracleack ─────────────────────────────────────────────


def fresh_repo(base: Path, name: str) -> Path:
    """建一个最小 git 仓库：一个行为文件 + 一个测试文件，已完成首次提交。"""
    repo = base / name
    (repo / "src").mkdir(parents=True, exist_ok=True)
    (repo / "hooks" / "lib").mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / "hooks/lib/testlock-rules.tsv", repo / "hooks/lib/testlock-rules.tsv")
    (repo / "src" / "checker.rs").write_text(
        "pub fn check_hang() -> bool {\n    true\n}\n", encoding="utf-8"
    )
    (repo / "src" / "checker_test.rs").write_text(
        "fn test_check_hang() {\n    assert!(check_hang());\n}\n", encoding="utf-8"
    )
    for cmd in (
        ["git", "init", "-q"],
        ["git", "config", "user.email", "t@example.com"],
        ["git", "config", "user.name", "t"],
        ["git", "add", "-A"],
        ["git", "commit", "-qm", "init"],
    ):
        import subprocess as sp

        sp.run(cmd, cwd=repo, check=False, capture_output=True)
    return repo


def stage(repo: Path) -> None:
    import subprocess as sp

    sp.run(["git", "add", "-A"], cwd=repo, check=False, capture_output=True)


def msgfile(base: Path, name: str, body: str) -> str:
    p = base / name
    p.write_text(body.rstrip("\n") + "\n", encoding="utf-8")
    return str(p)


def run_testlock(work: Path) -> None:
    print("\n== testlock")

    # 1. 只改行为代码，没动测试
    r = fresh_repo(work, "tl1")
    (r / "src" / "checker.rs").write_text(
        "pub fn check_hang() -> bool {\n    false\n}\n", encoding="utf-8"
    )
    stage(r)
    expect_code("改代码不改测试被拦", 1, mg.gate_testlock, r, "staged", [], None)

    # 2. 代码与测试同时改，且测试碰到同一个符号
    r = fresh_repo(work, "tl2")
    (r / "src" / "checker.rs").write_text(
        "pub fn check_hang() -> bool {\n    false\n}\n", encoding="utf-8"
    )
    (r / "src" / "checker_test.rs").write_text(
        "fn test_check_hang() {\n    assert!(!check_hang());\n}\n", encoding="utf-8"
    )
    stage(r)
    expect_code("代码与测试同步被放行", 0, mg.gate_testlock, r, "staged", [], None)

    # 3. 测试改了，但碰的不是被改动的符号
    r = fresh_repo(work, "tl3")
    (r / "src" / "checker.rs").write_text(
        "pub fn check_hang() -> bool {\n    false\n}\n", encoding="utf-8"
    )
    (r / "src" / "checker_test.rs").write_text(
        "fn test_check_hang() {\n    assert!(check_hang());\n}\n\n"
        "fn test_unrelated_thing() {\n    assert!(1 == 1);\n}\n",
        encoding="utf-8",
    )
    stage(r)
    expect_code("测试与改动无关被拦", 1, mg.gate_testlock, r, "staged", [], None)

    # 4. 只改注释
    r = fresh_repo(work, "tl4")
    (r / "src" / "checker.rs").write_text(
        "// 探活超时就强卸，否则 Finder 会一直转圈\npub fn check_hang() -> bool {\n    true\n}\n",
        encoding="utf-8",
    )
    stage(r)
    expect_code("纯注释改动放行", 0, mg.gate_testlock, r, "staged", [], None)

    # 5. 显式豁免，理由充分
    r = fresh_repo(work, "tl5")
    (r / "src" / "checker.rs").write_text(
        "pub fn check_hang() -> bool {\n    false\n}\n", encoding="utf-8"
    )
    stage(r)
    m = msgfile(work, "tl5-msg.txt", "refactor: 调整默认值\n\nTest-Exempt: 纯常量调整，等价测试位于集成层")
    expect_code("合法豁免放行", 0, mg.gate_testlock, r, "staged", [], m)

    # 6. 豁免理由敷衍
    r = fresh_repo(work, "tl6")
    (r / "src" / "checker.rs").write_text(
        "pub fn check_hang() -> bool {\n    false\n}\n", encoding="utf-8"
    )
    stage(r)
    m = msgfile(work, "tl6-msg.txt", "refactor: 调整默认值\n\nTest-Exempt: 略")
    expect_code("敷衍的豁免被拦", 1, mg.gate_testlock, r, "staged", [], m)

    # 7. 全仓巡检：行为文件从未被测试引用
    r = fresh_repo(work, "tl7")
    (r / "src" / "orphan.rs").write_text(
        "pub fn nobody_tests_this() -> u8 {\n    1\n}\n", encoding="utf-8"
    )
    stage(r)
    expect_code("无测试引用的源文件被拦", 1, mg.gate_testlock, r, "all", [], None)

    # 8. 规则表缺失必须报错，不能静默通过
    r = fresh_repo(work, "tl8")
    (r / "hooks" / "lib" / "testlock-rules.tsv").unlink()
    expect_code("规则表缺失即失败", 1, mg.gate_testlock, r, "all", [], None)

    # 9. 一次豁免盖住多个文件，却不点名是哪几个
    r = fresh_repo(work, "tl9")
    for name in ("alpha", "beta"):
        (r / "src" / f"{name}.rs").write_text(
            f"pub fn {name}_probe() -> bool {{\n    false\n}}\n", encoding="utf-8"
        )
    stage(r)
    m = msgfile(work, "tl9-msg.txt", "refactor: 调整探活\n\nTest-Exempt: 这次都是常量调整，集成层有覆盖")
    out = expect_code("多文件豁免不点名被拦", 1, mg.gate_testlock, r, "staged", [], m)
    expect_hit("不精确的豁免被点名", r"exempt-imprecise", out)

    # 10. 多文件豁免逐个点名
    r = fresh_repo(work, "tl10")
    for name in ("alpha", "beta"):
        (r / "src" / f"{name}.rs").write_text(
            f"pub fn {name}_probe() -> bool {{\n    false\n}}\n", encoding="utf-8"
        )
    stage(r)
    m = msgfile(
        work, "tl10-msg.txt",
        "refactor: 调整探活\n\nTest-Exempt: src/alpha.rs 与 src/beta.rs 都是常量调整，集成层覆盖",
    )
    expect_code("多文件豁免逐一点名放行", 0, mg.gate_testlock, r, "staged", [], m)

    # 11. 用「全部」这类词蒙过精确性要求
    r = fresh_repo(work, "tl11")
    for name in ("alpha", "beta"):
        (r / "src" / f"{name}.rs").write_text(
            f"pub fn {name}_probe() -> bool {{\n    false\n}}\n", encoding="utf-8"
        )
    stage(r)
    m = msgfile(
        work, "tl11-msg.txt",
        "refactor: 调整探活\n\nTest-Exempt: src/alpha.rs src/beta.rs 全部是常量调整，无需补测",
    )
    expect_code("用「全部」概括多个文件被拦", 1, mg.gate_testlock, r, "staged", [], m)


def run_oracleack(work: Path) -> None:
    print("\n== oracleack")

    # 1. 改测试断言但没登记
    r = fresh_repo(work, "oa1")
    (r / "src" / "checker_test.rs").write_text(
        "fn test_check_hang() {\n    assert!(true);\n}\n", encoding="utf-8"
    )
    stage(r)
    expect_code("改断言不登记被拦", 1, mg.gate_oracleack, r, "staged", [], None)

    # 2. 登记齐全且登记表本次被改
    r = fresh_repo(work, "oa2")
    (r / "src" / "checker_test.rs").write_text(
        "fn test_check_hang() {\n    assert!(true);\n}\n", encoding="utf-8"
    )
    (r / "test-oracle-ack.md").write_text(
        "# 断言变更登记\n\n"
        "src/checker_test.rs | assert!(check_hang()) | assert!(true) | 探活改为常量后不再有返回值\n",
        encoding="utf-8",
    )
    stage(r)
    expect_code("登记齐全被放行", 0, mg.gate_oracleack, r, "staged", [], None)

    # 3. 登记表没随本次提交改，旧条目不能背书
    r = fresh_repo(work, "oa3")
    (r / "test-oracle-ack.md").write_text(
        "# 断言变更登记\n\n"
        "src/checker_test.rs | assert!(check_hang()) | assert!(true) | 旧的一次变更\n",
        encoding="utf-8",
    )
    stage(r)
    import subprocess as sp

    sp.run(["git", "commit", "-qm", "ack"], cwd=r, check=False, capture_output=True)
    (r / "src" / "checker_test.rs").write_text(
        "fn test_check_hang() {\n    assert!(false);\n}\n", encoding="utf-8"
    )
    stage(r)
    expect_code("旧登记不能背书新改动", 1, mg.gate_oracleack, r, "staged", [], None)

    # 4. 登记条目缺依据
    r = fresh_repo(work, "oa4")
    (r / "src" / "checker_test.rs").write_text(
        "fn test_check_hang() {\n    assert!(true);\n}\n", encoding="utf-8"
    )
    (r / "test-oracle-ack.md").write_text(
        "# 断言变更登记\n\nsrc/checker_test.rs | assert!(check_hang()) | assert!(true) |\n",
        encoding="utf-8",
    )
    stage(r)
    expect_code("缺依据的登记被拦", 1, mg.gate_oracleack, r, "staged", [], None)

    # 5. 新增测试文件不触发
    r = fresh_repo(work, "oa5")
    (r / "src" / "extra_test.rs").write_text(
        "fn test_extra() {\n    assert!(1 == 1);\n}\n", encoding="utf-8"
    )
    stage(r)
    expect_code("新增测试不触发登记", 0, mg.gate_oracleack, r, "staged", [], None)

    # 6. 登记表里的说明文字不能被当成条目
    r = fresh_repo(work, "oa6")
    (r / "src" / "checker_test.rs").write_text(
        "fn test_check_hang() {\n    assert!(true);\n}\n", encoding="utf-8"
    )
    (r / "test-oracle-ack.md").write_text(
        "# 断言变更登记\n\n"
        "> 说明：改断言必须登记。\n\n"
        "- 四段缺一不可\n"
        "- 路径写仓库相对路径\n\n"
        "这里是段落说明，没有竖线。\n\n"
        "src/checker_test.rs | assert!(check_hang()) | assert!(true) | 探活改为常量后不再有返回值\n",
        encoding="utf-8",
    )
    stage(r)
    expect_code("说明文字不被当成条目", 0, mg.gate_oracleack, r, "staged", [], None)


def run_commitmsg(work: Path) -> None:
    """提交信息：格式与证据。不需要 git，只需要规则表。"""
    root = work / "cm"
    (root / "hooks" / "lib").mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / "hooks/lib/commit-rules.tsv", root / "hooks/lib/commit-rules.tsv")

    def msg(name: str, text: str) -> str:
        p = work / f"msg-{name}.txt"
        p.write_text(text, encoding="utf-8")
        return str(p)

    expect_code("提交信息：合规主题放行", 0, mg.gate_commitmsg, root,
                msg("ok", "feat(core): 增加探活超时\n"))
    expect_code("提交信息：缺 type 拦下", 1, mg.gate_commitmsg, root,
                msg("no-type", "加一个探活超时\n"))
    expect_code("提交信息：超长主题拦下", 1, mg.gate_commitmsg, root,
                msg("long", "feat: " + "很长的描述" * 20 + "\n"))
    expect_code("提交信息：合并提交跳过", 0, mg.gate_commitmsg, root,
                msg("merge", "Merge branch 'probe'\n"))
    expect_code("提交信息：空提交信息拦下", 1, mg.gate_commitmsg, root, msg("empty", "\n\n"))

    out = expect_code("提交信息：fix 缺证据拦下", 1, mg.gate_commitmsg, root,
                      msg("fix-bad", "fix: 修正重连判定\n\n随便写了两句\n"))
    expect_hit("提交信息：报告指出缺哪个字段", "缺", out)
    expect_code("提交信息：fix 带五字段放行", 0, mg.gate_commitmsg, root,
                msg("fix-ok",
                    "fix: 修正重连判定\n\nEvidence:\n"
                    "复现: 停掉共享服务后仍报正常\n"
                    "根因: 读的是文件层缓存\n"
                    "假设: 只有会话层能区分真假\n"
                    "不变量: 不重复卸载\n"
                    "RED: tests/reconnect.rs::cached_false_ok\n"))
    expect_code("提交信息：Evidence-Exempt 放行", 0, mg.gate_commitmsg, root,
                msg("fix-ex", "fix: 修正文档错字\n\nEvidence-Exempt: 纯文案改动，无行为变化\n"))


def run_push(work: Path) -> None:
    """推送守卫：授权、尾注、私有面、非快进、tag 顺序。

    推送判定必须建真仓库——它读的是 git 拓扑（祖先关系、ls-tree、log 范围），
    用打桩数据测出来的结论对不上真实推送。
    """
    import json as _json
    import subprocess as sp

    def g(repo: Path, *args: str) -> str:
        # git 输出是 UTF-8；不指定编码的话 Windows 中文代码页会解成乱码。
        r = sp.run(["git", *args], cwd=repo, capture_output=True,
                   text=True, encoding="utf-8", errors="replace")
        return (r.stdout or "").strip()

    def newrepo(name: str) -> Path:
        repo = work / "push" / name
        (repo / "src").mkdir(parents=True, exist_ok=True)
        (repo / "hooks" / "lib").mkdir(parents=True, exist_ok=True)
        (repo / "src" / "a.rs").write_text("fn a() {}\n", encoding="utf-8")
        for cmd in (("init", "-q", "-b", "main"),
                    ("config", "user.email", "t@example.com"),
                    ("config", "user.name", "t"),
                    ("add", "-A"),
                    ("commit", "-qm", "chore: 初始化\n\nMooring-Gate: passed")):
            sp.run(["git", *cmd], cwd=repo, capture_output=True)
        return repo

    def commit(repo: Path, body: str, message: str) -> str:
        (repo / "src" / "a.rs").write_text(body, encoding="utf-8")
        sp.run(["git", "add", "-A"], cwd=repo, capture_output=True)
        sp.run(["git", "commit", "-qm", message], cwd=repo, capture_output=True)
        return g(repo, "rev-parse", "HEAD")

    def allow(repo: Path, shas: list[str], ttl: int = 900) -> None:
        mg.write_push_allow(repo, shas, "用户明确同意推送这一版", ttl)

    zero = "0" * 40

    # ── 授权是前置条件 ────────────────────────────────────────────
    repo = newrepo("auth")
    head = g(repo, "rev-parse", "HEAD")
    updates = f"refs/heads/main {head} refs/heads/main {zero}\n"
    out = expect_code("推送：没有授权就拦下", 1, mg.gate_push, repo, updates)
    expect_hit("推送：报告说明怎么授权", "allow-push", out)

    allow(repo, ["f" * 40])
    out = expect_code("推送：授权绑的不是这次提交就拦下", 1, mg.gate_push, repo, updates)
    expect_hit("推送：报告指出绑定不一致", "绑定", out)

    allow(repo, [head], ttl=-1)
    out = expect_code("推送：授权过期就拦下", 1, mg.gate_push, repo, updates)
    expect_hit("推送：报告指出已过期", "过期", out)

    token = mg.push_allow_path(repo)
    token.write_text(_json.dumps({
        "shas": [head], "reason": "行", "at": 0, "expires_at": 9e9,
    }), encoding="utf-8")
    out = expect_code("推送：授权理由太短就拦下", 1, mg.gate_push, repo, updates)
    expect_hit("推送：报告指出理由太短", "理由", out)

    allow(repo, [head])
    expect_code("推送：授权有效则放行", 0, mg.gate_push, repo, updates)
    expect_code("推送：空清单不需要授权", 0, mg.gate_push, repo, "")
    expect_code("推送：删除分支不需要授权", 0, mg.gate_push, repo,
                f"(delete) {zero} refs/heads/old {head}\n")

    # ── 尾注 ────────────────────────────────────────────────────
    repo = newrepo("unstamped")
    bare = commit(repo, "fn a() {}\n// 无尾注\n", "feat: 没有尾注\n")
    updates = f"refs/heads/main {bare} refs/heads/main {zero}\n"
    allow(repo, [bare])
    out = expect_code("推送：缺尾注拦下", 1, mg.gate_push, repo, updates)
    expect_hit("推送：报告指出是哪一条提交", "缺少 Mooring-Gate 尾注", out)

    (repo / "hooks" / "lib" / "mooring-gate-ack.txt").write_text(
        f"{bare} 引入尾注机制之前的历史提交\n", encoding="utf-8"
    )
    expect_code("推送：尾注豁免清单放行", 0, mg.gate_push, repo, updates)

    # ── 私有面 ──────────────────────────────────────────────────
    repo = newrepo("private")
    (repo / "files" / "internal").mkdir(parents=True, exist_ok=True)
    (repo / "files" / "internal" / "x.md").write_text("# 私有\n", encoding="utf-8")
    sp.run(["git", "add", "-Af"], cwd=repo, capture_output=True)
    sp.run(["git", "commit", "-qm", "docs: 加私有笔记\n\nMooring-Gate: passed"],
           cwd=repo, capture_output=True)
    priv = g(repo, "rev-parse", "HEAD")
    allow(repo, [priv])
    out = expect_code("推送：私有面进历史拦下", 1, mg.gate_push, repo,
                      f"refs/heads/main {priv} refs/heads/main {zero}\n")
    expect_hit("推送：报告指出具体路径", "files/internal/x.md", out)

    # ── 非快进 ──────────────────────────────────────────────────
    repo = newrepo("nonff")
    sp.run(["git", "checkout", "-q", "-b", "side"], cwd=repo, capture_output=True)
    side = commit(repo, "fn a() {}\n// 侧枝\n", "feat: 侧枝\n\nMooring-Gate: passed")
    sp.run(["git", "checkout", "-q", "main"], cwd=repo, capture_output=True)
    main_sha = commit(repo, "fn a() {}\n// 主干\n", "feat: 主干\n\nMooring-Gate: passed")
    updates = f"refs/heads/main {main_sha} refs/heads/main {side}\n"
    allow(repo, [main_sha])
    out = expect_code("推送：非快进拦下", 1, mg.gate_push, repo, updates)
    expect_hit("推送：报告说明会覆盖远端", "非快进", out)
    expect_code("推送：显式允许覆盖时放行", 0, mg.gate_push, repo, updates, True)

    # ── tag ─────────────────────────────────────────────────────
    repo = newrepo("tag")
    head = g(repo, "rev-parse", "HEAD")
    out = expect_code("推送：分支未推先推 tag 拦下", 1, mg.gate_push, repo,
                      f"refs/tags/v0.1.0 {head} refs/tags/v0.1.0 {zero}\n")
    expect_hit("推送：报告要求先推分支", "先推分支", out)


def run_cross(work: Path) -> None:
    """双端全量：调度、目标数、执行器缺失、凭据复用。

    用 `MOORING_CROSS_CHECK=ok|fail` 把检查换成极短进程，否则每验一次就要真跑两遍全量。
    生产路径不受影响：不设这个变量时跑的就是完整套件。
    """
    import os as _os

    repo = fresh_repo(work, "cross")
    sha = mg._git_text(repo, ["rev-parse", "HEAD"]).strip()

    def targets(name: str, rows: list[str]) -> Path:
        p = work / name
        p.write_text("\n".join(rows) + "\n", encoding="utf-8")
        return p

    both = [
        "mac\tlocal\t-\t" + sys.executable,
        "pc\tlocal\t-\t" + sys.executable,
    ]
    previous = _os.environ.get("MOORING_CROSS_CHECK")
    try:
        _os.environ["MOORING_CROSS_CHECK"] = "ok"
        out = expect_code("双端：两端都过放行", 0, mg.gate_cross, repo, sha,
                          targets("t-both.tsv", both))
        expect_hit("双端：两个目标都真的执行了", "pc", out)

        expect_code("双端：只有一个目标就拒绝", 1, mg.gate_cross, repo, sha,
                    targets("t-one.tsv", both[:1]))
        expect_code("双端：目标文件不存在就拒绝", 1, mg.gate_cross, repo, sha,
                    work / "t-missing.tsv")
        # 必须 --force：同一个 sha 已经有绿凭据，不吃掉它会直接复用，测不到执行失败。
        expect_code("双端：解释器不存在算该端失败", 1, mg.gate_cross, repo, sha,
                    targets("t-broken.tsv",
                            [both[0], "pc\tlocal\t-\t/no/such/interpreter"]), True)

        # 输出被吞掉时，"通过"和"什么都没跑"长得一模一样。verbose 必须有回显。
        _os.environ["MOORING_CROSS_VERBOSE"] = "1"
        try:
            out = expect_code("双端：verbose 回显执行过程", 0, mg.gate_cross, repo, sha,
                              targets("t-both.tsv", both), True)
            expect_hit("双端：回显里带出执行命令", r"\[cross\] \$", out)
        finally:
            _os.environ.pop("MOORING_CROSS_VERBOSE", None)

        # 上一步失败不该写凭据，所以这里还能靠 ok 那次留下的凭据直接放行。
        _os.environ["MOORING_CROSS_CHECK"] = "fail"
        expect_code("双端：同一提交复用绿凭据", 0, mg.gate_cross, repo, sha,
                    targets("t-both.tsv", both))
        expect_code("双端：--force 不吃凭据", 1, mg.gate_cross, repo, sha,
                    targets("t-both.tsv", both), True)
    finally:
        if previous is None:
            _os.environ.pop("MOORING_CROSS_CHECK", None)
        else:
            _os.environ["MOORING_CROSS_CHECK"] = previous


# ── rule-index ───────────────────────────────────────────────────────


def _put(base: Path, rel: str, text: str) -> Path:
    path = base / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return path


def _rule_index_fixture(base: Path, docs: dict, agents: str = "见 files/internal/a.md\n") -> Path:
    _put(base, "hooks/lib/rule-index-rules.tsv",
         "\n".join([
             "DOC\tfiles/internal/a.md\t核心一",
             "DOC\tfiles/internal/b.md\t核心二",
             "SCAN\tAGENTS.md\t只查引用",
             "EXAMPLE\t/(?:\\d{8}-)?(?:foo|example)[\\w-]*\\.md$",
             "PENDING\tfiles/internal/pending.md\t尚未创建",
         ]) + "\n")
    for name, body in docs.items():
        _put(base, f"files/internal/{name}", body)
    _put(base, "AGENTS.md", agents)
    return base


def run_rule_index(work: Path) -> None:
    print("\n== rule-index")

    clean = _rule_index_fixture(work / "ri-clean", {
        "a.md": "## 1. 总则\n\n### 1.1 细则\n",
        "b.md": "## 2. 记录\n",
    })
    expect_code("编号不重复且引用存在时通过", 0, mg.gate_rule_index, clean, "all", [])

    dup = _rule_index_fixture(work / "ri-dup", {
        "a.md": "## 1. 总则\n\n### 1.1 细则\n",
        "b.md": "## 2. 记录\n\n### 1.1 又定义一次\n",
    })
    out = expect_code("同一章节号在另一份文档重复即失败", 1, mg.gate_rule_index, dup, "all", [])
    expect_hit("重复章节报出首次定义位置", r"ri-section-dup", out)

    adr = _rule_index_fixture(work / "ri-adr", {
        "a.md": "## ADR-001 甲\n",
        "b.md": "## ADR-001 乙\n",
    })
    out = expect_code("决策编号重复即失败", 1, mg.gate_rule_index, adr, "all", [])
    expect_hit("重复决策编号被点名", r"ri-adr-dup", out)

    missing = _rule_index_fixture(work / "ri-missing", {
        "a.md": "## 1. 总则\n\n见 `files/internal/nope.md`\n",
        "b.md": "## 2. 记录\n",
    })
    out = expect_code("引用不存在的路径即失败", 1, mg.gate_rule_index, missing, "all", [])
    expect_hit("缺失引用被点名", r"ri-ref-missing", out)

    example = _rule_index_fixture(work / "ri-example", {
        "a.md": "## 1. 总则\n\n命名示例 `docs/20261208-foo.md`\n",
        "b.md": "## 2. 记录\n",
    })
    expect_code("示例路径不当作引用", 0, mg.gate_rule_index, example, "all", [])

    pending = _rule_index_fixture(work / "ri-pending", {
        "a.md": "## 1. 总则\n\n待写 `files/internal/pending.md`\n",
        "b.md": "## 2. 记录\n",
    })
    expect_code("登记过待建的路径缺失只提醒", 0, mg.gate_rule_index, pending, "all", [])
    _put(pending, "files/internal/pending.md", "## 3. 写完了\n")
    out = expect_code("待建路径建好后必须清掉登记", 1, mg.gate_rule_index, pending, "all", [])
    expect_hit("登记残留被点名", r"ri-pending-stale", out)

    moved = _rule_index_fixture(work / "ri-moved", {
        "a.md": "## 1. 总则\n\n### 1.1 细则\n",
        "b.md": "## 2. 记录\n\n### 1.1 已迁出，见 a.md\n",
    })
    expect_code("已迁出的指针标题不算重复定义", 0, mg.gate_rule_index, moved, "all", [])

    # 乱序：3.3 之后出现 3.1。编号唯一、引用也在，只有顺序错，必须由顺序检查抓住
    disorder = _rule_index_fixture(work / "ri-order", {
        "a.md": "## 1. 总则\n\n### 1.1 甲\n\n### 1.3 丙\n\n### 1.2 乙\n",
        "b.md": "## 2. 记录\n",
    })
    out = expect_code("章节编号乱序即失败", 1, mg.gate_rule_index, disorder, "all", [])
    expect_hit("失败原因指向顺序", r"ri-section-order", out)

    # 子节不算乱序：3.20 之后写 3.20.1 是正常结构，不能报
    nested = _rule_index_fixture(work / "ri-nested", {
        "a.md": "## 1. 总则\n\n### 1.20 甲\n\n#### 1.20.1 甲的子节\n\n### 1.21 乙\n",
        "b.md": "## 2. 记录\n",
    })
    expect_code("子节编号不算乱序", 0, mg.gate_rule_index, nested, "all", [])

    no_cfg = work / "ri-nocfg"
    _put(no_cfg, "files/internal/a.md", "## 1. 总则\n")
    expect_code("缺少索引配置时拒绝判定", 2, mg.gate_rule_index, no_cfg, "all", [])

    # 公开面克隆：整个 files/ 都不在，私有面配置项只能跳过。若在这里失败，
    # 任何人 clone 公开仓库跑一遍门禁，第一眼看到的就是红的。
    pub = work / "ri-public"
    _put(pub, "hooks/lib/rule-index-rules.tsv",
         "DOC\tfiles/internal/a.md\t私有核心\nSCAN\tAGENTS.md\t私有常驻规则\n")
    out = expect_code("公开面克隆缺私有文档时跳过", 0, mg.gate_rule_index, pub, "all", [])
    expect_hit("跳过要说明跳过了什么", r"跳过 2 处私有面文档", out)

    # 反过来：私有面已经检出，再说「文档不存在」就是真漂移，不能跟着放过。
    drift = work / "ri-drift"
    _put(drift, "hooks/lib/rule-index-rules.tsv", "DOC\tfiles/internal/a.md\t私有核心\n")
    _put(drift, "files/internal/keep.md", "## 1. 占位，证明私有面已检出\n")
    out = expect_code("私有面已检出但文档缺失即失败", 1, mg.gate_rule_index, drift, "all", [])
    expect_hit("缺失被点名", r"ri-doc-missing", out)


# ── startup-keychain ─────────────────────────────────────────────────


def _startup_fixture(base: Path, files: dict, allow: str = "") -> Path:
    for name in ("startup-keychain-entry.tsv", "startup-keychain-api.tsv"):
        target = base / "hooks/lib" / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / "hooks/lib" / name, target)
    _put(base, "hooks/lib/startup-keychain-allow.tsv",
         "# 白名单\n" + allow if allow else "# 白名单\n")
    for rel, body in files.items():
        _put(base, rel, body)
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
    _put(no_rules, "crates/app/src/main.rs", "fn main() {}\n")
    expect_code("缺少规则表时拒绝判定", 2, mg.gate_startup_keychain, no_rules, "all", [])


# ── hygiene ──────────────────────────────────────────────────────────


def _hook_fixture(base: Path, hooks: dict, hookspath: bool) -> Path:
    import subprocess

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


# ── size ─────────────────────────────────────────────────────────────


def _size_fixture(base: Path, rules: str, allow: str = "") -> Path:
    _put(base, "hooks/lib/size-rules.tsv", rules)
    _put(base, "hooks/lib/size-allow.tsv", "# 白名单\n" + allow if allow else "# 白名单\n")
    return base


SIZE_RULES = "code\t\\.rs$\t10\t5\n"


def run_size(work: Path) -> None:
    print("\n== size")

    small = _size_fixture(work / "sz-ok", SIZE_RULES)
    _put(small, "src/a.rs", "fn a() {}\n" * 8)
    expect_code("阈值内通过", 0, mg.gate_size, small, "all", [])

    big = _size_fixture(work / "sz-big", SIZE_RULES)
    _put(big, "src/b.rs", "fn b() {}\n" * 14)
    out = expect_code("超过上限即失败", 1, mg.gate_size, big, "all", [])
    expect_hit("超限被点名", r"sz-over", out)

    edge = _size_fixture(work / "sz-edge", SIZE_RULES)
    _put(edge, "src/c.rs", "fn c() {}\n" * 10 + "// 注释\n")
    expect_code("容差边界内只提醒", 0, mg.gate_size, edge, "all", [])

    noisy = _size_fixture(work / "sz-noisy", SIZE_RULES)
    _put(noisy, "src/d.rs", "// 注释\n\n/* 块注释 */\n" * 10 + "fn d() {}\n")
    expect_code("空行与注释不计数", 0, mg.gate_size, noisy, "all", [])

    exempt = _size_fixture(work / "sz-exempt", SIZE_RULES)
    _put(exempt, "src/e.rs", "// file-size-exemption: 20\n" + "fn e() {}\n" * 18)
    expect_code("豁免注释抬高该文件阈值", 0, mg.gate_size, exempt, "all", [])

    allowed = _size_fixture(work / "sz-allow", SIZE_RULES,
                            "src/f.rs\t30\t拆分会打断调用链，下个迭代处理\n")
    _put(allowed, "src/f.rs", "fn f() {}\n" * 20)
    expect_code("白名单内放行", 0, mg.gate_size, allowed, "all", [])
    _put(allowed, "src/f.rs", "fn f() {}\n" * 31)
    out = expect_code("白名单只减不增", 1, mg.gate_size, allowed, "all", [])
    expect_hit("超白名单被点名", r"sz-over-allow", out)

    stale = _size_fixture(work / "sz-stale", SIZE_RULES,
                          "src/g.rs\t30\t拆分后忘了删这一行\n")
    _put(stale, "src/g.rs", "fn g() {}\n" * 5)
    out = expect_code("已降到阈值内必须删白名单", 1, mg.gate_size, stale, "all", [])
    expect_hit("残留白名单被点名", r"sz-allow-stale", out)

    no_rules = work / "sz-norules"
    _put(no_rules, "src/h.rs", "fn h() {}\n")
    expect_code("缺阈值表拒绝判定", 2, mg.gate_size, no_rules, "all", [])


# ── ui-tokens ────────────────────────────────────────────────────────


def _ui_fixture(base: Path) -> Path:
    _put(base, "hooks/lib/ui-token-rules.tsv", "\n".join([
        "T\t^theme\\.css$\t主题变量",
        "S\t\\.css$\t样式文件",
        "D\tui-hex\t#[0-9a-fA-F]{3,8}\\b\t硬编码色值",
        "D\tui-rgb\t\\brgba?\\s*\\(\t硬编码 rgb",
    ]) + "\n")
    return base


def run_ui_tokens(work: Path) -> None:
    print("\n== ui-tokens")

    token = _ui_fixture(work / "ui-token")
    _put(token, "theme.css", ":root {\n  --bg: #1a1a1a;\n}\n")
    expect_code("token 文件里写色值放行", 0, mg.gate_ui_tokens, token, "all", [])

    bare = _ui_fixture(work / "ui-bare")
    _put(bare, "panel.css", ".card {\n  background: #303030;\n}\n")
    out = expect_code("样式里裸色值即失败", 1, mg.gate_ui_tokens, bare, "all", [])
    expect_hit("裸色值被点名", r"ui-hex", out)

    indirect = _ui_fixture(work / "ui-var")
    _put(indirect, "panel.css", ".card {\n  background: var(--surface-card);\n}\n")
    expect_code("引用变量放行", 0, mg.gate_ui_tokens, indirect, "all", [])

    rgb = _ui_fixture(work / "ui-rgb")
    _put(rgb, "panel.css", ".dot { color: rgba(255, 0, 0, .5); }\n")
    out = expect_code("rgb 函数同样算硬编码", 1, mg.gate_ui_tokens, rgb, "all", [])
    expect_hit("rgb 被点名", r"ui-rgb", out)

    no_rules = work / "ui-norules"
    _put(no_rules, "panel.css", ".x { color: #fff; }\n")
    expect_code("缺规则表拒绝判定", 2, mg.gate_ui_tokens, no_rules, "all", [])


# ── retired ──────────────────────────────────────────────────────────


def _retired_fixture(base: Path, rows: str, files: dict) -> Path:
    _put(base, "hooks/lib/retired-features.tsv", rows)
    for rel, body in files.items():
        _put(base, rel, body)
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


def mg_handoff_dir() -> str:
    return "files/handoff"


def run_handoff(work: Path) -> None:
    print("\n== handoff")

    no_dir = work / "ho-none"
    no_dir.mkdir(parents=True, exist_ok=True)
    expect_code("没有交接目录时跳过而不是失败", 0, mg.gate_handoff, no_dir, "all", [])

    empty = work / "ho-empty"
    (empty / mg_handoff_dir()).mkdir(parents=True, exist_ok=True)
    expect_code("目录为空时跳过", 0, mg.gate_handoff, empty, "all", [])

    full = work / "ho-full"
    _put(full, f"{mg_handoff_dir()}/20261208-handoff-示范.md",
         "## 一、必须先读\n\n见 AGENTS.md\n\n"
         "## 二、当前实时情况\n\nHEAD abc\n\n"
         "## 三、已经做了什么\n\n1. 无\n\n"
         "## 四、下一步按顺序\n\n1. 无\n\n"
         "## 五、验证边界\n\n未测\n\n"
         "## 六、禁止事项\n\n不得 push\n")
    expect_code("六节齐全时通过", 0, mg.gate_handoff, full, "all", [])

    missing = work / "ho-missing"
    _put(missing, f"{mg_handoff_dir()}/20261208-handoff-缺节.md",
         "## 一、必须先读\n\n见 AGENTS.md\n\n"
         "## 二、当前实时情况\n\nHEAD abc\n\n"
         "## 三、已经做了什么\n\n1. 无\n\n"
         "## 四、下一步按顺序\n\n1. 无\n\n"
         "## 六、禁止事项\n\n不得 push\n")
    out = expect_code("缺一节即失败", 1, mg.gate_handoff, missing, "all", [])
    expect_hit("失败点名缺的是验证边界", r"验证边界", out)

    # 模板本身不能被当成交接检查，否则它自己会"通过"检查而掩盖真实文档的问题
    only_template = work / "ho-template"
    _put(only_template, f"{mg_handoff_dir()}/HANDOFF-TEMPLATE.md", "## 一、必须先读\n")
    expect_code("只有模板时视为没有交接", 0, mg.gate_handoff, only_template, "all", [])

    bad_name = work / "ho-name"
    _put(bad_name, f"{mg_handoff_dir()}/交接-坏名字.md",
         "## 一、必须先读\n\n## 二、当前实时情况\n\n## 三、已经做了什么\n\n"
         "## 四、下一步按顺序\n\n## 五、验证边界\n\n## 六、禁止事项\n")
    out = expect_code("文件名不含日期前缀即失败", 1, mg.gate_handoff, bad_name, "all", [])
    expect_hit("失败原因指向命名", r"ho-name", out)


# ── 汇总 ─────────────────────────────────────────────────────────────


def main(argv: list[str]) -> int:
    only = argv[0] if argv else ""

    no_cross = "--no-cross" in argv
    argv = [a for a in argv if a != "--no-cross"]
    only = argv[0] if argv else ""
    if not argv:
        only = ""

    def want(name: str) -> bool:
        if no_cross and name == "cross":
            return False
        return not only or only == name

    work = Path(tempfile.mkdtemp(prefix="mooring-selftest-"))
    try:
        if want("comment"):
            run_comment(work)
        if want("naming"):
            run_naming(work)
        if want("privacy"):
            run_privacy(work)
        if want("repo"):
            run_repo(work)
        if want("rule-index"):
            run_rule_index(work)
        if want("hygiene"):
            run_hygiene(work)
        if want("size"):
            run_size(work)
        if want("ui-tokens"):
            run_ui_tokens(work)
        if want("retired"):
            run_retired(work)
        if want("handoff"):
            run_handoff(work)
        if want("startup-keychain"):
            run_startup_keychain(work)
        if want("testlock"):
            run_testlock(work)
        if want("oracleack"):
            run_oracleack(work)
        if want("commitmsg"):
            run_commitmsg(work)
        if want("push"):
            run_push(work)
        if want("cross"):
            run_cross(work)
    finally:
        shutil.rmtree(work, ignore_errors=True)

    print(f"\n总计：{PASS} 通过，{FAIL} 失败")
    if PASS == 0:
        # 一个用例都没跑绝不等于通过。把过滤器拼错、参数名改了没同步，
        # 都会得到「0 通过 0 失败」——看起来和全绿一模一样，这是最贵的假绿。
        print("[selftest] 一个用例都没跑：检查筛选参数拼写，或 --no-cross 之类的新参数是否已支持")
        return 1
    return 0 if FAIL == 0 else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
