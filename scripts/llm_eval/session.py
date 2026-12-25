#!/usr/bin/env python3
"""Supervise a local Ollama process and restore the GPU services afterward."""

import argparse
from datetime import datetime, timezone
import fcntl
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import time
from urllib.request import build_opener, ProxyHandler, Request


SERVICES = ("pts-whisper-whisper-1", "pts-llm-api-1")
OLLAMA_ENV = {
    "OLLAMA_MAX_LOADED_MODELS": "1",
    "OLLAMA_NUM_PARALLEL": "1",
    "OLLAMA_KEEP_ALIVE": "1m",
    "OLLAMA_CONTEXT_LENGTH": "16384",
    "OLLAMA_FLASH_ATTENTION": "1",
    "OLLAMA_KV_CACHE_TYPE": "q8_0",
    "OLLAMA_NO_CLOUD": "1",
}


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


class Session:
    def __init__(self, out, deadline, host, models_dir):
        self.out = out
        self.deadline = deadline
        self.host = host
        self.models_dir = models_dir
        self.path = out / "session.json"
        self.process = None
        self.stop_requested = False
        self.opener = build_opener(ProxyHandler({}))
        self.state = {
            "deadline": deadline.isoformat(), "host": host, "ready": False,
            "restored": False, "errors": [],
        }

    def stop_reason(self):
        if self.stop_requested:
            return "signal"
        if now() >= self.deadline:
            return "deadline"
        if (self.out / "STOP").exists():
            return "STOP"
        return None

    def request(self, path, body=None):
        data = None if body is None else json.dumps(body).encode()
        request = Request(f"http://{self.host}/api/{path}", data=data,
                          headers={"Content-Type": "application/json"})
        with self.opener.open(request, timeout=3) as response:
            return json.load(response)

    def serve(self):
        env = os.environ | OLLAMA_ENV | {
            "OLLAMA_HOST": self.host, "OLLAMA_MODELS": str(self.models_dir),
        }
        with (self.out / "ollama.log").open("w") as log:
            self.process = subprocess.Popen(
                ("ollama", "serve"), env=env, stdin=subprocess.DEVNULL,
                stdout=log, stderr=subprocess.STDOUT, start_new_session=True,
            )

    def supervise(self):
        startup_until = time.monotonic() + 60
        while not (reason := self.stop_reason()):
            if (code := self.process.poll()) is not None:
                raise RuntimeError(f"ollama serve exited {code}")
            if not self.state["ready"]:
                try:
                    version = self.request("version")["version"]
                except (OSError, ValueError, KeyError):
                    if time.monotonic() >= startup_until:
                        raise RuntimeError("Ollama startup timed out") from None
                else:
                    self.state.update(ready=True, server_pid=self.process.pid, version=version)
                    save(self.path, self.state)
            time.sleep(0.5)
        return reason

    def record_error(self, action, error):
        detail = str(error) if type(error) is RuntimeError else type(error).__name__
        self.state["errors"].append(f"{action}: {detail[:160]}")

    def stop_server(self):
        if self.process is None:
            return
        try:
            if self.state["ready"] and self.process.poll() is None:
                for model in self.request("ps")["models"]:
                    self.request("generate", {"model": model["name"], "keep_alive": 0, "stream": False})
        except Exception as error:
            self.record_error("unload", error)
        finally:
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
        originals = inspect(*SERVICES)
        if originals.keys() != set(SERVICES):
            raise RuntimeError("Docker returned unexpected service identities")
        self.state.update(original=originals, started_at=now().isoformat())
        save(self.path, self.state)
        try:
            for name, original in originals.items():
                if self.stop_reason():
                    break
                if original["running"] and self.same_container(name, original)["running"]:
                    docker("stop", "--time", "60", original["id"], timeout=75)
            reason = self.stop_reason()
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
    args = parser.parse_args()
    address, _, port = args.host.partition(":")
    if address != "127.0.0.1" or not port.isascii() or not port.isdecimal() or not 1 <= int(port) <= 65535:
        parser.error("--host must be 127.0.0.1 with a valid port")
    if args.deadline.utcoffset() is None:
        parser.error("--deadline must include a timezone")
    if not args.models_dir.is_dir():
        parser.error("--models-dir must be a directory")
    args.out.mkdir(parents=True, exist_ok=True)
    session = Session(args.out, args.deadline, args.host, args.models_dir.resolve())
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
