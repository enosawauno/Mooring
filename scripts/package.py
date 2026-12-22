#!/usr/bin/env python3
"""打 macOS 产物：`.app` → 签名 → `.dmg` → 签名 → 校验。

为什么不用 `cargo tauri build` 自带的 dmg 步骤：它调 `bundle_dmg.sh`，那个脚本在本机
把挂载后的设备名（`/dev/disk6s1`）直接塞进 `grep`，`s` 被当成量词，报
`bad regex ... brackets ([ ]) not balanced`，最后抛出「interstitial disk image 找不到」，
还留下一个挂着没人清的镜像。dmg 本身用 `hdiutil` 一行就能做，索性自己做。

签名的口径与 FileOops 一致（见 files/internal/20261208-signing.md §10.1）：
没有身份就用 ad-hoc；**签不出来默认失败**，只有显式给 `--allow-unsigned` 才放行。

用法：
  python3 scripts/package.py                 # 构建 + 签名 + 打 dmg
  python3 scripts/package.py --skip-build    # 复用已有的 .app
  python3 scripts/package.py --out release   # 产物落点，默认 release/
  APPLE_SIGNING_IDENTITY="Developer ID Application: …" python3 scripts/package.py
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
from pathlib import Path

import packaged_artifacts as packaged

ROOT = Path(__file__).resolve().parent.parent
APP_DIR = ROOT / "crates" / "mooring-app"
CONFIG = APP_DIR / "tauri.conf.json"
ENTITLEMENTS = APP_DIR / "entitlements.plist"
BUNDLE = ROOT / "target" / "release" / "bundle" / "macos"
RCLONE_LOCK = ROOT / "scripts" / "rclone.lock"
RCLONE_LICENSE = ROOT / "scripts" / "rclone-LICENSE.txt"

# ad-hoc 签名标识。没有开发者证书时用这个，不是"跳过签名"。
ADHOC = "-"


class PackageError(Exception):
    """产物不成立的原因。退出码靠它区分「用法错」与「打不出来」。"""


def run(args: list[str], **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run(args, check=False, text=True, capture_output=True, **kwargs)


def product_version(config: Path = CONFIG) -> str:
    data = json.loads(config.read_text(encoding="utf-8"))
    version = str(data.get("version", "")).strip()
    if not version:
        raise PackageError(f"{config} 里没有 version")
    return version


def product_name(config: Path = CONFIG) -> str:
    data = json.loads(config.read_text(encoding="utf-8"))
    return str(data.get("productName") or "Mooring")


def arch_label(machine: str | None = None) -> str:
    """产物名里的架构。与发布清单里的 platform:arch 对齐（arm64 / x64）。"""
    raw = (machine or platform.machine()).lower()
    return "arm64" if raw in ("arm64", "aarch64") else "x64"


def artifact_name(name: str, version: str, arch: str) -> str:
    return f"{name}-{version}-{arch}.dmg"


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def signature_block_reason(verified: bool, detail: str, allow_unsigned: bool) -> str | None:
    """返回 None 表示放行，返回字符串表示拒绝原因。

    与 FileOops 的同名函数同一条判据：**静默跳过比报错更坏**——包照样打出来、
    照样发出去，用户那边却是坏的。
    """
    if allow_unsigned:
        return None
    if not verified:
        return f"签名没有成立，拒绝出包：{detail}"
    return None


def build_app() -> None:
    result = run(["cargo", "tauri", "build", "--bundles", "app"], cwd=APP_DIR)
    if result.returncode != 0:
        raise PackageError(f"构建失败：\n{result.stdout}\n{result.stderr}")


def sign_app(app: Path, identity: str) -> tuple[bool, str]:
    args = [
        "codesign",
        "--force",
        "--deep",
        "--options",
        "runtime",
        "--entitlements",
        str(ENTITLEMENTS),
        "--sign",
        identity,
        str(app),
    ]
    result = run(args)
    if result.returncode != 0:
        return False, result.stderr.strip()
    return verify_app(app)


def verify_app(app: Path) -> tuple[bool, str]:
    result = run(["codesign", "--verify", "--deep", "--strict", "--verbose=2", str(app)])
    return result.returncode == 0, (result.stderr or result.stdout).strip()


def make_dmg(app: Path, target: Path, volume_name: str) -> None:
    if target.exists():
        target.unlink()
    result = run(
        [
            "hdiutil",
            "create",
            "-volname",
            volume_name,
            "-srcfolder",
            str(app),
            "-ov",
            "-format",
            "UDZO",
            str(target),
        ]
    )
    if result.returncode != 0:
        raise PackageError(f"打 dmg 失败：{result.stderr.strip()}")


def sign_dmg(dmg: Path, identity: str) -> tuple[bool, str]:
    result = run(["codesign", "--force", "--sign", identity, str(dmg)])
    if result.returncode != 0:
        return False, result.stderr.strip()
    check = run(["codesign", "--verify", "--verbose=2", str(dmg)])
    return check.returncode == 0, (check.stderr or check.stdout).strip()


def locate_cached_rclone(lock_path: Path = RCLONE_LOCK, root: Path = ROOT) -> Path:
    """按 rclone.lock 找到本机解包好的 rclone 二进制（fetch_rclone.py 的解包位置）。"""
    try:
        lock = json.loads(Path(lock_path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        raise PackageError(f"读不到 rclone.lock：{exc}")
    version = str(lock.get("version") or "").strip()
    key = "darwin-arm64" if arch_label() == "arm64" else "darwin-amd64"
    target = (lock.get("targets") or {}).get(key) or {}
    archive = str(target.get("archive") or "").strip()
    if not version or not archive:
        raise PackageError(f"rclone.lock 里缺少 {key} 的产物信息")
    candidate = (
        Path(root) / "target" / "rclone" / version / key / Path(archive).stem / "rclone"
    )
    if not candidate.is_file():
        raise PackageError(
            f"找不到 rclone 侧车：{candidate}（先跑 python3 scripts/fetch_rclone.py fetch）"
        )
    return candidate


def bundle_rclone(app: Path, binary: Path, license_source: Path | None = None) -> Path:
    """把 rclone 二进制与 MIT 许可文本放入 .app 的 Resources（resource_dir 查这里）。"""
    resources = app / "Contents" / "Resources"
    resources.mkdir(parents=True, exist_ok=True)
    dest = resources / "rclone"
    shutil.copy2(binary, dest)
    dest.chmod(dest.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    source = license_source or RCLONE_LICENSE
    if not source.is_file():
        raise PackageError(f"找不到 rclone 许可文本：{source}")
    shutil.copy2(source, resources / "rclone-LICENSE.txt")
    return dest


def verify_packaged_app(app: Path, expected_rclone: str) -> None:
    """打包后验实物：Resources 里必需随包件必须齐全、可执行且哈希对得上。"""
    resources = app / "Contents" / "Resources"
    if not resources.is_dir():
        raise PackageError(f"打包产物缺少资源目录：{resources}")
    result = packaged.verify_resources(
        resources, "darwin", expected_hashes={"rclone": expected_rclone}
    )
    if result["optional"]:
        print(f"[package] 警告：随包清单有非必需项缺失 {len(result['optional'])} 项")
    if not result["ok"]:
        raise PackageError(packaged.format_problems(result, "darwin", str(resources)))
    print(f"[package] 打包产物校验通过：darwin {result['checked']} 项（{resources}）")


def discover_identity() -> str | None:
    """用钥匙串里那张可用的签名证书，不写死身份。

    写死 `-`（ad-hoc）会让人以为签名已经做过了：ad-hoc 的包在自己机器上打开都要
    右键选「打开」，别人机器直接被拦。只有真找不到证书时才退回 ad-hoc，并把这件事
    显式说出来，不静默降级。
    """
    result = run(["security", "find-identity", "-v", "-p", "codesigning"])
    if result.returncode != 0:
        return None
    for line in result.stdout.splitlines():
        match = re.search(r'"(.+)"', line)
        if match:
            return match.group(1)
    return None


def notarize(dmg: Path) -> str:
    """有 keychain profile 才跑公证，没有就明确跳过。

    凭据只能走 `notarytool store-credentials` 建好的 profile：把 apple-id 与密码
    拼进命令行等于把密码写进 ps 输出。没凭据时跳过不失败，但要在输出里说清楚，
    否则「看起来公证过了」比「知道没公证」更危险。
    """
    profile = os.environ.get("MOORING_NOTARY_PROFILE", "").strip()
    if not profile:
        return ("跳过公证：没有 keychain profile（先 xcrun notarytool store-credentials <名字>，"
                "再设 MOORING_NOTARY_PROFILE）")
    submitted = run(["xcrun", "notarytool", "submit", str(dmg), "--wait",
                     "--keychain-profile", profile])
    if submitted.returncode != 0:
        detail = (submitted.stderr or submitted.stdout).strip().replace("\n", " ")[:300]
        return f"公证失败：{detail}"
    stapled = run(["xcrun", "stapler", "staple", str(dmg)])
    if stapled.returncode != 0:
        detail = (stapled.stderr or stapled.stdout).strip().replace("\n", " ")[:300]
        return f"公证通过但装订失败：{detail}"
    return "公证完成并已装订"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="打 macOS 产物（app + dmg）")
    parser.add_argument("--skip-build", action="store_true", help="复用已有的 .app")
    parser.add_argument("--out", default="release", help="产物目录，默认 release/")
    parser.add_argument("--allow-unsigned", action="store_true", help="只在本地试跑时使用")
    args = parser.parse_args(argv)

    if sys.platform != "darwin":
        print("[package] 这个脚本只打 macOS 产物；Windows 用 cargo tauri build", file=sys.stderr)
        return 2

    version = product_version()
    name = product_name()
    identity = os.environ.get("APPLE_SIGNING_IDENTITY") or discover_identity() or ADHOC
    if identity == ADHOC:
        print("[package] 钥匙串里没有签名证书，退回 ad-hoc：这个包在本机也要右键打开", file=sys.stderr)

    try:
        if not args.skip_build:
            print(f"[package] 构建 {name} {version} …")
            build_app()

        app = BUNDLE / f"{name}.app"
        if not app.is_dir():
            raise PackageError(f"找不到 {app}，先跑一次不带 --skip-build 的")

        print("[package] 捆绑 rclone 侧车")
        rclone_source = locate_cached_rclone()
        bundle_rclone(app, rclone_source)
        verify_packaged_app(app, sha256_of(rclone_source))

        print(f"[package] 签名 app（{identity}）")
        ok, detail = sign_app(app, identity)
        reason = signature_block_reason(ok, detail, args.allow_unsigned)
        if reason:
            raise PackageError(reason + "\n（确需出无签名包时加 --allow-unsigned，并在发布说明里写明）")
        if not ok:
            print(f"[package] 警告：出的是无签名包 —— {detail}", file=sys.stderr)

        out_dir = (ROOT / args.out).resolve()
        out_dir.mkdir(parents=True, exist_ok=True)
        dmg = out_dir / artifact_name(name, version, arch_label())
        print(f"[package] 打 dmg → {dmg}")
        make_dmg(app, dmg, name)

        ok, detail = sign_dmg(dmg, identity)
        reason = signature_block_reason(ok, detail, args.allow_unsigned)
        if reason:
            raise PackageError(reason)
        notary = notarize(dmg)
        print(f"[package] {notary}")
    except PackageError as err:
        print(f"[package] 失败：{err}", file=sys.stderr)
        return 1

    size = dmg.stat().st_size
    digest = sha256_of(dmg)
    print("[package] 完成")
    print(f"  dmg     : {dmg}")
    print(f"  size    : {size}")
    print(f"  sha256  : {digest}")
    print(f"  公证    : {notary}")
    print("  下一步  : python3 scripts/release_manifest.py --version %s --asset macos:%s:%s" % (
        version,
        arch_label(),
        dmg,
    ))
    return 0


if __name__ == "__main__":
    sys.exit(main())
