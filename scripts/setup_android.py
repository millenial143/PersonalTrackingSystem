#!/usr/bin/env python3
"""Explicit, repository-local Android toolchain installation and smoke checks."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import shlex
import shutil
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
import xml.etree.ElementTree as ET
import zipfile

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / ".cache/mobile-tools"
DOWNLOADS = TOOLS / "downloads/android"
SDK = TOOLS / "android-sdk"
JDK = TOOLS / "jdk-17"
GRADLE = TOOLS / "gradle-8.13"
GRADLE_SHA256 = "20f1b1176237254a6fc204d8434196fa11a4cfb387567519c61556e8710aed78"
CMDLINE = SDK / "cmdline-tools/19.0"
PACKAGES = ["platform-tools", "platforms;android-36", "build-tools;35.0.0", "ndk;28.2.13676358", "cmake;3.22.1"]
EMULATOR_PACKAGES = ["emulator", "system-images;android-36;google_apis;x86_64"]
SMOKE = ROOT / "tests/tooling/android-smoke"
LAME = TOOLS / "sources/lame-3.100"
LAME_SHA256 = "ddfe36cab873794038ae2c1210557ad34857a4b6bdc515785d1da9e175b1da1e"


def run(argv: list[str | Path], *, env: dict[str, str] | None = None, input_text: str | None = None) -> None:
    print("→ " + shlex.join(str(x) for x in argv), flush=True)
    subprocess.run([str(x) for x in argv], check=True, env=env, input=input_text, text=True)


def fetch_bytes(url: str) -> bytes:
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "pts-toolchain-setup"}), timeout=90) as response:
        return response.read()


def digest(path: Path, algorithm: str = "sha256") -> str:
    h = hashlib.new(algorithm)
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def download(url: str, filename: str, checksum: str, algorithm: str = "sha256") -> Path:
    if not url.startswith("https://"):
        raise RuntimeError("Only HTTPS downloads are accepted")
    DOWNLOADS.mkdir(parents=True, exist_ok=True)
    dest = DOWNLOADS / filename
    if dest.exists() and digest(dest, algorithm) == checksum:
        print(f"Cached: {dest.name}", flush=True)
        return dest
    temporary = dest.with_suffix(dest.suffix + ".part")
    for attempt in range(3):
        try:
            print(f"Download: {url}", flush=True)
            with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "pts-toolchain-setup"}), timeout=90) as response, temporary.open("wb") as output:
                shutil.copyfileobj(response, output, 1024 * 1024)
            if digest(temporary, algorithm) != checksum:
                raise RuntimeError(f"Checksum mismatch: {filename}")
            temporary.replace(dest)
            return dest
        except Exception:
            if attempt == 2:
                raise
            time.sleep(2)
    raise AssertionError("unreachable")


def extract_zip(archive: Path, destination: Path) -> None:
    with zipfile.ZipFile(archive) as source:
        for entry in source.infolist():
            relative = PurePosixPath(entry.filename)
            if relative.is_absolute() or ".." in relative.parts or stat.S_ISLNK(entry.external_attr >> 16):
                raise RuntimeError(f"Unsafe archive member: {entry.filename}")
            source.extract(entry, destination)
            mode = (entry.external_attr >> 16) & 0o777
            if mode:
                (destination / entry.filename).chmod(mode)


def install_archive(archive: Path, destination: Path, nested: str | None = None) -> None:
    if destination.exists():
        raise RuntimeError(f"Refusing to overwrite an existing toolchain: {destination}")
    with tempfile.TemporaryDirectory(prefix="android-extract-", dir=TOOLS) as temp:
        unpacked = Path(temp)
        if archive.name.endswith(".zip"):
            extract_zip(archive, unpacked)
        else:
            with tarfile.open(archive) as source:
                source.extractall(unpacked, filter="data")
        contents = list(unpacked.iterdir())
        folder = unpacked / nested if nested else contents[0] if len(contents) == 1 and contents[0].is_dir() else None
        if folder is None or not folder.is_dir():
            raise RuntimeError("Unexpected archive layout")
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(folder), destination)


def environment() -> dict[str, str]:
    env = os.environ.copy()
    env.update({"JAVA_HOME": str(JDK), "ANDROID_HOME": str(SDK), "ANDROID_SDK_ROOT": str(SDK),
                "GRADLE_USER_HOME": str(TOOLS / "gradle-cache"), "ANDROID_USER_HOME": str(TOOLS / "android-user"),
                "ANDROID_AVD_HOME": str(TOOLS / "android-avd")})
    env["PATH"] = os.pathsep.join([str(JDK / "bin"), str(GRADLE / "bin"), str(CMDLINE / "bin"), str(SDK / "platform-tools"), env.get("PATH", "")])
    return env


def sdkmanager() -> Path:
    return CMDLINE / "bin/sdkmanager"


def dependency_install() -> None:
    """Fetch pinned source dependencies; no system package changes or builds."""
    TOOLS.mkdir(parents=True, exist_ok=True)
    url = "https://downloads.sourceforge.net/project/lame/lame/3.100/lame-3.100.tar.gz"
    archive = download(url, "lame-3.100.tar.gz", LAME_SHA256)
    if not (LAME / "include/lame.h").is_file():
        install_archive(archive, LAME)
    if not (LAME / "COPYING").is_file():
        raise RuntimeError("LAME source license is missing")
    (TOOLS / "android-native-dependencies.json").write_text(json.dumps({
        "lame": {"version": "3.100", "url": url, "sha256": LAME_SHA256, "source": str(LAME), "license": "LGPL-2.0-or-later"}
    }, indent=2) + "\n")
    print(f"LAME sources ready: {LAME}")


def bootstrap() -> None:
    if platform.system() != "Linux" or platform.machine() not in ("x86_64", "amd64"):
        raise RuntimeError("This preparation script currently supports Linux x86_64")
    TOOLS.mkdir(parents=True, exist_ok=True)
    manifest_path = TOOLS / "android-toolchain.json"
    manifest = json.loads(manifest_path.read_text()) if manifest_path.exists() else {}
    if not (JDK / "bin/java").is_file():
        # Pin the complete JDK release; publisher metadata supplies the checksum.
        url = "https://api.adoptium.net/v3/assets/version/17.0.17%2B10?architecture=x64&heap_size=normal&image_type=jdk&jvm_impl=hotspot&os=linux&vendor=eclipse"
        metadata = json.loads(fetch_bytes(url))
        package = metadata[0]["binaries"][0]["package"]
        archive = download(package["link"], package["name"], package["checksum"])
        install_archive(archive, JDK)
        manifest["jdk"] = {"release": "17.0.17+10", "url": package["link"], "sha256": package["checksum"]}
    if not (GRADLE / "bin/gradle").is_file():
        url = "https://services.gradle.org/distributions/gradle-8.13-bin.zip"
        archive = download(url, "gradle-8.13-bin.zip", GRADLE_SHA256)
        install_archive(archive, GRADLE)
        manifest["gradle"] = {"version": "8.13", "url": url, "sha256": GRADLE_SHA256}
    if not sdkmanager().is_file():
        tree = ET.fromstring(fetch_bytes("https://dl.google.com/android/repository/repository2-1.xml"))
        for element in tree.iter():
            element.tag = element.tag.rsplit("}", 1)[-1]
        package = next((p for p in tree.findall("remotePackage") if p.get("path") == "cmdline-tools;19.0"), None)
        if package is None:
            raise RuntimeError("Google repository does not contain pinned cmdline-tools;19.0")
        archive = next(a for a in package.findall("archives/archive") if a.findtext("host-os") == "linux")
        complete = archive.find("complete")
        assert complete is not None
        filename = complete.findtext("url")
        checksum = complete.find("checksum")
        assert filename and checksum is not None and checksum.text
        algorithm = checksum.get("type", "sha1")
        downloaded = download("https://dl.google.com/android/repository/" + filename, Path(filename).name, checksum.text, algorithm)
        install_archive(downloaded, CMDLINE, "cmdline-tools")
        manifest["cmdline_tools"] = {"version": "19.0", "archive": filename, algorithm: checksum.text, "sha256": digest(downloaded)}
    manifest["packages"] = PACKAGES
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")


def install(accept_licenses: bool, emulator: bool) -> None:
    if not accept_licenses:
        raise RuntimeError("Installation requires --accept-licenses; this accepts Android SDK/NDK licenses for this local SDK only")
    bootstrap()
    env = environment()
    # Explicit user-selected install action, never invoked by check or smoke.
    run([sdkmanager(), f"--sdk_root={SDK}", "--licenses"], env=env, input_text="y\n" * 100)
    run([sdkmanager(), f"--sdk_root={SDK}", "--install", *PACKAGES, *(EMULATOR_PACKAGES if emulator else [])], env=env, input_text="y\n" * 100)
    check()


def check() -> None:
    required = [JDK / "bin/java", GRADLE / "bin/gradle", sdkmanager(), SDK / "platforms/android-36/android.jar",
                SDK / "build-tools/35.0.0/aapt2", SDK / "platform-tools/adb", SDK / "ndk/28.2.13676358/ndk-build",
                SDK / "cmake/3.22.1/bin/cmake"]
    missing = [str(p) for p in required if not p.is_file()]
    if missing:
        raise RuntimeError("Missing Android tools; run install --accept-licenses:\n" + "\n".join(missing))
    env = environment()
    run([JDK / "bin/java", "-version"], env=env)
    run([GRADLE / "bin/gradle", "--version"], env=env)
    run([SDK / "platform-tools/adb", "version"], env=env)
    print("Android compilation toolchain: ready")
    print("KVM: " + ("accessible" if os.access("/dev/kvm", os.R_OK | os.W_OK) else "unavailable; emulator execution is not verified"))


def smoke(offline: bool) -> None:
    check()
    missing_commands = [name for name in ("sh", "make", "perl", "awk", "sed") if shutil.which(name) is None]
    if missing_commands:
        raise RuntimeError("Missing host build tools: " + ", ".join(missing_commands))
    if not (LAME / "include/lame.h").is_file():
        raise RuntimeError("LAME source dependency is missing; run dependency-install explicitly")
    # Build outputs, Gradle caches and signing material remain in ignored project cache.
    stage = TOOLS / "android-smoke"
    stage.mkdir(parents=True, exist_ok=True)
    shutil.copytree(SMOKE, stage, dirs_exist_ok=True)
    (stage / "local.properties").write_text(f"sdk.dir={SDK}\n")
    licenses = stage / "app/src/main/assets/third-party/lame"
    licenses.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(LAME / "COPYING", licenses / "COPYING")
    env = environment()
    env["PTS_LAME_SOURCE_DIR"] = str(LAME)
    keystore = stage / "debug.keystore"
    if not keystore.exists():
        # Standard Android test-only signing identity; never reuse production keys
        # or write the default ~/.android/debug.keystore.
        run([JDK / "bin/keytool", "-genkeypair", "-noprompt", "-keystore", keystore,
             "-storepass", "android", "-keypass", "android", "-alias", "androiddebugkey",
             "-dname", "CN=Android Debug,O=Android,C=US", "-keyalg", "RSA", "-keysize", "2048",
             "-validity", "10000", "-storetype", "JKS"], env=env)
    run([GRADLE / "bin/gradle", "--no-daemon", "--max-workers=2", "-p", stage,
         *(["--offline"] if offline else []), "testDebugUnitTest", "assembleDebug", "assembleDebugAndroidTest"], env=env)
    apk = stage / "app/build/outputs/apk/debug/app-debug.apk"
    if not apk.is_file():
        raise RuntimeError("Gradle succeeded but smoke APK is missing")
    run([SDK / "build-tools/35.0.0/apksigner", "verify", apk], env=env)
    print(f"Smoke APK (not the product): {apk}\nSHA256: {digest(apk)}")


def emulator_smoke(offline: bool) -> None:
    """Boot one isolated headless device, run probes, and terminate only our processes."""
    emulator = SDK / "emulator/emulator"
    image = SDK / "system-images/android-36/google_apis/x86_64/system.img"
    if not emulator.is_file() or not image.is_file():
        raise RuntimeError("Run emulator-install --accept-licenses first")
    if not os.access("/dev/kvm", os.R_OK | os.W_OK):
        raise RuntimeError("Headless smoke requires accessible /dev/kvm (a sandbox may hide it)")
    smoke(offline)
    # Dedicated ports avoid attaching to or shutting down a user's adb/emulator.
    for port in (15037, 5580, 5581):
        with socket.socket() as probe:
            try:
                probe.bind(("127.0.0.1", port))
            except OSError as error:
                raise RuntimeError(f"Isolated smoke port {port} is already occupied") from error
    env = environment()
    runtime_home = TOOLS / "android-runtime-home"
    runtime_home.mkdir(parents=True, exist_ok=True)
    env.update({"HOME": str(runtime_home), "ANDROID_ADB_SERVER_PORT": "15037", "ADB_SERVER_SOCKET": "tcp:localhost:15037"})
    avd_name = "pts_toolchain_api36"
    avd = TOOLS / "android-avd" / f"{avd_name}.avd"
    avd.parent.mkdir(parents=True, exist_ok=True)
    if not avd.exists():
        run([CMDLINE / "bin/avdmanager", "create", "avd", "--name", avd_name,
             "--path", avd, "--package", EMULATOR_PACKAGES[1]], env=env, input_text="no\n")
    adb = [str(SDK / "platform-tools/adb"), "-P", "15037"]
    serial = [*adb, "-s", "emulator-5580"]
    process = None
    adb_started = False
    log_path = TOOLS / "android-emulator-smoke.log"
    try:
        run([*adb, "start-server"], env=env)
        adb_started = True
        with log_path.open("w") as log:
            process = subprocess.Popen([str(emulator), "-avd", avd_name, "-port", "5580", "-no-window", "-no-audio",
                                        "-no-boot-anim", "-no-snapshot", "-gpu", "swiftshader", "-accel", "on",
                                        "-memory", "1536", "-cores", "2"], env=env, stdout=log, stderr=subprocess.STDOUT)
            deadline = time.monotonic() + 300
            while time.monotonic() < deadline:
                if process.poll() is not None:
                    raise RuntimeError(f"Emulator exited before boot; see {log_path}")
                result = subprocess.run([*serial, "shell", "getprop", "sys.boot_completed"], env=env,
                                        capture_output=True, text=True, timeout=15)
                if result.returncode == 0 and result.stdout.strip() == "1":
                    break
                time.sleep(2)
            else:
                raise RuntimeError(f"Emulator boot timed out; see {log_path}")
            stage = TOOLS / "android-smoke"
            for apk in (stage / "app/build/outputs/apk/debug/app-debug.apk",
                        stage / "app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk"):
                subprocess.run([*serial, "install", "-r", str(apk)], env=env, check=True, timeout=120)
            result = subprocess.run([*serial, "shell", "am", "instrument", "-w",
                                     "dev.pts.toolchainsmoke.test/androidx.test.runner.AndroidJUnitRunner"],
                                    env=env, capture_output=True, text=True, timeout=120)
            print(result.stdout, flush=True)
            if result.returncode != 0 or "OK (1 test)" not in result.stdout:
                raise RuntimeError(f"Android instrumentation smoke failed: {result.stderr}")
            subprocess.run([*serial, "shell", "am", "start", "-W", "-n", "dev.pts.toolchainsmoke/.MainActivity"],
                           env=env, check=True, timeout=30)
            print("Headless Android smoke passed: JNI/LAME PCM-to-MP3/Android decoder, Room, WorkManager; activity launch requested. No visual acceptance.")
    finally:
        if process is not None and process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=20)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=10)
        if adb_started:
            subprocess.run([*adb, "kill-server"], env=env, timeout=15, check=False)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    install_parser = commands.add_parser("install", help="Download pinned toolchains and SDK packages")
    install_parser.add_argument("--accept-licenses", action="store_true")
    install_parser.add_argument("--with-emulator", action="store_true", help="Also download emulator and API36 Google APIs x86_64 image; does not launch")
    commands.add_parser("check", help="Verify installed tools, without downloads")
    commands.add_parser("dependency-install", help="Download pinned LAME source dependency")
    smoke_parser = commands.add_parser("smoke", help="Compile isolated Kotlin/Compose/Room/WorkManager/NDK fixture")
    smoke_parser.add_argument("--offline", action="store_true", help="Require warmed dependency caches")
    emulator_install = commands.add_parser("emulator-install", help="Install tools and API36 emulator image without launching")
    emulator_install.add_argument("--accept-licenses", action="store_true")
    emulator_parser = commands.add_parser("emulator-smoke", help="Boot one local headless emulator, test and stop it")
    emulator_parser.add_argument("--offline", action="store_true")
    commands.add_parser("env", help="Print shell exports for this repository-local toolchain")
    args = parser.parse_args()
    if args.command == "install":
        install(args.accept_licenses, args.with_emulator)
    elif args.command == "check":
        check()
    elif args.command == "dependency-install":
        dependency_install()
    elif args.command == "smoke":
        smoke(args.offline)
    elif args.command == "emulator-install":
        install(args.accept_licenses, True)
    elif args.command == "emulator-smoke":
        emulator_smoke(args.offline)
    else:
        for key in ("JAVA_HOME", "ANDROID_HOME", "ANDROID_SDK_ROOT", "GRADLE_USER_HOME", "ANDROID_USER_HOME", "ANDROID_AVD_HOME", "PATH"):
            print(f"export {key}={shlex.quote(environment()[key])}")


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        print(f"Android preparation failed: {error}", file=sys.stderr)
        sys.exit(1)
