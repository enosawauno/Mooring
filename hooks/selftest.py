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


# ── 汇总 ─────────────────────────────────────────────────────────────


def main(argv: list[str]) -> int:
    only = argv[0] if argv else ""

    def want(name: str) -> bool:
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
        if want("testlock"):
            run_testlock(work)
        if want("oracleack"):
            run_oracleack(work)
    finally:
        shutil.rmtree(work, ignore_errors=True)

    print(f"\n总计：{PASS} 通过，{FAIL} 失败")
    return 0 if FAIL == 0 else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
