"""One generation at a time; durable ownership outlives API crashes."""
import asyncio
from datetime import datetime, timezone
import json
import sys
from contextlib import suppress
from contextvars import Context, ContextVar
from uuid import UUID, uuid4
from gpu_state import GpuState, GpuStateError
from contracts import ServiceError


REQUEST_CONTEXT = ContextVar("llm_request_context", default={})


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
    print(json.dumps({"timestamp": timestamp, "level": level, "service": "llm-gateway",
                      "event": event, "message": message, **fields},
                     ensure_ascii=False, separators=(",", ":")), file=sys.stderr, flush=True)


class Lifecycle:
    def __init__(self, settings, runner, gpu=None):
        self.settings, self.runner = settings, runner
        self.gpu = gpu if gpu is not None else (GpuState(settings.gpu_directory, "llm", settings.gpu_id) if settings.gpu_mode == "shared" else None)
        self.lease = None
        self.busy = False
        self.recovery = False
        self.model_may_be_loaded = False
        self.mutex = asyncio.Lock()
        self.idle_task = self.watchdog_task = None
        self.runner.on_active = lambda: self._phase("active")

    async def start(self):
        if self.gpu:
            self.gpu.open()
            state = self.gpu.snapshot()
            if state["owner"] == "llm":
                self.lease = self.gpu.adopt(state["generation"])
                if state["phase"] in ("loading", "active", "recovery"):
                    self._recovery("prior_request_state_unknown")
                    async with self.mutex:
                        await self._auto_recover()
                else:
                    async with self.mutex:
                        if not await self._cleanup():
                            await self._auto_recover()
        self.watchdog_task = asyncio.create_task(self._watchdog())

    def _phase(self, phase):
        if self.gpu and self.lease:
            self.lease = self.gpu.set_phase(self.lease, phase)
        log("gpu_phase", owner="llm", phase=phase, generation=self.lease["generation"] if self.lease else None)

    def _recovery(self, reason):
        self.recovery = True
        self._phase("recovery")
        log("gpu_recovery_required", owner="llm", generation=self.lease["generation"] if self.lease else None,
            reason=reason, action="automatic_ollama_restart" if self.settings.control_key else "restart_dedicated_ollama_then_confirm_recovery")

    def _owns_recovery(self):
        if not self.gpu:
            return True
        if not self.lease:
            return False
        state = self.gpu.snapshot()
        return state["phase"] == "recovery" and all(
            state.get(key) == self.lease.get(key)
            for key in ("owner", "owner_instance_id", "generation"))

    async def _auto_recover(self):
        """Called only under the lifecycle mutex; never guess from empty ps.

        Retain the lease on any failure, cancellation or changed ownership. The
        next watchdog pass can retry once the supervisor becomes reachable.
        """
        if not self.recovery or self.busy:
            return False
        if not self.settings.control_key:
            log("gpu_auto_recovery_disabled", reason="supervisor_not_configured")
            return False
        request_id = str(uuid4())
        generation = self.lease["generation"] if self.lease else None
        log("gpu_auto_recovery_started", generation=generation, recovery_request_id=request_id)
        try:
            if not self._owns_recovery():
                raise ServiceError("GPU_STATE_CHANGED")
            async with asyncio.timeout(self.settings.recovery_timeout):
                proof = await self.runner.restart_runtime(request_id)
                if (not isinstance(proof, dict) or proof.get("request_id") != request_id
                        or proof.get("stopped") is not True or proof.get("ready") is not True
                        or not isinstance(proof.get("epoch"), str)):
                    raise ServiceError("OLLAMA_RESTART_FAILED")
                epoch = str(UUID(proof["epoch"]))
                if await self.runner.running():
                    raise ServiceError("GPU_BUSY")
            if not self._owns_recovery():
                raise ServiceError("GPU_STATE_CHANGED")
            self._release()
            log("gpu_auto_recovery_completed", generation=generation,
                recovery_request_id=request_id, runtime_epoch=epoch)
            return True
        except asyncio.CancelledError:
            log("gpu_auto_recovery_cancelled", generation=generation,
                recovery_request_id=request_id, gpu_released=False)
            raise
        except Exception as error:
            code = (error.code if isinstance(error, ServiceError) else
                    "OLLAMA_RESTART_TIMEOUT" if isinstance(error, TimeoutError) else "GPU_RECOVERY_FAILED")
            log("gpu_auto_recovery_failed", generation=generation,
                recovery_request_id=request_id, error_code=code, retry_seconds=self.settings.watchdog,
                gpu_released=False)
            return False

    def _release(self):
        if self.gpu and self.lease and not self.gpu.release(self.lease):
            raise GpuStateError("GPU generation changed")
        self.lease = None
        self.recovery = False
        self.model_may_be_loaded = False
        log("gpu_released", owner="llm")

    async def _cleanup(self):
        self._phase("unloading")
        try:
            async with asyncio.timeout(self.settings.cleanup_timeout):
                await self.runner.unload_all()
                if await self.runner.running():
                    raise ServiceError("OLLAMA_UNAVAILABLE")
            self._release()
            return True
        except Exception:
            self._recovery("unload_not_confirmed")
            return False

    async def _acquire(self):
        if not self.gpu or self.lease:
            return
        until = asyncio.get_running_loop().time() + self.settings.gpu_wait
        announced = False
        while True:
            self.lease = self.gpu.try_acquire()
            if self.lease:
                log("gpu_acquired", owner="llm", generation=self.lease["generation"])
                return
            if not announced:
                state = self.gpu.snapshot()
                log("gpu_waiting", owner=state["owner"], generation=state["generation"])
                announced = True
            if asyncio.get_running_loop().time() >= until:
                raise ServiceError("GPU_BUSY")
            await asyncio.sleep(min(1, max(0, until - asyncio.get_running_loop().time())))

    async def process(self, payload):
        # No await between admission test and reservation. Waiting callers are not queued.
        if self.busy:
            raise ServiceError("SERVICE_BUSY")
        if self.recovery:
            raise ServiceError("GPU_BUSY")
        self.busy = True
        if self.idle_task and not self.mutex.locked():
            self.idle_task.cancel()
        try:
            async with self.mutex:
                # An idle unload may have failed while admission waited for this mutex.
                if self.recovery:
                    raise ServiceError("GPU_BUSY")
                try:
                    async with asyncio.timeout(self.settings.deadline):
                        await self.runner.preflight(payload)
                        await self._acquire()
                        self._phase("loading")
                        self.model_may_be_loaded = True
                        result = await self.runner.generate(payload)
                        self._phase("idle")
                        # Deferred maintenance is independent of the completed request.
                        self.idle_task = asyncio.create_task(self._idle(), context=Context())
                        return result
                except TimeoutError:
                    # Runner's finally closes its dedicated client/stream before propagation.
                    if self.lease or self.model_may_be_loaded:
                        await self._cleanup()
                    raise ServiceError("MODEL_TIMEOUT") from None
                except asyncio.CancelledError:
                    if self.lease or self.model_may_be_loaded:
                        await self._cleanup()
                    raise
                except Exception:
                    if self.lease or self.model_may_be_loaded:
                        await self._cleanup()
                    raise
        finally:
            self.busy = False

    async def _idle(self):
        try:
            await asyncio.sleep(self.settings.idle)
            async with self.mutex:
                if not self.busy and not self.recovery:
                    await self._cleanup()
        except asyncio.CancelledError:
            pass

    async def _watchdog(self):
        while True:
            await asyncio.sleep(self.settings.watchdog)
            async with self.mutex:
                if self.recovery:
                    if not self.busy:
                        await self._auto_recover()
                elif not self.busy and self.lease:
                    try:
                        if not await self.runner.running():
                            self._release()
                    except Exception:
                        log("gpu_watchdog_failed", error_code="OLLAMA_UNAVAILABLE")

    def snapshot(self):
        if self.gpu:
            return self.gpu.snapshot()
        return {"owner": "llm" if self.recovery else "free", "generation": 0,
                "phase": "recovery" if self.recovery else "idle", "mode": "dedicated"}

    async def recover(self, request):
        if self.busy:
            raise ServiceError("RECOVERY_CONFLICT", 409, False)
        async with self.mutex:
            state = self.snapshot()
            if (not request.confirm_ollama_restarted or not self.recovery or
                    state["owner"] != "llm" or state["phase"] != "recovery" or
                    state["generation"] != request.expected_generation):
                raise ServiceError("RECOVERY_CONFLICT", 409, False)
            if await self.runner.running():
                raise ServiceError("GPU_BUSY")
            self._release()
            log("gpu_recovery_completed", generation=request.expected_generation, request_id=request.request_id)
            return self.snapshot()

    async def close(self):
        for task in (self.watchdog_task, self.idle_task):
            if task:
                # Do not abort an unload already holding the lifecycle mutex.
                if task is not self.idle_task or not self.mutex.locked():
                    task.cancel()
                with suppress(asyncio.CancelledError):
                    await task
        async with self.mutex:
            if not self.recovery and (self.lease or self.model_may_be_loaded):
                await self._cleanup()
        if self.gpu:
            self.gpu.close()
        await self.runner.close()
