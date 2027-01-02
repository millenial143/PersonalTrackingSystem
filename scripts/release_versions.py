#!/usr/bin/env python3
"""Independent component versions. Only stable X.Y.Z releases are supported.

set_version changes just one component; Android also increments versionCode.
Tracked files with local edits are refused. No tags, builds, or commits are made.
"""
from __future__ import annotations

import copy
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile
import tomllib

COMPONENTS = {
    "desktop": ("apps/desktop", "appimage"),
    "android": ("apps/mobile", "apk"),
    "sync-server": ("services/sync-server", "source"),
    "whisper": ("services/whisper", "source"),
    "llm-server": ("services/llm-server", "source"),
    "dozzle": ("services/dozzle", "source"),
}
SEMVER = re.compile(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\Z")
DESKTOP_PACKAGES = ("pts-desktop", "pts-domain", "pts-service", "pts-storage")
RELEASE_MANIFEST = "scripts/releases.json"

# Files read by _native_values; the release manifest is handled by load_manifest.
NATIVE_VERSION_FILES = (
    "apps/desktop/Cargo.toml", "apps/desktop/Cargo.lock", "apps/desktop/package.json", "apps/desktop/package-lock.json",
    "apps/desktop/src-tauri/tauri.conf.json", "apps/desktop/src-tauri/Cargo.toml",
    "apps/mobile/app/build.gradle.kts", "services/sync-server/Cargo.toml",
    "services/sync-server/Cargo.lock",
)


def load_manifest(root: Path) -> dict:
    value = json.loads((root / RELEASE_MANIFEST).read_text())
    if not isinstance(value, dict) or type(value.get("schema_version")) is not int or value["schema_version"] != 1:
        raise ValueError("releases.json: unsupported schema_version")
    components = value.get("components")
    if not isinstance(components, dict) or set(components) != set(COMPONENTS):
        raise ValueError("releases.json: expected exactly the six release components")
    for name, (directory, kind) in COMPONENTS.items():
        entry = components[name]
        if not isinstance(entry, dict) or set(entry) != {"version", "source_dir", "tag_prefix", "kind"}:
            raise ValueError(f"releases.json: invalid {name} entry")
        if not isinstance(entry["version"], str) or not SEMVER.fullmatch(entry["version"]):
            raise ValueError(f"releases.json: invalid stable version for {name}")
        if (entry["source_dir"], entry["kind"], entry["tag_prefix"]) != (directory, kind, name + "-v"):
            raise ValueError(f"releases.json: invalid paths, kind or tag prefix for {name}")
    return value


def _json_replace(text: str, target: tuple[str, ...], replacement: str) -> str:
    """Find a JSON value by path and replace only its token, retaining formatting."""
    decoder = json.JSONDecoder()
    spans = []

    def skip(index):
        while index < len(text) and text[index].isspace():
            index += 1
        return index

    def walk(index, path):
        index = skip(index)
        start = index
        if text[index] == "{":
            index = skip(index + 1)
            while text[index] != "}":
                key, end = decoder.raw_decode(text, index)
                index = skip(end)
                if text[index] != ":":
                    raise ValueError("Invalid JSON object")
                index = skip(walk(index + 1, path + (key,)))
                if text[index] == ",":
                    index = skip(index + 1)
                else:
                    break
            end = index + 1
        else:
            _, end = decoder.raw_decode(text, index)
        if path == target:
            spans.append((start, end))
        return end

    json.loads(text)
    walk(0, ())
    if len(spans) != 1:
        raise ValueError(f"Expected exactly one JSON field {target}")
    start, end = spans[0]
    return text[:start] + json.dumps(replacement) + text[end:]


def _section_replace(text: str, section: str, field: str, version: str) -> str:
    pattern = re.compile(r"(?ms)(^\[" + re.escape(section) + r"\]\s*\n)(.*?)(?=^\[|\Z)")
    found = list(pattern.finditer(text))
    if len(found) != 1:
        raise ValueError(f"Expected one TOML section {section}")
    match = found[0]
    body, count = re.subn(r'(?m)^(\s*' + re.escape(field) + r'\s*=\s*)"[^"]*"', lambda m: m[1] + json.dumps(version), match[2])
    if count != 1:
        raise ValueError(f"Expected one {section}.{field}")
    return text[:match.start(2)] + body + text[match.end(2):]


def _lock_replace(text: str, names: tuple[str, ...], version: str) -> str:
    for name in names:
        matches = list(re.finditer(r'(?ms)^\[\[package\]\]\s*\n(?P<body>.*?)(?=^\[\[|\Z)', text))
        selected = [m for m in matches if re.search(r'(?m)^name\s*=\s*"' + re.escape(name) + r'"\s*$', m['body'])]
        if len(selected) != 1:
            raise ValueError(f"Expected one Cargo.lock package {name}")
        match = selected[0]
        body, count = re.subn(r'(?m)^(version\s*=\s*)"[^"]*"', lambda m: m[1] + json.dumps(version), match['body'])
        if count != 1:
            raise ValueError(f"Missing lock version for {name}")
        text = text[:match.start('body')] + body + text[match.end('body'):]
    return text


def _native_values(root: Path):
    def read(path):
        return (root / path).read_text()
    yield "desktop", "apps/desktop/Cargo.toml", tomllib.loads(read("apps/desktop/Cargo.toml"))["workspace"]["package"]["version"]
    for path in ("apps/desktop/package.json", "apps/desktop/src-tauri/tauri.conf.json"):
        yield "desktop", path, json.loads(read(path))["version"]
    lock = json.loads(read("apps/desktop/package-lock.json"))
    yield "desktop", "apps/desktop/package-lock.json root", lock["version"]
    yield "desktop", "apps/desktop/package-lock.json packages root", lock["packages"][""]["version"]
    yield "desktop", "apps/desktop/src-tauri/Cargo.toml", tomllib.loads(read("apps/desktop/src-tauri/Cargo.toml"))["package"]["version"]
    for component, path, names in (("desktop", "apps/desktop/Cargo.lock", DESKTOP_PACKAGES), ("sync-server", "services/sync-server/Cargo.lock", ("pts-sync-server",))):
        packages = tomllib.loads(read(path))["package"]
        for name in names:
            selected = [item for item in packages if item["name"] == name]
            if len(selected) != 1:
                raise ValueError(f"{path}: expected one package {name}")
            yield component, path + " " + name, selected[0]["version"]
    gradle = read("apps/mobile/app/build.gradle.kts")
    names = re.findall(r'(?m)^\s*versionName\s*=\s*"([^"]+)"', gradle)
    codes = re.findall(r'(?m)^\s*versionCode\s*=\s*([0-9]+)\s*$', gradle)
    if len(names) != 1 or len(codes) != 1 or not 1 <= int(codes[0]) <= 2100000000:
        raise ValueError("Android needs one versionName and valid versionCode")
    yield "android", "apps/mobile/app/build.gradle.kts", names[0]
    yield "sync-server", "services/sync-server/Cargo.toml", tomllib.loads(read("services/sync-server/Cargo.toml"))["package"]["version"]


def validate_versions(root: Path) -> list[str]:
    try:
        manifest = load_manifest(root)
        errors = []
        for component, path, value in _native_values(root):
            expected = manifest["components"][component]["version"]
            if value != expected:
                errors.append(f"{path}: {value!r} differs from {component} {expected}")
        return errors
    except (OSError, ValueError, KeyError, TypeError) as error:
        return [str(error)]


def _atomic_write(path: Path, content: bytes, mode: int):
    descriptor, temporary = tempfile.mkstemp(prefix=".release-version-", dir=path.parent)
    try:
        with os.fdopen(descriptor, "wb") as stream:
            stream.write(content)
            stream.flush()
            os.fsync(stream.fileno())
        os.chmod(temporary, mode)
        os.replace(temporary, path)
    finally:
        Path(temporary).unlink(missing_ok=True)


def set_version(root: Path, component: str, version: str) -> list[str]:
    root = root.resolve()
    manifest = load_manifest(root)
    if component not in COMPONENTS:
        raise ValueError(f"Unknown component: {component}")
    if not isinstance(version, str) or not SEMVER.fullmatch(version):
        raise ValueError("Version must be stable X.Y.Z without leading zeroes")
    errors = validate_versions(root)
    if errors:
        raise ValueError("Inconsistent native versions: " + "; ".join(errors))
    if manifest["components"][component]["version"] == version:
        return []
    updates = {}

    def change(path, transform):
        updates[path] = transform((root / path).read_text())

    if component == "desktop":
        change("apps/desktop/Cargo.toml", lambda text: _section_replace(text, "workspace.package", "version", version))
        change("apps/desktop/src-tauri/Cargo.toml", lambda text: _section_replace(text, "package", "version", version))
        for path in ("apps/desktop/package.json", "apps/desktop/src-tauri/tauri.conf.json"):
            change(path, lambda text: _json_replace(text, ("version",), version))
        change("apps/desktop/package-lock.json", lambda text: _json_replace(_json_replace(text, ("version",), version), ("packages", "", "version"), version))
        change("apps/desktop/Cargo.lock", lambda text: _lock_replace(text, DESKTOP_PACKAGES, version))
    elif component == "android":
        def android(text):
            code = int(re.findall(r'(?m)^\s*versionCode\s*=\s*([0-9]+)\s*$', text)[0])
            if code >= 2100000000:
                raise ValueError("Android versionCode exhausted")
            text = re.sub(r'(?m)^(\s*versionCode\s*=\s*)[0-9]+', lambda m: m[1] + str(code + 1), text)
            return re.sub(r'(?m)^(\s*versionName\s*=\s*)"[^"]+"', lambda m: m[1] + json.dumps(version), text)
        change("apps/mobile/app/build.gradle.kts", android)
    elif component == "sync-server":
        change("services/sync-server/Cargo.toml", lambda text: _section_replace(text, "package", "version", version))
        change("services/sync-server/Cargo.lock", lambda text: _lock_replace(text, ("pts-sync-server",), version))
    changed_manifest = copy.deepcopy(manifest)
    changed_manifest["components"][component]["version"] = version
    updates[RELEASE_MANIFEST] = json.dumps(changed_manifest, indent=2, ensure_ascii=False) + "\n"
    # Git diff HEAD includes both staged and unstaged edits, while new manifest is allowed.
    if (root / ".git").exists():
        result = subprocess.run(["git", "diff", "--name-only", "HEAD", "--", *updates], cwd=root, check=True, capture_output=True, text=True)
        if result.stdout.strip():
            raise ValueError("Refusing locally modified version files: " + ", ".join(result.stdout.splitlines()))
    originals = {}
    for path in updates:
        target = root / path
        if target.is_symlink() or not target.resolve().is_relative_to(root):
            raise ValueError(f"Unsafe version file: {path}")
        originals[path] = (target.read_bytes(), stat.S_IMODE(target.stat().st_mode))
    written = []
    try:
        for path, content in updates.items():
            _atomic_write(root / path, content.encode(), originals[path][1])
            written.append(path)
        errors = validate_versions(root)
        if errors:
            raise ValueError("Version validation failed: " + "; ".join(errors))
    except BaseException:
        for path in reversed(written):
            _atomic_write(root / path, *originals[path])
        raise
    return list(updates)
