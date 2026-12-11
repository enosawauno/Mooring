#!/usr/bin/env python3
"""Mooring 门禁反向测试。

每道门禁至少要有一条「违规输入确实失败」的用例，否则这道门禁等于没有。
用例正文在 hooks/selftest/*.txt，自动枚举时被跳过（否则每次提交都会自己拦自己）。

用例本体按门禁类别分在 hooks/tests/ 下：
    test_static.py  comment / naming / privacy / repo / surface / deps / danger
    test_git.py     testlock / oracleack / commitmsg / push / cross
    test_docs.py    rule-index / handoff
    test_scan.py    startup-keychain / hygiene / size / ui-tokens / retired / dev
共享夹具（计数、断言、临时仓库）在 tests/_support.py。

    python3 hooks/selftest.py            测全部
    python3 hooks/selftest.py comment    只测一道
"""

from __future__ import annotations

import shutil
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent / "tests"))

import _support  # noqa: E402
import test_docs  # noqa: E402
import test_git  # noqa: E402
import test_scan  # noqa: E402
import test_static  # noqa: E402

RUNNERS = {
    "comment": test_static.run_comment,
    "naming": test_static.run_naming,
    "privacy": test_static.run_privacy,
    "repo": test_static.run_repo,
    "surface": test_static.run_surface,
    "deps": test_static.run_deps,
    "danger": test_static.run_danger,
    "release": test_static.run_release,
    "rule-index": test_docs.run_rule_index,
    "handoff": test_docs.run_handoff,
    "startup-keychain": test_scan.run_startup_keychain,
    "hygiene": test_scan.run_hygiene,
    "size": test_scan.run_size,
    "ui-tokens": test_scan.run_ui_tokens,
    "retired": test_scan.run_retired,
    "dev": test_scan.run_dev,
    "testlock": test_git.run_testlock,
    "oracleack": test_git.run_oracleack,
    "commitmsg": test_git.run_commitmsg,
    "push": test_git.run_push,
    "cross": test_git.run_cross,
    "mirror": test_git.run_mirror,
}


def main(argv: list[str]) -> int:
    no_cross = "--no-cross" in argv
    argv = [a for a in argv if a != "--no-cross"]
    only = argv[0] if argv else ""

    def want(name: str) -> bool:
        if no_cross and name == "cross":
            return False
        return not only or only == name

    work = Path(tempfile.mkdtemp(prefix="mooring-selftest-"))
    try:
        for name, fn in RUNNERS.items():
            if want(name):
                fn(work)
    finally:
        shutil.rmtree(work, ignore_errors=True)

    passed, failed = _support.summary()
    print(f"\n总计：{passed} 通过，{failed} 失败")
    if passed == 0:
        # 一个用例都没跑绝不等于通过。把过滤器拼错、参数名改了没同步，
        # 都会得到「0 通过 0 失败」——看起来和全绿一模一样，这是最贵的假绿。
        print("[selftest] 一个用例都没跑：检查筛选参数拼写，或 --no-cross 之类的新参数是否已支持")
        return 1
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
