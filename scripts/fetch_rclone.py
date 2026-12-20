#!/usr/bin/env python3
"""rclone 侧车二进制的获取与离线校验。

单一事实来源是同目录的 rclone.lock：版本、双端产物名与 sha256、签名公钥指纹。
只有 fetch 子命令联网；verify 子命令只读本地缓存，供门禁调用。
不走 GitHub：本机的 GitHub 域名解析会被投到非官方地址。
"""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOCK = Path(__file__).resolve().parent / "rclone.lock"
CACHE = ROOT / "release" / "rclone"
UNPACK = ROOT / "target" / "rclone"


def load_lock():
    return json.loads(LOCK.read_text(encoding="utf-8"))


def gpg_home(lock, workdir):
    """用临时钥匙串只导入仓库固定公钥，避免污染调用者的钥匙串。"""
    home = Path(workdir) / "gnupg"
    home.mkdir(parents=True, exist_ok=True)
    os.chmod(home, 0o700)
    pub = ROOT / lock["signature"]["public_key"]
    subprocess.run(
        ["gpg", "--batch", "--homedir", str(home), "--import", str(pub)],
        check=True, capture_output=True,
    )
    out = subprocess.run(
        ["gpg", "--batch", "--homedir", str(home), "--with-colons",
         "--fingerprint", "--list-keys"],
        check=True, capture_output=True, text=True,
    ).stdout
    fps = [line.split(":")[9] for line in out.splitlines() if line.startswith("fpr:")]
    expected = lock["signature"]["key_fingerprint"].replace(" ", "")
    if expected not in fps:
        raise RuntimeError("固定公钥指纹与 lock 不一致: 期望 %s, 实得 %s" % (expected, fps))
    return home


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def verify_checksums(home, sums_path):
    """SHA256SUMS 是 clearsign 内嵌签名，gpg --verify 直接读文件即可。"""
    r = subprocess.run(
        ["gpg", "--batch", "--homedir", str(home), "--verify", str(sums_path)],
        capture_output=True, text=True,
    )
    if r.returncode != 0:
        raise RuntimeError("SHA256SUMS 验签失败: " + (r.stderr or r.stdout).strip())
    signed = subprocess.run(
        ["gpg", "--batch", "--homedir", str(home), "--decrypt", str(sums_path)],
        check=True, capture_output=True, text=True,
    ).stdout
    table = {}
    for line in signed.splitlines():
        line = line.strip()
        if not line or line[0] == "-":
            continue
        parts = line.split(None, 1)
        if len(parts) == 2:
            table[parts[1].strip()] = parts[0].lower()
    return table


def download(url, dest):
    # 官方 CDN 对无 User-Agent 的请求返回 403。
    req = urllib.request.Request(url, headers={"User-Agent": "Mooring-rclone-fetch/1.0"})
    with urllib.request.urlopen(req, timeout=60) as resp, open(dest, "wb") as f:
        shutil.copyfileobj(resp, f)


def cmd_fetch(lock):
    ver = lock["version"]
    base = lock["base_url"]
    # 临时 homedir 放短路径：gpg-agent 的 unix socket 受 104 字节路径上限约束，
    # 系统 temp 的长路径会让 agent 连不上、import 返回 2。
    with tempfile.TemporaryDirectory(prefix="mrf-", dir="/tmp") as td:
        home = gpg_home(lock, td)
        sums = Path(td) / lock["checksum_file"]
        print("下载 %s/%s" % (base, lock["checksum_file"]))
        download("%s/%s" % (base, lock["checksum_file"]), sums)
        table = verify_checksums(home, sums)
        print("SHA256SUMS 签名有效")
        for target, meta in lock["targets"].items():
            name = meta["archive"]
            expected = meta["sha256"].lower()
            if table.get(name) != expected:
                raise RuntimeError("%s 的签名哈希与 lock 不一致" % name)
            cached = CACHE / ver / target / name
            cached.parent.mkdir(parents=True, exist_ok=True)
            tmp = cached.with_suffix(cached.suffix + ".part")
            print("下载 %s" % name)
            download("%s/%s" % (base, name), tmp)
            got = sha256(tmp)
            if got != expected:
                tmp.unlink(missing_ok=True)
                raise RuntimeError("%s 下载哈希不符: 期望 %s, 实得 %s" % (name, expected, got))
            os.replace(tmp, cached)
            print("  %s 缓存完成 sha256=%s" % (target, got[:16]))


def cmd_verify(lock):
    ver = lock["version"]
    for target, meta in lock["targets"].items():
        name = meta["archive"]
        cached = CACHE / ver / target / name
        if not cached.exists():
            raise RuntimeError("缺缓存 %s，请先运行 fetch 子命令" % cached)
        got = sha256(cached)
        if got != meta["sha256"].lower():
            raise RuntimeError("%s 缓存哈希不符" % name)
        out = UNPACK / ver / target
        with zipfile.ZipFile(cached) as z:
            z.extractall(out)
        exe = out / Path(name).stem / ("rclone.exe" if target.startswith("windows") else "rclone")
        if not exe.exists():
            raise RuntimeError("解压后未找到可执行文件: %s" % exe)
        # 版本常量只能在本平台核：exe 不能在 macOS 上跑，反之亦然。
        current = "windows-amd64" if os.name == "nt" else "darwin-arm64"
        if target == current:
            if not target.startswith("windows"):
                os.chmod(exe, 0o755)  # zip 不保留可执行位
            r = subprocess.run([str(exe), "version"], capture_output=True, text=True)
            if r.returncode != 0 or ("rclone v" + ver) not in r.stdout:
                raise RuntimeError("版本核对失败: %s / %s" % (r.stdout[:120], r.stderr[:120]))
            print("%s 缓存哈希与版本核对通过: %s" % (target, r.stdout.splitlines()[0]))
        else:
            print("%s 缓存哈希与解压核对通过（异平台，version 留待该端核对）" % target)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("command", choices=["fetch", "verify"])
    args = ap.parse_args()
    lock = load_lock()
    try:
        if args.command == "fetch":
            cmd_fetch(lock)
        else:
            cmd_verify(lock)
    except Exception as exc:
        print("失败: %s" % exc, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
