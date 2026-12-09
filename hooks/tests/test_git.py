"""git 类门禁的用例：testlock / oracleack / commitmsg / push / cross。

这些要么建真仓库（push 读 git 拓扑），要么读规则表与提交信息，
从 _support 拿最小仓库夹具。
"""

from __future__ import annotations

import shutil
import sys
from pathlib import Path

import cross_run as cr

from _support import (
    ROOT,
    bad,
    expect_code,
    expect_hit,
    fresh_repo,
    mg,
    msgfile,
    ok,
    stage,
)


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
    """双端全量：调度、目标数、执行器缺失、凭据复用，以及 Rust 段的失败边界。

    用 `MOORING_CROSS_CHECK=ok|fail` 把检查换成极短进程，否则每验一次就要真跑两遍全量。
    生产路径不受影响：不设这个变量时跑的就是完整套件。
    Rust 段单独验：夹具树里没有 Cargo.toml，所以不受那个短路口令影响。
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

        # Rust 段：无 manifest 才是「无此项」；有 manifest 就必须真有工具链、真编过。
        plain = work / "rust-plain"
        plain.mkdir(parents=True, exist_ok=True)
        expect_code("交叉：树里没有 Cargo.toml 时空过", 0, cr.run_rust, plain)

        manifest = work / "rust-manifest"
        manifest.mkdir(parents=True, exist_ok=True)
        (manifest / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
        out = expect_code("交叉：有 manifest 缺工具链判失败", 4, cr.run_rust,
                          manifest, "/no/such/cargo")
        expect_hit("交叉：缺工具链要指名缺的是什么", "找不到 cargo", out)

        # 用解释器冒充 cargo：参数被当成脚本名，必然非零退出，验证失败会被上报。
        out = expect_code("交叉：编译失败判失败", 5, cr.run_rust, manifest,
                          sys.executable)
        expect_hit("交叉：失败要指出挂在哪一步", r"cargo build", out)

        fake_home = work / "rust-home"
        fake_bin = fake_home / ".cargo" / "bin"
        fake_bin.mkdir(parents=True, exist_ok=True)
        fake_cargo = fake_bin / "cargo"
        fake_cargo.write_text("#!/bin/sh\n", encoding="utf-8")
        found = cr.resolve_cargo(home=fake_home, path_env="")
        if found == str(fake_cargo):
            ok("交叉：PATH 上没有 cargo 时回落到家目录")
        else:
            bad("交叉：PATH 上没有 cargo 时回落到家目录", f"解析结果 {found!r}")
    finally:
        if previous is None:
            _os.environ.pop("MOORING_CROSS_CHECK", None)
        else:
            _os.environ["MOORING_CROSS_CHECK"] = previous


def run_mirror(work: Path) -> None:
    """镜像门禁：状态文件是本机清单的快照，门禁只比它，不联网。

    用例都在夹具树里跑，不碰真工作区——这道门禁一旦判错，人就会去删状态文件，
    而不是去查到底哪个文件没同步。
    """
    print("\n== mirror")
    import os as _os
    import subprocess as sp

    fixture = work / "mirror-proj"
    (fixture / "scripts").mkdir(parents=True, exist_ok=True)
    (fixture / "hooks" / "lib").mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / "scripts" / "pc_mirror.py", fixture / "scripts" / "pc_mirror.py")
    shutil.copy(ROOT / "hooks" / "lib" / "mirror-rules.tsv",
                fixture / "hooks" / "lib" / "mirror-rules.tsv")
    (fixture / "README.md").write_text("# 夹具\n", encoding="utf-8")

    state = work / "mirror-state.json"
    config = work / "mirror-config.tsv"
    keys = ("MOORING_MIRROR_CONFIG", "MOORING_MIRROR_STATE")
    previous = {key: _os.environ.get(key) for key in keys}
    try:
        _os.environ["MOORING_MIRROR_STATE"] = str(state)
        _os.environ["MOORING_MIRROR_CONFIG"] = str(work / "absent.tsv")
        expect_code("没配镜像目标时跳过", 0, mg.gate_mirror, fixture, "all", [])

        config.write_text("pc\tssh\tuser@host\tE:/Mooring\tpython\n", encoding="utf-8")
        _os.environ["MOORING_MIRROR_CONFIG"] = str(config)
        expect_code("从未同步过就报没同步", 1, mg.gate_mirror, fixture, "all", [])

        stamp = sp.run(
            [sys.executable, str(fixture / "scripts" / "pc_mirror.py"), "stamp"],
            capture_output=True, text=True,
        )
        if stamp.returncode != 0:
            bad("记录本机清单", (stamp.stderr or stamp.stdout).strip()[:200])
        else:
            ok("记录本机清单")
        expect_code("记录之后判一致", 0, mg.gate_mirror, fixture, "all", [])

        (fixture / "README.md").write_text("# 夹具\n改了\n", encoding="utf-8")
        out = expect_code("改过没同步被拦", 1, mg.gate_mirror, fixture, "all", [])
        expect_hit("指出是哪个文件没同步", r"README\.md", out)

        (fixture / "README.md").write_text("# 夹具\n", encoding="utf-8")
        (fixture / "新增.txt").write_text("hello\n", encoding="utf-8")
        out = expect_code("新增文件没同步被拦", 1, mg.gate_mirror, fixture, "all", [])
        expect_hit("指出是哪个文件是新的", r"新增\.txt", out)
    finally:
        for key, value in previous.items():
            if value is None:
                _os.environ.pop(key, None)
            else:
                _os.environ[key] = value
