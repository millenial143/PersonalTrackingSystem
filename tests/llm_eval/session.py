#!/usr/bin/env python3
"""Supervise a local Ollama process and restore the GPU services afterward."""

import argparse
from dataclasses import dataclass
from datetime import datetime, timezone
import fcntl
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import stat
import subprocess
import sys
import time
from urllib.request import build_opener, ProxyHandler, Request
from uuid import uuid4


SERVICES = ("pts-whisper-whisper-1", "pts-llm-api-1")
OLLAMA_ENV = {
    "OLLAMA_MAX_LOADED_MODELS": "1",
    "OLLAMA_NUM_PARALLEL": "1",
    "OLLAMA_KEEP_ALIVE": "1m",
    "OLLAMA_CONTEXT_LENGTH": "16384",
    "OLLAMA_FLASH_ATTENTION": "1",
    "OLLAMA_KV_CACHE_TYPE": "q8_0",
    "OLLAMA_NO_CLOUD": "1",
    "OLLAMA_NOPRUNE": "1",
}
BROWSER_LIMITS = (
    "CPUQuota=200%", "Nice=10", "IOSchedulingClass=idle", "MemoryHigh=7G",
    "MemoryMax=9G", "MemorySwapMax=512M", "OOMPolicy=kill",
    "KillMode=control-group", "TimeoutStopSec=8s",
)
BROWSER_BACKEND_FIT_TARGET_MIB = 3072
GPU_FREE_FLOOR_MIB = 2048
FIREFOX_SERVICE = re.compile(r"app-[A-Za-z0-9._@-]*firefox[A-Za-z0-9._@-]*\.service")
FIREFOX_NAMES = {"firefox", "firefox-bin", "firefox-esr"}
PROC_ROOT = Path("/proc")
CGROUP_ROOT = Path("/sys/fs/cgroup")
CGROUP_PROBE = """
import os
from pathlib import Path
import subprocess

cgroup = next(line[3:] for line in Path("/proc/self/cgroup").read_text().splitlines()
              if line.startswith("0::"))
root = Path("/sys/fs/cgroup") / cgroup.lstrip("/")
def read(name):
    return (root / name).read_text().split()

quota, period = map(int, read("cpu.max"))
io_priority = subprocess.check_output(
    ("ionice", "-p", str(os.getpid())), text=True, timeout=2,
).strip().split(":", 1)[0]
if not (
    quota == 2 * period and os.getpriority(os.PRIO_PROCESS, 0) == 10
    and io_priority == "idle"
    and int(read("memory.high")[0]) == 7 * 1024**3
    and int(read("memory.max")[0]) == 9 * 1024**3
    and int(read("memory.swap.max")[0]) == 512 * 1024**2
):
    raise SystemExit(1)
"""


def now():
    return datetime.now(timezone.utc)


def save(path, state):
    temporary = path.with_suffix(".tmp")
    with temporary.open("w") as stream:
        json.dump(state, stream, indent=2)
        stream.write("\n")
        stream.flush()
        os.fsync(stream.fileno())
    temporary.replace(path)
    directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def docker(*args, timeout=10):
    result = subprocess.run(
        ("docker", *args), capture_output=True, text=True, timeout=timeout,
    )
    if result.returncode:
        # Docker diagnostics can include host paths or container configuration.
        raise RuntimeError(f"docker {args[0]} exited {result.returncode}")
    return result.stdout


def inspect(*containers, timeout=10):
    fields = "{{.Id}}\t{{.Name}}\t{{json .State}}"
    rows = docker("inspect", "--type", "container", "--format", fields, *containers, timeout=timeout)
    result = {}
    for row in rows.splitlines():
        identifier, name, raw_state = row.split("\t", 2)
        state = json.loads(raw_state)
        result[name.removeprefix("/")] = {
            "id": identifier,
            "running": state["Running"],
            "health": (state.get("Health") or {}).get("Status"),
        }
    return result


def systemd(*args, timeout=15):
    return subprocess.run(
        args, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout,
    )


def transient(unit):
    return (
        "systemd-run", "--user", "--no-ask-password", "--quiet", "--collect",
        "--service-type=exec", "--expand-environment=no", f"--unit={unit}",
        *(f"--property={limit}" for limit in BROWSER_LIMITS),
    )


def stop_unit(unit):
    command = ("systemctl", "--user", "--no-ask-password")
    if systemd(*command, "stop", unit).returncode:
        state = systemd(*command, "show", "--property=LoadState", "--value", unit)
        if state.stdout.strip() != "not-found":
            raise RuntimeError("could not stop dedicated Ollama user service")


def read_full_avg10(path):
    full, = [fields[1:] for fields in map(str.split, path.read_text().splitlines())
             if fields[:1] == ["full"]]
    value, = [value for key, _, value in (field.partition("=") for field in full) if key == "avg10"]
    pressure = float(value)
    if not 0 <= pressure <= 100:
        raise ValueError("full avg10 outside 0–100 percent")
    return pressure


def firefox_start_ticks(process, uid, membership):
    if (process.stat().st_uid != uid
            or (process / "comm").read_text().strip() not in FIREFOX_NAMES
            or f"0::{membership}" not in (process / "cgroup").read_text().splitlines()):
        raise RuntimeError("Firefox MainPID does not belong to the watched user cgroup")
    # The comm field in /proc/PID/stat can contain spaces and closing parentheses.
    header, _, tail = (process / "stat").read_text().rpartition(") ")
    fields = tail.split()
    if not header.startswith(f"{process.name} (") or len(fields) <= 19 or fields[0] not in {
        "R", "S", "D", "T", "t", "I", "P", "W",
    }:
        raise RuntimeError("Firefox MainPID is not live")
    return int(fields[19])


def cgroup_identity(directory):
    info = directory.stat()
    if not stat.S_ISDIR(info.st_mode):
        raise RuntimeError("Firefox cgroup is not a directory")
    return info.st_dev, info.st_ino


@dataclass(frozen=True)
class FirefoxWatch:
    process: Path
    uid: int
    membership: str
    directory: Path
    start_ticks: int
    directory_identity: tuple[int, int]

    @classmethod
    def discover(cls):
        command = ("systemctl", "--user", "--no-ask-password")
        listed = systemd(
            *command, "list-units", "--type=service", "--state=running", "--plain",
            "--no-legend", "--no-pager", "app-*firefox*.service", timeout=3,
        )
        units = [fields[0] for fields in map(str.split, listed.stdout.splitlines())
                 if fields and FIREFOX_SERVICE.fullmatch(fields[0])]
        if listed.returncode or len(units) != 1:
            raise RuntimeError("browser-friendly mode requires one running Firefox application service")
        unit, = units
        shown = systemd(*command, "show", "--property=MainPID,ControlGroup", "--", unit, timeout=3)
        properties = dict(line.split("=", 1) for line in shown.stdout.splitlines() if "=" in line)
        pid, membership = properties.get("MainPID", ""), properties.get("ControlGroup", "")
        uid = os.getuid()
        parts = membership.split("/")
        prefix = ["", "user.slice", f"user-{uid}.slice", f"user@{uid}.service"]
        if (shown.returncode or not pid.isascii() or not pid.isdecimal() or int(pid) <= 0
                or parts[:4] != prefix or parts[-1] != unit or any(
                    part in {"", ".", ".."} for part in parts[4:]
                )):
            raise RuntimeError("Firefox service has no valid MainPID or dedicated user cgroup")
        directory = CGROUP_ROOT.joinpath(*parts[1:])
        if directory.resolve(strict=True) != directory:
            raise RuntimeError("Firefox cgroup path is not canonical")
        process = PROC_ROOT / pid
        watch = cls(process, uid, membership, directory, firefox_start_ticks(process, uid, membership),
                    cgroup_identity(directory))
        watch.full_avg10()
        return watch

    def verify_identity(self):
        if (firefox_start_ticks(self.process, self.uid, self.membership) != self.start_ticks
                or cgroup_identity(self.directory) != self.directory_identity):
            raise RuntimeError("watched Firefox process or cgroup was replaced")

    def full_avg10(self):
        try:
            self.verify_identity()
            pressure = read_full_avg10(self.directory / "memory.pressure")
            self.verify_identity()
        except (OSError, ValueError) as error:
            raise RuntimeError("watched Firefox cgroup telemetry is unavailable or invalid") from error
        return pressure


def firefox_present():
    uid, own_pid = os.getuid(), str(os.getpid())
    own_pid_visible = False
    for process in PROC_ROOT.iterdir():
        if not process.name.isascii() or not process.name.isdecimal():
            continue
        try:
            if process.stat().st_uid != uid:
                continue
            comm = (process / "comm").read_text(errors="surrogateescape")
        except FileNotFoundError:
            try:
                process.stat()
            except FileNotFoundError:
                continue
            raise
        if not comm.strip() or not comm.endswith("\n"):
            raise RuntimeError("incomplete process metadata while checking Firefox presence")
        own_pid_visible |= process.name == own_pid
        if "firefox" in comm.casefold():
            return True
    if not own_pid_visible:
        raise RuntimeError("could not verify current-user process visibility")
    units = systemd(
        "systemctl", "--user", "--no-ask-password", "list-units", "--type=service,scope",
        "--state=active,activating,reloading,deactivating", "--plain", "--no-legend", "--no-pager",
        timeout=3,
    )
    rows = [line.split() for line in units.stdout.splitlines() if line.strip()]
    if units.returncode or any(len(row) < 4 or not row[0].endswith((".service", ".scope")) for row in rows):
        raise RuntimeError("Firefox user unit discovery is unavailable or invalid")
    return any("firefox" in row[0].casefold() for row in rows)


def resource_sample():
    available = next(
        int(line.split()[1]) for line in (PROC_ROOT / "meminfo").read_text().splitlines()
        if line.startswith("MemAvailable:")
    )
    global_pressure = read_full_avg10(PROC_ROOT / "pressure" / "memory")
    gpu = subprocess.run(
        ("nvidia-smi", "--query-gpu=memory.free", "--format=csv,noheader,nounits"),
        capture_output=True, text=True, timeout=3, check=True,
    )
    return {
        "mem_available_kib": available, "global_memory_full_avg10": global_pressure,
        "gpu_free_mib": min(map(int, gpu.stdout.splitlines())),
    }


class Session:
    def __init__(self, out, deadline, host, models_dir, browser_friendly=False, *,
                 backend_fit_target_mib=None, require_firefox_absent=False):
        if require_firefox_absent and not browser_friendly:
            raise ValueError("--require-firefox-absent requires --browser-friendly")
        if backend_fit_target_mib is not None and not browser_friendly:
            raise ValueError("--backend-fit-target-mib requires --browser-friendly")
        if backend_fit_target_mib is None:
            backend_fit_target_mib = BROWSER_BACKEND_FIT_TARGET_MIB
        if not isinstance(backend_fit_target_mib, int) or backend_fit_target_mib < GPU_FREE_FLOOR_MIB:
            raise ValueError(f"--backend-fit-target-mib must be an integer of at least {GPU_FREE_FLOOR_MIB}")
        self.backend_fit_target_mib = backend_fit_target_mib
        self.require_firefox_absent = require_firefox_absent
        self.out = out
        self.deadline = deadline
        self.host = host
        self.models_dir = models_dir
        self.path = out / "session.json"
        self.process = None
        self.unit = None
        self.unit_started = False
        self.ollama_executable = None
        self.browser_watch = None
        self.next_resource_check = 0
        self.pressure_started = None
        self.stop_requested = False
        self.opener = build_opener(ProxyHandler({}))
        self.state = {
            "deadline": deadline.isoformat(), "host": host, "ready": False,
            "restored": False, "errors": [],
        }
        if browser_friendly:
            fingerprint = sha256(os.fsencode(out.resolve())).hexdigest()[:10]
            self.unit = f"pts-llm-eval-{fingerprint}-{os.getpid()}-{uuid4().hex[:8]}.service"
            self.state.update(
                unit=self.unit, browser_friendly=True, prompt_cache_mib=0,
                backend_fit_target_mib=self.backend_fit_target_mib,
            )

    def browser_stop_reason(self):
        if not self.require_firefox_absent:
            return None
        try:
            if not firefox_present():
                return None
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            self.record_error("Firefox presence", error)
            self.state.update(ready=False, browser_state="unknown", reason="resource_monitor_error")
        else:
            self.state.update(ready=False, browser_state="present", reason="browser_appeared")
        save(self.path, self.state)
        return self.state["reason"]

    def stop_reason(self, monitor=False):
        if self.stop_requested:
            return "signal"
        if now() >= self.deadline:
            return "deadline"
        if (self.out / "STOP").exists():
            return "STOP"
        if monitor and self.unit and (sample_at := time.monotonic()) >= self.next_resource_check:
            self.next_resource_check = sample_at + 5
            try:
                sample = resource_sample()
                pressure = None if self.require_firefox_absent else self.browser_watch.full_avg10()
            except (OSError, ValueError, RuntimeError, StopIteration, subprocess.SubprocessError) as error:
                self.record_error("resource monitor", error)
                return "resource_monitor_error"
            if reason := self.browser_stop_reason():
                return reason
            sample["browser_memory_full_avg10"] = pressure
            sampled_at = now().isoformat()
            if pressure is not None and pressure > 1:
                if self.pressure_started is None:
                    self.pressure_started = sample_at
                    self.state["pressure_since"] = sampled_at
                pressure_seconds = sample_at - self.pressure_started
            else:
                self.pressure_started = None
                self.state["pressure_since"] = None
                pressure_seconds = 0
            self.state.update(
                resource_sample=sample, resource_sampled_at=sampled_at,
                pressure_seconds=pressure_seconds,
            )
            save(self.path, self.state)
            if (
                sample["mem_available_kib"] < 3 * 1024**2
                or pressure_seconds >= 30
                or sample["gpu_free_mib"] < GPU_FREE_FLOOR_MIB
            ):
                return "resource_pressure"
        return None

    def request(self, path, body=None):
        data = None if body is None else json.dumps(body).encode()
        request = Request(f"http://{self.host}/api/{path}", data=data,
                          headers={"Content-Type": "application/json"})
        with self.opener.open(request, timeout=3) as response:
            return json.load(response)

    def serve(self):
        env = OLLAMA_ENV | {
            "OLLAMA_HOST": self.host, "OLLAMA_MODELS": str(self.models_dir),
        }
        if self.unit:
            env["OLLAMA_GPU_OVERHEAD"] = "3221225472"
            env["LLAMA_ARG_CACHE_RAM"] = "0"
            env["LLAMA_ARG_FIT_TARGET"] = str(self.backend_fit_target_mib)
            log = self.out.resolve() / "ollama.log"
            runtime = max(1, int((self.deadline - now()).total_seconds()))
            self.unit_started = True
            result = systemd(
                *transient(self.unit),
                f"--property=RuntimeMaxSec={runtime}s",
                f"--property=StandardOutput=append:{log}", "--property=StandardError=inherit",
                *(f"--setenv={key}={value}" for key, value in env.items()),
                "--", self.ollama_executable, "serve",
            )
            if result.returncode:
                raise RuntimeError("failed to start dedicated Ollama user service")
            return
        with (self.out / "ollama.log").open("w") as log:
            self.process = subprocess.Popen(
                ("ollama", "serve"), env=os.environ | env, stdin=subprocess.DEVNULL,
                stdout=log, stderr=subprocess.STDOUT, start_new_session=True,
            )

    def preflight(self):
        executable = shutil.which("ollama")
        if executable is None:
            raise RuntimeError("ollama executable is unavailable")
        self.ollama_executable = str(Path(executable).resolve())
        probe = self.unit.removesuffix(".service") + "-probe.service"
        try:
            result = systemd(
                *transient(probe), "--pipe", "--wait", "--property=RuntimeMaxSec=10s",
                "--", sys.executable, "-c", CGROUP_PROBE,
            )
        except subprocess.TimeoutExpired:
            stop_unit(probe)
            raise RuntimeError("systemd user resource preflight timed out") from None
        if result.returncode:
            raise RuntimeError("systemd user resource limits could not be verified")
        if self.require_firefox_absent:
            try:
                present = firefox_present()
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                raise RuntimeError("Firefox absence could not be verified") from error
            if present:
                raise RuntimeError("--require-firefox-absent requires Firefox to be closed")
            self.state.update(browser_state="absent", pressure_source=None)
            return
        try:
            self.browser_watch = FirefoxWatch.discover()
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            raise RuntimeError("Firefox cgroup telemetry is unavailable or invalid") from error
        self.state.update(browser_cgroup=self.browser_watch.membership,
                          pressure_source="browser_memory_full_avg10")

    def server_pid(self):
        if self.unit:
            result = systemd(
                "systemctl", "--user", "--no-ask-password", "show",
                "--property=MainPID", "--value", self.unit, timeout=5,
            )
            if not result.returncode and result.stdout.strip().isdigit():
                return int(result.stdout.strip()) or None
            return None
        return self.process.pid if self.process.poll() is None else None

    def supervise(self):
        startup_until = time.monotonic() + 60
        while not (reason := self.stop_reason(monitor=True)):
            pid = self.server_pid()
            if pid is None:
                detail = "dedicated Ollama user service exited" if self.unit else f"ollama serve exited {self.process.returncode}"
                raise RuntimeError(detail)
            if not self.state["ready"]:
                try:
                    version = self.request("version")["version"]
                except (OSError, ValueError, KeyError):
                    if time.monotonic() >= startup_until:
                        raise RuntimeError("Ollama startup timed out") from None
                else:
                    self.state.update(ready=True, server_pid=pid, version=version)
                    save(self.path, self.state)
            time.sleep(0.5)
        return reason

    def record_error(self, action, error):
        detail = str(error) if type(error) is RuntimeError else type(error).__name__
        self.state["errors"].append(f"{action}: {detail[:160]}")

    def stop_server(self):
        if self.process is None and not self.unit_started:
            return
        try:
            if self.state["ready"] and self.server_pid() is not None:
                for model in self.request("ps")["models"]:
                    self.request("generate", {"model": model["name"], "keep_alive": 0, "stream": False})
        except Exception as error:
            self.record_error("unload", error)
        finally:
            if self.unit_started:
                stop_unit(self.unit)
            else:
                self.stop_process()

    def stop_process(self):
        # The runner can outlive the server leader in the same process group.
        group = self.process.pid
        try:
            os.killpg(group, signal.SIGTERM)
            self.process.wait(timeout=8)
        except ProcessLookupError:
            self.process.wait(timeout=8)
        except subprocess.TimeoutExpired:
            pass
        try:
            os.killpg(group, signal.SIGKILL)
        except ProcessLookupError:
            pass
        self.process.wait(timeout=3)

    def restore(self):
        originals = self.state["original"]
        targets = {name: original for name, original in originals.items() if original["running"]}
        for name, original in targets.items():
            try:
                current = self.same_container(name, original)
                if not current["running"]:
                    docker("start", original["id"], timeout=20)
            except Exception as error:
                self.record_error(f"start {name}", error)
        until = time.monotonic() + 90
        statuses = {}
        while True:
            statuses.clear()
            for name, original in originals.items():
                try:
                    current = self.same_container(name, original, timeout=max(0.1, min(5, until - time.monotonic())))
                    statuses[name] = current
                except Exception:
                    statuses[name] = None
            restored = all(
                (current := statuses[name]) is not None
                and current["running"] == original["running"]
                and (original["health"] != "healthy" or current["health"] == "healthy")
                for name, original in originals.items()
            )
            if restored or time.monotonic() >= until:
                self.state.update(restored=restored, final=statuses, restored_at=now().isoformat())
                return
            time.sleep(0.5)

    @staticmethod
    def same_container(name, original, timeout=10):
        current = inspect(name, timeout=timeout).get(name)
        if current is None or current["id"] != original["id"]:
            raise RuntimeError(f"container identity changed for {name}")
        return current

    def run(self):
        if self.path.exists() or self.stop_reason():
            raise RuntimeError("session already exists or is no longer authorized to start")
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", int(self.host.split(":")[1])))
        if self.unit:
            self.preflight()
            if self.stop_reason():
                raise RuntimeError("session is no longer authorized to start")
        originals = inspect(*SERVICES)
        if originals.keys() != set(SERVICES):
            raise RuntimeError("Docker returned unexpected service identities")
        self.state.update(original=originals, started_at=now().isoformat())
        save(self.path, self.state)
        try:
            reason = None
            for name, original in originals.items():
                if self.stop_reason():
                    break
                if original["running"] and self.same_container(name, original)["running"]:
                    if reason := self.browser_stop_reason():
                        break
                    docker("stop", "--time", "60", original["id"], timeout=75)
            reason = reason or self.stop_reason(monitor=True)
            if reason is None:
                self.serve()
                reason = self.supervise()
            self.state["reason"] = reason
        except Exception as error:
            self.record_error("session", error)
            self.state["reason"] = "error"
        finally:
            try:
                self.stop_server()
            except Exception as error:
                self.record_error("stop Ollama", error)
            try:
                self.restore()
            finally:
                self.state["ready"] = False
                save(self.path, self.state)
        return 0 if self.state["restored"] and not self.state["errors"] else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--deadline", type=datetime.fromisoformat, required=True)
    parser.add_argument("--host", default="127.0.0.1:11435")
    parser.add_argument("--models-dir", type=Path, required=True)
    parser.add_argument("--browser-friendly", action="store_true", help="limit Ollama in a dedicated systemd user service")
    parser.add_argument("--require-firefox-absent", action="store_true", help="start only while Firefox is closed")
    parser.add_argument(
        "--backend-fit-target-mib", type=int,
        help=f"backend VRAM margin for --browser-friendly (default {BROWSER_BACKEND_FIT_TARGET_MIB})",
    )
    args = parser.parse_args()
    address, _, port = args.host.partition(":")
    if address != "127.0.0.1" or not port.isascii() or not port.isdecimal() or not 1 <= int(port) <= 65535:
        parser.error("--host must be 127.0.0.1 with a valid port")
    if args.deadline.utcoffset() is None:
        parser.error("--deadline must include a timezone")
    if not args.models_dir.is_dir():
        parser.error("--models-dir must be a directory")
    try:
        session = Session(
            args.out, args.deadline, args.host, args.models_dir.resolve(), args.browser_friendly,
            backend_fit_target_mib=args.backend_fit_target_mib, require_firefox_absent=args.require_firefox_absent,
        )
    except ValueError as error:
        parser.error(str(error))
    args.out.mkdir(parents=True, exist_ok=True)
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, lambda *_: setattr(session, "stop_requested", True))
    try:
        with (args.out / ".session.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return session.run()
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        session.record_error("startup", error)
        print(session.state["errors"][-1], file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
