#!/usr/bin/env python3
"""Prepare local release assets from an immutable, committed Git tree."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

from release_versions import NATIVE_VERSION_FILES, RELEASE_MANIFEST, load_manifest, set_version, validate_versions

ROOT = Path(__file__).resolve().parents[1]


class ReleaseError(RuntimeError):
    pass


def git(root: Path, *args: str) -> bytes:
    result = subprocess.run(["git", "-C", str(root), *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if result.returncode:
        raise ReleaseError(result.stderr.decode(errors="replace").strip())
    return result.stdout


def digest(path: Path) -> str:
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(chunk)
    return sha.hexdigest()


def json_bytes(value: object) -> bytes:
    return (json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode()


def safe_path(name: str) -> PurePosixPath:
    path = PurePosixPath(name)
    if path.is_absolute() or not path.parts or any(part in {"", ".", ".."} for part in name.split("/")) or "\\" in name or "\x00" in name:
        raise ReleaseError(f"Unsafe archive path: {name!r}")
    return path


def sensitive_path(path: PurePosixPath) -> bool:
    parts = {part.lower() for part in path.parts}
    name = path.name.lower()
    return bool(parts & {".git", "gpu_lock", "backups", "backup", "server-data", "__pycache__", ".pytest_cache", ".venv", "node_modules", "target"}) or any(part.startswith(".configure-") for part in parts) or (
        name.startswith(".env") or name.endswith(".env") or name in {
            "runtime.env", "operator.env", "processor.env", "config.json", "configuration.json", "desktop-key.json", "mobile-key.json", "users.yml", "users.yaml", "caddyfile", "compose.yaml", "compose.yml",
            "id_rsa", "id_ed25519", "debug.keystore",
        } or name.endswith((".pem", ".key", ".crt", ".p12", ".pfx", ".keystore", ".mp3", ".wav", ".m4a", ".ogg", ".flac", ".sqlite", ".sqlite3", ".db", ".lock.bak", ".pts-recording.json"))
    )


def component_meta(component: str, info: dict, commit: str) -> dict:
    return {"component": component, "version": info["version"], "git_commit": commit,
            "tag": info["tag_prefix"] + info["version"]}


def snapshot_manifest(root: Path, commit: str) -> bytes:
    paths = git(root, "ls-tree", "--name-only", commit, "--", RELEASE_MANIFEST).splitlines()
    name = RELEASE_MANIFEST if paths else "releases.json"
    return git(root, "show", f"{commit}:{name}")


def validate_snapshot_versions(root: Path, commit: str, manifest: bytes) -> None:
    # Validate the selected commit too: an older tree can have the same registry
    # while its native package metadata differs from the current checkout.
    legacy_desktop_files = {
        "apps/desktop/Cargo.toml": "Cargo.toml",
        "apps/desktop/Cargo.lock": "Cargo.lock",
        "apps/desktop/package.json": "package.json",
        "apps/desktop/package-lock.json": "package-lock.json",
    }
    committed = set(git(root, "ls-tree", "-r", "--name-only", commit, "--", *legacy_desktop_files).decode().splitlines())
    with tempfile.TemporaryDirectory(prefix="pts-release-metadata-") as temporary:
        snapshot = Path(temporary)
        target = snapshot / RELEASE_MANIFEST
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(manifest)
        for name in NATIVE_VERSION_FILES:
            target = snapshot / name
            target.parent.mkdir(parents=True, exist_ok=True)
            source = name if name in committed else legacy_desktop_files.get(name, name)
            target.write_bytes(git(root, "show", f"{commit}:{source}"))
        errors = validate_versions(snapshot)
        if errors:
            raise ReleaseError("Selected commit version check failed:\n" + "\n".join(errors))


def source_zip(root: Path, destination: Path, component: str, info: dict, commit: str) -> None:
    source = str(safe_path(info["source_dir"]))
    prefix = source.rstrip("/") + "/"
    folder = f"pts-{component}-{info['version']}"
    entries: dict[str, tuple[bytes, int]] = {}
    # Read blobs directly: git archive's export-ignore/export-subst attributes can
    # otherwise omit tracked files or alter committed bytes.
    for record in git(root, "ls-tree", "-rz", "--full-tree", commit, "--", source).split(b"\0"):
        if not record:
            continue
        header, raw_name = record.split(b"\t", 1)
        mode, kind, oid = header.decode("ascii").split()
        name = raw_name.decode("utf-8")
        safe_path(name)
        if not name.startswith(prefix):
            raise ReleaseError(f"Archive entry outside component: {name}")
        relative = name[len(prefix):]
        path = safe_path(relative)
        if sensitive_path(path):
            raise ReleaseError(f"Sensitive tracked path blocks release: {name}")
        if kind != "blob" or mode not in {"100644", "100755"}:
            raise ReleaseError(f"Only regular tracked files are allowed: {name}")
        if relative in {"VERSION", "RELEASE.json"}:
            raise ReleaseError(f"Reserved generated release filename: {name}")
        entries[relative] = (git(root, "cat-file", "blob", oid), 0o755 if mode == "100755" else 0o644)
    if not entries:
        raise ReleaseError(f"No committed files in {source}")
    entries["VERSION"] = ((info["version"] + "\n").encode(), 0o644)
    entries["RELEASE.json"] = (json_bytes(component_meta(component, info, commit)), 0o644)
    with zipfile.ZipFile(destination, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as output:
        for name, (content, mode) in sorted(entries.items()):
            item = zipfile.ZipInfo(f"{folder}/{name}", date_time=(1980, 1, 1, 0, 0, 0))
            item.create_system = 3
            item.external_attr = (0o100000 | mode) << 16
            item.compress_type = zipfile.ZIP_DEFLATED
            output.writestr(item, content, compresslevel=9)


def inspect_apk(root: Path, asset: Path, version: str) -> dict:
    tools = root / ".cache/mobile-tools"
    sdk = tools / "android-sdk/build-tools"
    candidates = sorted(sdk.glob("*/aapt2"), reverse=True)
    executable = str(candidates[0]) if candidates else shutil.which("aapt2")
    if not executable:
        raise ReleaseError("APK version inspection requires prepared aapt2 (scripts/prepare-android.sh)")
    result = subprocess.run([executable, "dump", "badging", str(asset)], capture_output=True, text=True, timeout=30)
    match = re.search(r"package: name='([^']+)' versionCode='([^']+)' versionName='([^']+)'", result.stdout)
    if result.returncode or not match:
        raise ReleaseError("Cannot read embedded APK package/version")
    if match[3] != version:
        raise ReleaseError(f"APK embedded version {match[3]} differs from release {version}")
    gradle = (root / "apps/mobile/app/build.gradle.kts").read_text()
    code = re.search(r"\bversionCode\s*=\s*(\d+)", gradle)
    if match[1] != "dev.ltt.mobile" or not code or match[2] != code[1]:
        raise ReleaseError("APK package/versionCode differs from the Android release source")
    if "application-debuggable" not in result.stdout.splitlines():
        raise ReleaseError("Expected the current debug APK (application-debuggable)")
    metadata = {"package": match[1], "version_code": match[2], "version_name": match[3]}
    signer = Path(executable).with_name("apksigner")
    if signer.is_file():
        env = os.environ.copy()
        java = tools / "jdk-17"
        if java.is_dir():
            env["JAVA_HOME"] = str(java)
            env["PATH"] = str(java / "bin") + os.pathsep + env.get("PATH", "")
        signed = subprocess.run([str(signer), "verify", "--print-certs", str(asset)], capture_output=True, text=True, env=env, timeout=30)
        if signed.returncode:
            raise ReleaseError("APK signature verification failed")
        fingerprints = re.findall(r"certificate SHA-256 digest: ([0-9a-fA-F]+)", signed.stdout)
        if not fingerprints:
            raise ReleaseError("APK signer certificate fingerprint unavailable")
        metadata["signer_sha256"] = fingerprints
    else:
        raise ReleaseError("APK signature verification requires prepared apksigner")
    return metadata


def inspect_appimage(asset: Path, version: str) -> dict:
    env = os.environ.copy()
    env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
    result = subprocess.run([str(asset), "--pts-cli", "--version"], capture_output=True, text=True, env=env, timeout=120)
    if result.returncode or not re.search(r"(?:^|\s)" + re.escape(version) + r"(?:\s|$)", result.stdout):
        raise ReleaseError("AppImage embedded CLI version does not match release version")
    return {"version_output": result.stdout.strip()}


def package(root: Path, args: argparse.Namespace) -> Path:
    manifest = load_manifest(root)
    components = manifest["components"]
    names = list(components) if args.component == "all" else [args.component]
    if any(name not in components for name in names):
        raise ReleaseError(f"Unknown component: {args.component}")
    errors = validate_versions(root)
    if errors:
        raise ReleaseError("Version check failed:\n" + "\n".join(errors))
    commit = git(root, "rev-parse", "--verify", "--end-of-options", args.ref + "^{commit}").decode().strip()
    if not git(root, "ls-tree", "--name-only", "HEAD", "--", RELEASE_MANIFEST) or git(root, "diff", "HEAD", "--", RELEASE_MANIFEST):
        raise ReleaseError(f"Commit {RELEASE_MANIFEST} before packaging")
    recorded = snapshot_manifest(root, commit)
    if json.loads(recorded) != manifest:
        raise ReleaseError("Selected commit releases.json differs from current release registry")
    validate_snapshot_versions(root, commit, recorded)
    for name in names:
        source = components[name]["source_dir"]
        if git(root, "diff", "HEAD", "--", source):
            raise ReleaseError(f"Commit tracked changes in {source} before packaging {name}")
    output = Path(args.output).expanduser().resolve() if args.output else root / "artifacts/release-packages" / commit[:12]
    if output.exists():
        raise ReleaseError(f"Output already exists; choose a fresh directory: {output}")
    output.parent.mkdir(parents=True, exist_ok=True)
    assets = []
    with tempfile.TemporaryDirectory(prefix=".pts-release-", dir=output.parent) as temporary:
        stage = Path(temporary)
        for name in names:
            info = components[name]
            metadata = component_meta(name, info, commit)
            if info["kind"] == "source":
                filename = f"pts-{name}-{info['version']}.zip"
                source_zip(root, stage / filename, name, info, commit)
                metadata["provenance"] = {"status": "committed_source", "source_commit": commit}
            else:
                supplied = args.appimage if info["kind"] == "appimage" else args.apk
                if not supplied:
                    raise ReleaseError(f"Provide --{ 'appimage' if info['kind'] == 'appimage' else 'apk'} for {name}")
                asset = Path(supplied).expanduser().resolve(strict=True)
                if not asset.is_file():
                    raise ReleaseError(f"Not a regular asset: {asset}")
                if not args.allow_existing_apps:
                    raise ReleaseError("Existing app assets need --allow-existing-apps; packaging does not establish their build revision")
                original_sha = digest(asset)
                extension = "linux-x86_64.AppImage" if info["kind"] == "appimage" else "debug.apk"
                filename = f"pts-{name}-{info['version']}-{extension}"
                staged_asset = stage / filename
                shutil.copyfile(asset, staged_asset)
                if digest(staged_asset) != original_sha:
                    raise ReleaseError("App asset changed during copying; retry with a stable file")
                staged_asset.chmod(0o755 if info["kind"] == "appimage" else 0o644)
                inspected = inspect_appimage(staged_asset, info["version"]) if info["kind"] == "appimage" else inspect_apk(root, staged_asset, info["version"])
                if digest(staged_asset) != original_sha:
                    raise ReleaseError("Staged app asset changed during inspection")
                metadata["provenance"] = {"status": "provided_existing_asset", "source_revision": "unverified", "embedded_metadata": inspected}
            metadata.update(filename=filename, sha256=digest(stage / filename), size_bytes=(stage / filename).stat().st_size)
            assets.append(metadata)
        summary = {"schema_version": 1, "source_commit": commit, "assets": assets,
                   "note": "source_commit identifies packaging source; app build revision is stated separately in provenance"}
        (stage / "release-manifest.json").write_bytes(json_bytes(summary))
        files = sorted(path for path in stage.iterdir() if path.is_file())
        (stage / "SHA256SUMS").write_text("".join(f"{digest(path)}  {path.name}\n" for path in files))
        # A rename publishes the completed set; incomplete runs leave no release directory.
        stage.rename(output)
    return output


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list", help="List independently versioned release components")
    commands.add_parser("check", help="Check registry and component versions")
    version = commands.add_parser("version", help="Change one component version; does not commit")
    version.add_argument("component")
    version.add_argument("version")
    build = commands.add_parser("package", help="Prepare local assets; never tags, pushes, or publishes")
    build.add_argument("component", help="Component ID or all")
    build.add_argument("--ref", default="HEAD")
    build.add_argument("--output")
    build.add_argument("--appimage")
    build.add_argument("--apk")
    build.add_argument("--allow-existing-apps", action="store_true", help="Acknowledge app build source revision is unverified; embedded versions still checked")
    args = parser.parse_args(argv)
    try:
        if args.command == "list":
            for name, info in load_manifest(ROOT)["components"].items():
                print(f"{name}\t{info['version']}\t{info['kind']}\t{info['tag_prefix']}{info['version']}")
        elif args.command == "check":
            errors = validate_versions(ROOT)
            if errors:
                raise ReleaseError("\n".join(errors))
            print("Release versions are consistent")
        elif args.command == "version":
            for path in set_version(ROOT, args.component, args.version):
                print(path)
        else:
            print(package(ROOT, args))
    except (ReleaseError, ValueError, OSError, subprocess.SubprocessError) as error:
        print(f"Release error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
