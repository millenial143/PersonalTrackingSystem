#!/usr/bin/env python3
"""Download the two missing evaluation models through a dedicated local Ollama."""

import argparse
from datetime import datetime, timezone
import fcntl
import json
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import sys
import threading
import time
from urllib.request import build_opener, ProxyHandler, Request


MODELS = ("qwen3:8b", "gemma3:4b")
HOST = "127.0.0.1:11436"
LIMIT = 30 * 1024**3
PROXIES = {"http_proxy", "https_proxy", "all_proxy"}
DIGEST = re.compile(r"sha256:[a-f0-9]{64}")


class Stopped(Exception):
    pass


def now():
    return datetime.now(timezone.utc)


def server_env(models_dir):
    return {key: value for key, value in os.environ.items() if key.lower() not in PROXIES} | {
        "OLLAMA_HOST": HOST, "OLLAMA_MODELS": str(models_dir),
        "CUDA_VISIBLE_DEVICES": "-1", "OLLAMA_NO_CLOUD": "1", "OLLAMA_NOPRUNE": "1",
    }


def stop_server(process):
    for sig, timeout in ((signal.SIGTERM, 5), (signal.SIGKILL, 3)):
        try:
            os.killpg(process.pid, sig)
        except ProcessLookupError:
            pass
        try:
            process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            if sig == signal.SIGKILL:
                raise


def copy_log(source, path):
    with source, path.open("w") as log:
        for line in source:
            log.write(re.sub(r"https?://[^\s\"<>]+", "[url]", line))
            log.flush()


class Downloads:
    def __init__(self, out, deadline, models, models_dir):
        self.out, self.deadline, self.models = out, deadline, models
        self.models_dir = models_dir
        self.opener = build_opener(ProxyHandler({}))
        self.totals = {}
        self.state = {"deadline": deadline.isoformat(), "status": "starting", "models": {}}
        self.interrupted = None
        self.interruptible = False

    def stop(self, sig, _frame):
        self.interrupted = "deadline" if sig == signal.SIGALRM else "signal"
        if self.interruptible:
            raise Stopped(self.interrupted)

    def check_deadline(self):
        if self.interrupted or now() >= self.deadline:
            raise Stopped(self.interrupted or "deadline")

    def save(self):
        path = self.out / "downloads.json"
        temporary = path.with_suffix(".tmp")
        self.state["updated_at"] = now().isoformat()
        temporary.write_text(json.dumps(self.state, indent=2) + "\n")
        temporary.replace(path)

    def open(self, route, payload=None, timeout=30):
        data = None if payload is None else json.dumps(payload).encode()
        request = Request(f"http://{HOST}/api/{route}", data=data,
                          headers={"Content-Type": "application/json"})
        return self.opener.open(request, timeout=timeout)

    def wait_ready(self, process):
        until = time.monotonic() + 30
        while time.monotonic() < until:
            self.check_deadline()
            if process.poll() is not None:
                raise RuntimeError("Ollama exited during startup")
            try:
                with self.open("version", timeout=1) as response:
                    self.state["version"] = json.load(response)["version"]
                return
            except OSError:
                time.sleep(0.25)
        raise RuntimeError("Ollama startup timed out")

    def pull(self, model, item):
        last_time = time.monotonic() - 10
        last_completed = 0
        last_digest = None
        # Blob verification can be silent until the session alarm fires.
        with self.open("pull", {"model": model, "stream": True}, timeout=None) as response:
            while line := response.readline(65537):
                self.check_deadline()
                if len(line) > 65536:
                    raise RuntimeError("Ollama progress line exceeded its size limit")
                event = json.loads(line)
                if event.get("error"):
                    raise RuntimeError("Ollama pull returned an error")
                status = event["status"]
                if status == "success":
                    item.update(status="complete")
                    return
                digest = event.get("digest")
                if isinstance(digest, str) and DIGEST.fullmatch(digest):
                    total = event.get("total", 0)
                    completed = event.get("completed", 0)
                    self.totals[digest] = max(total, self.totals.get(digest, 0))
                    self.state["declared_bytes"] = sum(self.totals.values())
                    if self.state["declared_bytes"] > LIMIT:
                        raise RuntimeError("Declared blob sizes exceed 30 GiB")
                    timestamp = time.monotonic()
                    if item.get("digest") != digest:
                        item["bytes_per_second"] = None
                    item.update(digest=digest, total=total, completed=completed)
                    if timestamp - last_time >= 10:
                        rate = None
                        if digest == last_digest and completed >= last_completed:
                            rate = round((completed - last_completed) / (timestamp - last_time))
                        item["bytes_per_second"] = rate
                        last_time, last_completed, last_digest = timestamp, completed, digest
                        self.save()
        raise RuntimeError("Ollama pull stream closed before success")

    def run(self):
        process = None
        log_thread = None
        try:
            self.check_deadline()
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", 11436))
            self.save()
            process = subprocess.Popen(
                ("ollama", "serve"), env=server_env(self.models_dir), stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                errors="replace", start_new_session=True,
            )
            log_thread = threading.Thread(
                target=copy_log, args=(process.stdout, self.out / "download-server.log"), daemon=True,
            )
            log_thread.start()
            self.interruptible = True
            signal.setitimer(signal.ITIMER_REAL, max(0.001, (self.deadline - now()).total_seconds()))
            self.wait_ready(process)
            with self.open("tags") as response:
                existing = {entry["name"] for entry in json.load(response)["models"]}
            for model in self.models:
                self.check_deadline()
                item = self.state["models"][model] = {"status": "already_present" if model in existing else "pulling"}
                self.save()
                if model not in existing:
                    self.pull(model, item)
                    self.save()
            self.state["status"] = "complete"
        except Stopped as error:
            self.state.update(status="stopped", reason=str(error))
        except Exception as error:
            reason = str(error) if type(error) is RuntimeError else type(error).__name__
            self.state.update(status="error", reason=reason)
        finally:
            self.interruptible = False
            signal.setitimer(signal.ITIMER_REAL, 0)
            try:
                if process is not None:
                    stop_server(process)
                if log_thread is not None:
                    log_thread.join(timeout=1)
            except Exception as error:
                self.state.update(status="error", cleanup_error=type(error).__name__)
            self.save()
        return 0 if self.state["status"] == "complete" else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=Path("artifacts/llm-eval/2026-12-25"))
    parser.add_argument("--deadline", type=datetime.fromisoformat, default="2026-12-25T16:20:44Z")
    parser.add_argument("--models-dir", type=Path, default=Path.home() / "HDD/Files/assets/ollama-LLMs")
    parser.add_argument("--models", nargs="+", choices=MODELS, default=MODELS)
    args = parser.parse_args()
    if args.deadline.utcoffset() is None or args.deadline <= now():
        parser.error("--deadline must be in the future and include a timezone")
    if len(set(args.models)) != len(args.models):
        parser.error("--models must not contain duplicates")
    if not args.models_dir.is_dir():
        parser.error("--models-dir must be a directory")
    args.out.mkdir(parents=True, exist_ok=True)
    job = Downloads(args.out, args.deadline, args.models, args.models_dir.resolve())
    for sig in (signal.SIGALRM, signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, job.stop)
    try:
        with (args.out / ".download.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return job.run()
    except OSError as error:
        print(f"download startup failed: {type(error).__name__}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
