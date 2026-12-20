#!/usr/bin/env python3
"""rclone 供应链脚本的回归测试。

跑法：python3 scripts/test_fetch_rclone.py
锁四件事：锁文件字段齐全、缓存缺失必须报错并要求先 fetch、
SHA256SUMS 解析按已签名内容取哈希、公钥指纹必须与锁文件一致。
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import fetch_rclone as fr  # noqa: E402


class LockFileTests(unittest.TestCase):
    def test_lock_declares_both_targets(self):
        lock = fr.load_lock()
        self.assertRegex(lock["version"], r"^\d+\.\d+\.\d+$")
        self.assertEqual(
            sorted(lock["targets"].keys()), ["darwin-arm64", "windows-amd64"]
        )
        for meta in lock["targets"].values():
            self.assertEqual(len(meta["sha256"]), 64)
            self.assertIn(lock["version"], meta["archive"])
            self.assertTrue(meta["archive"].endswith(".zip"))

    def test_signature_block_has_public_key_and_fingerprint(self):
        lock = fr.load_lock()
        sig = lock["signature"]
        self.assertEqual(sig["kind"], "clearsign-embedded")
        self.assertEqual(len(sig["key_fingerprint"]), 40)
        self.assertTrue((fr.ROOT / sig["public_key"]).is_file())


class Sha256Tests(unittest.TestCase):
    def test_matches_a_known_digest(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "blob"
            path.write_bytes(b"mooring\n")
            self.assertEqual(
                fr.sha256(path),
                "301e18667552f236d52ce63daaec7e797d93ed9e4eb9088518a4e4c26a6f01dd",
            )


class ChecksumParseTests(unittest.TestCase):
    def test_skips_signature_armor_and_parses_hashes(self):
        signed = "\n".join([
            "- -----BEGIN PGP SIGNED MESSAGE-----",
            "- Hash: SHA512",
            "- ",
            "a" * 64 + "  rclone-x.zip",
            "b" * 64 + "  rclone-y.zip",
        ]) + "\n"
        ok = subprocess.CompletedProcess([], 0, "", "")
        decrypt = subprocess.CompletedProcess([], 0, signed, "")
        with mock.patch.object(fr.subprocess, "run", side_effect=[ok, decrypt]):
            table = fr.verify_checksums(Path("/tmp"), Path("/tmp/SHA256SUMS"))
        self.assertEqual(table["rclone-x.zip"], "a" * 64)
        self.assertEqual(table["rclone-y.zip"], "b" * 64)

    def test_invalid_signature_is_rejected(self):
        bad = subprocess.CompletedProcess([], 1, "", "BAD signature")
        with mock.patch.object(fr.subprocess, "run", return_value=bad):
            with self.assertRaises(RuntimeError):
                fr.verify_checksums(Path("/tmp"), Path("/tmp/SHA256SUMS"))


class FingerprintTests(unittest.TestCase):
    def test_fingerprint_mismatch_raises(self):
        lock = fr.load_lock()
        out = "fpr:::::::::" + "0" * 40 + ":\n"
        result = subprocess.CompletedProcess([], 0, out, "")
        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch.object(fr.subprocess, "run", return_value=result):
                with self.assertRaises(RuntimeError):
                    fr.gpg_home(lock, tmp)


class VerifyCacheTests(unittest.TestCase):
    def test_missing_cache_reports_fetch_hint(self):
        lock = fr.load_lock()
        with tempfile.TemporaryDirectory() as tmp:
            saved_cache, saved_unpack = fr.CACHE, fr.UNPACK
            fr.CACHE, fr.UNPACK = Path(tmp), Path(tmp)
            try:
                with self.assertRaises(RuntimeError) as ctx:
                    fr.cmd_verify(lock)
            finally:
                fr.CACHE, fr.UNPACK = saved_cache, saved_unpack
        self.assertIn("fetch", str(ctx.exception))

    def test_wrong_cached_hash_is_rejected(self):
        lock = fr.load_lock()
        with tempfile.TemporaryDirectory() as tmp:
            saved_cache, saved_unpack = fr.CACHE, fr.UNPACK
            fr.CACHE, fr.UNPACK = Path(tmp), Path(tmp)
            try:
                for target, meta in lock["targets"].items():
                    path = fr.CACHE / lock["version"] / target / meta["archive"]
                    path.parent.mkdir(parents=True)
                    path.write_bytes(b"not-the-real-archive")
                with self.assertRaises(RuntimeError) as ctx:
                    fr.cmd_verify(lock)
            finally:
                fr.CACHE, fr.UNPACK = saved_cache, saved_unpack
        self.assertIn("哈希不符", str(ctx.exception))


class CliTests(unittest.TestCase):
    def test_unknown_subcommand_exits(self):
        with mock.patch.object(sys, "argv", ["fetch_rclone.py", "bogus"]):
            with self.assertRaises(SystemExit):
                fr.main()


if __name__ == "__main__":
    unittest.main(verbosity=2)
