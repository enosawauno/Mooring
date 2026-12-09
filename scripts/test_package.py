#!/usr/bin/env python3
"""打包脚本的单元测试。

跑法：python3 scripts/test_package.py
锁三件事：产物名与发布清单的 platform:arch 对得上、摘要必须对应真文件、
**签名不成立时默认失败**（而不是打出一个坏包）。
"""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import package as pk  # noqa: E402


class NamingTests(unittest.TestCase):
    def test_arch_label_folds_the_two_arm_spellings(self):
        self.assertEqual(pk.arch_label("arm64"), "arm64")
        self.assertEqual(pk.arch_label("aarch64"), "arm64")
        self.assertEqual(pk.arch_label("x86_64"), "x64")
        self.assertEqual(pk.arch_label("AMD64"), "x64")

    def test_artifact_name_carries_name_version_arch(self):
        self.assertEqual(
            pk.artifact_name("Mooring", "0.1.0", "arm64"), "Mooring-0.1.0-arm64.dmg"
        )


class SignatureRuleTests(unittest.TestCase):
    def test_a_missing_signature_blocks_the_package(self):
        reason = pk.signature_block_reason(False, "code object is not signed at all", False)
        self.assertIsNotNone(reason)
        assert reason is not None
        self.assertIn("拒绝出包", reason)

    def test_a_good_signature_passes(self):
        self.assertIsNone(pk.signature_block_reason(True, "", False))

    def test_the_escape_hatch_is_explicit(self):
        # 逃生舱只放行，不改变"签名没成立"这个事实。
        self.assertIsNone(pk.signature_block_reason(False, "unsigned", True))


class VersionTests(unittest.TestCase):
    def test_version_comes_from_the_tauri_config(self):
        self.assertEqual(pk.product_version(), "0.1.0")
        self.assertEqual(pk.product_name(), "Mooring")

    def test_a_config_without_version_is_an_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "tauri.conf.json"
            path.write_text('{"productName": "X"}', encoding="utf-8")
            with self.assertRaises(pk.PackageError):
                pk.product_version(path)


class DigestTests(unittest.TestCase):
    def test_sha256_matches_a_known_value(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "blob"
            path.write_bytes(b"mooring\n")
            self.assertEqual(
                pk.sha256_of(path),
                "301e18667552f236d52ce63daaec7e797d93ed9e4eb9088518a4e4c26a6f01dd",
            )


if __name__ == "__main__":
    unittest.main(verbosity=2)
