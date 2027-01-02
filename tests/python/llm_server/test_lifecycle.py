import asyncio
import json
import sys
from pathlib import Path
from uuid import uuid4
import pytest
sys.path.insert(0, str((Path(__file__).resolve().parents[3] / "services/llm-server")))
from contracts import GenerateInput, RecoveryInput, ServiceError, GenerateOutput
from lifecycle import Lifecycle
from settings import Settings
from gpu_state import GpuState, initialize


class Runner:
    def __init__(self):
        self.events = []
        self.delay = 0
        self.models = []
        self.fail_unload = False
    async def preflight(self, text): pass
    async def generate(self, text):
        self.events.append("generate")
        try:
            await asyncio.sleep(self.delay)
            return GenerateOutput(request_id=text.request_id, content="generic result", model="phi4", done_reason="stop")
        finally:
            self.events.append("request_closed")
    async def unload_all(self):
        self.events.append("unload")
        if self.fail_unload:
            raise RuntimeError("network")
        self.models = []
    async def running(self):
        self.events.append("ps")
        return self.models
    async def close(self): pass


def request():
    return GenerateInput(messages=[{"role":"user","content":"input"}], request_id=str(uuid4()))


def test_timeout_closes_before_unload_and_free(tmp_path):
    async def run():
        initialize(tmp_path)
        runner = Runner()
        runner.delay = 10
        state = Lifecycle(Settings(key="k", gpu_directory=str(tmp_path), deadline=.03), runner)
        await state.start()
        with pytest.raises(ServiceError) as error:
            await state.process(request())
        assert error.value.code == "MODEL_TIMEOUT"
        assert runner.events[:4] == ["generate", "request_closed", "unload", "ps"]
        assert state.snapshot()["owner"] == "free"
        await state.close()
    asyncio.run(run())


def test_failed_cleanup_and_manual_recovery(tmp_path):
    async def run():
        initialize(tmp_path)
        runner = Runner()
        runner.delay, runner.fail_unload = 10, True
        state = Lifecycle(Settings(key="k", gpu_directory=str(tmp_path), deadline=.01), runner)
        await state.start()
        with pytest.raises(ServiceError): await state.process(request())
        snapshot = state.snapshot()
        assert snapshot["phase"] == "recovery"
        with pytest.raises(ServiceError): await state.process(request())
        with pytest.raises(ServiceError):
            await state.recover(RecoveryInput(request_id=str(uuid4()), expected_generation=snapshot["generation"]+1, confirm_ollama_restarted=True))
        await state.recover(RecoveryInput(request_id=str(uuid4()), expected_generation=snapshot["generation"], confirm_ollama_restarted=True))
        assert state.snapshot()["owner"] == "free"
        await state.close()
    asyncio.run(run())


def test_restart_loading_not_freed_by_empty_ps(tmp_path):
    async def run():
        initialize(tmp_path)
        old = GpuState(tmp_path, "llm").open()
        old.try_acquire()
        old.close()
        runner = Runner()
        state = Lifecycle(Settings(key="k", gpu_directory=str(tmp_path), watchdog=.01), runner)
        await state.start()
        await asyncio.sleep(.035)
        assert state.recovery and state.snapshot()["owner"] == "llm"
        assert "ps" not in runner.events
        await state.close()
    asyncio.run(run())


def test_idle_new_request_delays_unload(tmp_path):
    async def run():
        initialize(tmp_path)
        runner = Runner()
        state = Lifecycle(Settings(key="k", gpu_directory=str(tmp_path), idle=.04), runner)
        await state.start()
        await state.process(request())
        await asyncio.sleep(.02)
        await state.process(request())
        await asyncio.sleep(.025)
        assert state.snapshot()["owner"] == "llm"
        await asyncio.sleep(.03)
        assert state.snapshot()["owner"] == "free"
        assert runner.events.count("unload") == 1
        await state.close()
    asyncio.run(run())


def test_watchdog_cannot_free_loading_and_busy_is_not_queued(tmp_path):
    async def run():
        initialize(tmp_path)
        runner = Runner()
        runner.delay = .06
        state = Lifecycle(Settings(key="k", gpu_directory=str(tmp_path), watchdog=.01), runner)
        await state.start()
        first = asyncio.create_task(state.process(request()))
        await asyncio.sleep(.02)
        assert state.snapshot()["owner"] == "llm"
        assert "ps" not in runner.events
        with pytest.raises(ServiceError) as error:
            await state.process(request())
        assert error.value.code == "SERVICE_BUSY"
        await first
        await state.close()
    asyncio.run(run())


def test_admission_does_not_cancel_unload_already_in_progress(tmp_path):
    async def run():
        initialize(tmp_path)
        started = asyncio.Event()
        finish = asyncio.Event()
        class SlowRunner(Runner):
            async def unload_all(self):
                started.set()
                await finish.wait()
                await super().unload_all()
        runner = SlowRunner()
        state = Lifecycle(Settings(key="k", gpu_directory=str(tmp_path), idle=.01), runner)
        await state.start()
        await state.process(request())
        await started.wait()
        second = asyncio.create_task(state.process(request()))
        await asyncio.sleep(.01)
        assert not second.done()
        finish.set()
        await second
        assert runner.events.count("generate") == 2
        assert state.snapshot()["owner"] == "llm"
        await state.close()
    asyncio.run(run())


def test_admission_rechecks_recovery_after_failed_idle_cleanup(tmp_path):
    async def run():
        initialize(tmp_path)
        started, finish = asyncio.Event(), asyncio.Event()
        class FailingUnload(Runner):
            async def unload_all(self):
                started.set()
                await finish.wait()
                raise RuntimeError("unconfirmed")
        runner = FailingUnload()
        state = Lifecycle(Settings(key="k", gpu_directory=str(tmp_path), idle=.01), runner)
        await state.start()
        await state.process(request())
        await started.wait()
        second = asyncio.create_task(state.process(request()))
        await asyncio.sleep(.01)
        finish.set()
        with pytest.raises(ServiceError) as error:
            await second
        assert error.value.code == "GPU_BUSY"
        assert runner.events.count("generate") == 1
        assert state.snapshot()["phase"] == "recovery"
        await state.close()
    asyncio.run(run())


def recovery_settings(path, **changes):
    return Settings(key="k", gpu_directory=str(path), control_url="http://ollama:11435",
                    control_key="private-control-key", **changes)


def stale_llm(path):
    initialize(path)
    old = GpuState(path, "llm").open()
    lease = old.try_acquire()
    old.set_phase(lease, "active")
    old.close()


class RestartRunner(Runner):
    def __init__(self):
        super().__init__()
        self.fail_restart = False
        self.proof = None
    async def restart_runtime(self, request_id):
        self.events.append("restart")
        if self.fail_restart:
            raise ServiceError("OLLAMA_RESTART_FAILED")
        self.models = []
        return self.proof if self.proof is not None else {"request_id":request_id,
            "stopped":True, "ready":True, "epoch":str(uuid4())}


def test_automatic_startup_recovery_restarts_before_empty_ps_then_releases(tmp_path, capsys):
    async def run():
        stale_llm(tmp_path)
        runner = RestartRunner()
        state = Lifecycle(recovery_settings(tmp_path), runner)
        await state.start()
        assert runner.events == ["restart", "ps"]
        assert state.snapshot()["owner"] == "free" and not state.recovery
        await state.process(request())
        assert runner.events.count("restart") == 1
        await state.close()
    asyncio.run(run())
    logs = capsys.readouterr().err
    events = [json.loads(line) for line in logs.splitlines()]
    assert {event["event"] for event in events} >= {"gpu_auto_recovery_started", "gpu_auto_recovery_completed"}
    assert all(not any(key.endswith("request_id") for key in event) for event in events)
    assert "private-control-key" not in logs


def test_automatic_failed_restart_keeps_blocked_then_watchdog_recovers(tmp_path):
    async def run():
        stale_llm(tmp_path)
        runner = RestartRunner(); runner.fail_restart = True
        state = Lifecycle(recovery_settings(tmp_path, watchdog=.015), runner)
        await state.start()
        assert state.recovery and state.snapshot()["phase"] == "recovery"
        assert runner.events == ["restart"]
        with pytest.raises(ServiceError) as error:
            await state.process(request())
        assert error.value.code == "GPU_BUSY"
        runner.fail_restart = False
        for _ in range(30):
            if not state.recovery: break
            await asyncio.sleep(.01)
        assert not state.recovery and state.snapshot()["owner"] == "free"
        assert runner.events == ["restart", "restart", "ps"]
        await state.close()
    asyncio.run(run())


def test_automatic_never_restarts_or_frees_whisper_owner(tmp_path):
    async def run():
        initialize(tmp_path)
        whisper = GpuState(tmp_path, "whisper").open()
        lease = whisper.try_acquire()
        runner = RestartRunner()
        state = Lifecycle(recovery_settings(tmp_path, watchdog=.01), runner)
        await state.start()
        await asyncio.sleep(.025)
        assert runner.events == []
        assert state.snapshot() == lease
        await state.close()
        assert whisper.snapshot() == lease
        whisper.release(lease); whisper.close()
    asyncio.run(run())


@pytest.mark.parametrize("proof", [{}, {"stopped":False}, {"stopped":True,"ready":True,"epoch":"bad"}])
def test_invalid_restart_proof_does_not_release(tmp_path, proof):
    async def run():
        stale_llm(tmp_path)
        runner = RestartRunner(); runner.proof = proof
        state = Lifecycle(recovery_settings(tmp_path), runner)
        await state.start()
        assert state.recovery and state.snapshot()["owner"] == "llm"
        assert runner.events == ["restart"]
        await state.close()
    asyncio.run(run())


def test_nonempty_ps_after_restart_does_not_release(tmp_path):
    async def run():
        stale_llm(tmp_path)
        class StillLoaded(RestartRunner):
            async def running(self): return [{"name":"phi4"}]
        state = Lifecycle(recovery_settings(tmp_path), StillLoaded())
        await state.start()
        assert state.recovery and state.snapshot()["phase"] == "recovery"
        await state.close()
    asyncio.run(run())


def test_recovery_cancel_and_shutdown_keep_marker(tmp_path):
    async def run():
        stale_llm(tmp_path)
        entered = asyncio.Event()
        class Blocked(RestartRunner):
            async def restart_runtime(self, request_id):
                entered.set()
                await asyncio.Event().wait()
        state = Lifecycle(recovery_settings(tmp_path), Blocked())
        starting = asyncio.create_task(state.start())
        await entered.wait()
        starting.cancel()
        with pytest.raises(asyncio.CancelledError): await starting
        assert state.recovery and state.snapshot()["phase"] == "recovery"
        await state.close()
        assert GpuState(tmp_path,"llm").snapshot()["phase"] == "recovery"
    asyncio.run(run())


def test_recovery_rejects_changed_lease_without_touching_runtime(tmp_path):
    async def run():
        stale_llm(tmp_path)
        runner = RestartRunner(); runner.fail_restart = True
        state = Lifecycle(recovery_settings(tmp_path, watchdog=.01), runner)
        await state.start()
        original = state.lease
        assert state.gpu.release(original)
        whisper = GpuState(tmp_path,"whisper").open()
        lease = whisper.try_acquire()
        runner.events.clear()
        await asyncio.sleep(.025)
        assert runner.events == [] and state.snapshot() == lease
        assert state.recovery
        await state.close()
        assert whisper.snapshot() == lease
        whisper.release(lease); whisper.close()
    asyncio.run(run())


def test_failed_normal_cleanup_recovers_on_watchdog_when_no_request_running(tmp_path):
    async def run():
        initialize(tmp_path)
        runner = RestartRunner(); runner.delay = .1; runner.fail_unload = True
        state = Lifecycle(recovery_settings(tmp_path, deadline=.01, watchdog=.015), runner)
        await state.start()
        with pytest.raises(ServiceError): await state.process(request())
        assert state.recovery
        for _ in range(30):
            if not state.recovery: break
            await asyncio.sleep(.01)
        assert not state.recovery and state.snapshot()["owner"] == "free"
        assert runner.events.index("request_closed") < runner.events.index("restart")
        await state.close()
    asyncio.run(run())


def test_ownership_change_during_reset_cannot_release_another_generation(tmp_path):
    async def run():
        stale_llm(tmp_path)
        changed = []
        class ChangingOwner(RestartRunner):
            async def restart_runtime(self, request_id):
                proof = await super().restart_runtime(request_id)
                assert state.gpu.release(state.lease)
                whisper = GpuState(tmp_path,'whisper').open()
                changed.append((whisper,whisper.try_acquire()))
                return proof
        state = Lifecycle(recovery_settings(tmp_path),ChangingOwner())
        await state.start()
        whisper,lease = changed[0]
        assert state.recovery and state.snapshot() == lease
        await state.close()
        assert whisper.snapshot() == lease
        whisper.release(lease); whisper.close()
    asyncio.run(run())


def test_automatic_recovery_deadline_retains_lease_and_logs_timeout(tmp_path,capsys):
    async def run():
        stale_llm(tmp_path)
        class NeverReturns(RestartRunner):
            async def restart_runtime(self,request_id): await asyncio.Event().wait()
        state = Lifecycle(recovery_settings(tmp_path,recovery_timeout=.01),NeverReturns())
        await state.start()
        assert state.recovery and state.snapshot()['phase']=='recovery'
        await state.close()
    asyncio.run(run())
    assert 'OLLAMA_RESTART_TIMEOUT' in capsys.readouterr().err
