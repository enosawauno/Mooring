#!/usr/bin/env python3
"""双端全量门禁的远端执行器。

为什么单独一个脚本，而不是在命令行里拼 `cd && tar && python ...`：
这台 PC 的 OpenSSH 默认 shell 是 PowerShell，不是 cmd。`&&`、`%TEMP%`、内层引号
在两种 shell 里语义完全不同，拼出来的命令一会儿被当成分号、一会儿被当成字面量。
与其写一层转义，不如让远端只执行一条无参数的 python 调用——引号问题彻底消失。

用法：python cross_run.py <工作目录> <计划文件>

计划文件是 JSON 数组，每项是一条命令；`{py}` 会替换成本解释器的绝对路径，
所以同一份计划在本机和远端解出来的是同一套动作，不会漂移。
"""

from __future__ import annotations

import json
import subprocess
import sys
import tarfile
from pathlib import Path


def main(argv: list[str]) -> int:
    if len(argv) < 2:
        print("用法: cross_run.py <工作目录> <计划文件>", file=sys.stderr)
        return 2
    work = Path(argv[0]).resolve()
    plan_path = Path(argv[1]).resolve()

    archive = work / "src.tar"
    if archive.is_file():
        with tarfile.open(archive) as tf:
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
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
