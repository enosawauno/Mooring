#!/usr/bin/env python3
"""生成随 Release 一起发布的更新清单。

客户端只读两个固定名的资产：latest.json 与 latest.json.sig。清单里写清每个平台
的确切文件名、大小与 sha256，客户端据此拼下载地址并校验；签名解决的是
「Release 资产被换掉」——清单的摘要只能证明文件没坏，证明不了来源。

用法：
  python3 scripts/release_manifest.py --version 0.2.0 \
    --asset macos:arm64:release/Mooring-0.2.0-arm64.dmg \
    --asset windows:x64:release/Mooring-0.2.0-x64.exe \
    --rclone macos:arm64:target/rclone/1.76.1/darwin-arm64/rclone-v1.76.1-osx-arm64/rclone \
    --rclone windows:x64:target/rclone/1.76.1/windows-amd64/rclone-v1.76.1-windows-amd64/rclone.exe \
    --notes release/notes.txt --out release --sign-key ~/.mooring/runtime-manifest-signing-key.pem
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

SCHEMA = 1
SEMVER_PATTERN = re.compile(
    r"^(?P<major>0|[1-9]\d*)\.(?P<minor>0|[1-9]\d*)\.(?P<patch>0|[1-9]\d*)"
    r"(?P<pre>-[0-9A-Za-z.-]+)?$"
)
PLATFORM_ARCH = {("macos", "arm64"), ("macos", "x64"), ("windows", "x64"), ("windows", "arm64")}


class ManifestError(Exception):
    """清单不成立的原因。命令行的退出码靠它区分「用法错」与「文件坏」。"""


def normalize_version(raw: str) -> str:
    version = (raw or "").strip()
    if version[:1] in ("v", "V"):
        version = version[1:]
    if not SEMVER_PATTERN.match(version):
        raise ManifestError(f"版本号不是 MAJOR.MINOR.PATCH：{raw!r}")
    return version


def expected_asset_name(version: str, platform: str, arch: str) -> str:
    extension = ".dmg" if platform == "macos" else ".exe"
    return f"Mooring-{version}-{arch}{extension}"


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def collect_assets(version: str, specs, allow_missing: bool) -> list:
    assets = []
    seen = set()
    for spec in specs:
        # 只切前两个冒号：Windows 盘符本身带冒号，切满三刀会把路径劈碎。
        parts = spec.split(":", 2)
        if len(parts) != 3:
            raise ManifestError(f"--asset 需要 platform:arch:路径，收到 {spec!r}")
        platform, arch, raw_path = parts
        platform, arch = platform.strip().lower(), arch.strip().lower()
        if (platform, arch) not in PLATFORM_ARCH:
            raise ManifestError(f"不支持的平台组合：{platform}/{arch}")
        if (platform, arch) in seen:
            raise ManifestError(f"{platform}/{arch} 出现了两次")
        seen.add((platform, arch))

        path = Path(raw_path).expanduser()
        if not path.is_file():
            raise ManifestError(f"安装包不存在：{path}")
        if path.stat().st_size <= 0:
            raise ManifestError(f"安装包是空文件：{path}")

        expected = expected_asset_name(version, platform, arch)
        if path.name != expected:
            # 名字对不上就不能上传：清单按名字拼下载地址，拼错就是一条打不开的更新。
            raise ManifestError(f"安装包应命名为 {expected}，实际是 {path.name}")

        assets.append(
            {
                "platform": platform,
                "arch": arch,
                "url": path.name,
                "sha256": sha256_of(path),
                "bytes": path.stat().st_size,
            }
        )

    if not allow_missing:
        mac = any(asset["platform"] == "macos" and asset["arch"] == "arm64" for asset in assets)
        win = any(asset["platform"] == "windows" and asset["arch"] == "x64" for asset in assets)
        # 只发一半等于让另一半平台的用户永远收不到更新，而清单本身不会报错。
        if not mac or not win:
            raise ManifestError(
                "缺少平台产物：macos/arm64 与 windows/x64 必须同时提供（--allow-missing-platforms 可跳过）"
            )
    return assets


DEFAULT_RCLONE_LOCK = Path(__file__).resolve().parent / "rclone.lock"


def read_rclone_version(lock_path: Path | None = None) -> str:
    """从单一来源 rclone.lock 读捆绑的 rclone 版本。"""
    path = Path(lock_path) if lock_path is not None else DEFAULT_RCLONE_LOCK
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        raise ManifestError(f"读不到 rclone.lock：{exc}")
    version = str(data.get("version") or "").strip()
    if not version:
        raise ManifestError(f"rclone.lock 里没有 version：{path}")
    return version


def attach_rclone(assets: list, specs, version: str) -> None:
    """把捆绑 rclone 的版本与二进制 sha256 挂到对应平台资产上。"""
    by_key = {(asset["platform"], asset["arch"]): asset for asset in assets}
    seen = set()
    for spec in specs or []:
        parts = spec.split(":", 2)
        if len(parts) != 3:
            raise ManifestError(f"--rclone 需要 platform:arch:路径，收到 {spec!r}")
        platform, arch, raw_path = (part.strip().lower() for part in (parts[0], parts[1], parts[2]))
        key = (platform, arch)
        if key in seen:
            raise ManifestError(f"{platform}/{arch} 的 rclone 出现了两次")
        seen.add(key)
        asset = by_key.get(key)
        if asset is None:
            raise ManifestError(f"rclone 对应的安装包资产不存在：{platform}/{arch}")
        path = Path(raw_path).expanduser()
        if not path.is_file() or path.stat().st_size <= 0:
            raise ManifestError(f"rclone 二进制不存在或为空：{path}")
        asset["rclone"] = {"version": version, "sha256": sha256_of(path)}


def read_notes(note_args, notes_file: str | None) -> list:
    notes = [item.strip() for item in (note_args or []) if item and item.strip()]
    if notes_file:
        text = Path(notes_file).expanduser().read_text(encoding="utf-8")
        notes.extend(line.strip() for line in text.splitlines() if line.strip())
    if not notes:
        raise ManifestError("更新说明为空：至少给一条 --note 或一个 --notes 文件")
    return notes


def build_manifest(version: str, released_at: str, notes: list, assets: list) -> dict:
    return {
        "schema": SCHEMA,
        "version": version,
        "releaseTag": f"v{version}",
        "releasedAt": released_at,
        "notes": notes,
        "assets": assets,
    }


def serialize(manifest: dict) -> bytes:
    """清单的字节就是被签名的字节：换一种缩进，旧签名立刻失效。"""
    return (json.dumps(manifest, ensure_ascii=False, indent=2) + "\n").encode("utf-8")


def sign_bytes(payload: bytes, key_path: Path) -> bytes:
    """用 openssl 对清单做 Ed25519 签名，返回原始 64 字节签名。

    Ed25519 是单次签名算法，OpenSSL 要求输入可定位长度，所以走临时文件而不是管道。
    """
    if not key_path.is_file():
        raise ManifestError(f"签名私钥不存在：{key_path}")
    with tempfile.NamedTemporaryFile(prefix="latest-", suffix=".json") as staging:
        staging.write(payload)
        staging.flush()
        try:
            result = subprocess.run(
                ["openssl", "pkeyutl", "-sign", "-inkey", str(key_path), "-rawin", "-in", staging.name],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=False,
            )
        except FileNotFoundError:
            raise ManifestError("找不到 openssl：签名需要 OpenSSL 3 及以上")
    if result.returncode != 0:
        raise ManifestError(
            "签名失败（私钥可能不是 Ed25519）：" + result.stderr.decode("utf-8", "replace").strip()
        )
    if len(result.stdout) != 64:
        raise ManifestError(f"签名长度异常：{len(result.stdout)} 字节，Ed25519 应为 64")
    return result.stdout


def write_outputs(manifest: dict, out_dir: Path, key_path: Path | None, allow_unsigned: bool):
    out_dir.mkdir(parents=True, exist_ok=True)
    payload = serialize(manifest)
    manifest_path = out_dir / "latest.json"
    signature_path = out_dir / "latest.json.sig"

    signature = None
    if key_path is not None:
        signature = sign_bytes(payload, key_path)
    elif allow_unsigned:
        signature_path.unlink(missing_ok=True)
    else:
        raise ManifestError("没有 --sign-key：拒绝生成未签名的清单（--allow-unsigned 仅供本地试跑）")

    manifest_path.write_bytes(payload)
    if signature is not None:
        signature_path.write_bytes(base64.b64encode(signature) + b"\n")
    return manifest_path, (signature_path if signature is not None else None)


def parse_args(argv):
    parser = argparse.ArgumentParser(description="生成 latest.json 与 latest.json.sig")
    parser.add_argument("--version", required=True, help="版本号，如 0.2.0")
    parser.add_argument("--asset", action="append", default=[], help="platform:arch:路径，可重复")
    parser.add_argument(
        "--rclone",
        action="append",
        default=[],
        help="platform:arch:rclone 二进制路径，可重复；记入对应资产的 rclone 版本与 sha256",
    )
    parser.add_argument("--rclone-lock", default=None, help="rclone.lock 路径，默认取 scripts/rclone.lock")
    parser.add_argument("--note", action="append", default=[], help="一条更新说明，可重复")
    parser.add_argument("--notes", help="更新说明文件，一行一条")
    parser.add_argument("--released-at", default=None, help="ISO 时间，默认取当前 UTC")
    parser.add_argument("--out", default="release", help="输出目录")
    parser.add_argument(
        "--sign-key",
        default=str(Path.home() / ".mooring" / "runtime-manifest-signing-key.pem"),
        help="Ed25519 私钥（PEM），默认取本机那把",
    )
    parser.add_argument(
        "--allow-unsigned",
        action="store_true",
        default=os.environ.get("MOORING_ALLOW_UNSIGNED") == "1",
        help="只在本地试跑时使用（也可用 MOORING_ALLOW_UNSIGNED=1）",
    )
    parser.add_argument("--allow-missing-platforms", action="store_true")
    parser.add_argument("--print-command", action="store_true", help="打印 gh release 命令")
    return parser.parse_args(argv)


def main(argv=None) -> int:
    args = parse_args(argv if argv is not None else sys.argv[1:])
    try:
        version = normalize_version(args.version)
        assets = collect_assets(version, args.asset, args.allow_missing_platforms)
        if args.rclone:
            rclone_version = read_rclone_version(
                Path(args.rclone_lock).expanduser() if args.rclone_lock else None
            )
            attach_rclone(assets, args.rclone, rclone_version)
        notes = read_notes(args.note, args.notes)
        released_at = args.released_at or now_iso()
        manifest = build_manifest(version, released_at, notes, assets)
        key_path = Path(args.sign_key).expanduser() if args.sign_key else None
        if key_path is not None and not key_path.is_file():
            # 私钥缺失有两种命运：显式允许时出无签名清单（本地试跑），否则由
            # write_outputs 直接拒绝——不能既没有签名又不吭声地出包。
            if not args.allow_unsigned:
                raise ManifestError(f"签名私钥不存在：{key_path}")
            print(f"[warn] 私钥不存在（{key_path}），按 --allow-unsigned 出无签名清单", file=sys.stderr)
            key_path = None
        manifest_path, signature_path = write_outputs(
            manifest, Path(args.out).expanduser(), key_path, args.allow_unsigned,
        )
    except ManifestError as error:
        sys.stderr.write(f"[error] {error}\n")
        return 2

    print(f"写入 {manifest_path}（{len(assets)} 个产物）")
    if signature_path is None:
        print("[warn] 未签名：这份清单只能本地试跑，不得发布")
    else:
        print(f"写入 {signature_path}")
    if args.print_command:
        assets_arg = " ".join(asset["url"] for asset in assets)
        signature = signature_path.name if signature_path else ""
        command = (
            f"gh release create v{version} --repo enosawauno/Mooring --title v{version} "
            f"{manifest_path.name} {signature} {assets_arg}"
        )
        print()
        print(" ".join(command.split()))
    return 0


def now_iso() -> str:
    from datetime import datetime, timezone

    return datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


if __name__ == "__main__":
    sys.exit(main())
