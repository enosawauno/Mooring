"""dev 重启门禁：改完必须重启 dev，且安装版必须先完全退出。

为什么单独一个文件：`gate_extras.py` 也到了脚本规模上限。这道门禁的输入是暂存区
与进程表、不依赖别的门禁的内部状态，搬出来零风险。

基础设施（Report / _git）从主文件导入。调用方向是单向的：主文件在分发处延迟导入
`gate_extras`，`gate_extras` 在顶层导入本模块——运行时主文件已加载完成。
"""

from __future__ import annotations

import json as _json
import os as _os
import subprocess as _subprocess
import sys
from pathlib import Path

from mooring_gate import Report, _git

DEV_MARKER = "target/tmp/dev-session.json"
# 文件系统的时间粒度可能是 1 秒；给两秒余量，否则刚改完就重启也会被判「没重启」。
DEV_TOLERANCE_MS = 2000
# 挂载与扫描辅助进程跑的是同一个二进制，几十毫秒就走。把它们当成「另一个实例」，
# 这道门禁就会时灵时不灵。
DEV_HELPER_FLAGS = ("--smb-mount-helper", "--smb-list-helper")


def load_dev_rules(root: Path) -> tuple[list[str], list[str]]:
    """返回 (改动范围, 进程名)，两者都来自 hooks/lib/dev-rules.tsv。"""
    scope: list[str] = []
    binaries: list[str] = []
    path = root / "hooks/lib/dev-rules.tsv"
    if not path.is_file():
        return scope, binaries
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) < 2:
            continue
        kind, value = cols[0].strip(), cols[1].strip()
        if kind == "S":
            scope.append(value)
        elif kind == "B":
            binaries.append(value.lower())
    return scope, binaries


def dev_processes(binaries: list[str]) -> list[tuple[int, str]] | None:
    """(pid, 命令行)。按进程名认，不按路径——两端安装位置不同，名字是同一个。

    返回 `None` 表示进程表读不到（沙箱、受限 shell、系统工具缺失）。
    这不是「没有实例」，判不了就得说出来，不能当成通过。
    """
    wanted = {name.lower() for name in binaries}
    if not wanted:
        return []
    if _os.name == "nt":
        try:
            out = _subprocess.run(
                ["tasklist", "/FO", "CSV", "/NH"], capture_output=True, check=False
            )
        except OSError:
            return None
        found: list[tuple[int, str]] = []
        for row in out.stdout.decode("utf-8", "replace").splitlines():
            cols = row.replace('"', "").split(",")
            if len(cols) < 2:
                continue
            image, pid = cols[0].strip(), cols[1].strip()
            if image.lower() in wanted and pid.isdigit():
                found.append((int(pid), image))
        return found

    try:
        out = _subprocess.run(
            ["ps", "-Ao", "pid=,command="], capture_output=True, check=False
        )
    except OSError:
        out = None
    if out is None or out.returncode != 0:
        # 受限 shell 里 ps 会被挡（沙箱只放行部分二进制）。pgrep 按进程名精确匹配，
        # 拿不到命令行，但足够回答「有没有第二个实例」。
        return _dev_processes_by_name(wanted)
    found: list[tuple[int, str]] = []
    for line in out.stdout.decode("utf-8", "replace").splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) != 2 or not parts[0].isdigit():
            continue
        cmd = parts[1].strip()
        base = cmd.split()[0].rsplit("/", 1)[-1].lower()
        if base in wanted:
            found.append((int(parts[0]), cmd))
    if found:
        return found
    # ps 在受限 shell 里可能「成功但一行都不给」，这时空表不等于没有实例。
    # 再问一次 pgrep：它答得了就用它的结果，答不了才是真的读不到。
    return _dev_processes_by_name(wanted)


def _dev_processes_by_name(wanted: set[str]) -> list[tuple[int, str]] | None:
    """`ps` 不可用时的退路：逐个名字问 pgrep。仍拿不到就是 `None`。

    这条路只能拿到进程名，拿不到命令行，所以挂载辅助进程没法从名字上区分开。
    方向是「宁可多报」：受限 shell 里可能把辅助进程算成第二个实例，
    那时应当换一个未受限的 shell 重跑，而不是把判定放宽。
    """
    found: list[tuple[int, str]] = []
    answered = False
    for name in wanted:
        try:
            out = _subprocess.run(
                ["pgrep", "-x", "-l", name], capture_output=True, check=False
            )
        except OSError:
            continue
        answered = True
        for line in out.stdout.decode("utf-8", "replace").splitlines():
            parts = line.strip().split(None, 1)
            if len(parts) == 2 and parts[0].isdigit():
                found.append((int(parts[0]), parts[1].strip()))
    return found if answered else None


def _touches(path: str, scope: list[str]) -> bool:
    for entry in scope:
        if entry.endswith("/"):
            if path.startswith(entry):
                return True
        elif path == entry:
            return True
    return False


def run_dev(root: Path, mode: str, paths: list[str]) -> int:
    """改完必须重启 dev，且安装版必须先完全退出。

    两种「假验证」要一起堵住：只重启进程不重编（前端资源是编译时嵌进去的，看到的是旧页面），
    以及「我看过了」其实看的是还开着的安装版。证据不靠口头声明——dev 进程启动时自己写一条
    带 pid 与时刻的记录，只有抢到单实例锁的那个会写，安装版从不写。

    为什么只在暂存区模式判：整棵树模式没有「这次改了什么」，新鲜度无从比较。
    """
    report = Report("dev")
    if mode not in ("staged", "paths"):
        print("[dev] 跳过：整棵树模式判不了「改完有没有重启」，只在提交时检查")
        return 0

    scope, binaries = load_dev_rules(root)
    if not scope or not binaries:
        print("[dev] 规则表缺失，无法判定（不要当成通过）", file=sys.stderr)
        return 2

    staged = paths or _git(root, ["diff", "--cached", "--name-only", "--diff-filter=ACMR", "-z"])
    if not staged:
        print("[dev] 跳过：暂存区为空")
        return 0

    touched = [p for p in staged if _touches(p, scope)]
    if not touched:
        print("[dev] 跳过：本次没有改动界面或核心源码")
        return 0

    marker_file = root / DEV_MARKER
    if not marker_file.is_file():
        report.add(DEV_MARKER, 0, "dev-no-marker",
                   "没有 dev 启动记录：改完之后没起过 dev（python3 scripts/dev_restart.py）")
        return report.finish()

    try:
        marker = _json.loads(marker_file.read_text(encoding="utf-8", errors="replace"))
        pid = int(marker["pid"])
        started_at = int(marker["at"])
    except (ValueError, KeyError, TypeError):
        report.add(DEV_MARKER, 0, "dev-bad-marker",
                   "启动记录读不出来：删掉这个文件再重启 dev，不要手写")
        return report.finish()

    newest, newest_path = 0.0, ""
    for rel in touched:
        try:
            stamp = (root / rel).stat().st_mtime
        except OSError:
            continue
        if stamp > newest:
            newest, newest_path = stamp, rel
    if newest and started_at < newest * 1000 - DEV_TOLERANCE_MS:
        report.add(newest_path, 0, "dev-stale",
                   f"改完之后没重启 dev：这个文件比 {DEV_MARKER} 新（先重启再提交）")
        return report.finish()

    running = dev_processes(binaries)
    if running is None:
        report.add(DEV_MARKER, 0, "dev-no-process-table",
                   "读不到进程表，无法确认 dev 与安装版：换个未受限的 shell 重跑")
        return report.finish()
    running = [
        item for item in running
        if not any(flag in item[1] for flag in DEV_HELPER_FLAGS)
    ]
    if not any(item[0] == pid for item in running):
        report.add(DEV_MARKER, 0, "dev-not-running",
                   f"记录里的 dev 进程（pid {pid}）已经退出：重新起 dev 再提交")
    for other_pid, cmd in running:
        if other_pid != pid:
            report.add(DEV_MARKER, 0, "dev-foreign",
                       f"还有另一个实例在跑（pid {other_pid}）：{cmd[:70]}；先完全退出它")
    return report.finish()
