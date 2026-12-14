#!/usr/bin/env python3
"""Explicit lifecycle for the isolated pts-sync Compose project; never touches desktop data."""
import argparse
import json
import os
from pathlib import Path
import stat
import uuid
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
LOCAL = ROOT / ".cache/sync-server"
def env_value(name, default=None):
    return os.environ.get(name, os.environ.get(name.replace("PTS_", "LTT_", 1), default))


def default_operator():
    base = Path(os.environ.get("XDG_DATA_HOME", str(Path.home() / ".local/share")))
    current, legacy = base / "pts-sync/operator", base / "ltt-sync/operator"
    return current if (current / "compose.env").exists() or not (legacy / "compose.env").exists() else legacy


OPERATOR = Path(env_value("PTS_SERVER_OPERATOR_DIR", str(default_operator()))).expanduser()
ENV = OPERATOR / "compose.env"
# Retain the old project namespace when reusing its operator settings/volumes.
PROJECT = "ltt-sync" if OPERATOR.parent.name == "ltt-sync" else "pts-sync"


def run(command, *, capture=False, input_data=None):
    return subprocess.run([str(v) for v in command], cwd=ROOT, check=True, input=input_data,
                          stdout=subprocess.PIPE if capture else None,
                          stderr=subprocess.PIPE if capture else None)


def compose(*args):
    if not ENV.exists():
        raise RuntimeError("Run server.sh init first")
    secure(OPERATOR, 0o700)
    secure(ENV, 0o600)
    return ["docker", "compose", "--project-name", PROJECT, "--env-file", ENV, "--file", ROOT / "compose.sync.yaml", *args]


def private_file(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    secure(path, 0o600)


def secure(path, mode):
    details = path.lstat()
    if path.is_symlink() or details.st_uid != os.getuid() or stat.S_IMODE(details.st_mode) != mode:
        raise RuntimeError(f"Private path requires owner-only permissions: {path}")


def init():
    OPERATOR.mkdir(parents=True, exist_ok=True)
    OPERATOR.chmod(0o700)
    secure(OPERATOR, 0o700)
    if not ENV.exists():
        private_file(ENV, ("PTS_ASR_URL=\nPTS_ASR_KEY=\n"
                           "PTS_PROCESSOR_URL=\nPTS_PROCESSOR_KEY=\nPTS_LLM_TIMEOUT_SECONDS=1800\nPTS_GPU_MODE=dedicated\n"
                           "PTS_PROCESSING_ALLOW_HTTP=false\nPTS_ASR_CA_FILE=\n"
                           "PTS_TLS_ADDRESS=localhost\nPTS_TLS_BIND=127.0.0.1\nPTS_TLS_PORT=18443\nPTS_HTTP_PORT=18080\nPTS_DEV_HTTP_PORT=18766\n").encode())
    secure(ENV, 0o600)
    print(f"Private operator settings: {ENV}")


def configure_ports(https, http, debug_http):
    compose("ps")  # Validate private operator settings without starting containers.
    values = {"PTS_TLS_PORT": https, "PTS_HTTP_PORT": http, "PTS_DEV_HTTP_PORT": debug_http}
    if any(value is not None and not 1 <= value <= 65535 for value in values.values()):
        raise RuntimeError("Ports must be between 1 and 65535")
    lines = ENV.read_text().splitlines()
    for key, value in values.items():
        if value is not None:
            lines = [line for line in lines if not line.startswith(key + "=")]
            lines.append(f"{key}={value}")
    replacement = OPERATOR / f".ports-{uuid.uuid4()}.env"
    private_file(replacement, ("\n".join(lines) + "\n").encode())
    os.replace(replacement, ENV)
    print("Operator ports updated; run server.sh up to apply")


def key(role, name):
    path = OPERATOR / f"{name}.json"
    if path.exists():
        raise RuntimeError(f"Refusing to overwrite key file: {path}")
    result = run(compose("run", "--rm", "--no-deps", "--pull", "never", "sync", "key", role, name), capture=True)
    value = json.loads(result.stdout)
    private_file(path, json.dumps(value, indent=2).encode() + b"\n")
    print(f"Device key saved: {path}; device_id={value['device_id']}")


def export_ca():
    path = OPERATOR / "root-ca.crt"
    result = run(compose("exec", "-T", "caddy", "cat", "/data/caddy/pki/authorities/local/root.crt"), capture=True)
    if b"BEGIN CERTIFICATE" not in result.stdout:
        raise RuntimeError("Caddy CA is not ready")
    path.write_bytes(result.stdout)
    print(f"Public CA certificate: {path}")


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
        raise RuntimeError("Run server.sh fixture first")
    command = "import os,sys,json,urllib.request; data=sys.stdin.buffer.read(); req=urllib.request.Request('http://127.0.0.1:8000/v1/transcribe',data=data,headers={'Content-Type':'audio/mpeg','Authorization':'Bearer '+os.environ['PTS_ASR_KEY']}); result=json.load(urllib.request.urlopen(req,timeout=300)); assert result['model']==os.environ.get('PTS_ASR_MODEL', 'medium') and result['text'].strip(); print(json.dumps(result,ensure_ascii=False))"
    result=run(["docker", "compose", "--project-directory", whisper_dir, "--file", whisper_dir / "compose.yaml", "exec", "-T", "whisper", "python", "-c", command], capture=True, input_data=audio.read_bytes())
    value=json.loads(result.stdout)
    (LOCAL / "fixtures/asr-result.json").write_text(json.dumps(value,ensure_ascii=False,indent=2)+"\n")
    print(f"Whisper {value['model']} recognized synthetic speech: {len(value['text'])} characters; result in {LOCAL / 'fixtures/asr-result.json'}")


def backup(path):
    if path.exists():
        raise RuntimeError("Backup destination already exists")
    # The backup includes secret material and must reside on a private filesystem.
    private_file(path, b"")
    run(compose("stop"))
    with tempfile.TemporaryDirectory(prefix="pts-server-backup-", dir=OPERATOR) as temporary:
        staging = Path(temporary)
        for volume in ("sync-data", "caddy-data", "caddy-config"):
            with (staging / f"{volume}.tar").open("wb") as stream:
                subprocess.run(["docker", "run", "--rm", "--network", "none", "--user", "0", "--entrypoint", "tar", "--volume", f"{PROJECT}_{volume}:/source:ro", "pts-sync-server:dev", "-C", "/source", "-cf", "-", "."], stdout=stream, check=True)
        shutil.copy2(ENV, staging / "compose.env")
        with tarfile.open(path, "w:gz") as archive:
            for item in staging.iterdir():
                archive.add(item, arcname=item.name)
        with path.open("rb") as stream:
            os.fsync(stream.fileno())
    print(f"Backup created: {path}; stack remains stopped. Run server.sh up to restart.")


def restore(path):
    # Validate before stopping anything. Existing volumes are never replaced.
    compose("ps")  # Validate operator permissions/configuration only.
    for volume in ("sync-data", "caddy-data", "caddy-config"):
        check = subprocess.run(["docker", "volume", "inspect", f"{PROJECT}_{volume}"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if check.returncode == 0:
            raise RuntimeError("Restore requires a clean deployment with no existing pts-sync volumes; existing volumes are never removed")
    with tempfile.TemporaryDirectory(prefix="pts-server-restore-", dir=OPERATOR) as temporary:
        staging = Path(temporary)
        with tarfile.open(path, "r:gz") as archive:
            entries = archive.getmembers()
            expected = {"sync-data.tar", "caddy-data.tar", "caddy-config.tar", "compose.env"}
            if len(entries) != 4 or {e.name for e in entries} != expected or any(not e.isfile() for e in entries):
                raise RuntimeError("Invalid backup layout")
            archive.extractall(staging, filter="data")
        for volume in ("sync-data", "caddy-data", "caddy-config"):
            with tarfile.open(staging / f"{volume}.tar") as archive:
                for entry in archive:
                    relative = Path(entry.name)
                    if relative.is_absolute() or ".." in relative.parts or not (entry.isfile() or entry.isdir()):
                        raise RuntimeError("Unsafe file in backup")
        run(compose("down"))
        for volume in ("sync-data", "caddy-data", "caddy-config"):
            run(["docker", "volume", "create", f"{PROJECT}_{volume}"])
            with (staging / f"{volume}.tar").open("rb") as stream:
                subprocess.run(["docker", "run", "--interactive", "--rm", "--network", "none", "--user", "0", "--entrypoint", "tar", "--volume", f"{PROJECT}_{volume}:/target", "pts-sync-server:dev", "-C", "/target", "-xf", "-"], stdin=stream, check=True)
        private_file(OPERATOR / f"before-restore-{uuid.uuid4()}.env", ENV.read_bytes())
        restored = OPERATOR / f".restored-{uuid.uuid4()}.env"
        private_file(restored, (staging / "compose.env").read_bytes())
        os.replace(restored, ENV)
        print("Volumes and internal keys restored. Start with server.sh up and verify access using existing device keys.")


def main():
    global PROJECT, OPERATOR, ENV
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--project", default=None, help="Separate Compose project for isolated restore checks")
    parser.add_argument("--operator-dir", type=Path, default=OPERATOR, help="Absolute private operator directory")
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("init", "down", "status", "ca", "fixture", "check", "check-asr", "info"):
        commands.add_parser(command)
    asr = commands.add_parser("asr-check")
    asr.add_argument("--whisper-dir", type=Path, default=ROOT / "services/whisper", help="Absolute path to the configured standalone Whisper folder")
    build = commands.add_parser("build")
    build.add_argument("services", nargs="*", choices=("sync",))
    up = commands.add_parser("up")
    up.add_argument("services", nargs="*", choices=("sync", "caddy"))
    ports = commands.add_parser("ports")
    ports.add_argument("--https", type=int)
    ports.add_argument("--http", type=int)
    ports.add_argument("--debug-http", type=int)
    keys = commands.add_parser("key"); keys.add_argument("role", choices=("desktop", "mobile")); keys.add_argument("name")
    revoke = commands.add_parser("revoke"); revoke.add_argument("device_id")
    for command in ("backup", "restore"):
        item = commands.add_parser(command); item.add_argument("path", type=Path)
    args = parser.parse_args()
    if args.project is None:
        args.project = "ltt-sync" if args.operator_dir.parent.name == "ltt-sync" else "pts-sync"
    if not re.fullmatch(r"(?:pts|ltt)-sync(?:-[a-z0-9-]{1,30})?", args.project):
        raise RuntimeError("Project name must be pts-sync or pts-sync-<test suffix> (legacy ltt-sync is accepted)")
    if not args.operator_dir.is_absolute():
        raise RuntimeError("Operator directory must be absolute")
    PROJECT, OPERATOR = args.project, args.operator_dir
    ENV = OPERATOR / "compose.env"
    if args.command == "init": init()
    elif args.command == "build":
        if not args.services:
            run(compose("pull", "caddy"))
        run(compose("build", *args.services))
    elif args.command == "up": run(compose("up", "--no-build", "--pull", "never", "--detach", "--wait", "--wait-timeout", "300", *args.services))
    elif args.command == "down": run(compose("down"))
    elif args.command == "status": run(compose("ps"))
    elif args.command == "info": run(compose("run", "--rm", "--no-deps", "--pull", "never", "sync", "init"))
    elif args.command == "ports": configure_ports(args.https, args.http, args.debug_http)
    elif args.command == "key":
        if not args.name or not all(c.isalnum() or c in "-_" for c in args.name): raise RuntimeError("Key name must be a simple filename")
        key(args.role, args.name)
    elif args.command == "revoke": run(compose("run", "--rm", "--no-deps", "--pull", "never", "sync", "revoke", args.device_id))
    elif args.command == "ca": export_ca()
    elif args.command == "fixture": fixture()
    elif args.command == "asr-check":
        asr_check(args.whisper_dir)
    elif args.command == "check-asr":
        python = ROOT / ".cache/mobile-tools/services-venv/bin/python"
        if not python.exists():
            raise RuntimeError("Run prepare-services.sh install first")
        run([python, "-m", "pytest", "-q", "services/whisper/test_app.py"])
    elif args.command == "backup": backup(args.path.resolve())
    elif args.command == "restore": restore(args.path.resolve())
    elif args.command == "check":
        env = os.environ.copy(); env.update(CARGO_BUILD_JOBS="2", CARGO_TARGET_DIR=str(ROOT / ".cache/mobile-tools/product-server-target"))
        subprocess.run(["cargo", "+stable", "test", "--manifest-path", str(ROOT / "services/sync-server/Cargo.toml"), "--locked", "--offline"], cwd=ROOT, env=env, check=True)


if __name__ == "__main__":
    try: main()
    except (RuntimeError, subprocess.SubprocessError, OSError, ValueError) as error:
        print(f"Server command failed: {error}", file=sys.stderr)
        sys.exit(1)
