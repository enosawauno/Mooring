"""门禁自测的共享夹具。

各门禁的用例分在 hooks/tests/test_*.py，这里只放它们共用的东西：
计数、断言、临时文件与最小 git 仓库。用例正文不在这里。

PASS/FAIL 必须是模块级全局，由 ok/bad 各自累加——若各用例文件各存一份，
汇总数就对不上，而且「0 例也退出 0」的假绿会重新长出来。
"""

from __future__ import annotations

import contextlib
import io
import shutil
import subprocess as sp
import sys
from pathlib import Path

# 让用例文件无论从入口还是单文件导入，都能找到 hooks/ 下的 mooring_gate。
_HOOKS = Path(__file__).resolve().parent.parent
for _p in (str(_HOOKS), str(_HOOKS / "tests")):
    if _p not in sys.path:
        sys.path.insert(0, _p)

import mooring_gate as mg  # noqa: E402

ROOT = _HOOKS.parent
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
        sp.run(cmd, cwd=repo, check=False, capture_output=True)
    return repo


def stage(repo: Path) -> None:
    sp.run(["git", "add", "-A"], cwd=repo, check=False, capture_output=True)


def msgfile(base: Path, name: str, body: str) -> str:
    p = base / name
    p.write_text(body.rstrip("\n") + "\n", encoding="utf-8")
    return str(p)


def put(base: Path, rel: str, text: str) -> Path:
    path = base / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return path


def summary() -> tuple[int, int]:
    return PASS, FAIL
