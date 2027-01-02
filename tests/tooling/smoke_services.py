#!/usr/bin/env python3
"""Check local HTTP/test tools and FFmpeg decoding; no model/GPU is loaded."""
from importlib.metadata import version
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT / ".cache/mobile-tools"


def check() -> None:
    if sys.version_info[:2] != (3, 12):
        raise RuntimeError(f"Expected Python 3.12, got {sys.version}")
    for line in (ROOT / "tests/tooling/requirements-services.txt").read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        package, expected = line.split("==")
        actual = version(package)
        if actual != expected:
            raise RuntimeError(f"{package}: expected {expected}, found {actual}")
        print(f"{package} {actual}")
    import fastapi, uvicorn, httpx, pydantic, numpy, pytest  # noqa: F401
    print(f"Python {sys.version.split()[0]}; runtime imports passed")


def smoke() -> None:
    import numpy as np
    started = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="audio-smoke-", dir=CACHE) as temporary:
        mp3 = Path(temporary) / "synthetic-silence.mp3"
        decoded = Path(temporary) / "decoded.f32"
        subprocess.run([
            "ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-f", "lavfi",
            "-i", "anullsrc=r=16000:cl=mono", "-t", "1", "-c:a", "libmp3lame", str(mp3),
        ], check=True, timeout=30)
        subprocess.run([
            "ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-i", str(mp3),
            "-ar", "16000", "-ac", "1", "-f", "f32le", str(decoded),
        ], check=True, timeout=30)
        audio = np.fromfile(decoded, dtype=np.float32)
        assert 15000 <= len(audio) <= 17000 and np.isfinite(audio).all()
    print(f"FFmpeg decoded synthetic MP3 in {time.monotonic()-started:.1f}s")
    print("Whisper/GPU inference was not run. Deploy services/whisper and run its documented GPU check.")


if __name__ == "__main__":
    if sys.argv[1:] == ["check"]:
        check()
    elif sys.argv[1:] == ["smoke"]:
        smoke()
    else:
        raise SystemExit("Usage: smoke_services.py check|smoke")
