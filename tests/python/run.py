#!/usr/bin/env python3
"""Run one Python test suite in its own interpreter for service module isolation."""
import argparse
import os
from pathlib import Path
import subprocess
import sys


TESTS = Path(__file__).resolve().parent
ROOT = TESTS.parents[1]
SOURCES = {
    "scripts": ROOT / "scripts",
    "llm_eval": ROOT / "tests/llm_eval",
    "dozzle": ROOT / "services/dozzle",
    "whisper": ROOT / "services/whisper",
    "llm_server": ROOT / "services/llm-server",
    "mock_llm": ROOT / "tests/tooling/mock-llm",
    "sync_server": ROOT / "services/sync-server",
    "processor": ROOT / "services/sync-server/processor",
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--unittest", action="store_true", help="Run stdlib unittest discovery")
    parser.add_argument("suite", choices=SOURCES)
    parser.add_argument("args", nargs=argparse.REMAINDER, help="Suite-relative test files and runner options")
    args = parser.parse_args()
    directory = TESTS / args.suite
    env = os.environ.copy()
    env["PYTHONPATH"] = os.pathsep.join(str(path) for path in (SOURCES[args.suite], ROOT))
    if args.unittest:
        command = ["unittest", "discover", "-s", str(directory), *args.args]
    else:
        command = ["pytest", *(args.args or ["."])]
    return subprocess.call([sys.executable, "-m", *command], cwd=directory, env=env)


if __name__ == "__main__":
    sys.exit(main())
