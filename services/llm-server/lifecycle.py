"""One generation at a time; durable ownership outlives API crashes."""
import asyncio
import json
import sys
import time
from contextlib import suppress
from contextvars import Context, ContextVar
from gpu_state import GpuState, GpuStateError
from contracts import ServiceError


REQUEST_CONTEXT = ContextVar("llm_request_context", default={})


def log(event, **fields):
    print(json.dumps({"event": event, "timestamp": time.time(), **REQUEST_CONTEXT.get(), **fields}, ensure_ascii=False), file=sys.stderr, flush=True)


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
                else:
                    async with self.mutex:
                        await self._cleanup()
        self.watchdog_task = asyncio.create_task(self._watchdog())

    def _phase(self, phase):
        if self.gpu and self.lease:
            self.lease = self.gpu.set_phase(self.lease, phase)
        log("gpu_phase", owner="llm", phase=phase, generation=self.lease["generation"] if self.lease else None)

    def _recovery(self, reason):
        self.recovery = True
        self._phase("recovery")
        log("gpu_recovery_required", owner="llm", generation=self.lease["generation"] if self.lease else None,
            reason=reason, action="restart_dedicated_ollama_then_confirm_recovery")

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
                    self._recovery("manual_confirmation_required")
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
