#!/usr/bin/env python3
"""清单生成脚本的回归测试。

跑法：python3 scripts/test_release_manifest.py
重点锁三件事：摘要必须对应真文件、资产名必须与清单一致（拼错就是一条打不开的更新）、
没签名就必须失败而不是静默放过。
"""

from __future__ import annotations

import base64
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_manifest as rm  # noqa: E402


class VersionTests(unittest.TestCase):
    def test_accepts_plain_semver(self):
        self.assertEqual(rm.normalize_version("0.2.0"), "0.2.0")

    def test_strips_v_prefix(self):
        self.assertEqual(rm.normalize_version("v1.10.3"), "1.10.3")

    def test_accepts_prerelease(self):
        self.assertEqual(rm.normalize_version("1.0.0-rc.1"), "1.0.0-rc.1")

    def test_rejects_two_part_version(self):
        with self.assertRaises(rm.ManifestError):
            rm.normalize_version("0.2")

    def test_rejects_leading_zero(self):
        with self.assertRaises(rm.ManifestError):
            rm.normalize_version("01.2.3")

    def test_rejects_garbage(self):
        with self.assertRaises(rm.ManifestError):
            rm.normalize_version("latest")


class AssetNamingTests(unittest.TestCase):
    def test_macos_name(self):
        self.assertEqual(rm.expected_asset_name("0.2.0", "macos", "arm64"), "Mooring-0.2.0-arm64.dmg")

    def test_windows_name(self):
        self.assertEqual(rm.expected_asset_name("0.2.0", "windows", "x64"), "Mooring-0.2.0-x64.exe")


class CollectAssetTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self):
        self._tmp.cleanup()

    def touch(self, name: str, payload: bytes = b"payload") -> Path:
        path = self.root / name
        path.write_bytes(payload)
        return path

    def test_records_size_and_digest(self):
        dmg = self.touch("Mooring-0.2.0-arm64.dmg", b"mac-bytes")
        assets = rm.collect_assets("0.2.0", [f"macos:arm64:{dmg}"], allow_missing=True)
        self.assertEqual(assets[0]["bytes"], 9)
        self.assertEqual(assets[0]["url"], "Mooring-0.2.0-arm64.dmg")
        self.assertEqual(assets[0]["sha256"], rm.sha256_of(dmg))

    def test_digest_changes_with_content(self):
        first = self.touch("Mooring-0.2.0-arm64.dmg", b"a")
        before = rm.collect_assets("0.2.0", [f"macos:arm64:{first}"], True)[0]["sha256"]
        first.write_bytes(b"b")
        after = rm.collect_assets("0.2.0", [f"macos:arm64:{first}"], True)[0]["sha256"]
        self.assertNotEqual(before, after)

    def test_rejects_version_mismatch_in_filename(self):
        path = self.touch("Mooring-0.1.0-arm64.dmg")
        with self.assertRaises(rm.ManifestError):
            rm.collect_assets("0.2.0", [f"macos:arm64:{path}"], True)

    def test_rejects_duplicate_platform(self):
        path = self.touch("Mooring-0.2.0-arm64.dmg")
        with self.assertRaises(rm.ManifestError):
            rm.collect_assets("0.2.0", [f"macos:arm64:{path}", f"macos:arm64:{path}"], True)

    def test_rejects_unknown_platform(self):
        path = self.touch("Mooring-0.2.0-arm64.dmg")
        with self.assertRaises(rm.ManifestError):
            rm.collect_assets("0.2.0", [f"linux:arm64:{path}"], True)

    def test_rejects_missing_file(self):
        with self.assertRaises(rm.ManifestError):
            rm.collect_assets("0.2.0", [f"macos:arm64:{self.root / 'nope.dmg'}"], True)

    def test_rejects_empty_file(self):
        path = self.touch("Mooring-0.2.0-arm64.dmg", b"")
        with self.assertRaises(rm.ManifestError):
            rm.collect_assets("0.2.0", [f"macos:arm64:{path}"], True)

    def test_requires_both_platforms_by_default(self):
        dmg = self.touch("Mooring-0.2.0-arm64.dmg")
        with self.assertRaises(rm.ManifestError):
            rm.collect_assets("0.2.0", [f"macos:arm64:{dmg}"], allow_missing=False)


class RcloneMetadataTests(unittest.TestCase):
    def test_attaches_rclone_version_and_digest_to_matching_asset(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dmg = root / "Mooring-0.2.0-arm64.dmg"
            exe = root / "Mooring-0.2.0-x64.exe"
            rclone = root / "rclone-mac"
            dmg.write_bytes(b"mac")
            exe.write_bytes(b"win")
            rclone.write_bytes(b"rclone-bytes")
            assets = rm.collect_assets(
                "0.2.0", [f"macos:arm64:{dmg}", f"windows:x64:{exe}"], allow_missing=False
            )
            rm.attach_rclone(assets, [f"macos:arm64:{rclone}"], "1.76.1")
            self.assertEqual(
                assets[0]["rclone"], {"version": "1.76.1", "sha256": rm.sha256_of(rclone)}
            )
            self.assertNotIn("rclone", assets[1])

    def test_rejects_rclone_without_matching_asset_or_duplicate(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dmg = root / "Mooring-0.2.0-arm64.dmg"
            rclone = root / "rclone-mac"
            dmg.write_bytes(b"mac")
            rclone.write_bytes(b"rclone-bytes")
            assets = rm.collect_assets("0.2.0", [f"macos:arm64:{dmg}"], allow_missing=True)
            with self.assertRaises(rm.ManifestError):
                rm.attach_rclone(assets, [f"windows:x64:{rclone}"], "1.76.1")
            with self.assertRaises(rm.ManifestError):
                rm.attach_rclone(
                    assets, [f"macos:arm64:{rclone}", f"macos:arm64:{rclone}"], "1.76.1"
                )

    def test_reads_rclone_version_from_lock(self):
        with tempfile.TemporaryDirectory() as tmp:
            lock = Path(tmp) / "rclone.lock"
            lock.write_text('{"version": "1.76.1"}', encoding="utf-8")
            self.assertEqual(rm.read_rclone_version(lock), "1.76.1")
            lock.write_text("{}", encoding="utf-8")
            with self.assertRaises(rm.ManifestError):
                rm.read_rclone_version(lock)


class NotesTests(unittest.TestCase):
    def test_reads_inline_notes(self):
        self.assertEqual(rm.read_notes(["修好重连", " "], None), ["修好重连"])

    def test_reads_notes_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "notes.txt"
            path.write_text("一\n\n二\n", encoding="utf-8")
            self.assertEqual(rm.read_notes([], str(path)), ["一", "二"])

    def test_empty_notes_rejected(self):
        with self.assertRaises(rm.ManifestError):
            rm.read_notes([], None)


class OutputTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.dist = self.root / "dist"
        self.mac = self.root / "Mooring-0.2.0-arm64.dmg"
        self.win = self.root / "Mooring-0.2.0-x64.exe"
        self.mac.write_bytes(b"mac")
        self.win.write_bytes(b"win")
        self.manifest = rm.build_manifest(
            "0.2.0",
            "2026-12-08T00:00:00Z",
            ["修好重连"],
            rm.collect_assets(
                "0.2.0",
                [f"macos:arm64:{self.mac}", f"windows:x64:{self.win}"],
                allow_missing=False,
            ),
        )

    def tearDown(self):
        self._tmp.cleanup()

    def test_serialized_bytes_are_stable(self):
        first = rm.serialize(self.manifest)
        second = rm.serialize(json.loads(first))
        self.assertEqual(first, second)
        self.assertTrue(first.endswith(b"\n"))

    def test_refuses_unsigned_output(self):
        with self.assertRaises(rm.ManifestError):
            rm.write_outputs(self.manifest, self.dist, None, allow_unsigned=False)
        self.assertFalse((self.dist / "latest.json").exists())

    def test_writes_unsigned_when_allowed(self):
        path, signature = rm.write_outputs(self.manifest, self.dist, None, allow_unsigned=True)
        self.assertIsNone(signature)
        payload = json.loads(path.read_text(encoding="utf-8"))
        self.assertEqual(payload["schema"], 1)
        self.assertEqual(payload["releaseTag"], "v0.2.0")
        self.assertEqual(len(payload["assets"]), 2)

    def test_manifest_round_trips_assets(self):
        path, _ = rm.write_outputs(self.manifest, self.dist, None, allow_unsigned=True)
        payload = json.loads(path.read_text(encoding="utf-8"))
        urls = [asset["url"] for asset in payload["assets"]]
        self.assertEqual(sorted(urls), ["Mooring-0.2.0-arm64.dmg", "Mooring-0.2.0-x64.exe"])

    def test_signature_is_64_bytes_base64(self):
        if shutil.which("openssl") is None:
            self.skipTest("本机没有 openssl，跳过签名用例")
        key = self.root / "key.pem"
        subprocess.run(
            ["openssl", "genpkey", "-algorithm", "ED25519", "-out", str(key)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        path, signature_path = rm.write_outputs(self.manifest, self.dist, key, allow_unsigned=False)
        decoded = base64.b64decode(signature_path.read_bytes().strip())
        self.assertEqual(len(decoded), 64)

        # 用公钥验一遍：签名件与清单字节必须严格对应。
        pub = self.root / "pub.pem"
        subprocess.run(
            ["openssl", "pkey", "-in", str(key), "-pubout", "-out", str(pub)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        sig_file = self.root / "sig.bin"
        sig_file.write_bytes(decoded)
        verify = subprocess.run(
            ["openssl", "pkeyutl", "-verify", "-pubin", "-inkey", str(pub), "-rawin",
             "-in", str(path), "-sigfile", str(sig_file)],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.assertEqual(verify.returncode, 0, verify.stderr.decode("utf-8", "replace"))

    def test_missing_key_file_is_reported(self):
        with self.assertRaises(rm.ManifestError):
            rm.write_outputs(self.manifest, self.dist, self.root / "absent.pem", allow_unsigned=False)


class CommandLineTests(unittest.TestCase):
    def test_returns_two_on_usage_error(self):
        self.assertEqual(rm.main(["--version", "0.2"]), 2)

    def test_returns_zero_on_unsigned_trial(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Mooring-0.2.0-arm64.dmg").write_bytes(b"mac")
            (root / "Mooring-0.2.0-x64.exe").write_bytes(b"win")
            code = rm.main(
                [
                    "--version", "0.2.0",
                    "--asset", f"macos:arm64:{root / 'Mooring-0.2.0-arm64.dmg'}",
                    "--asset", f"windows:x64:{root / 'Mooring-0.2.0-x64.exe'}",
                    "--note", "修好重连",
                    "--out", str(root / "dist"),
                    "--allow-unsigned",
                ]
            )
            self.assertEqual(code, 0)
            self.assertTrue((root / "dist" / "latest.json").is_file())


if __name__ == "__main__":
    unittest.main(verbosity=2)
