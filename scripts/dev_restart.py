#!/usr/bin/env python3
"""退出所有 mooring-app 实例，再启动开发构建，并等到它写下启动记录。

为什么要有这个脚本：安装版和 dev 抢同一把单实例锁。抢不到的那个会写一张
「抬窗口」的纸条然后安静退出（退出码 0），看起来像「dev 起不来」，而真正的原因
是托盘里那个已经装好的程序还开着。窗口关掉不等于进程退出，手工清场容易漏。

顺序固定，不提供「只启动不清场」：先完全退出，确认没有残留，再启动。
启动之后等 dev 自己写下 target/tmp/dev-session.json——提交门禁只认这条记录，
脚本自己写一份等于伪造证据。

    python3 scripts/dev_restart.py            清场 + 起 dev（亮窗）+ 等记录
    MOORING_DEV_SHOW= python3 scripts/dev_restart.py   清场 + 起 dev（不亮窗）
    python3 scripts/dev_restart.py --dry-run  只报会退出哪些进程
"""

from __future__ import annotations

import argparse
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "hooks"))

from dev_gate import DEV_HELPER_FLAGS, DEV_MARKER, dev_processes, load_dev_rules  # noqa: E402

# 退出一个进程最多等这么久；托盘程序收到 TERM 应在一秒内走完析构。
QUIT_TIMEOUT = 6.0
# dev 要重编、启动、抢锁、写记录，冷构建可能两分钟以上。
START_TIMEOUT = 300.0


def live_instances(binaries: list[str]) -> list[tuple[int, str]] | None:
    """读不到进程表时返回 None：清场之前必须先看得见场上有谁。"""
    rows = dev_processes(binaries)
    if rows is None:
        return None
    return [
        item for item in rows
        if not any(flag in item[1] for flag in DEV_HELPER_FLAGS)
    ]


def dev_supervisors(root: Path) -> list[tuple[int, str]]:
    """守着这个应用的 `cargo tauri dev` 进程。

    只杀应用不管它没用：应用一退出，它立刻重新起一个，而且往往比本脚本快，
    抢到单实例锁之后真正的 dev 就再也起不来，表现为「等不到启动记录」。
    只认工作目录在本仓的那些，避免把别的 tauri 项目连坐。
    Windows 上没有 pgrep，返回空——那边起 dev 走自己的脚本。
    """
    if os.name == "nt":
        return []
    try:
        out = subprocess.run(["pgrep", "-fl", "tauri dev"], capture_output=True, check=False)
    except OSError:
        return []
    found: list[tuple[int, str]] = []
    for line in out.stdout.decode("utf-8", "replace").splitlines():
        head, _, cmd = line.strip().partition(" ")
        if not head.isdigit():
            continue
        if _cwd_of(int(head)) != str(root):
            continue
        found.append((int(head), cmd.strip()))
    return found


def _cwd_of(pid: int) -> str:
    """进程的工作目录。拿不到就返回空串，调用方按「不是本仓」处理。"""
    try:
        out = subprocess.run(
            ["lsof", "-a", "-p", str(pid), "-d", "cwd", "-Fn"], capture_output=True, check=False
        )
    except OSError:
        return ""
    for line in out.stdout.decode("utf-8", "replace").splitlines():
        if line.startswith("n"):
            return line[1:].strip()
    return ""


def terminate(pid: int, command: str) -> bool:
    """先礼后兵：TERM，等一会儿，还在就 KILL。返回是否已经不在。"""
    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(pid)], capture_output=True, check=False)
    else:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            return True
        except PermissionError:
            print(f"[dev] 没有权限退出 pid {pid}（{command}），请手动退出", file=sys.stderr)
            return False

    deadline = time.time() + QUIT_TIMEOUT
    while time.time() < deadline:
        if not _alive(pid):
            return True
        time.sleep(0.2)

    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True, check=False)
    else:
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            return True
    time.sleep(0.5)
    return not _alive(pid)


def _alive(pid: int) -> bool:
    if os.name == "nt":
        out = subprocess.run(
            ["tasklist", "/FI", f"PID eq {pid}", "/NH"], capture_output=True, check=False
        )
        return str(pid) in out.stdout.decode("utf-8", "replace")
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def cargo_binary() -> str:
    found = shutil.which("cargo")
    if found:
        return found
    # 非交互会话里 cargo 常常不在 PATH 上，回落安装位置。
    home = Path.home() / ".cargo" / "bin" / ("cargo.exe" if os.name == "nt" else "cargo")
    if home.is_file():
        return str(home)
    print("[dev] 找不到 cargo：装上 Rust 工具链，或把 ~/.cargo/bin 拼进 PATH", file=sys.stderr)
    sys.exit(2)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="清掉旧实例并启动 dev")
    parser.add_argument("--dry-run", action="store_true", help="只报会退出哪些进程")
    args = parser.parse_args(argv)

    scope, binaries = load_dev_rules(ROOT)
    if not binaries:
        print("[dev] hooks/lib/dev-rules.tsv 缺失或没有进程名，无法判定", file=sys.stderr)
        return 2

    # 先掐监督进程：它比本脚本更早看到「应用没了」，会抢先重启并占住锁。
    supervisors = dev_supervisors(ROOT)
    for pid, command in supervisors:
        if args.dry_run:
            print(f"[dev] 会退出监督进程 pid {pid}：{command}")
        elif terminate(pid, command):
            print(f"[dev] 已退出监督进程 pid {pid}")
    if supervisors and not args.dry_run:
        time.sleep(0.5)

    instances = live_instances(binaries)
    if instances is None:
        print("[dev] 读不到进程表（受限 shell？），先确认没有实例在跑再手工启动", file=sys.stderr)
        return 2
    if not instances:
        print("[dev] 没有正在运行的实例")
    for pid, command in instances:
        if args.dry_run:
            print(f"[dev] 会退出 pid {pid}：{command}")
            continue
        if terminate(pid, command):
            print(f"[dev] 已完全退出 pid {pid}")
        else:
            print(f"[dev] pid {pid} 仍在运行，停止后续步骤", file=sys.stderr)
            return 1

    if args.dry_run:
        return 0

    left = live_instances(binaries)
    if left is None:
        print("[dev] 清场后读不到进程表，无法确认已退出", file=sys.stderr)
        return 2
    if left:
        print(f"[dev] 清场后仍有实例在跑：{left}", file=sys.stderr)
        return 1

    marker = ROOT / DEV_MARKER
    if marker.is_file():
        marker.unlink()

    started = time.time() * 1000
    log_dir = ROOT / "target" / "tmp"
    log_dir.mkdir(parents=True, exist_ok=True)
    log = log_dir / "dev.log"
    env = dict(os.environ)
    # 默认亮窗：改完 UI 要能直接看到界面，不用再单独叫一次窗口。
    # 想安静重编时，外面显式给 MOORING_DEV_SHOW= 空值覆盖。
    env.setdefault("MOORING_DEV_SHOW", "main")
    with log.open("ab") as sink:
        sink.write(f"\n=== dev_restart {time.strftime('%Y-%m-%d %H:%M:%S')} ===\n".encode())
        sink.flush()
        subprocess.Popen(
            [cargo_binary(), "tauri", "dev"],
            cwd=str(ROOT / "crates" / "mooring-app"),
            stdout=sink,
            stderr=subprocess.STDOUT,
            env=env,
            start_new_session=os.name != "nt",
        )
    print(f"[dev] 已启动，日志：{log}")

    deadline = time.time() + START_TIMEOUT
    while time.time() < deadline:
        if marker.is_file():
            stamp = marker.stat().st_mtime * 1000
            pids = [pid for pid, _cmd in (live_instances(binaries) or [])]
            if stamp >= started - 1000 and pids:
                print(f"[dev] 记录已写下：pid {pids[0]}，{marker}")
                return 0
        time.sleep(0.5)

    print(
        f"[dev] {START_TIMEOUT:.0f} 秒内没等到启动记录：看 {log} 的最后几十行",
        file=sys.stderr,
    )
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
