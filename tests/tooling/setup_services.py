#!/usr/bin/env python3
"""Prepare lightweight local HTTP/testing tools; GPU Whisper is deployed separately."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT / ".cache/mobile-tools"
UV = CACHE / "uv-bootstrap/bin/uv"
PYTHON = CACHE / "services-venv/bin/python"
REQUIREMENTS = ROOT / "tests/tooling/requirements-services.txt"
LOCK = ROOT / "tests/tooling/requirements-services.lock"
RUST_MANIFEST = ROOT / "tests/tooling/server-smoke/Cargo.toml"
UV_VERSION = "0.9.18"
PYTHON_VERSION = "3.12.12"



def environment() -> dict[str, str]:
    env = os.environ.copy()
    env.update({
        "UV_CACHE_DIR": str(CACHE / "uv-cache"),
        "UV_PYTHON_INSTALL_DIR": str(CACHE / "python"),
        "UV_PYTHON_BIN_DIR": str(CACHE / "bin"),
        "UV_NO_CONFIG": "1",
        "PIP_DISABLE_PIP_VERSION_CHECK": "1",
        "PIP_CACHE_DIR": str(CACHE / "pip-cache"),
        "CARGO_HOME": str(CACHE / "cargo-home"),
        "CARGO_TARGET_DIR": str(CACHE / "server-target"),
        "CARGO_BUILD_JOBS": "2",
        "DO_NOT_TRACK": "1",
    })
    return env


def run(*args: object, timeout: int = 1800, quiet_stdout: bool = False) -> None:
    command = [str(arg) for arg in args]
    print("+ " + " ".join(command), flush=True)
    subprocess.run(command, cwd=ROOT, env=environment(), check=True, timeout=timeout,
                   stdout=subprocess.DEVNULL if quiet_stdout else None)


def install(source: Path | None) -> None:
    if source is not None:
        raise RuntimeError("--model-source is no longer used: deploy GPU Whisper from services/whisper/README.md; no local model is installed")
    CACHE.mkdir(parents=True, exist_ok=True)
    missing = [command for command in ("cargo", "cc", "ffmpeg") if not shutil.which(command)]
    if missing:
        raise RuntimeError(f"Missing prerequisites: {', '.join(missing)}; no system packages are changed")
    if not UV.is_file():
        run(sys.executable, "-m", "venv", CACHE / "uv-bootstrap")
        run(CACHE / "uv-bootstrap/bin/python", "-m", "pip", "install", "--no-deps", f"uv=={UV_VERSION}")
    version = subprocess.check_output([str(UV), "--version"], text=True).strip()
    if version != f"uv {UV_VERSION}":
        raise RuntimeError(f"Expected uv {UV_VERSION}, found {version}")
    run(UV, "python", "install", PYTHON_VERSION)
    if not PYTHON.is_file():
        run(UV, "venv", "--python", PYTHON_VERSION, CACHE / "services-venv")
    run(PYTHON, "-c", f"import platform; assert platform.python_version() == '{PYTHON_VERSION}', platform.python_version()")
    if not LOCK.is_file():
        run(UV, "pip", "compile", REQUIREMENTS.relative_to(ROOT),
            "--python", PYTHON.relative_to(ROOT), "--generate-hashes",
            "--output-file", LOCK.relative_to(ROOT), "--quiet")
    run(UV, "pip", "sync", "--python", PYTHON, "--require-hashes", LOCK)
    run(UV, "pip", "check", "--python", PYTHON)
    # First preparation creates the fixture lockfile. Subsequent installs retain it.
    args = ["cargo", "+stable", "fetch", "--manifest-path", str(RUST_MANIFEST)]
    if RUST_MANIFEST.with_name("Cargo.lock").exists():
        args.append("--locked")
    run(*args)
    print("Services installed. Run ./tests/tooling/prepare-services.sh smoke to compile and exercise them.")


def check() -> None:
    if not PYTHON.is_file() or not UV.is_file():
        raise RuntimeError("Services are not installed; run ./tests/tooling/prepare-services.sh install")
    run(PYTHON, ROOT / "tests/tooling/smoke_services.py", "check")
    run(UV, "pip", "check", "--python", PYTHON)
    run("cargo", "+stable", "metadata", "--manifest-path", RUST_MANIFEST,
        "--locked", "--offline", "--format-version", "1", "--no-deps", quiet_stdout=True)
    print("Rust fixture metadata and lockfile verified offline")
    print("Whisper model/GPU are checked separately in the services/whisper Docker deployment")


def smoke() -> None:
    check()
    run(PYTHON, ROOT / "tests/tooling/smoke_services.py", "smoke")
    run("cargo", "+stable", "test", "--manifest-path", RUST_MANIFEST, "--locked", "--offline")
    print("Audio decoding and isolated Rust HTTP smoke passed; GPU inference was not run. No user data was used.")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    installer = sub.add_parser("install", help="Explicitly download lightweight tools/test dependencies into .cache/mobile-tools")
    installer.add_argument("--model-source", type=Path, help="Obsolete; rejected with instructions for the standalone GPU deployment")
    sub.add_parser("check", help="Verify installed HTTP/test dependencies without downloads")
    sub.add_parser("smoke", help="Decode synthetic audio and compile/run isolated Rust HTTP fixture offline (no model)")
    args = parser.parse_args()
    try:
        if args.command == "install":
            install(args.model_source)
        elif args.command == "check":
            check()
        else:
            smoke()
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"Service toolchain error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
