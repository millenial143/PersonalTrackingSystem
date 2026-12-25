"""Private control plane for one Ollama process; no Docker or host process access.

Run as container PID 1. Linux subreaping plus descendant checks also cover runners
that create a new process group/session. A failed reset never provides proof that
GPU ownership may be released. The public Ollama port stays unchanged.
"""
from __future__ import annotations

import ctypes
import hmac
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import threading
import time
import urllib.request
from uuid import UUID, uuid4


BODY_LIMIT = 1024
RECEIPT_LIMIT = 4096


class ResetFailed(Exception):
    pass


def log(event, **fields):
    for key in ("timestamp", "service", "event", "message", "request_id", "client_request_id",
                "gateway_request_id", "recovery_request_id"):
        fields.pop(key, None)
    status, outcome = fields.get("status"), fields.get("outcome")
    level = fields.pop("level", None)
    if level is None:
        if outcome == "cancelled" or status == 499 or event.endswith(("_request_cancelled", "_recovery_cancelled", "_required")):
            level = "warning"
        elif outcome == "error" or (status is not None and status >= 400) or fields.get("error_code") or event.endswith(("_failed", "_error")):
            level = "error"
        else:
            level = "info"
    timestamp = datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")
    message = event.replace("_", " ").replace("http ", "HTTP ").replace("gpu ", "GPU ")
    print(json.dumps({"timestamp": timestamp, "level": level, "service": "ollama-supervisor",
                      "event": event, "message": message, **fields},
                     ensure_ascii=False, separators=(",", ":")), file=sys.stderr, flush=True)


def enable_subreaper():
    # Children of dead Ollama runners are adopted here rather than escaping our
    # accounting. Container PID 1 has this property as well; prctl helps tests.
    if ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0):
        raise ResetFailed("subreaper unavailable")


def open_pidfd(pid):
    if hasattr(os, "pidfd_open"):
        return os.pidfd_open(pid)
    # Some portable Python builds omit wrappers even on a capable Linux host.
    libc = ctypes.CDLL(None, use_errno=True)
    call = getattr(libc, "pidfd_open", None)
    if call is None:
        raise ResetFailed("pidfd unsupported")
    call.argtypes, call.restype = [ctypes.c_int, ctypes.c_uint], ctypes.c_int
    result = call(pid, 0)
    if result < 0:
        number = ctypes.get_errno()
        raise OSError(number, os.strerror(number))
    return result


def signal_pidfd(descriptor, sig):
    if hasattr(signal, "pidfd_send_signal"):
        return signal.pidfd_send_signal(descriptor, sig)
    libc = ctypes.CDLL(None, use_errno=True)
    call = getattr(libc, "pidfd_send_signal", None)
    if call is None:
        raise ResetFailed("pidfd unsupported")
    call.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_void_p, ctypes.c_uint]
    call.restype = ctypes.c_int
    if call(descriptor, sig, None, 0) < 0:
        number = ctypes.get_errno()
        raise OSError(number, os.strerror(number))


def children(pid):
    result = set()
    try:
        tasks = list(Path(f"/proc/{pid}/task").iterdir())
    except FileNotFoundError:
        return result
    for task in tasks:
        try:
            result.update(int(value) for value in (task / "children").read_text().split())
        except FileNotFoundError:
            pass
    return result


def identity(pid):
    try:
        # starttime guards against a PID being recycled between discovery/kill.
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
    except FileNotFoundError:
        return None


def descendants():
    pending = list(children(os.getpid()))
    found = {}
    while pending:
        pid = pending.pop()
        if pid in found:
            continue
        start = identity(pid)
        if start is not None:
            found[pid] = start
            pending.extend(children(pid))
    return found


class Supervisor:
    def __init__(self, command, *, term_timeout=5.0, kill_timeout=5.0,
                 ready_timeout=35.0, probe=None):
        if not command:
            raise ValueError("missing Ollama command")
        self.command = list(command)
        self.term_timeout, self.kill_timeout, self.ready_timeout = term_timeout, kill_timeout, ready_timeout
        self.probe = probe or self._probe
        self.lock = threading.Lock()
        self.process = None
        self.epoch = None
        # No eviction: an old request must never restart a newer generation.
        # The cap fails closed; receipts are intentionally per supervisor boot.
        self.receipts = {}
        self.closed = False
        enable_subreaper()

    @staticmethod
    def _probe():
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open("http://127.0.0.1:11434/api/ps", timeout=1) as response:
            raw = response.read(2 * 1024 * 1024 + 1)
        if len(raw) > 2 * 1024 * 1024:
            return False
        value = json.loads(raw)
        return isinstance(value, dict) and value.get("models") == []

    def _spawn(self):
        self.process = subprocess.Popen(self.command, start_new_session=True,
                                        stdin=subprocess.DEVNULL)
        self.epoch = str(uuid4())
        log("ollama_process_started", epoch=self.epoch)

    def start(self):
        with self.lock:
            self._spawn()

    def _reap(self):
        while True:
            try:
                pid, status = os.waitpid(-1, os.WNOHANG)
            except ChildProcessError:
                return
            if not pid:
                return
            if self.process is not None and pid == self.process.pid:
                self.process.returncode = os.waitstatus_to_exitcode(status)

    def _stop(self):
        # Only descendants of this single-purpose supervisor can be signalled.
        # Re-enumeration catches children adopted after a parent exits, including
        # setsid/setpgid runners that would survive a simple killpg().
        for sig, timeout in ((signal.SIGTERM, self.term_timeout),
                             (signal.SIGKILL, self.kill_timeout)):
            until = time.monotonic() + timeout
            while True:
                self._reap()
                owned = descendants()
                if not owned:
                    self.process = None
                    return
                for pid, start in owned.items():
                    try:
                        descriptor = open_pidfd(pid)
                    except ProcessLookupError:
                        continue
                    try:
                        if identity(pid) == start:
                            signal_pidfd(descriptor, sig)
                    except ProcessLookupError:
                        pass
                    finally:
                        os.close(descriptor)
                if time.monotonic() >= until:
                    break
                time.sleep(.025)
        self._reap()
        if descendants():
            raise ResetFailed("old descendants remain")
        self.process = None

    def restart(self, request_id):
        with self.lock:
            if self.closed:
                raise ResetFailed("supervisor stopping")
            if request_id in self.receipts:
                result = self.receipts[request_id]
                if result["epoch"] != self.epoch or self.process is None or self.process.poll() is not None:
                    raise ResetFailed("stale receipt")
                log("ollama_restart_replayed", request_id=request_id, epoch=self.epoch)
                return result
            if len(self.receipts) >= RECEIPT_LIMIT:
                raise ResetFailed("receipt capacity exceeded")
            log("ollama_restart_started", request_id=request_id, epoch=self.epoch)
            try:
                self._stop()
                log("ollama_previous_processes_stopped", request_id=request_id)
                self._spawn()
                until = time.monotonic() + self.ready_timeout
                while True:
                    if self.process.poll() is not None:
                        raise ResetFailed("new Ollama exited")
                    try:
                        ready = self.probe()
                    except (OSError, ValueError):
                        ready = False
                    if ready:
                        result = {"request_id": request_id, "stopped": True,
                                  "ready": True, "epoch": self.epoch}
                        self.receipts[request_id] = result
                        log("ollama_restart_completed", **result)
                        return result
                    if time.monotonic() >= until:
                        raise ResetFailed("new Ollama not ready")
                    time.sleep(.1)
            except Exception:
                log("ollama_restart_failed", request_id=request_id, error_code="OLLAMA_RESTART_FAILED")
                raise ResetFailed("reset failed") from None

    def close(self):
        with self.lock:
            self.closed = True
            self._stop()


def make_server(supervisor, key, address=("0.0.0.0", 11435)):
    if not key or any(c.isspace() for c in key):
        raise ValueError("set a private supervisor key")

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_args):
            pass

        def reply(self, status, value):
            body = json.dumps(value).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.close_connection = True
            try:
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                pass  # The committed reset receipt remains replayable.

        def do_GET(self):
            self.reply(200, {"status": "ok", "service": "pts-ollama-supervisor"}) if self.path == "/health" else self.reply(404, {"error": {"code": "NOT_FOUND"}})

        def do_POST(self):
            if self.path != "/restart":
                return self.reply(404, {"error": {"code": "NOT_FOUND"}})
            authorization = self.headers.get("Authorization", "")
            if not hmac.compare_digest(authorization.encode(), ("Bearer " + key).encode()):
                return self.reply(401, {"error": {"code": "UNAUTHORIZED"}})
            try:
                self.connection.settimeout(3)
                if self.headers.get("Transfer-Encoding") or self.headers.get_content_type() != "application/json":
                    raise ValueError()
                length = int(self.headers.get("Content-Length", "0"))
                if not 0 < length <= BODY_LIMIT:
                    raise ValueError()
                raw = self.rfile.read(length)
                if len(raw) != length:
                    raise ValueError()
                def unique(pairs):
                    value = {}
                    for name, item in pairs:
                        if name in value:
                            raise ValueError()
                        value[name] = item
                    return value
                data = json.loads(raw, object_pairs_hook=unique)
                if not isinstance(data, dict) or set(data) != {"request_id"} or not isinstance(data["request_id"], str):
                    raise ValueError()
                request_id = str(UUID(data["request_id"]))
            except (ValueError, OSError, RecursionError):
                return self.reply(400, {"error": {"code": "INVALID_REQUEST"}})
            try:
                result = supervisor.restart(request_id)
            except ResetFailed:
                return self.reply(503, {"error": {"code": "OLLAMA_RESTART_FAILED"}})
            self.reply(200, result)

    class Server(ThreadingHTTPServer):
        daemon_threads = True
        allow_reuse_address = True

        def get_request(self):
            connection, address = super().get_request()
            connection.settimeout(3)
            return connection, address

    return Server(address, Handler)


def main():
    binary = shutil.which("ollama")
    if binary is None:
        raise SystemExit("Ollama executable unavailable")
    supervisor = Supervisor([binary, "serve"])
    server = make_server(supervisor, os.environ.get("PTS_OLLAMA_CONTROL_KEY", ""))
    stopping = threading.Event()
    for sig in (signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, lambda *_args: stopping.set())
    supervisor.start()
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        while not stopping.wait(.25):
            with supervisor.lock:
                if supervisor.process is None or supervisor.process.poll() is not None:
                    raise ResetFailed("Ollama exited")
    finally:
        server.shutdown()
        server.server_close()
        supervisor.close()


if __name__ == "__main__":
    main()
