#!/usr/bin/env python3
"""双端全量门禁的远端执行器。

为什么单独一个脚本，而不是在命令行里拼 `cd && tar && python ...`：
这台 PC 的 OpenSSH 默认 shell 是 PowerShell，不是 cmd。`&&`、`%TEMP%`、内层引号
在两种 shell 里语义完全不同，拼出来的命令一会儿被当成分号、一会儿被当成字面量。
与其写一层转义，不如让远端只执行一条无参数的 python 调用——引号问题彻底消失。

用法：python cross_run.py <工作目录> <计划文件>

计划文件是 JSON 数组，每项是一条命令；`{py}` 会替换成本解释器的绝对路径，
所以同一份计划在本机和远端解出来的是同一套动作，不会漂移。

计划跑完后接着跑 Rust 全量（见 run_rust）。放在执行器里而不是计划里：
cargo 的可执行路径在两端不同，需要现场解析 PATH 与家目录，
而执行器是唯一「两端都运行、又知道自己在哪一端」的角色。
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path

# 首次编译要下载索引并编译依赖；卡住不返回时门禁应当报错，而不是挂在推送前。
CARGO_TIMEOUT = 900


def resolve_cargo(home: Path | None = None, path_env: str | None = None) -> str | None:
    """找 cargo：先 PATH，再 `~/.cargo/bin`。

    为什么要兜底：ssh 直接执行命令时不读登录脚本，`~/.cargo/bin` 往往不在 PATH 上。
    只查 PATH 会在这一端报「没有 cargo」，而人手敲同一句是通的——看起来像门禁坏了，
    实际是把「没装」和「装了但不在 PATH」混成同一个结论。
    """
    search = os.environ.get("PATH", "") if path_env is None else path_env
    exe = shutil.which("cargo", path=search)
    if exe:
        return exe
    base = (home or Path.home()) / ".cargo" / "bin"
    for name in ("cargo", "cargo.exe"):
        cand = base / name
        if cand.is_file():
            return str(cand)
    return None


def run_cargo_step(cargo: str, args: list[str], work: Path) -> tuple[bool, str]:
    cmd = [cargo, *args]
    print(f"[cross] $ cargo {' '.join(args)}", flush=True)
    try:
        result = subprocess.run(cmd, cwd=work, capture_output=True,
                                timeout=CARGO_TIMEOUT)
    except subprocess.TimeoutExpired:
        return False, f"cargo {' '.join(args)} 超过 {CARGO_TIMEOUT} 秒未返回"
    except OSError as exc:
        return False, f"无法执行 {cargo}：{exc}"
    for stream in (result.stdout, result.stderr):
        if stream:
            sys.stdout.write(stream.decode("utf-8", "replace"))
    sys.stdout.flush()
    if result.returncode != 0:
        return False, f"cargo {' '.join(args)} 退出码 {result.returncode}"
    return True, ""


def run_rust(work: Path, cargo: str | None = None) -> int:
    """Rust 全量：树里有 `Cargo.toml` 就必须真编译、真跑测试。

    缺工具链算失败，不算跳过。跳过和全绿在日志里长得一模一样，
    而 Rust 端编不过时门禁若报绿，推上去的那棵树等于没人验证过。
    树里没有 `Cargo.toml` 才是真正的「无此项」，那才允许空过。
    """
    if not (work / "Cargo.toml").is_file():
        print("[cross] Rust：树里没有 Cargo.toml，无 Rust 产物可验", flush=True)
        return 0
    exe = cargo or resolve_cargo()
    if not exe or not Path(exe).is_file():
        print("[cross] 失败：树里有 Cargo.toml，但这一端找不到 cargo"
              "（装 rustup，或把 ~/.cargo/bin 放进 PATH）", flush=True)
        return 4
    steps = (
        ["build", "--workspace", "--all-targets", "--locked"],
        ["test", "--workspace", "--locked"],
    )
    for args in steps:
        passed, detail = run_cargo_step(exe, args, work)
        if not passed:
            print(f"[cross] 失败：{detail}", flush=True)
            return 5
    return 0


def main(argv: list[str]) -> int:
    if len(argv) < 2:
        print("用法: cross_run.py <工作目录> <计划文件>", file=sys.stderr)
        return 2
    work = Path(argv[0]).resolve()
    plan_path = Path(argv[1]).resolve()

    archive = work / "src.tar"
    if archive.is_file():
        with tarfile.open(archive) as tf:
            try:
                tf.extractall(work, filter="data")
            except TypeError:  # 3.11 及更早没有 filter 参数，退回旧行为
                tf.extractall(work)

    plan = json.loads(plan_path.read_text(encoding="utf-8"))
    for raw in plan:
        cmd = [str(part).replace("{py}", sys.executable) for part in raw]
        print(f"[cross] $ {' '.join(cmd[1:]) or cmd[0]}", flush=True)
        result = subprocess.run(cmd, cwd=work, capture_output=True)
        for stream in (result.stdout, result.stderr):
            if stream:
                sys.stdout.write(stream.decode("utf-8", "replace"))
        sys.stdout.flush()
        if result.returncode != 0:
            print(f"[cross] 失败：退出码 {result.returncode}", flush=True)
            return result.returncode
    return run_rust(work)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
