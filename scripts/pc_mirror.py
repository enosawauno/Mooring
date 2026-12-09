#!/usr/bin/env python3
"""把工作树镜像到另一台机器上的同名目录，并证明两边内容相同。

为什么不用 rsync / git：PC 上没有 rsync；那份拷贝也不是仓库（没有 `.git`），
它只是一棵编译与运行用的工作树。所以判据只有一个——逐文件内容相同。

为什么先传清单再传文件：大小与时间戳都会撒谎（两端时钟不同、换行转换、杀软改写），
只有哈希不会。清单先算出来，才知道要传什么、要删什么；传完再取一次清单复核。

为什么删除要单独走 `plan.json`：`tar` 只会覆盖、不会删除。远端多出来的文件如果
留着，两边就不再一致，而「看起来都对」正是这类同步最容易骗人的地方。

子命令（本机与远端跑的是同一份文件，远端由 ssh 把本文件喂给 python 的标准输入）：
    status     报差异，不动任何东西
    sync       增量上传 + 删远端多余 + 复核 + 记录状态
    manifest   打印清单 JSON（`--root` 与 `--rules` 由调用方给）
    apply      远端执行：解开 `.mirror.tar`，按清单删除多余文件
    stamp      只记录本机清单，不联网（离线核对与自测用）

配置：`~/.mooring/pc-mirror.tsv`，制表符分隔
    名字 <TAB> 传输 <TAB> 目标 <TAB> 远端目录 <TAB> 解释器
    pc      ssh    user@host  E:/Mooring   python
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import time
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RULES = ROOT / "hooks" / "lib" / "mirror-rules.tsv"
CONTROL = ".mirror"
TAR_NAME = ".mirror.tar"

# 规则表缺失时的兜底。远端永远由调用方把规则随命令传过去，所以两端不会各用各的。
FALLBACK = {
    "dirs": [".git", "target", "__pycache__", ".workbuddy", ".playwright-mcp"],
    "names": [".DS_Store", "Thumbs.db"],
    "suffixes": [".pyc"],
}


class MirrorError(RuntimeError):
    """同步失败。消息要能直接告诉人下一步怎么做。"""


# ── 配置与规则 ───────────────────────────────────────────────────────


def config_path() -> Path:
    return Path(os.environ.get("MOORING_MIRROR_CONFIG") or Path.home() / ".mooring" / "pc-mirror.tsv")


def state_path() -> Path:
    return Path(os.environ.get("MOORING_MIRROR_STATE") or Path.home() / ".mooring" / "mirror-state.json")


def load_rules(path: Path | None = None) -> dict[str, list[str]]:
    path = path or RULES
    rules = {key: list(value) for key, value in FALLBACK.items()}
    if not path.is_file():
        return rules
    found: dict[str, list[str]] = {"dirs": [], "names": [], "suffixes": []}
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cols = line.split("\t")
        kind = cols[0].strip().upper()
        pattern = cols[1].strip() if len(cols) > 1 else ""
        if not pattern:
            continue
        key = {"DIR": "dirs", "NAME": "names", "SUFFIX": "suffixes"}.get(kind)
        if key:
            found[key].append(pattern)
    # 表存在但三条全空，说明表被写坏了；用兜底会把排除项悄悄放回来。
    if not any(found.values()):
        raise MirrorError(f"{path} 里没有一条有效规则")
    return found


def encode_rules(rules: dict[str, list[str]]) -> str:
    raw = json.dumps(rules, ensure_ascii=True, sort_keys=True).encode()
    return base64.urlsafe_b64encode(raw).decode().rstrip("=")


def decode_rules(text: str) -> dict[str, list[str]]:
    pad = "=" * (-len(text) % 4)
    data = json.loads(base64.urlsafe_b64decode(text + pad))
    return {key: list(data.get(key, [])) for key in ("dirs", "names", "suffixes")}


def read_target() -> tuple[str, str, str]:
    path = config_path()
    if not path.is_file():
        raise MirrorError(f"没有镜像目标配置：{path}")
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cols = [col.strip() for col in line.split("\t")]
        if len(cols) < 4 or cols[0] != "pc":
            continue
        py = cols[4] if len(cols) > 4 and cols[4] else "python"
        return cols[2], cols[3].rstrip("/"), py
    raise MirrorError(f"{path} 里没有 pc 这一行")


# ── 清单 ─────────────────────────────────────────────────────────────


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def collect(root: Path, rules: dict[str, list[str]]) -> dict[str, str]:
    dirs = set(rules["dirs"])
    names = set(rules["names"])
    suffixes = tuple(suffix for suffix in rules["suffixes"] if suffix)
    manifest: dict[str, str] = {}
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(name for name in dirnames if name not in dirs)
        for name in sorted(filenames):
            if name in names or (suffixes and name.endswith(suffixes)):
                continue
            full = Path(dirpath) / name
            if full.is_symlink() or not full.is_file():
                continue
            manifest[full.relative_to(root).as_posix()] = sha256_of(full)
    return manifest


def digest_of(manifest: dict[str, str]) -> str:
    digest = hashlib.sha256()
    for rel in sorted(manifest):
        digest.update(f"{rel}\0{manifest[rel]}\n".encode())
    return digest.hexdigest()


def diff_of(local: dict[str, str], other: dict[str, str]) -> tuple[list[str], list[str], list[str]]:
    added = sorted(rel for rel in local if rel not in other)
    changed = sorted(rel for rel in local if rel in other and local[rel] != other[rel])
    removed = sorted(rel for rel in other if rel not in local)
    return added, changed, removed


# ── 远端 ─────────────────────────────────────────────────────────────


def run_ssh(target: str, command: str, stdin_bytes: bytes | None = None) -> str:
    proc = subprocess.run(
        ["ssh", "-o", "BatchMode=yes", target, command],
        input=stdin_bytes,
        capture_output=True,
    )
    if proc.returncode != 0:
        detail = proc.stderr.decode("utf-8", "replace").strip()[:400]
        raise MirrorError(f"远端命令失败：{command}\n{detail}")
    return proc.stdout.decode("utf-8", "replace")


def remote_manifest(target: str, remote_dir: str, py: str, rules: dict[str, list[str]]) -> dict[str, str]:
    source = Path(__file__).read_bytes()
    command = f'{py} - manifest --root "{remote_dir}" --rules {encode_rules(rules)}'
    out = run_ssh(target, command, stdin_bytes=source)
    try:
        return json.loads(out)
    except json.JSONDecodeError:
        raise MirrorError(f"远端清单不是合法 JSON，输出开头是：{out.strip()[:200]}")


def remote_apply(target: str, remote_dir: str, py: str) -> None:
    source = Path(__file__).read_bytes()
    run_ssh(target, f'{py} - apply --root "{remote_dir}"', stdin_bytes=source)


def copy(local: Path, remote: str, target: str, remote_dir: str) -> None:
    proc = subprocess.run(
        ["scp", "-q", str(local), f"{target}:{remote_dir}/{remote}"],
        capture_output=True,
    )
    if proc.returncode != 0:
        detail = proc.stderr.decode("utf-8", "replace").strip()[:300]
        raise MirrorError(f"scp 上传失败：{detail}")


# ── 打包与远端执行 ───────────────────────────────────────────────────


def build_tar(paths: list[str], delete: list[str]) -> Path:
    staging = ROOT / "target" / "tmp"
    staging.mkdir(parents=True, exist_ok=True)
    out = staging / f"pc-mirror-{os.getpid()}.tar.gz"
    with tarfile.open(out, "w:gz") as archive:
        for rel in paths:
            archive.add(ROOT / Path(*rel.split("/")), arcname=rel, recursive=False)
        plan = json.dumps({"delete": delete, "when": datetime.now(timezone.utc).isoformat()}).encode()
        info = tarfile.TarInfo(f"{CONTROL}/plan.json")
        info.size = len(plan)
        info.mtime = int(time.time())
        archive.addfile(info, io.BytesIO(plan))
    return out


def unpack(archive: tarfile.TarFile, root: Path) -> None:
    try:
        archive.extractall(root, filter="data")
    except TypeError:  # 3.11 及更早没有 filter 参数
        archive.extractall(root)


def prune_empty(root: Path) -> None:
    for dirpath, _dirnames, _filenames in os.walk(root, topdown=False):
        path = Path(dirpath)
        if path == root:
            continue
        try:
            if not any(path.iterdir()):
                path.rmdir()
        except OSError:
            continue


# ── 状态 ─────────────────────────────────────────────────────────────


def write_state(manifest: dict[str, str], remote: str) -> Path:
    path = state_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "remote": remote,
        "when": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "count": len(manifest),
        "digest": digest_of(manifest),
        "manifest": manifest,
    }
    path.write_text(json.dumps(payload, ensure_ascii=False, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    return path


# ── 子命令 ───────────────────────────────────────────────────────────


def cmd_manifest(root: Path, rules_b64: str) -> int:
    rules = decode_rules(rules_b64) if rules_b64 else load_rules()
    print(json.dumps(collect(root, rules), ensure_ascii=False, sort_keys=True))
    return 0


def cmd_apply(root: Path) -> int:
    tar_path = root / TAR_NAME
    if not tar_path.is_file():
        raise MirrorError(f"远端没有 {TAR_NAME}，先跑 sync")
    with tarfile.open(tar_path, "r:gz") as archive:
        unpack(archive, root)
    plan_file = root / CONTROL / "plan.json"
    plan = json.loads(plan_file.read_text(encoding="utf-8")) if plan_file.is_file() else {"delete": []}
    removed = 0
    for rel in plan.get("delete", []):
        victim = root / Path(*rel.split("/"))
        if victim.is_file() or victim.is_symlink():
            victim.unlink()
            removed += 1
    shutil.rmtree(root / CONTROL, ignore_errors=True)
    tar_path.unlink(missing_ok=True)
    prune_empty(root)
    print(f"[mirror] 远端落盘完成：删掉 {removed} 个多余文件")
    return 0


def cmd_stamp() -> int:
    target = ""
    remote_dir = ""
    try:
        target, remote_dir, _py = read_target()
    except MirrorError:
        pass
    manifest = collect(ROOT, load_rules())
    remote = f"{target}:{remote_dir}" if target else "offline"
    path = write_state(manifest, remote)
    print(f"[mirror] 已记录 {len(manifest)} 个文件 → {path}")
    return 0


def cmd_status() -> int:
    target, remote_dir, py = read_target()
    rules = load_rules()
    local = collect(ROOT, rules)
    remote = remote_manifest(target, remote_dir, py, rules)
    added, changed, removed = diff_of(local, remote)
    print(f"[mirror] 本机 {len(local)} 个文件 ↔ {target}:{remote_dir} {len(remote)} 个")
    for label, items in (("本机新增", added), ("内容不同", changed), ("远端多余", removed)):
        if not items:
            continue
        print(f"  {label} {len(items)} 个")
        for rel in items[:8]:
            print(f"    {rel}")
        if len(items) > 8:
            print(f"    …还有 {len(items) - 8} 个")
    if added or changed or removed:
        return 1
    print("  [ok] 两端逐字节相同")
    return 0


def cmd_sync() -> int:
    target, remote_dir, py = read_target()
    rules = load_rules()
    local = collect(ROOT, rules)
    remote = remote_manifest(target, remote_dir, py, rules)
    added, changed, removed = diff_of(local, remote)
    remote_name = f"{target}:{remote_dir}"
    if not (added or changed or removed):
        write_state(local, remote_name)
        print(f"[mirror] 已一致：{len(local)} 个文件，{remote_name}")
        return 0

    print(f"[mirror] {len(local)} 个文件 → {remote_name}")
    print(f"         上传 {len(added)} 新增 / {len(changed)} 改动，删除 {len(removed)} 个多余")
    archive = build_tar(added + changed, removed)
    try:
        copy(archive, TAR_NAME, target, remote_dir)
        remote_apply(target, remote_dir, py)
    finally:
        archive.unlink(missing_ok=True)

    after = remote_manifest(target, remote_dir, py, rules)
    left_added, left_changed, left_removed = diff_of(local, after)
    if left_added or left_changed or left_removed:
        detail = (left_added + left_changed + left_removed)[:12]
        raise MirrorError("复核没通过，仍不一致：\n  " + "\n  ".join(detail))
    path = write_state(local, remote_name)
    print(f"[mirror] 复核通过：两端各 {len(local)} 个文件逐字节相同；状态记在 {path}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="把工作树镜像到 PC 上的同名目录")
    subs = parser.add_subparsers(dest="cmd", required=True)

    subs.add_parser("status", help="报差异，不改动")
    subs.add_parser("sync", help="增量上传 + 删除多余 + 复核")
    subs.add_parser("stamp", help="只记录本机清单，不联网")

    manifest = subs.add_parser("manifest", help="打印清单 JSON")
    manifest.add_argument("--root", default=str(ROOT))
    manifest.add_argument("--rules", default="")

    apply_cmd = subs.add_parser("apply", help="远端解包并删除多余")
    apply_cmd.add_argument("--root", required=True)

    args = parser.parse_args(argv)
    try:
        if args.cmd == "manifest":
            return cmd_manifest(Path(args.root).resolve(), args.rules)
        if args.cmd == "apply":
            return cmd_apply(Path(args.root).resolve())
        if args.cmd == "stamp":
            return cmd_stamp()
        if args.cmd == "status":
            return cmd_status()
        return cmd_sync()
    except MirrorError as err:
        print(f"[mirror] {err}", file=sys.stderr)
        return 2
    except KeyboardInterrupt:
        return 130


if __name__ == "__main__":
    sys.exit(main())
