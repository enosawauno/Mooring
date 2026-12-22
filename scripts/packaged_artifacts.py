#!/usr/bin/env python3
"""随包文件校验：把打包产物里「实际有什么」对照声明清单逐项核对。

照 FileOops 的 bundled-artifacts 做：必需项缺失、没有执行位或哈希不符都必须失败，
不允许静默跳过。清单是 scripts/packaged-artifacts.json。
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import stat
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "scripts" / "packaged-artifacts.json"


class ArtifactError(Exception):
    """清单本身不成立。"""


def load_artifacts(path: Path = MANIFEST) -> list[dict]:
    try:
        data = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        raise ArtifactError(f"读不到随包清单 {path}：{exc}")
    artifacts = data.get("artifacts")
    if not isinstance(artifacts, list):
        raise ArtifactError(f"{path} 缺少 artifacts 数组")
    return artifacts


def resolve_path(entry: dict, platform: str) -> str | None:
    paths = entry.get("paths") or {}
    return paths.get(platform) or paths.get("default")


def is_required(entry: dict, platform: str) -> bool:
    required = entry.get("required")
    if required is True:
        return True
    if isinstance(required, list):
        return platform in required
    return False


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with Path(path).open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verify_resources(
    resources_dir: Path,
    platform: str,
    artifacts: list[dict] | None = None,
    expected_hashes: dict[str, str] | None = None,
) -> dict:
    """返回 {ok, checked, required: [问题], optional: [缺失但非必需]}。"""
    entries = artifacts if artifacts is not None else load_artifacts()
    problems: list[dict] = []
    optional: list[dict] = []
    checked = 0
    for entry in entries:
        relative = resolve_path(entry, platform)
        if relative is None:
            continue
        checked += 1
        absolute = Path(resources_dir) / relative
        item = {"id": entry.get("id", relative), "path": relative}
        if not absolute.is_file():
            if is_required(entry, platform):
                problems.append({**item, "problem": "missing"})
            else:
                optional.append(item)
            continue
        if entry.get("executable") and platform != "win32":
            if not (absolute.stat().st_mode & stat.S_IXUSR):
                problems.append({**item, "problem": "not-executable"})
        expected = (expected_hashes or {}).get(entry.get("id", ""))
        if entry.get("hash") and expected is not None:
            actual = sha256_of(absolute)
            if actual != expected:
                problems.append({**item, "problem": "hash-mismatch", "expected": expected, "actual": actual})
    return {"ok": not problems, "checked": checked, "required": problems, "optional": optional}


def format_problems(result: dict, platform: str, where: str) -> str:
    lines = [f"打包产物缺少必需组件（{platform}，{where}）："]
    for item in result["required"]:
        detail = item["problem"]
        if item.get("expected"):
            detail += f"（期望 {item['expected'][:12]}… 实际 {item['actual'][:12]}…）"
        lines.append(f"  - {item['id']}（{item['path']}）：{detail}")
    return "\n".join(lines)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description="校验 .app 内的随包文件（对照 packaged-artifacts.json）")
    parser.add_argument("--app", required=True, help="Mooring.app 路径")
    parser.add_argument("--expected-rclone-sha256", default=None, help="期望的 rclone 二进制 sha256")
    args = parser.parse_args(argv)
    resources = Path(args.app) / "Contents" / "Resources"
    if not resources.is_dir():
        print(f"[packaged-artifacts] 找不到资源目录：{resources}", file=sys.stderr)
        return 1
    expected = {"rclone": args.expected_rclone_sha256.lower()} if args.expected_rclone_sha256 else None
    result = verify_resources(resources, "darwin", expected_hashes=expected)
    if not result["ok"]:
        print(format_problems(result, "darwin", str(resources)), file=sys.stderr)
        return 1
    print(f"[packaged-artifacts] 通过：darwin {result['checked']} 项（{resources}）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
