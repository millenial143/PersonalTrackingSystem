"""Serial lazy CUDA worker with confirmed process exit before GPU release."""
import asyncio
from contextvars import ContextVar
from datetime import datetime, timezone
import fcntl
import json
import os
from pathlib import Path
import sys
import tempfile
import time

from gpu_state import GpuState, GpuStateError, GpuStateInvalid
from worker import diagnostic_text


REQUEST_CONTEXT = ContextVar("whisper_request_context", default={})

def log(event, **fields):
    fields = {**REQUEST_CONTEXT.get(), **fields}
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
    print(json.dumps({"timestamp": timestamp, "level": level, "service": "whisper",
                      "event": event, "message": message, **fields},
                     ensure_ascii=False, separators=(",", ":")), file=sys.stderr, flush=True)


class ProcessingError(RuntimeError):
    def __init__(self, code):
        self.code = code
        super().__init__(code)


class ModelRuntime:
    def __init__(self, state=None, idle_seconds=10, wait_seconds=30, poll_seconds=1,
                 stop_seconds=30, worker_command=None):
        self.state = state
        self.idle_seconds, self.wait_seconds = idle_seconds, wait_seconds
        self.poll_seconds, self.stop_seconds = poll_seconds, stop_seconds
        self.command = worker_command or [sys.executable, str(Path(__file__).with_name("worker.py"))]
        self.process = None
        self.lease = None
        self.model_state = "unloaded"
        self.mutex = asyncio.Lock()
        self.idle_task = None
        self.private_directory = None
        self.last_wait_log = float("-inf")
        self.closed = False

    def _guard(self):
        directory = self.state.directory if self.state else Path(self.private_directory.name)
        fd = os.open(directory / "whisper.worker.lock", (0 if self.state else os.O_CREAT) | os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW, 0o666)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BaseException:
            os.close(fd)
            raise
        return fd

    async def open(self):
        if self.state:
            self.state.open()
            self._recover()
        else:
            self.private_directory = tempfile.TemporaryDirectory(prefix="pts-worker-")

    def _recover(self):
        snapshot = self.state.snapshot()
        if snapshot["owner"] != "whisper":
            return
        # No PID checks: the worker inherited its guard before CUDA was loaded.
        try:
            guard = self._guard()
        except BlockingIOError:
            self.model_state = "recovery"
            self._wait_log(snapshot, event="gpu_recovery_required")
            return
        try:
            lease = self.state.adopt(snapshot["generation"])
            self.state.release(lease)
            self.model_state = "unloaded"
            log("gpu_recovery_completed", generation=lease["generation"], reason="worker_exit_confirmed")
        finally:
            os.close(guard)

    def _wait_log(self, snapshot, event="gpu_waiting"):
        now = time.monotonic()
        if now - self.last_wait_log >= 60:
            log(event, owner=snapshot["owner"], generation=snapshot["generation"], phase=snapshot["phase"])
            self.last_wait_log = now

    def _phase(self, phase):
        if self.state and self.lease:
            self.lease = self.state.set_phase(self.lease, phase)
        log("gpu_phase_changed", phase=phase, generation=self.lease["generation"] if self.lease else None)

    async def _acquire(self):
        deadline = time.monotonic() + self.wait_seconds
        while self.state:
            if self.model_state == "recovery":
                self._recover()
            self.lease = self.state.try_acquire()
            if self.lease:
                log("gpu_acquired", generation=self.lease["generation"])
                break
            self._wait_log(self.state.snapshot())
            if time.monotonic() >= deadline:
                raise ProcessingError("GPU_BUSY")
            await asyncio.sleep(min(self.poll_seconds, max(0, deadline - time.monotonic())))

    async def _reply(self):
        line = await self.process.stdout.readline()
        if not line:
            raise ProcessingError("ASR_UNAVAILABLE")
        try:
            reply = json.loads(line)
            if not isinstance(reply, dict):
                raise ValueError()
        except (ValueError, UnicodeError):
            raise ProcessingError("ASR_UNAVAILABLE") from None
        if reply.get("error"):
            code = reply["error"] if reply["error"] in ("INVALID_AUDIO", "CUDA_UNAVAILABLE", "MODEL_LOAD_FAILED", "ASR_UNAVAILABLE") else "ASR_UNAVAILABLE"
            fields = {}
            diagnostic = reply.get("diagnostic")
            if code in ("MODEL_LOAD_FAILED", "CUDA_UNAVAILABLE") and isinstance(diagnostic, dict):
                for name, limit in (("exception_type", 128), ("exception_message", 2048), ("engine", 32), ("model", 64)):
                    if isinstance(diagnostic.get(name), str):
                        fields[name] = diagnostic_text(diagnostic[name], limit)
                frames = diagnostic.get("traceback")
                if isinstance(frames, list):
                    fields["traceback"] = [
                        {"file": diagnostic_text(frame["file"], 256), "line": frame["line"],
                         "function": diagnostic_text(frame["function"], 128)}
                        for frame in frames[-12:]
                        if isinstance(frame, dict) and isinstance(frame.get("file"), str)
                        and type(frame.get("line")) is int and isinstance(frame.get("function"), str)
                    ]
            log("model_worker_failed", error_code=code, **fields)
            raise ProcessingError("INVALID_AUDIO" if reply["error"] == "INVALID_AUDIO" else "ASR_UNAVAILABLE")
        return reply

    async def _start(self):
        await self._acquire()
        self.model_state = "loading"
        self._phase("loading")
        try:
            guard = self._guard()
        except BlockingIOError:
            # Unexpected surviving child: never release ownership on this path.
            self.model_state = "recovery"
            self._phase("recovery")
            raise ProcessingError("GPU_BUSY") from None
        try:
            self.process = await asyncio.create_subprocess_exec(
                *self.command, "--guard-fd", str(guard), "--parent-pid", str(os.getpid()),
                pass_fds=(guard,), stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.DEVNULL, limit=20 * 1024 * 1024)
        finally:
            os.close(guard)
        if (await self._reply()).get("ready") is not True:
            raise ProcessingError("ASR_UNAVAILABLE")
        self.model_state = "ready"
        log("model_loaded", device="cuda")

    def _cancel_idle(self, reason="next_request"):
        if self.idle_task is not None:
            self.idle_task.cancel()
            self.idle_task = None
            log("model_idle_cancelled", reason=reason)

    async def transcribe(self, source, output):
        # Called within a shielded operation by the HTTP boundary. The mutex also
        # serializes admission against the exact idle timer/unload boundary.
        self._cancel_idle()
        async with self.mutex:
            self._cancel_idle()
            if self.closed:
                raise ProcessingError("ASR_UNAVAILABLE")
            try:
                if self.model_state == "recovery" and self.process is not None:
                    if not await self._stop():
                        raise ProcessingError("GPU_BUSY")
                if self.process is None:
                    await self._start()
                self._phase("active")
                self.process.stdin.write((json.dumps({"source": str(source), "output": str(output)}) + "\n").encode())
                await self.process.stdin.drain()
                reply = await self._reply()
                if "result" not in reply:
                    raise ProcessingError("ASR_UNAVAILABLE")
                return reply["result"]
            except ProcessingError as error:
                if error.code not in ("INVALID_AUDIO", "GPU_BUSY"):
                    await self._stop()
                raise
            except GpuStateInvalid:
                await self._stop()
                raise
            except (OSError, ValueError, GpuStateError):
                await self._stop()
                raise ProcessingError("ASR_UNAVAILABLE") from None
            finally:
                if self.process is not None and self.model_state == "ready":
                    try:
                        self._phase("idle")
                    except (GpuStateError, OSError):
                        await self._stop()
                        raise
                    log("model_idle_started", idle_seconds=self.idle_seconds)
                    self.idle_task = asyncio.create_task(self._idle())

    async def _idle(self):
        try:
            await asyncio.sleep(self.idle_seconds)
            async with self.mutex:
                # Clearing before stop means a new request cannot cancel an
                # unload already in progress; it waits for confirmed exit.
                self.idle_task = None
                await self._stop()
        except asyncio.CancelledError:
            pass
        except Exception:
            self.model_state = "recovery"
            log("gpu_recovery_required", reason="idle_unload_failed")

    async def _stop(self):
        process = self.process
        if process is not None:
            self.model_state = "unloading"
            try:
                self._phase("unloading")
            except (GpuStateError, OSError):
                log("gpu_state_error", reason="unload_phase_write_failed")
            log("model_unloading")
            if process.returncode is None:
                try:
                    process.terminate()
                except ProcessLookupError:
                    pass
                try:
                    await asyncio.wait_for(process.wait(), self.stop_seconds / 2)
                except asyncio.TimeoutError:
                    log("worker_kill_required")
                    try:
                        process.kill()
                    except ProcessLookupError:
                        pass
                    try:
                        await asyncio.wait_for(process.wait(), self.stop_seconds / 2)
                    except asyncio.TimeoutError:
                        self.model_state = "recovery"
                        try:
                            self._phase("recovery")
                        except (GpuStateError, OSError):
                            log("gpu_state_error", reason="recovery_phase_write_failed")
                        log("gpu_recovery_required", reason="worker_exit_unconfirmed")
                        return False
            # wait()/returncode confirms actual process termination, not a
            # request cancellation or a model attribute becoming None.
            self.process = None
            log("worker_exit_confirmed", returncode=process.returncode)
        if self.lease is not None:
            try:
                # Also covers a failed spawn/unknown pre-existing child. A
                # missing Process handle alone never proves GPU is unused.
                guard = self._guard()
            except (BlockingIOError, OSError):
                self.model_state = "recovery"
                log("gpu_recovery_required", reason="worker_guard_unconfirmed")
                return False
            try:
                if self.state and not self.state.release(self.lease):
                    raise GpuStateError("Ownership changed")
            except (GpuStateError, OSError):
                self.model_state = "recovery"
                log("gpu_recovery_required", reason="ownership_release_failed")
                return False
            finally:
                os.close(guard)
            log("gpu_released", generation=self.lease["generation"])
            self.lease = None
        self.model_state = "unloaded"
        return True

    async def close(self):
        self._cancel_idle(reason="shutdown")
        async with self.mutex:
            self.closed = True
            stopped = await self._stop()
            if stopped:
                if self.state:
                    self.state.close()
                if self.private_directory:
                    self.private_directory.cleanup()
