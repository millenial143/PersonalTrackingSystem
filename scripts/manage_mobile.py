#!/usr/bin/env python3
"""Build and exercise the real Android application using the prepared local tools."""
from __future__ import annotations

import argparse
import fcntl
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shlex
import shutil
import socket
import subprocess
import sys
import time
import uuid
import urllib.parse

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / ".cache/mobile-tools"
SOURCE = ROOT / "apps/mobile"
STAGE = TOOLS / "mobile-app"
ARTIFACTS = ROOT / "artifacts/mobile"
SDK = TOOLS / "android-sdk"
PACKAGE = "dev.ltt.mobile"  # Stable Android installation identity for existing user data.
NAMESPACE = "dev.pts.mobile"
COMPONENT = PACKAGE + "/" + NAMESPACE + ".MainActivity"
SPEC = importlib.util.spec_from_file_location("android_setup", ROOT / "scripts/setup_android.py")
assert SPEC and SPEC.loader
SETUP = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SETUP)


def run(args: list[str | Path], *, env: dict[str, str] | None = None, timeout: int = 1200, input_bytes: bytes | None = None, capture: bool = False) -> subprocess.CompletedProcess:
    argv = [str(arg) for arg in args]
    print("→ " + shlex.join(argv), flush=True)
    return subprocess.run(argv, env=env, input=input_bytes, stdout=subprocess.PIPE if capture else None,
                          stderr=subprocess.PIPE if capture else None, check=True, timeout=timeout)


def environment() -> dict[str, str]:
    env = SETUP.environment()
    env["PTS_LAME_SOURCE_DIR"] = str(TOOLS / "sources/lame-3.100")
    return env


def prepare_stage() -> None:
    SETUP.check()
    if not (TOOLS / "sources/lame-3.100/include/lame.h").is_file():
        raise RuntimeError("Run scripts/prepare-android.sh dependency-install first")
    STAGE.mkdir(parents=True, exist_ok=True)
    manifest = STAGE / ".source-manifest.json"
    old = set(json.loads(manifest.read_text())) if manifest.exists() else set()
    files = {str(path.relative_to(SOURCE)) for path in SOURCE.rglob("*") if path.is_file() and not any(part in {"build", ".gradle", ".cxx"} for part in path.relative_to(SOURCE).parts)}
    for relative in old - files:
        candidate = Path(relative)
        if candidate.is_absolute() or ".." in candidate.parts:
            raise RuntimeError("Invalid mobile source manifest")
        destination = STAGE / candidate
        if destination.is_file() and not destination.is_symlink():
            destination.unlink()
    for relative in files:
        destination = STAGE / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(SOURCE / relative, destination)
    manifest.write_text(json.dumps(sorted(files)) + "\n")
    (STAGE / "local.properties").write_text(f"sdk.dir={SDK}\n")
    license_path = STAGE / "app/src/main/assets/third-party/lame"
    license_path.mkdir(parents=True, exist_ok=True)
    shutil.copy2(TOOLS / "sources/lame-3.100/COPYING", license_path / "COPYING")
    if not (STAGE / "debug.keystore").exists():
        run([TOOLS / "jdk-17/bin/keytool", "-genkeypair", "-noprompt", "-keystore", STAGE / "debug.keystore", "-storepass", "android", "-keypass", "android", "-alias", "androiddebugkey", "-dname", "CN=PTS Debug,O=PTS,C=US", "-keyalg", "RSA", "-keysize", "2048", "-validity", "10000", "-storetype", "JKS"], env=environment())


def build(offline: bool, tests: bool) -> None:
    prepare_stage()
    tasks = ["testDebugUnitTest", "assembleDebug", "assembleDebugAndroidTest"] if tests else ["assembleDebug"]
    options = ["--offline"] if offline else []
    if tests:
        options.append(f"-PptsAndroidTestsDir={ROOT / 'tests/android'}")
    run([TOOLS / "gradle-8.13/bin/gradle", "--no-daemon", "--max-workers=2", "-p", STAGE, *options, *tasks], env=environment(), timeout=1800)
    apk = STAGE / "app/build/outputs/apk/debug/app-debug.apk"
    run([SDK / "build-tools/35.0.0/apksigner", "verify", apk], env=environment())
    ARTIFACTS.mkdir(parents=True, exist_ok=True)
    temporary = ARTIFACTS / "PersonalTrackingSystem-debug.apk.part"
    shutil.copy2(apk, temporary)
    temporary.replace(ARTIFACTS / "PersonalTrackingSystem-debug.apk")
    digest = hashlib.sha256(apk.read_bytes()).hexdigest()
    (ARTIFACTS / "PersonalTrackingSystem-debug.apk.sha256").write_text(digest + "  PersonalTrackingSystem-debug.apk\n")
    print(f"Product APK: {ARTIFACTS / 'PersonalTrackingSystem-debug.apk'}\nSHA256: {digest}", flush=True)


def manual_emulator(args: argparse.Namespace) -> None:
    """Launch the persistent user AVD; test commands use a different AVD/adb."""
    apk = ARTIFACTS / "PersonalTrackingSystem-debug.apk"
    if not apk.is_file() and (ARTIFACTS / "PersonalTaskTracker-debug.apk").is_file():
        apk = ARTIFACTS / "PersonalTaskTracker-debug.apk"  # Retained pre-PTS build.
    if not apk.is_file():
        raise RuntimeError("Готовый APK не найден. Сначала выполните scripts/mobile.sh build")
    if not os.environ.get("DISPLAY") and not os.environ.get("WAYLAND_DISPLAY"):
        raise RuntimeError("Для окна Android нужна графическая сессия Linux")
    required = [SDK / "emulator/emulator", SDK / "platform-tools/adb", SDK / "cmdline-tools/19.0/bin/avdmanager",
                SDK / "system-images/android-36/google_apis/x86_64/system.img"]
    if any(not path.is_file() for path in required) or not os.access("/dev/kvm", os.R_OK | os.W_OK):
        raise RuntimeError("Нужны подготовленный Android API36 emulator и доступ к /dev/kvm; см. specs/ANDROID_TOOLCHAIN.md")
    env = environment()
    env.update({"ANDROID_ADB_SERVER_PORT": "15048", "ADB_SERVER_SOCKET": "tcp:localhost:15048", "QT_QPA_PLATFORM": "xcb"})
    avd_name = "pts_mobile_user_api36"
    if not (TOOLS / "android-avd" / (avd_name + ".avd")).exists() and (TOOLS / "android-avd/ltt_mobile_user_api36.avd").exists():
        avd_name = "ltt_mobile_user_api36"  # Reuse recordings and settings; do not move a running AVD.
    avd = TOOLS / "android-avd" / (avd_name + ".avd")
    adb = [SDK / "platform-tools/adb", "-P", "15048"]
    serial = [*adb, "-s", "emulator-5592"]
    ARTIFACTS.mkdir(parents=True, exist_ok=True)
    with (ARTIFACTS / "manual-emulator.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("Запуск Android уже выполняется; дождитесь открытия окна") from None
        run([*adb, "start-server"], env=env)
        devices = run([*adb, "devices"], env=env, capture=True).stdout.decode(errors="replace")
        existing = any(line.split()[:1] == ["emulator-5592"] for line in devices.splitlines())
        process = None
        try:
            if existing:
                identity = run([*serial, "emu", "avd", "name"], env=env, capture=True).stdout.decode(errors="replace").splitlines()
                if avd_name not in [line.strip() for line in identity]:
                    raise RuntimeError("Порт emulator-5592 занят другим AVD; он не изменён")
            else:
                for port in (5592, 5593):
                    with socket.socket() as probe:
                        probe.bind(("127.0.0.1", port))
                if not avd.exists():
                    run([required[2], "create", "avd", "--name", avd_name, "--path", avd, "--package", "system-images;android-36;google_apis;x86_64"], env=env, input_bytes=b"no\n")
                with (ARTIFACTS / "manual-emulator.log").open("a") as log:
                    process = subprocess.Popen([str(required[0]), "-avd", avd_name, "-port", "5592", "-no-boot-anim", "-no-snapshot", "-gpu", "swiftshader", "-accel", "on", "-memory", "1536", "-cores", "2", "-allow-host-audio"],
                                               env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
            deadline = time.monotonic() + 300
            while time.monotonic() < deadline:
                if process is not None and process.poll() is not None:
                    raise RuntimeError("Окно эмулятора не запустилось; см. artifacts/mobile/manual-emulator.log")
                result = subprocess.run([str(x) for x in [*serial, "shell", "getprop", "sys.boot_completed"]], env=env, capture_output=True, timeout=15)
                if result.returncode == 0 and result.stdout.strip() == b"1":
                    break
                time.sleep(2)
            else:
                raise RuntimeError("Android не загрузился за 5 минут; см. artifacts/mobile/manual-emulator.log")
            # Recheck identity before modifying the emulator, including a newly started one.
            identity = run([*serial, "emu", "avd", "name"], env=env, capture=True).stdout.decode(errors="replace").splitlines()
            if avd_name not in [line.strip() for line in identity]:
                raise RuntimeError("ID эмулятора не совпадает; установка отменена")
            run([*serial, "install", "-r", apk], env=env, timeout=120)
            if args.reverse_port:
                run([*serial, "reverse", f"tcp:{args.reverse_port}", f"tcp:{args.reverse_port}"], env=env)
            try:
                microphone = run([*serial, "emu", "avd", "hostmicon"], env=env, capture=True)
                microphone_enabled = b"OK" in microphone.stdout
            except subprocess.CalledProcessError:
                microphone_enabled = False
            if not microphone_enabled:
                print("Включите микрофон в Extended controls → Microphone → Virtual microphone uses host audio input", flush=True)
            component = PACKAGE + "/.MainActivity" if apk.name == "PersonalTaskTracker-debug.apk" else COMPONENT
            launched = run([*serial, "shell", "am", "start", "-W", "-n", component], env=env, timeout=30, capture=True)
            launch_output = (launched.stdout + launched.stderr).decode(errors="replace")
            if "Error:" in launch_output or "Status: ok" not in launch_output:
                raise RuntimeError("Android не подтвердил открытие приложения: " + launch_output.strip()[:500])
        except BaseException:
            # Only the process created by this invocation is owned here. Reused
            # windows and the dedicated adb server are never stopped on failure.
            if process is not None and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=10)
            raise
    print("Android открыт. Окно остаётся работать после выхода команды; закройте его крестиком. Данные и настройки сохраняются.", flush=True)


def emulator(args: argparse.Namespace) -> None:
    build(args.offline, True)
    image = SDK / "system-images/android-36/google_apis/x86_64/system.img"
    if not image.is_file() or not os.access("/dev/kvm", os.R_OK | os.W_OK):
        raise RuntimeError("Install the API36 emulator image and allow access to /dev/kvm")
    for port in (15047, 5590, 5591):
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", port))
    env = environment()
    runtime = TOOLS / "mobile-runtime-home"
    runtime.mkdir(parents=True, exist_ok=True)
    env.update({"HOME": str(runtime), "ANDROID_ADB_SERVER_PORT": "15047", "ADB_SERVER_SOCKET": "tcp:localhost:15047"})
    avd_name = "pts_mobile_api36"
    avd = TOOLS / "android-avd" / (avd_name + ".avd")
    if not avd.exists():
        run([SDK / "cmdline-tools/19.0/bin/avdmanager", "create", "avd", "--name", avd_name, "--path", avd, "--package", "system-images;android-36;google_apis;x86_64"], env=env, input_bytes=b"no\n")
    adb = [SDK / "platform-tools/adb", "-P", "15047"]
    serial = [*adb, "-s", "emulator-5590"]
    process = None
    started_adb = False
    report: dict = {"mode": args.command, "passed": False, "visual_acceptance": False}
    ARTIFACTS.mkdir(parents=True, exist_ok=True)
    try:
        run([*adb, "start-server"], env=env); started_adb = True
        with (ARTIFACTS / "emulator.log").open("w") as log:
            process = subprocess.Popen([str(SDK / "emulator/emulator"), "-avd", avd_name, "-port", "5590", "-no-window", "-no-audio", "-no-boot-anim", "-no-snapshot", "-gpu", "swiftshader", "-accel", "on", "-memory", "1536", "-cores", "2"], env=env, stdout=log, stderr=subprocess.STDOUT)
            deadline = time.monotonic() + 300
            while time.monotonic() < deadline:
                if process.poll() is not None:
                    raise RuntimeError("Emulator exited before boot; see artifacts/mobile/emulator.log")
                result = subprocess.run([str(x) for x in [*serial, "shell", "getprop", "sys.boot_completed"]], env=env, capture_output=True, timeout=15)
                if result.returncode == 0 and result.stdout.strip() == b"1": break
                time.sleep(2)
            else: raise RuntimeError("Emulator boot timed out")
            for path in (STAGE / "app/build/outputs/apk/debug/app-debug.apk", STAGE / "app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk"):
                run([*serial, "install", "-r", path], env=env, timeout=120)
            # This dedicated test AVD contains synthetic data only. Never targets a phone/user adb server.
            run([*serial, "shell", "pm", "clear", PACKAGE], env=env)
            run([*serial, "shell", "pm", "grant", PACKAGE, "android.permission.RECORD_AUDIO"], env=env)
            run([*serial, "shell", "pm", "grant", PACKAGE, "android.permission.POST_NOTIFICATIONS"], env=env)
            if args.command == "emulator-e2e":
                if args.reverse_port:
                    run([*serial, "reverse", f"tcp:{args.reverse_port}", f"tcp:{args.reverse_port}"], env=env)
                key = Path(args.key_file).read_bytes().strip()
                pcm = Path(args.pcm_file).read_bytes()
                if not key or len(key) > 4096 or not pcm or len(pcm) > 230368000 or len(pcm) % 2:
                    raise RuntimeError("Invalid test key file or raw PCM fixture")
                run([*serial, "shell", "run-as", PACKAGE, "mkdir", "-p", "files/e2e"], env=env)
                run([*serial, "shell", shlex.join(["run-as", PACKAGE, "sh", "-c", "cat > files/e2e/device-key"])], env=env, input_bytes=key)
                run([*serial, "shell", shlex.join(["run-as", PACKAGE, "sh", "-c", "cat > files/e2e/synthetic.pcm"])], env=env, input_bytes=pcm)
                if args.ca_file:
                    ca = Path(args.ca_file).read_bytes()
                    if not ca or len(ca) > 65536:
                        raise RuntimeError("Invalid public CA fixture (maximum 64 KiB)")
                    run([*serial, "shell", shlex.join(["run-as", PACKAGE, "sh", "-c", "cat > files/e2e/root-ca.pem"])], env=env, input_bytes=ca)
                output = instrument(serial, env, "E2ETests", ["-e", "endpoint", args.endpoint, "-e", "project_id", args.project_id], 180)
                result = run([*serial, "shell", "run-as", PACKAGE, "cat", "files/e2e/result.json"], env=env, capture=True)
                report["recordings"] = json.loads(result.stdout)
                print("E2E recordings: " + json.dumps(report["recordings"]), flush=True)
            else:
                instrument(serial, env, "DeviceTests", [], 180)
                instrument(serial, env, "CategoryDataTests", [], 120)
                instrument(serial, env, "MobileUiTests", [], 120)
            screenshots(serial, env)
            if args.command != "emulator-e2e":
                instrument(serial, env, "PersistenceSeedTest", [], 60)
                run([*serial, "shell", "am", "force-stop", PACKAGE], env=env)
                run([*serial, "shell", "am", "start", "-W", "-n", COMPONENT], env=env)
                instrument(serial, env, "PersistenceVerifyTest", [], 60)
                report["process_restart"] = "passed"
            report["passed"] = True
            print("Product Android instrumentation passed; screenshots saved. Physical microphone and visual acceptance are separate.", flush=True)
    finally:
        if process is not None and process.poll() is None:
            process.terminate()
            try: process.wait(timeout=20)
            except subprocess.TimeoutExpired: process.kill(); process.wait(timeout=10)
        if started_adb:
            subprocess.run([str(x) for x in [*adb, "kill-server"]], env=env, timeout=15, check=False)
        (ARTIFACTS / (args.command + "-report.json")).write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")


def instrument(serial: list, env: dict, cls: str, extra: list, timeout: int) -> str:
    remote = ["am", "instrument", "-w", "-e", "class", f"{NAMESPACE}.{cls}", *extra, PACKAGE + ".test/androidx.test.runner.AndroidJUnitRunner"]
    result = run([*serial, "shell", shlex.join(remote)], env=env, timeout=timeout, capture=True)
    output = result.stdout.decode(errors="replace")
    print(output, flush=True)
    with (ARTIFACTS / "instrumentation.log").open("a") as log: log.write(output + "\n")
    if "OK (" not in output or "FAILURES!!!" in output or "INSTRUMENTATION_FAILED" in output:
        raise RuntimeError(f"Instrumentation failed: {cls}")
    return output


def screenshots(serial: list, env: dict) -> None:
    # This helper is called only for the isolated automated-test AVD.
    try:
        for mode, suffix in (("no", ""), ("yes", "-dark")):
            run([*serial, "shell", "cmd", "uimode", "night", mode], env=env)
            for tab, name in enumerate(("tasks", "diary", "settings")):
                run([*serial, "shell", "am", "start", "-W", "-n", COMPONENT, "--ei", "start_tab", str(tab)], env=env)
                time.sleep(1)
                with (ARTIFACTS / (name + suffix + ".png")).open("wb") as image:
                    subprocess.run([str(x) for x in [*serial, "exec-out", "screencap", "-p"]], env=env, stdout=image, check=True, timeout=20)
    finally:
        run([*serial, "shell", "cmd", "uimode", "night", "no"], env=env)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    launch = sub.add_parser("run", help="Открыть готовый APK в постоянном окне Android (без сборки и очистки данных)")
    launch.add_argument("--reverse-port", type=int, help="Пробросить один localhost-порт ПК в Android, например 18444 для HTTPS")
    for name in ("build", "check", "emulator-check", "emulator-e2e"):
        command = sub.add_parser(name)
        command.add_argument("--offline", action="store_true", help="Use already downloaded Gradle dependencies")
        if name == "emulator-e2e":
            command.add_argument("--endpoint", required=True)
            command.add_argument("--project-id", required=True)
            command.add_argument("--key-file", required=True, help="Test mobile-device key; never printed")
            command.add_argument("--pcm-file", required=True, help="Synthetic signed little-endian 16kHz mono PCM fixture")
            command.add_argument("--ca-file", help="Public internal CA fixture; verifies rejection without it before connecting")
            command.add_argument("--reverse-port", type=int, help="Expose a host loopback test port through this dedicated emulator's adb reverse")
    args = parser.parse_args()
    if args.command == "run":
        if args.reverse_port is not None and not 1 <= args.reverse_port <= 65535:
            parser.error("--reverse-port должен быть от 1 до 65535")
        manual_emulator(args)
        return
    if args.command == "emulator-e2e":
        args.project_id = str(uuid.UUID(args.project_id))
        if args.reverse_port is not None:
            endpoint = urllib.parse.urlsplit(args.endpoint)
            if not 1 <= args.reverse_port <= 65535 or endpoint.hostname not in {"localhost", "127.0.0.1", "::1"} or endpoint.port != args.reverse_port:
                parser.error("--reverse-port must match the endpoint's explicit loopback port")
        if args.ca_file and not args.endpoint.startswith("https://"):
            parser.error("--ca-file requires HTTPS")
    if args.command.startswith("emulator-"): emulator(args)
    else: build(args.offline, args.command == "check")


if __name__ == "__main__":
    try: main()
    except (Exception, KeyboardInterrupt) as error:
        print(f"Mobile operation failed: {error}", file=sys.stderr)
        sys.exit(1)
