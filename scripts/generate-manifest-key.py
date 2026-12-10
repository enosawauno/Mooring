#!/usr/bin/env python3
"""生成发布清单的 Ed25519 签名私钥（一次）。

私钥只落在本机 `~/.mooring/`，不进仓库、不进镜像。已存在时拒绝覆盖：换密钥意味着
已经发出去的客户端验不了新清单，必须跟着发新版并把新公钥带进去。

用法：
  python3 scripts/generate-manifest-key.py            # 首次生成
  python3 scripts/generate-manifest-key.py --force    # 轮换（要同步发新版）
"""

from __future__ import annotations

import argparse
import os
import stat
import subprocess
import sys
from pathlib import Path

KEY_DIR = Path.home() / ".mooring"
KEY_PATH = KEY_DIR / "runtime-manifest-signing-key.pem"
PUB_PATH = KEY_DIR / "runtime-manifest-signing-key.pub.pem"


def generate(path: Path, pub_path: Path, force: bool) -> int:
    if path.exists() and not force:
        print(f"私钥已存在：{path}", file=sys.stderr)
        print("轮换请加 --force，并同步发一版带新公钥的客户端", file=sys.stderr)
        return 1
    KEY_DIR.mkdir(parents=True, exist_ok=True)
    result = subprocess.run(
        ["openssl", "genpkey", "-algorithm", "ed25519", "-out", str(path)],
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        print(f"生成失败：{result.stderr.strip()}", file=sys.stderr)
        return 1
    # 私钥只给本人读：同机其它账户读到就等于拿到签名权。
    path.chmod(stat.S_IRUSR | stat.S_IWUSR)
    derived = subprocess.run(
        ["openssl", "pkey", "-in", str(path), "-pubout", "-out", str(pub_path)],
        capture_output=True,
        text=True,
    )
    if derived.returncode != 0:
        print(f"导出公钥失败：{derived.stderr.strip()}", file=sys.stderr)
        return 1
    text = path.read_text(encoding="utf-8")
    if "PRIVATE KEY" not in text:
        print("私钥文件校验失败：没有 PRIVATE KEY 头", file=sys.stderr)
        return 1
    print(f"私钥已写入：{path}（权限 600）")
    print(f"公钥已写入：{pub_path}")
    repo_copy = Path(__file__).resolve().parent.parent / "hooks/lib/manifest-pubkey.pem"
    repo_copy.parent.mkdir(parents=True, exist_ok=True)
    repo_copy.write_bytes(pub_path.read_bytes())
    print(f"公钥副本：{repo_copy}（公开材料，随仓库走；两端靠它验签）")
    print("备份提醒：这把钥匙丢了就只能换新密钥，老客户端将验不了新清单。")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="生成发布清单的 Ed25519 签名密钥")
    parser.add_argument("--force", action="store_true", help="覆盖已有私钥（需同步发新版）")
    args = parser.parse_args(argv)
    if os.environ.get("MOORING_ALLOW_UNSIGNED") == "1":
        print("[warn] MOORING_ALLOW_UNSIGNED=1：这次出的包不带清单签名，不得发布", file=sys.stderr)
    return generate(KEY_PATH, PUB_PATH, args.force)


if __name__ == "__main__":
    sys.exit(main())
