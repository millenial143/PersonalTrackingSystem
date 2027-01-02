#!/usr/bin/env python3
"""Check the Sync server and standalone Whisper tooling."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
LOCAL = ROOT / ".cache/sync-server"


def run(command, *, capture=False, input_data=None):
    return subprocess.run([str(v) for v in command], cwd=ROOT, check=True, input=input_data,
                          stdout=subprocess.PIPE if capture else None,
                          stderr=subprocess.PIPE if capture else None)


def fixture():
    destination = LOCAL / "fixtures"
    destination.mkdir(parents=True, exist_ok=True)
    run(["docker", "build", "--target", "fixture", "--tag", "pts-whisper-fixture:dev", "--file", ROOT / "services/whisper/Dockerfile", ROOT / "services/whisper"])
    # No host-directory mount: write the synthetic waveform through stdout.
    result = run(["docker", "run", "--rm", "--network", "none", "pts-whisper-fixture:dev", "-v", "ru", "-s", "130", "--stdout", "Подготовить заметки для встречи. Проверить список задач на завтра."], capture=True)
    wav = destination / "speech.wav"
    wav.write_bytes(result.stdout)
    for suffix, options in [("mp3", ["-c:a", "libmp3lame", "-b:a", "64k"]), ("pcm", ["-f", "s16le"])]:
        run(["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i", wav, "-ar", "16000", "-ac", "1", *options, destination / f"speech.{suffix}"])
    print(f"Synthetic speech fixtures: {destination}")


def asr_check(whisper_dir):
    if not whisper_dir.is_absolute():
        raise RuntimeError("Whisper directory must be absolute")
    if not (whisper_dir / "compose.yaml").is_file():
        raise RuntimeError("Configure the standalone Whisper deployment first: services/whisper/README.md")
    audio = LOCAL / "fixtures/speech.mp3"
    if not audio.exists():
        raise RuntimeError("Run tests/tooling/server.sh fixture first")
    command = "import os,sys,json,urllib.request; data=sys.stdin.buffer.read(); req=urllib.request.Request('http://127.0.0.1:8000/v1/transcribe',data=data,headers={'Content-Type':'audio/mpeg','Authorization':'Bearer '+os.environ['PTS_ASR_KEY']}); result=json.load(urllib.request.urlopen(req,timeout=300)); assert result['model']==os.environ.get('PTS_ASR_MODEL', 'medium') and result['text'].strip(); print(json.dumps(result,ensure_ascii=False))"
    result=run(["docker", "compose", "--project-directory", whisper_dir, "--file", whisper_dir / "compose.yaml", "exec", "-T", "whisper", "python", "-c", command], capture=True, input_data=audio.read_bytes())
    value=json.loads(result.stdout)
    (LOCAL / "fixtures/asr-result.json").write_text(json.dumps(value,ensure_ascii=False,indent=2)+"\n")
    print(f"Whisper {value['model']} recognized synthetic speech: {len(value['text'])} characters; result in {LOCAL / 'fixtures/asr-result.json'}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("fixture", "check", "check-asr"):
        commands.add_parser(command)
    asr = commands.add_parser("asr-check")
    asr.add_argument(
        "--whisper-dir",
        type=Path,
        default=ROOT / "services/whisper",
        help="Absolute path to the configured standalone Whisper folder",
    )
    args = parser.parse_args()
    if args.command == "fixture":
        fixture()
    elif args.command == "asr-check":
        asr_check(args.whisper_dir)
    elif args.command == "check-asr":
        python = ROOT / ".cache/mobile-tools/services-venv/bin/python"
        if not python.exists():
            raise RuntimeError("Run tests/tooling/prepare-services.sh install first")
        run([python, "tests/python/run.py", "whisper", "test_app.py", "-q"])
    elif args.command == "check":
        env = os.environ.copy()
        env.update(CARGO_BUILD_JOBS="2", CARGO_TARGET_DIR=str(ROOT / ".cache/mobile-tools/product-server-target"))
        subprocess.run(
            ["cargo", "test", "--locked", "--offline"],
            cwd=ROOT / "services/sync-server",
            env=env,
            check=True,
        )


if __name__ == "__main__":
    try: main()
    except (RuntimeError, subprocess.SubprocessError, OSError, ValueError) as error:
        print(f"Server command failed: {error}", file=sys.stderr)
        sys.exit(1)
