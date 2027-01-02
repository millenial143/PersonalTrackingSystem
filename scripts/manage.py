#!/usr/bin/env python3
"""Local development commands. No dependency installation or credential handling."""
from __future__ import annotations

import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
IMAGE_GLOB = "Personal Tracking System_*_amd64.AppImage"
LEGACY_IMAGE_GLOB = "Local Task Tracker_*_amd64.AppImage"
BINARY_NAMES = {"pts", "pts-desktop", "ltt", "ltt-desktop"}
MAX_APPIMAGE_RUNTIME = 8 * 1024 * 1024


class CommandError(Exception):
    pass


@dataclass(frozen=True)
class Process:
    pid: int
    started: str
    kind: str
    data: Path
    executable: str


class Manager:
    def __init__(self, root: Path = ROOT, environ=None):
        self.root = root.resolve()
        self.desktop = self.root / "apps/desktop"
        self.env = dict(os.environ if environ is None else environ)
        self.env.setdefault("CARGO_BUILD_JOBS", "2")
        self.artifacts = self.root / "artifacts"
        self.bundle = self.root / "target/release/bundle/appimage"
        self.releases = self.artifacts / "releases"
        self.current = self.artifacts / "current.AppImage"
        self.previous = self.artifacts / "previous.AppImage"

    def data_dir(self, dev=False, environ=None):
        env = self.env if environ is None else environ
        override = "PTS_DATA_DIR" if "PTS_DATA_DIR" in env else "LTT_DATA_DIR" if "LTT_DATA_DIR" in env else None
        if override:
            value = env[override]
            if not value:
                raise CommandError(f"{override} не может быть пустым")
            path = Path(value)
        else:
            base = Path(env.get("XDG_DATA_HOME") or str(Path(env.get("HOME", str(Path.home()))) / ".local/share"))
            path = base / ("pts-dev" if dev else "pts-stage2")
            legacy = base / ("ltt-dev" if dev else "ltt-stage2")
            if not path.exists() and legacy.exists():
                path = legacy
        if not path.is_absolute():
            raise CommandError("Папка данных должна быть абсолютной: PTS_DATA_DIR / XDG_DATA_HOME")
        return path.resolve()

    def command(self, args, *, cwd, env=None):
        print("→ " + " ".join(str(arg) for arg in args), flush=True)
        subprocess.run([str(arg) for arg in args], cwd=cwd, env=env or self.env, check=True)

    def bundle_images(self):
        return [*self.bundle.glob(IMAGE_GLOB), *self.bundle.glob(LEGACY_IMAGE_GLOB)]

    @staticmethod
    def cli_marker(image):
        # Old retained AppImages must not receive an unknown flag and open a GUI.
        name = Path(image).resolve().name
        return "--pts-cli" if name in {"pts", "pts-desktop"} or name.startswith(("Personal Tracking System_", "Personal_Tracking_System_")) else "--ltt-cli"

    def image_candidates(self):
        paths = [self.current, self.previous]
        version = json.loads((self.desktop / "package.json").read_text())["version"]
        paths.append(self.bundle / f"Personal Tracking System_{version}_amd64.AppImage")
        for directory, pattern in [(self.bundle, IMAGE_GLOB), (self.bundle, LEGACY_IMAGE_GLOB), (self.releases, "*.AppImage"), (self.artifacts, "*.AppImage")]:
            paths.extend(sorted(directory.glob(pattern), key=lambda p: p.stat().st_mtime if p.exists() else 0, reverse=True))
        seen = set()
        for path in paths:
            target = path.resolve()
            if target not in seen and target.is_relative_to(self.root) and target.is_file() and os.access(target, os.X_OK):
                seen.add(target)
                yield target

    def image(self):
        if self.current.is_symlink() and not self.current.exists():
            raise CommandError("artifacts/current.AppImage недоступен. Выполните ./build.sh")
        try:
            return next(self.image_candidates())
        except StopIteration:
            raise CommandError("Готовая сборка не найдена. Сначала выполните ./build.sh") from None

    @staticmethod
    def digest(path):
        with path.open("rb") as stream:
            return hashlib.file_digest(stream, "sha256").hexdigest()

    @staticmethod
    def write_text(path, text):
        temp = path.with_name(f".{path.name}.{uuid.uuid4().hex}.tmp")
        try:
            with temp.open("x") as stream:
                stream.write(text)
            os.replace(temp, path)
        finally:
            temp.unlink(missing_ok=True)

    @staticmethod
    def link(path, target):
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.exists() and not path.is_symlink():
            raise CommandError(f"Не заменяю обычный файл ссылкой: {path}")
        temp = path.with_name(f".{path.name}.{uuid.uuid4().hex}.tmp")
        try:
            temp.symlink_to(os.path.relpath(target, path.parent))
            os.replace(temp, path)
        finally:
            temp.unlink(missing_ok=True)

    def archive(self, source):
        """Rename, never unlink/overwrite a possibly mounted backing inode."""
        self.releases.mkdir(parents=True, exist_ok=True)
        digest = self.digest(source)
        stem = source.stem.replace(" ", "_")
        target = self.releases / f"{stem}_{digest[:16]}.AppImage"
        if target.exists() or target.is_symlink():
            target = target.with_name(f"{target.stem}_{uuid.uuid4().hex[:8]}.AppImage")
        source.rename(target)
        try:
            self.write_text(target.with_suffix(".AppImage.sha256"), f"{digest}  {target.name}\n")
        except BaseException:
            # A failed ancillary checksum must not strand existing launch paths.
            if not source.exists() and not source.is_symlink():
                target.rename(source)
            raise
        return target

    @contextmanager
    def build_lock(self):
        self.artifacts.mkdir(parents=True, exist_ok=True)
        with (self.artifacts / ".build.lock").open("a") as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise CommandError("Сборка уже выполняется") from None
            yield

    def restore_aliases(self, aliases):
        for name, target in aliases.items():
            path = self.bundle / name
            if not path.exists() or path.resolve() != target:
                self.link(path, target)

    def appimage_runtime(self, image):
        """Reuse a bounded type-2 x86_64 runtime from our retained working image."""
        temp = None
        try:
            source = image.resolve(strict=True)
            if not source.is_relative_to(self.root) or not self.artifacts.resolve().is_relative_to(self.root):
                return None
            fd = os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
            with os.fdopen(fd, "rb") as stream:
                metadata = os.fstat(stream.fileno())
                if not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.getuid():
                    return None
                header = stream.read(64)
                if len(header) != 64 or header[:6] != b"\x7fELF\x02\x01" or header[8:11] != b"AI\x02" or header[18:20] != b"\x3e\x00":
                    return None
                result = subprocess.run([str(source), "--appimage-offset"], cwd=self.root, env=self.env,
                                        capture_output=True, text=True, timeout=10, check=True)
                value = result.stdout.strip()
                if len(value) > 8 or not value.isascii() or not value.isdigit():
                    return None
                offset = int(value)
                if not 64 <= offset <= MAX_APPIMAGE_RUNTIME or offset + 4 > metadata.st_size:
                    return None
                stream.seek(offset)
                if stream.read(4) != b"hsqs":
                    return None
                stream.seek(0)
                runtime = stream.read(offset)
                final = os.fstat(stream.fileno())
                unchanged = all(getattr(final, key) == getattr(metadata, key) for key in ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns"))
                if len(runtime) != offset or runtime[:64] != header or not unchanged:
                    return None
            digest = hashlib.sha256(runtime).hexdigest()
            target = self.artifacts / f"appimage-runtime-{digest}.bin"
            if target.is_symlink():
                return None
            if target.exists():
                fd = os.open(target, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
                with os.fdopen(fd, "rb") as stream:
                    meta = os.fstat(stream.fileno())
                    if not stat.S_ISREG(meta.st_mode) or meta.st_size != len(runtime) or stream.read(MAX_APPIMAGE_RUNTIME + 1) != runtime:
                        return None
                return target
            temp = target.with_name(f".{target.name}.{uuid.uuid4().hex}.tmp")
            with temp.open("xb") as stream:
                stream.write(runtime)
                stream.flush()
                os.fsync(stream.fileno())
            os.replace(temp, target)
            return target
        except (OSError, ValueError, subprocess.SubprocessError):
            # First builds and unsupported old images retain the packager's
            # normal behavior. Never change the retained executable itself.
            return None
        finally:
            if temp is not None:
                temp.unlink(missing_ok=True)

    def build(self, verbose=False):
        with self.build_lock():
            aliases = {p.name: p.resolve() for p in self.bundle_images() if p.exists()}
            old_previous = self.previous.resolve() if self.previous.exists() else None
            published = None
            try:
                prior = self.image()
            except CommandError:
                prior = None
            try:
                # Move every regular package away before Tauri clears its bundle directory.
                for path in list(self.bundle_images()):
                    if path.is_file() and not path.is_symlink():
                        old = path.resolve()
                        saved = self.archive(path)
                        aliases = {name: saved if target == old else target for name, target in aliases.items()}
                        if prior == old:
                            prior = saved
                        self.restore_aliases(aliases)
                if prior:
                    self.link(self.current, prior)
            except BaseException:
                self.restore_aliases(aliases)
                if prior:
                    self.link(self.current, prior)
                raise
            try:
                # A packager may write through an existing output symlink rather
                # than unlink it. Never expose an archived backing inode there.
                for path in self.bundle_images():
                    if path.is_symlink():
                        path.unlink()
                command = ["npm", "run", "tauri:build", "--"]
                if verbose:
                    command.append("--verbose")
                runtime = self.appimage_runtime(prior) if prior and "LDAI_RUNTIME_FILE" not in self.env else None
                if runtime:
                    print(f"Runtime AppImage из предыдущей сборки: {runtime}", flush=True)
                    self.command([*command, "--", "--locked"], cwd=self.desktop, env=dict(self.env, LDAI_RUNTIME_FILE=str(runtime)))
                else:
                    self.command([*command, "--", "--locked"], cwd=self.desktop)
                version = json.loads((self.desktop / "package.json").read_text())["version"]
                built = self.bundle / f"Personal Tracking System_{version}_amd64.AppImage"
                if built.is_symlink() or not built.is_file() or built.stat().st_size == 0 or not os.access(built, os.X_OK):
                    raise CommandError("Сборщик не создал новый исполняемый AppImage")
                published = self.archive(built)
                if prior:
                    self.link(self.previous, prior)
                self.link(self.current, published)
                for name in set(aliases) | {built.name}:
                    self.link(self.bundle / name, published)
                self.write_text(self.current.with_suffix(".AppImage.sha256"), f"{self.digest(published)}  current.AppImage\n")
                print(f"Сборка готова: {self.current}\nЗапуск: ./run.sh; обновить открытое окно: ./restart.sh")
            except BaseException:
                # Do not let incomplete output become a fallback runnable release.
                for path in self.bundle_images():
                    if path.is_file() and not path.is_symlink():
                        failed = self.artifacts / "failed"
                        failed.mkdir(parents=True, exist_ok=True)
                        path.rename(failed / f"{uuid.uuid4().hex}_{path.name}")
                    elif path.is_symlink() and path.name not in aliases:
                        path.unlink()
                if published and published.exists():
                    failed = self.artifacts / "failed"
                    failed.mkdir(parents=True, exist_ok=True)
                    published.rename(failed / published.name)
                if prior:
                    self.link(self.current, prior)
                elif self.current.is_symlink():
                    self.current.unlink()
                    self.current.with_suffix(".AppImage.sha256").unlink(missing_ok=True)
                if old_previous:
                    self.link(self.previous, old_previous)
                elif self.previous.is_symlink():
                    self.previous.unlink()
                for name, target in aliases.items():
                    self.link(self.bundle / name, target)
                if prior:
                    try:
                        self.write_text(self.current.with_suffix(".AppImage.sha256"), f"{self.digest(prior)}  current.AppImage\n")
                    except OSError:
                        # Restoring launch paths matters more than optional metadata.
                        self.current.with_suffix(".AppImage.sha256").unlink(missing_ok=True)
                raise

    def process(self, pid, proc=Path("/proc")):
        path = proc / str(pid)
        try:
            if path.stat().st_uid != os.getuid():
                return None
            argv = (path / "cmdline").read_bytes().split(b"\0")
            argv = [os.fsdecode(arg) for arg in argv if arg]
            executable = os.readlink(path / "exe").removesuffix(" (deleted)")
            if not argv or Path(argv[0]).name not in BINARY_NAMES or Path(executable).name not in BINARY_NAMES:
                return None
            env = dict(os.fsdecode(value).split("=", 1) for value in (path / "environ").read_bytes().split(b"\0") if b"=" in value)
            app = env.get("APPIMAGE", "")
            from_repo = Path(executable).is_relative_to(self.root)
            from_image = bool(app) and Path(app).is_absolute() and Path(app).resolve().is_relative_to(self.root) and app.endswith(".AppImage") and "/.mount_" in executable
            if not (from_repo or from_image):
                return None
            args = argv[1:]
            if args[:1] in (["--pts-cli"], ["--ltt-cli"]):
                args = args[1:]
            if not args and Path(argv[0]).name in {"pts-desktop", "ltt-desktop"}:
                kind, data = "gui", self.data_dir(environ=env)
            elif len(args) == 3 and args[0] == "service" and args[1] == "--data-dir" and Path(args[2]).is_absolute():
                kind, data = "service", Path(args[2]).resolve()
            else:
                return None
            fields = (path / "stat").read_text().rsplit(")", 1)[1].split()
            if fields[0] == "Z":
                return None
            started = fields[19]
            return Process(int(pid), started, kind, data, executable)
        except (OSError, ValueError, IndexError, CommandError):
            return None

    def processes(self, data):
        return [p for item in Path("/proc").iterdir() if item.name.isdigit() and (p := self.process(item.name)) and p.data == data]

    def mcp_processes(self, proc=Path("/proc")):
        """Inventory only: never start/stop a bridge or read its credentials."""
        result = []
        for path in sorted(proc.iterdir()):
            if not path.name.isdigit():
                continue
            try:
                if path.stat().st_uid != os.getuid():
                    continue
                argv = [os.fsdecode(arg) for arg in (path / "cmdline").read_bytes().split(b"\0") if arg]
                executable = os.readlink(path / "exe")
                binary = executable.removesuffix(" (deleted)")
                if not argv or Path(argv[0]).name not in BINARY_NAMES or Path(binary).name not in BINARY_NAMES:
                    continue
                args = argv[1:]
                if args[:1] in (["--pts-cli"], ["--ltt-cli"]):
                    args = args[1:]
                if not args or args[0] != "mcp":
                    continue
                options = args[1:]
                if len(options) % 2 or any(key not in {"--profile", "--data-dir"} for key in options[::2]):
                    continue
                options = dict(zip(options[::2], options[1::2]))
                if "--profile" not in options:
                    continue
                app = next((os.fsdecode(item[len(b"APPIMAGE="):]) for item in (path / "environ").read_bytes().split(b"\0") if item.startswith(b"APPIMAGE=")), None)
                from_image = app and Path(app).is_absolute() and Path(app).resolve().is_relative_to(self.root) and app.endswith(".AppImage") and "/.mount_" in binary
                if not (Path(binary).is_relative_to(self.root) or from_image):
                    continue
                fields = (path / "stat").read_text().rsplit(")", 1)[1].split()
                if fields[0] == "Z":
                    continue
                started = fields[19]
                version = None
                # Pin the running executable inode, not an AppImage alias that a build
                # may already have repointed. --version exits before any service code.
                try:
                    fd = os.open(path / "exe", os.O_RDONLY)
                except OSError:
                    fd = None
                if fd is not None:
                    try:
                        if os.readlink(f"/proc/self/fd/{fd}") != executable:
                            continue
                        try:
                            response = subprocess.run([f"/proc/self/fd/{fd}", "--ltt-cli" if Path(binary).name.startswith("ltt") else "--pts-cli", "--version"], pass_fds=(fd,), capture_output=True, text=True, timeout=3, cwd=self.root)
                            if response.returncode == 0 and re.fullmatch(r"(?:pts|ltt) [0-9]+\.[0-9]+\.[0-9]+(?:[-+][\w.-]+)?\n?", response.stdout):
                                version = response.stdout.strip().split(" ", 1)[1]
                        except (OSError, subprocess.SubprocessError):
                            pass
                    finally:
                        os.close(fd)
                if (path / "stat").read_text().rsplit(")", 1)[1].split()[19] != started or os.readlink(path / "exe") != executable:
                    continue
                result.append({"pid": int(path.name), "executable": executable, "appimage": app, "data_dir": options.get("--data-dir"), "version": version})
            except (OSError, ValueError, IndexError):
                continue  # Exited or inaccessible processes must not break status.
        return result

    def terminate_gui(self, process):
        if not hasattr(os, "pidfd_open") or not hasattr(signal, "pidfd_send_signal"):
            raise CommandError("Для безопасной остановки GUI нужны Linux pidfd и Python 3.9+")
        try:
            fd = os.pidfd_open(process.pid)
        except ProcessLookupError:
            return
        try:
            if self.process(process.pid) != process:
                raise CommandError("Процесс изменился; остановка отменена")
            signal.pidfd_send_signal(fd, signal.SIGTERM)
        finally:
            os.close(fd)

    def cli(self, image, data, command):
        return subprocess.run([str(image), self.cli_marker(image), command, "--data-dir", str(data)], cwd=self.root, env=self.env, capture_output=True, text=True, timeout=15)

    def service(self, data):
        errors = []
        # A development service can be newer than the last packaged release.
        candidates = [*self.image_candidates()]
        candidates.extend(path for path in [self.root / "target/debug/pts", self.root / "target/debug/pts-desktop", self.root / "target/debug/ltt", self.root / "target/debug/ltt-desktop"] if path.is_file() and os.access(path, os.X_OK))
        for image in candidates:
            response = self.cli(image, data, "status")
            if response.returncode == 0:
                info = json.loads(response.stdout)
                if Path(info["data_dir"]).resolve() != data:
                    raise CommandError("Ответ службы относится к другой папке")
                return image, info
            errors.append(response.stderr.strip())
            if not any(p.kind == "service" for p in self.processes(data)):
                break
        return None, errors[-1] if errors else "Сборка не найдена"

    @contextmanager
    def runtime_lock(self, data):
        data.mkdir(parents=True, mode=0o700, exist_ok=True)
        metadata = data.stat()
        if metadata.st_uid != os.getuid() or stat.S_IMODE(metadata.st_mode) & 0o077:
            raise CommandError(f"Папка данных должна принадлежать вам и иметь права 0700: {data}")
        fd = os.open(data / ".launcher.lock", os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
        try:
            meta = os.fstat(fd)
            if not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.getuid() or stat.S_IMODE(meta.st_mode) & 0o077:
                raise CommandError("Небезопасный файл блокировки запуска")
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            yield
        except BlockingIOError:
            raise CommandError("Другой запуск/перезапуск ещё выполняется") from None
        finally:
            os.close(fd)

    def run(self, data):
        image = self.image()
        guis = [p for p in self.processes(data) if p.kind == "gui"]
        if guis:
            compatible, reason = self.service(data)
            if not compatible:
                raise CommandError(f"Окно уже открыто, но служба не отвечает: {reason}. Используйте ./restart.sh")
            print(f"Окно уже запущено (PID {guis[0].pid}). Для обновления используйте ./restart.sh\nДанные: {data}")
            return
        service_image, _ = self.service(data)
        if service_image and self.cli(image, data, "status").returncode:
            raise CommandError("Работает служба другой версии. Выполните ./restart.sh")
        log_path = data / "gui.log"
        fd = os.open(log_path, os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
        try:
            meta = os.fstat(fd)
            if not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.getuid() or stat.S_IMODE(meta.st_mode) & 0o077:
                raise CommandError(f"Небезопасный файл лога: {log_path}")
            env = dict(self.env, PTS_DATA_DIR=str(data), LTT_DATA_DIR=str(data))
            gui = subprocess.Popen([str(image)], cwd=self.root, env=env, stdin=subprocess.DEVNULL, stdout=fd, stderr=fd, start_new_session=True)
        finally:
            os.close(fd)
        try:
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                if gui.poll() is not None:
                    raise CommandError(f"Окно завершилось при запуске. Лог: {log_path}")
                response = self.cli(image, data, "status")
                if response.returncode == 0:
                    time.sleep(0.5)
                    if gui.poll() is None:
                        print(f"Запущено: PID {gui.pid}\nСборка: {image}\nДанные: {data}\nЛог: {log_path}")
                        return
                time.sleep(0.2)
            raise CommandError(f"Служба не ответила после запуска. Лог: {log_path}")
        except BaseException:
            if gui.poll() is None:
                gui.terminate()  # Only the child created by this invocation.
            raise

    def open_from_terminal(self, cwd, init):
        data = self.data_dir()
        ticket = str(uuid.uuid4())
        pending = False
        connected = False
        image = None

        def request(action, *args, timeout=15):
            return subprocess.run(
                [str(image), self.cli_marker(image), action, "--data-dir", str(data),
                 "--id", ticket, *args],
                cwd=self.root, env=self.env, capture_output=True, text=True, timeout=timeout,
            )

        try:
            with self.runtime_lock(data):
                image = self.image()
                args = ["--cwd", str(cwd), *(["--init"] if init else [])]
                queued = request("desktop-open", *args)
                if queued.returncode:
                    detail = queued.stderr.strip()
                    if "unrecognized subcommand" in detail or "METHOD_NOT_FOUND" in detail:
                        raise CommandError("Сборка или локальная служба устарела. Выполните build.sh и restart.sh.")
                    raise CommandError(detail)
                pending = True
                connected = json.loads(queued.stdout)["connected"]
                self.run(data)
            result = request("desktop-open-wait", timeout=33)
            if result.returncode:
                raise CommandError(result.stderr.strip())
            pending = False
            print("Проект открыт.")
        except (CommandError, OSError, subprocess.SubprocessError) as error:
            if connected:
                raise CommandError(f"{error}\nПапка подключена. Для открытия повторите pts.") from error
            raise
        except KeyboardInterrupt:
            if connected:
                print("Папка подключена. Для открытия повторите pts.", file=sys.stderr)
            raise
        finally:
            if pending:
                try:
                    request("desktop-open-cancel", timeout=3)
                except (OSError, subprocess.SubprocessError):
                    pass

    def stop(self, data):
        processes = self.processes(data)
        image, info = self.service(data)
        if any(p.kind == "service" for p in processes) and not image:
            raise CommandError(f"Не удалось найти совместимый CLI для остановки службы: {info}")
        if image and not any(p.kind == "service" and p.pid == info["service_pid"] for p in processes):
            raise CommandError("Не подтверждена принадлежность процесса службы этому проекту; остановка отменена")
        for process in processes:
            if process.kind == "gui":
                self.terminate_gui(process)
        deadline = time.monotonic() + 5
        while any(p.kind == "gui" for p in self.processes(data)) and time.monotonic() < deadline:
            time.sleep(0.1)
        if any(p.kind == "gui" for p in self.processes(data)):
            raise CommandError("Окно не завершилось; принудительное завершение не выполнялось")
        if image:
            response = self.cli(image, data, "stop")
            if response.returncode:
                raise CommandError(response.stderr.strip())
            deadline = time.monotonic() + 10
            while any(p.kind == "service" for p in self.processes(data)) and time.monotonic() < deadline:
                time.sleep(0.1)
            if any(p.kind == "service" for p in self.processes(data)):
                raise CommandError("Служба ещё завершает работу; повторите позже")
        print(f"Окно и служба остановлены. Данные сохранены: {data}")

    def status(self, data, mcp=False):
        image, info = self.service(data)
        if not image and not mcp:
            raise CommandError(f"Служба не отвечает: {info}")
        try:
            available_appimage = str(self.image())
        except CommandError:
            available_appimage = None
        report = {"available_appimage": available_appimage, **(info if image else {"service_error": info})}
        if mcp:
            report["mcp_processes"] = self.mcp_processes()
        print(json.dumps(report, ensure_ascii=False, indent=2))

    def check(self, quick=False):
        commands = [
            (self.root, [sys.executable, "tests/python/run.py", "--unittest", "scripts", "-p", "test_manage.py"]),
            (self.desktop, ["npm", "run", "check"]),
            (self.desktop, ["cargo", "fmt", "--all", "--", "--check"]),
            (self.root, [sys.executable, "scripts/generate_contracts.py", "--check"]),
        ]
        if not quick:
            commands += [
                (self.desktop, ["npm", "run", "test:ui"]),
                (self.desktop, ["cargo", "test", "--workspace", "--locked", "--offline"]),
                (self.desktop, ["cargo", "clippy", "--workspace", "--all-targets", "--locked", "--offline", "--", "-D", "warnings"]),
            ]
        for cwd, command in commands:
            self.command(command, cwd=cwd)

    def dev(self):
        data = self.data_dir(dev=True)
        print(f"Режим разработки. Отдельные данные: {data}\nCtrl+C завершает запуск разработки.", flush=True)
        self.command(["npm", "run", "tauri:dev"], cwd=self.desktop, env=dict(self.env, PTS_DATA_DIR=str(data), LTT_DATA_DIR=str(data)))


def main(argv=None):
    argv = list(sys.argv[1:] if argv is None else argv)
    if argv[:1] == ["terminal"]:
        manager = Manager()
        args = argv[1:]
        try:
            if not args or args == ["--init"]:
                manager.open_from_terminal(Path.cwd(), bool(args))
                return 0
            image = manager.image()
            os.execve(image, [str(image), manager.cli_marker(image), *args], manager.env)
            return 0
        except (CommandError, OSError, ValueError, subprocess.SubprocessError) as error:
            print(f"Ошибка: {error}", file=sys.stderr)
            return 1
        except KeyboardInterrupt:
            return 130
    parser = argparse.ArgumentParser(description="Управление Personal Tracking System из папки проекта. Зависимости не устанавливаются автоматически.")
    sub = parser.add_subparsers(dest="action", required=True)
    descriptions = {"run": "Открыть готовую сборку", "restart": "Закрыть окно и службу выбранного хранилища, затем открыть актуальную сборку", "stop": "Остановить окно и службу выбранного хранилища", "status": "Показать состояние службы", "build": "Собрать AppImage и сохранить предыдущую сборку", "check": "Выполнить проверки без изменения пользовательских задач", "dev": "Запустить разработку с отдельными данными pts-dev"}
    for action, description in descriptions.items():
        child = sub.add_parser(action, help=description, description=description)
        if action in {"run", "restart", "stop", "status"}:
            child.add_argument("--data-dir", metavar="ABS", help="Абсолютная папка данных; переопределяет PTS_DATA_DIR")
        if action == "build":
            child.add_argument("--verbose", action="store_true", help="Подробный вывод сборки и упаковки Tauri")
        if action == "check":
            child.add_argument("--quick", action="store_true", help="Только тесты скриптов, TypeScript, форматирование и контракты")
        if action == "status":
            child.add_argument("--mcp", action="store_true", help="Также показать процессы MCP и версии их загруженных бинарников без перезапуска")
    args = parser.parse_args(argv)
    manager = Manager()
    try:
        if getattr(args, "data_dir", None) is not None:
            manager.env["PTS_DATA_DIR"] = args.data_dir
            manager.data_dir()  # Validate before any process or filesystem action.
        if args.action == "build":
            manager.build(verbose=args.verbose)
        elif args.action == "check":
            manager.check(args.quick)
        elif args.action == "dev":
            manager.dev()
        elif args.action == "status":
            manager.status(manager.data_dir(), mcp=args.mcp)
        else:
            data = manager.data_dir()
            with manager.runtime_lock(data):
                if args.action in {"stop", "restart"}:
                    manager.stop(data)
                if args.action in {"run", "restart"}:
                    manager.run(data)
        return 0
    except (CommandError, OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Ошибка: {error}", file=sys.stderr)
        return error.returncode if isinstance(error, subprocess.CalledProcessError) else 1
    except KeyboardInterrupt:
        print("Операция прервана", file=sys.stderr)
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
