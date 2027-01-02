#!/usr/bin/env python3
"""Isolated checks for independent release metadata; never build or touch user data."""
from pathlib import Path
import json
import tempfile
import unittest
from unittest.mock import patch

import release_versions as versions

ROOT = Path(__file__).resolve().parents[3]
NATIVE = (
    versions.RELEASE_MANIFEST, "apps/desktop/Cargo.toml", "apps/desktop/Cargo.lock", "apps/desktop/package.json", "apps/desktop/package-lock.json",
    "apps/desktop/src-tauri/Cargo.toml", "apps/desktop/src-tauri/tauri.conf.json",
    "apps/mobile/app/build.gradle.kts", "services/sync-server/Cargo.toml",
    "services/sync-server/Cargo.lock", "services/sync-server/vendor/domain/Cargo.toml",
)


class ReleaseVersionTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="pts-version-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        manifest = {"schema_version": 1, "components": {
            key: {"version": "0.8.0" if key in {"desktop", "android"} else "0.1.0",
                  "source_dir": directory, "kind": kind, "tag_prefix": key + "-v"}
            for key, (directory, kind) in versions.COMPONENTS.items()
        }}
        fixtures = {
            versions.RELEASE_MANIFEST: json.dumps(manifest, indent=2) + "\n",
            "apps/desktop/Cargo.toml": '[workspace.package]\nversion = "0.8.0"\nedition = "2024"\n',
            "apps/desktop/Cargo.lock": 'version = 4\n\n' + ''.join(
                '[[package]]\nname = "' + name + '"\nversion = "0.8.0"\n\n'
                for name in versions.DESKTOP_PACKAGES) + '[[package]]\nname = "unrelated"\nversion = "0.8.0"\n',
            "apps/desktop/package.json": '{\n  "name": "fixture",\n  "version": "0.8.0"\n}\n',
            "apps/desktop/package-lock.json": '{\n  "version": "0.8.0",\n  "packages": {\n    "": {"version": "0.8.0"},\n    "node_modules/other": {"version": "0.8.0"}\n  }\n}\n',
            "apps/desktop/src-tauri/Cargo.toml": '[package]\nname = "pts-desktop"\nversion = "0.8.0"\n',
            "apps/desktop/src-tauri/tauri.conf.json": '{\n  "version": "0.8.0",\n  "bundle": {"active": true}\n}\n',
            "apps/mobile/app/build.gradle.kts": 'android {\n  defaultConfig {\n    applicationId = "dev.ltt.mobile"\n    versionCode = 2\n    versionName = "0.8.0"\n  }\n}\n',
            "services/sync-server/Cargo.toml": '[package]\nname = "pts-sync-server"\nversion = "0.1.0"\n',
            "services/sync-server/Cargo.lock": 'version = 4\n\n[[package]]\nname = "pts-sync-server"\nversion = "0.1.0"\n\n[[package]]\nname = "pts-domain"\nversion = "0.8.0"\n',
            "services/sync-server/vendor/domain/Cargo.toml": '[package]\nname = "pts-domain"\nversion = "0.8.0"\n',
        }
        for name, content in fixtures.items():
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content)

    def snapshot(self):
        return {name: (self.root / name).read_bytes() for name in NATIVE}

    def test_current_versions_and_noop(self):
        self.assertEqual(versions.validate_versions(self.root), [])
        before = self.snapshot()
        self.assertEqual(versions.set_version(self.root, "android", "0.8.0"), [])
        self.assertEqual(self.snapshot(), before)

    def test_desktop_updates_only_own_native_versions(self):
        before = self.snapshot()
        changed = versions.set_version(self.root, "desktop", "0.9.0")
        self.assertIn("apps/desktop/Cargo.lock", changed)
        self.assertEqual(versions.validate_versions(self.root), [])
        for path in ("apps/mobile/app/build.gradle.kts", "services/sync-server/Cargo.toml", "services/sync-server/Cargo.lock", "services/sync-server/vendor/domain/Cargo.toml"):
            self.assertEqual((self.root / path).read_bytes(), before[path])
        # Preserve the entire lockfile aside from exactly its two root version tokens.
        expected = before["apps/desktop/package-lock.json"].decode().replace('"version": "0.8.0"', '"version": "0.9.0"', 2)
        self.assertEqual((self.root / "apps/desktop/package-lock.json").read_text(), expected)
        self.assertEqual(versions.load_manifest(self.root)["components"]["sync-server"]["version"], "0.1.0")

    def test_android_increments_install_version_once(self):
        before = self.snapshot()
        self.assertEqual(set(versions.set_version(self.root, "android", "0.8.1")), {versions.RELEASE_MANIFEST, "apps/mobile/app/build.gradle.kts"})
        gradle = (self.root / "apps/mobile/app/build.gradle.kts").read_text()
        self.assertIn('versionName = "0.8.1"', gradle)
        self.assertIn("versionCode = 3", gradle)
        self.assertIn('applicationId = "dev.ltt.mobile"', gradle)
        self.assertEqual(versions.set_version(self.root, "android", "0.8.1"), [])
        self.assertEqual((self.root / "apps/desktop/Cargo.toml").read_bytes(), before["apps/desktop/Cargo.toml"])

    def test_sync_does_not_change_vendored_domain(self):
        before = self.snapshot()
        self.assertEqual(set(versions.set_version(self.root, "sync-server", "0.2.0")), {versions.RELEASE_MANIFEST, "services/sync-server/Cargo.toml", "services/sync-server/Cargo.lock"})
        self.assertEqual(versions.validate_versions(self.root), [])
        self.assertEqual((self.root / "services/sync-server/vendor/domain/Cargo.toml").read_bytes(), before["services/sync-server/vendor/domain/Cargo.toml"])
        self.assertEqual((self.root / "apps/desktop/Cargo.lock").read_bytes(), before["apps/desktop/Cargo.lock"])

    def test_wrapper_service_changes_registry_only(self):
        before = self.snapshot()
        self.assertEqual(versions.set_version(self.root, "whisper", "0.2.0"), [versions.RELEASE_MANIFEST])
        after = self.snapshot()
        self.assertEqual([path for path in NATIVE if after[path] != before[path]], [versions.RELEASE_MANIFEST])

    def test_inconsistent_native_version_refuses_without_writes(self):
        path = self.root / "apps/desktop/src-tauri/tauri.conf.json"
        path.write_text(path.read_text().replace('"version": "0.8.0"', '"version": "0.7.0"'))
        before = self.snapshot()
        self.assertTrue(any("tauri.conf.json" in error for error in versions.validate_versions(self.root)))
        with self.assertRaisesRegex(ValueError, "Inconsistent native"):
            versions.set_version(self.root, "android", "0.8.1")
        self.assertEqual(self.snapshot(), before)

    def test_failed_replace_restores_every_written_file(self):
        before = self.snapshot()
        original_replace = versions.os.replace
        counter = 0

        def fail_once(source, target):
            nonlocal counter
            counter += 1
            if counter == 3:
                raise OSError("simulated disk failure")
            return original_replace(source, target)

        with patch.object(versions.os, "replace", side_effect=fail_once):
            with self.assertRaisesRegex(OSError, "simulated disk failure"):
                versions.set_version(self.root, "desktop", "0.9.0")
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(list(self.root.rglob(".release-version-*")), [])

    def test_dirty_tracked_files_are_refused(self):
        (self.root / ".git").mkdir()
        before = self.snapshot()
        result = type("Result", (), {"stdout": "apps/desktop/package.json\n"})()
        with patch.object(versions.subprocess, "run", return_value=result) as command:
            with self.assertRaisesRegex(ValueError, "locally modified"):
                versions.set_version(self.root, "desktop", "0.9.0")
        self.assertIn("HEAD", command.call_args.args[0])
        self.assertEqual(self.snapshot(), before)

    def test_rejects_bad_registry_and_versions(self):
        for version in ("01.0.0", "1.2", "1.0.0-beta", "../1.0.0"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                versions.set_version(self.root, "whisper", version)
        path = self.root / versions.RELEASE_MANIFEST
        manifest = json.loads(path.read_text())
        manifest["components"]["whisper"]["source_dir"] = "../secret"
        path.write_text(json.dumps(manifest))
        with self.assertRaises(ValueError):
            versions.load_manifest(self.root)


if __name__ == "__main__":
    unittest.main()
