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
import packaged_artifacts as pa  # noqa: E402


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
        self.assertEqual(pk.product_version(), "0.2.0")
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


class RcloneBundleTests(unittest.TestCase):
    def test_bundles_rclone_and_license_into_app_resources(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            app = root / "Mooring.app"
            (app / "Contents" / "Resources").mkdir(parents=True)
            src = root / "rclone"
            src.write_bytes(b"rclone-binary")
            lic = root / "LICENSE"
            lic.write_text("MIT\n", encoding="utf-8")
            dest = pk.bundle_rclone(app, src, lic)
            self.assertEqual(dest, app / "Contents" / "Resources" / "rclone")
            self.assertEqual(dest.read_bytes(), b"rclone-binary")
            self.assertTrue(dest.stat().st_mode & 0o111, "随包 rclone 必须可执行")
            self.assertEqual(
                (app / "Contents" / "Resources" / "rclone-LICENSE.txt").read_text(encoding="utf-8"),
                "MIT\n",
            )

    def test_locates_cached_rclone_from_lock_and_rejects_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            lock = root / "rclone.lock"
            lock.write_text(
                '{"version":"9.9.9","targets":{"darwin-arm64":{"archive":"rclone-v9.9.9-osx-arm64.zip"}}}',
                encoding="utf-8",
            )
            cached = root / "target" / "rclone" / "9.9.9" / "darwin-arm64" / "rclone-v9.9.9-osx-arm64" / "rclone"
            self.assertRaises(pk.PackageError, pk.locate_cached_rclone, lock, root)
            cached.parent.mkdir(parents=True)
            cached.write_bytes(b"bin")
            self.assertEqual(pk.locate_cached_rclone(lock, root), cached)
            cached.unlink()
            self.assertRaises(pk.PackageError, pk.locate_cached_rclone, lock, root)


class WindowsInstallerPayloadTests(unittest.TestCase):
    def test_windows_installer_embeds_and_copies_rclone_with_license(self):
        root = Path(__file__).resolve().parent.parent
        core = (
            root / "crates" / "mooring-app" / "installer-win" / "InstallerCore.cs"
        ).read_text(encoding="utf-8")
        build = (
            root / "crates" / "mooring-app" / "installer-win" / "build-installer.ps1"
        ).read_text(encoding="utf-8")
        for needle in ("payload.rclone.exe.gz", "RcloneExeName = \"rclone.exe\"", "rclone-LICENSE.txt"):
            self.assertIn(needle, core)
        self.assertIn("/resource:' + $gzRclone + ',payload.rclone.exe.gz", build)
        self.assertIn("/resource:' + $licenseFile + ',rclone-LICENSE.txt", build)
        self.assertIn("scripts\\rclone.lock", build)
        self.assertIn("File.Copy(payloadRclone, targetRclone, true)", core)


class PackagedArtifactsTests(unittest.TestCase):
    def make_resources(self, tmp: Path, *, with_rclone=True, executable=True) -> Path:
        resources = tmp / "Mooring.app" / "Contents" / "Resources"
        resources.mkdir(parents=True)
        if with_rclone:
            rclone = resources / "rclone"
            rclone.write_bytes(b"rclone-bytes")
            if executable:
                rclone.chmod(0o755)
        (resources / "rclone-LICENSE.txt").write_text("MIT\n", encoding="utf-8")
        return resources

    def test_manifest_has_required_paths_for_both_platforms(self):
        artifacts = pa.load_artifacts()
        self.assertTrue(artifacts, "随包清单不能为空")
        for entry in artifacts:
            self.assertTrue(pa.is_required(entry, "darwin"), f"{entry.get('id')} 必须在 darwin 必需")
            self.assertTrue(pa.is_required(entry, "win32"), f"{entry.get('id')} 必须在 win32 必需")
            self.assertTrue(pa.resolve_path(entry, "darwin"))
            self.assertTrue(pa.resolve_path(entry, "win32"))

    def test_packaged_resources_pass_and_fail_on_missing_or_non_executable(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            good = self.make_resources(root / "good")
            expected = {"rclone": pa.sha256_of(good / "rclone")}
            result = pa.verify_resources(good, "darwin", expected_hashes=expected)
            self.assertTrue(result["ok"], result)
            self.assertEqual(result["checked"], 2)

            missing = self.make_resources(root / "missing", with_rclone=False)
            result = pa.verify_resources(missing, "darwin", expected_hashes=expected)
            self.assertFalse(result["ok"])
            self.assertEqual(result["required"][0]["problem"], "missing")

            plain = self.make_resources(root / "plain", executable=False)
            result = pa.verify_resources(plain, "darwin", expected_hashes=expected)
            self.assertFalse(result["ok"])
            self.assertEqual(result["required"][0]["problem"], "not-executable")

            tampered = self.make_resources(root / "tampered")
            (tampered / "rclone").write_bytes(b"other")
            result = pa.verify_resources(tampered, "darwin", expected_hashes=expected)
            self.assertFalse(result["ok"])
            self.assertEqual(result["required"][0]["problem"], "hash-mismatch")

    def test_macos_packager_runs_post_bundle_verification_without_skip(self):
        source = (Path(__file__).resolve().parent / "package.py").read_text(encoding="utf-8")
        self.assertIn("verify_packaged_app(app, sha256_of(rclone_source))", source)
        self.assertIn("bundle_rclone(app, rclone_source)", source)
        self.assertNotIn("跳过打包产物校验", source)


if __name__ == "__main__":
    unittest.main(verbosity=2)
