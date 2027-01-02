#!/usr/bin/env python3
"""Release packaging tests use isolated repositories, never application data."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import zipfile

import manage_releases as releases


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.run_git("init", "-q")
        self.run_git("config", "user.name", "Release Tests")
        self.run_git("config", "user.email", "release@example.invalid")
        self.info = {"version": "0.1.0", "source_dir": "services/sync-server", "tag_prefix": "sync-server-v", "kind": "source"}
        self.manifest = {"schema_version": 1, "components": {"sync-server": self.info}}
        self.write(releases.RELEASE_MANIFEST, json.dumps(self.manifest))
        self.write("services/sync-server/README.md", "Standalone\n")
        self.write("services/sync-server/.dockerignore", ".env\n")
        self.write("services/sync-server/processor/app.py", "print('processor')\n")
        self.write("services/sync-server/vendor/domain/Cargo.toml", "[package]\n")
        self.write("unrelated.txt", "outside\n")
        self.write(".gitignore", "*.mp3\n.env\n")
        from release_versions import NATIVE_VERSION_FILES
        for name in NATIVE_VERSION_FILES:
            if not (self.root / name).exists():
                self.write(name, "metadata fixture\n")
        self.commit()
        self.commit_id = self.run_git("rev-parse", "HEAD").strip()

    def run_git(self, *args):
        return subprocess.check_output(["git", "-C", str(self.root), *args], stderr=subprocess.PIPE, text=True)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def commit(self):
        self.run_git("add", ".")
        self.run_git("commit", "-qm", "fixture")

    def package(self, **overrides):
        options = dict(component="sync-server", ref="HEAD", output=str(self.root / "out"), appimage=None, apk=None, allow_existing_apps=False)
        options.update(overrides)
        with patch.object(releases, "load_manifest", return_value=self.manifest), patch.object(releases, "validate_versions", return_value=[]):
            return releases.package(self.root, argparse.Namespace(**options))

    def test_committed_standalone_archive_is_scoped_deterministic_and_hashed(self):
        self.write("services/sync-server/.env", "SECRET=must-not-leak")
        self.write("services/sync-server/recording.mp3", "private audio")
        self.write("unrelated.txt", "unrelated dirty edit")
        output = self.package()
        filename = "pts-sync-server-0.1.0.zip"
        with zipfile.ZipFile(output / filename) as archive:
            files = archive.namelist()
            prefix = "pts-sync-server-0.1.0/"
            self.assertIn(prefix + ".dockerignore", files)
            self.assertIn(prefix + "processor/app.py", files)
            self.assertIn(prefix + "vendor/domain/Cargo.toml", files)
            self.assertFalse(any(".env" in name or ".mp3" in name or "unrelated" in name for name in files))
            metadata = json.loads(archive.read(prefix + "RELEASE.json"))
            self.assertEqual(metadata["git_commit"], self.commit_id)
            self.assertEqual(metadata["tag"], "sync-server-v0.1.0")
            self.assertTrue(all(info.date_time == (1980, 1, 1, 0, 0, 0) for info in archive.infolist()))
        second = self.package(output=str(self.root / "second"))
        self.assertEqual((output / filename).read_bytes(), (second / filename).read_bytes())
        manifest = json.loads((output / "release-manifest.json").read_text())
        self.assertEqual(manifest["assets"][0]["sha256"], hashlib.sha256((output / filename).read_bytes()).hexdigest())
        for line in (output / "SHA256SUMS").read_text().splitlines():
            sha, name = line.split("  ")
            self.assertEqual(sha, hashlib.sha256((output / name).read_bytes()).hexdigest())

    def test_tracked_dirty_source_refused_and_no_output_left(self):
        self.write("services/sync-server/README.md", "dirty\n")
        with self.assertRaisesRegex(releases.ReleaseError, "Commit tracked"):
            self.package()
        self.assertFalse((self.root / "out").exists())

    def test_staged_changes_refused(self):
        self.write("services/sync-server/new.py", "changed\n")
        self.run_git("add", "services/sync-server/new.py")
        with self.assertRaisesRegex(releases.ReleaseError, "Commit tracked"):
            self.package()

    def test_explicit_ref_reads_snapshot_instead_of_current_files(self):
        self.write("services/sync-server/README.md", "new committed contents\n")
        self.commit()
        output = self.package(ref=self.commit_id)
        with zipfile.ZipFile(next(output.glob("*.zip"))) as archive:
            self.assertEqual(archive.read("pts-sync-server-0.1.0/README.md"), b"Standalone\n")

    def test_explicit_ref_reads_historical_root_registry(self):
        manifest = self.root / releases.RELEASE_MANIFEST
        legacy = self.root / "releases.json"
        manifest.rename(legacy)
        self.commit()
        old_commit = self.run_git("rev-parse", "HEAD").strip()
        legacy.rename(manifest)
        self.commit()

        output = self.package(ref=old_commit)
        metadata = json.loads((output / "release-manifest.json").read_text())
        self.assertEqual(metadata["source_commit"], old_commit)

    def test_registry_must_match_ref_and_be_committed(self):
        self.write(releases.RELEASE_MANIFEST, json.dumps({**self.manifest, "extra": True}))
        with self.assertRaisesRegex(releases.ReleaseError, "Commit scripts/releases.json"):
            self.package()
        self.commit()
        with self.assertRaisesRegex(releases.ReleaseError, "differs"):
            self.package()

    def test_explicit_ref_reads_historical_root_desktop_metadata(self):
        files = ("Cargo.toml", "Cargo.lock", "package.json", "package-lock.json")
        for name in files:
            (self.root / "apps/desktop" / name).rename(self.root / name)
            self.write(name, f"legacy {name}\n")
        self.commit()
        old_commit = self.run_git("rev-parse", "HEAD").strip()
        for name in files:
            (self.root / name).rename(self.root / "apps/desktop" / name)
        self.commit()

        def verify(snapshot):
            for name in files:
                self.assertEqual((snapshot / "apps/desktop" / name).read_text(), f"legacy {name}\n")
            return []

        manifest = (self.root / releases.RELEASE_MANIFEST).read_bytes()
        with patch.object(releases, "validate_versions", side_effect=verify):
            releases.validate_snapshot_versions(self.root, old_commit, manifest)

    def test_selected_commit_metadata_is_validated(self):
        self.write("services/sync-server/Cargo.toml", "wrong old version\n")
        self.commit()
        old_commit = self.run_git("rev-parse", "HEAD").strip()
        self.write("services/sync-server/Cargo.toml", "correct current version\n")
        self.commit()
        def verify(snapshot):
            return ["old version mismatch"] if "wrong" in (snapshot / "services/sync-server/Cargo.toml").read_text() else []
        with patch.object(releases, "load_manifest", return_value=self.manifest), patch.object(releases, "validate_versions", side_effect=verify):
            options = argparse.Namespace(component="sync-server", ref=old_commit, output=str(self.root / "out"), appimage=None, apk=None, allow_existing_apps=False)
            with self.assertRaisesRegex(releases.ReleaseError, "Selected commit version check"):
                releases.package(self.root, options)

    def test_tracked_sensitive_files_block_package(self):
        for relative in ["operator.env", "processor.env", "desktop-key.json", "mobile-key.json", "configuration.json", "server-data/state", "users.yml", "compose.yaml", "Caddyfile", "tls/private.pem", "audio.mp3"]:
            with self.subTest(relative=relative):
                path = self.write("services/sync-server/" + relative, "private")
                self.run_git("add", "-f", str(path))
                self.run_git("commit", "-qm", "sensitive fixture")
                with self.assertRaisesRegex(releases.ReleaseError, "Sensitive tracked"):
                    self.package()
                self.run_git("rm", "-q", str(path))
                self.run_git("commit", "-qm", "remove sensitive fixture")

    def test_symlink_refused(self):
        (self.root / "services/sync-server/link").symlink_to("../../unrelated.txt")
        self.commit()
        with self.assertRaisesRegex(releases.ReleaseError, "regular tracked"):
            self.package()

    def test_git_export_attributes_do_not_change_committed_payload(self):
        self.write("services/sync-server/.gitattributes", "README.md export-ignore\nprocessor/app.py export-subst\n")
        self.write("services/sync-server/processor/app.py", "revision = '$Format:%H$'\n")
        self.commit()
        output = self.package()
        with zipfile.ZipFile(next(output.glob("*.zip"))) as archive:
            prefix = "pts-sync-server-0.1.0/"
            self.assertEqual(archive.read(prefix + "README.md"), b"Standalone\n")
            self.assertEqual(archive.read(prefix + "processor/app.py"), b"revision = '$Format:%H$'\n")

    def test_no_overwrite(self):
        output = self.package()
        before = (output / "SHA256SUMS").read_bytes()
        with self.assertRaisesRegex(releases.ReleaseError, "already exists"):
            self.package()
        self.assertEqual(before, (output / "SHA256SUMS").read_bytes())

    def test_unsafe_paths_refused(self):
        for name in ["/absolute", "../outside", "a/../outside", "a\\outside", "a//b", "./a"]:
            with self.subTest(name=name), self.assertRaises(releases.ReleaseError):
                releases.safe_path(name)

    def test_existing_app_needs_acknowledgement_and_truthful_provenance(self):
        self.info.update(source_dir="apps/mobile", kind="apk", version="0.8.0")
        self.write("apps/mobile/build.gradle.kts", "versionName=0.8.0")
        self.write(releases.RELEASE_MANIFEST, json.dumps(self.manifest))
        self.commit()
        apk = self.write("provided.apk", "binary fixture")
        with self.assertRaisesRegex(releases.ReleaseError, "allow-existing-apps"):
            self.package(apk=str(apk))
        with patch.object(releases, "inspect_apk", return_value={"version_name": "0.8.0", "version_code": "8"}):
            output = self.package(apk=str(apk), allow_existing_apps=True)
        metadata = json.loads((output / "release-manifest.json").read_text())["assets"][0]
        self.assertEqual(metadata["provenance"]["source_revision"], "unverified")
        self.assertEqual(metadata["provenance"]["status"], "provided_existing_asset")

    def test_apk_embedded_metadata_and_signature_are_required(self):
        self.write("apps/mobile/app/build.gradle.kts", 'versionCode = 2\nversionName = "0.8.0"\n')
        self.write(".cache/mobile-tools/android-sdk/build-tools/35.0.0/aapt2", "fixture")
        signer = self.write(".cache/mobile-tools/android-sdk/build-tools/35.0.0/apksigner", "fixture")
        apk = self.write("fixture.apk", "fixture")
        valid = "package: name='dev.ltt.mobile' versionCode='2' versionName='0.8.0'\napplication-debuggable\n"
        fingerprint = "Signer #1 certificate SHA-256 digest: " + "ab" * 32
        def result(text):
            return SimpleNamespace(returncode=0, stdout=text, stderr="")
        with patch.object(releases.subprocess, "run", side_effect=[result(valid), result(fingerprint)]):
            metadata = releases.inspect_apk(self.root, apk, "0.8.0")
        self.assertEqual(metadata["signer_sha256"], ["ab" * 32])
        for invalid in [valid.replace("dev.ltt.mobile", "wrong.package"), valid.replace("versionCode='2'", "versionCode='1'"), valid.replace("0.8.0", "0.7.0"), valid.replace("application-debuggable", "")]:
            with self.subTest(invalid=invalid), patch.object(releases.subprocess, "run", return_value=result(invalid)), self.assertRaises(releases.ReleaseError):
                releases.inspect_apk(self.root, apk, "0.8.0")
        signer.unlink()
        with patch.object(releases.subprocess, "run", return_value=result(valid)), self.assertRaisesRegex(releases.ReleaseError, "apksigner"):
            releases.inspect_apk(self.root, apk, "0.8.0")

    def test_appimage_embedded_version_is_checked_without_gui(self):
        asset = self.write("fixture.AppImage", "fixture")
        with patch.object(releases.subprocess, "run", return_value=SimpleNamespace(returncode=0, stdout="pts 0.8.0\n")) as run:
            self.assertEqual(releases.inspect_appimage(asset, "0.8.0")["version_output"], "pts 0.8.0")
            self.assertEqual(run.call_args.args[0], [str(asset), "--pts-cli", "--version"])
            self.assertEqual(run.call_args.kwargs["env"]["APPIMAGE_EXTRACT_AND_RUN"], "1")
        with patch.object(releases.subprocess, "run", return_value=SimpleNamespace(returncode=0, stdout="pts 0.7.0\n")), self.assertRaises(releases.ReleaseError):
            releases.inspect_appimage(asset, "0.8.0")


if __name__ == "__main__":
    unittest.main()
