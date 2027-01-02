"""Real child process/fake model tests. No CUDA, network, Docker or downloads."""
import asyncio
import fcntl
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

import pytest
from gpu_state import GpuState, initialize
from model_runtime import ModelRuntime, ProcessingError

SOURCE_DIR = Path(__file__).resolve().parents[3] / "services/whisper"


async def eventually(predicate, timeout=3):
    deadline = asyncio.get_running_loop().time() + timeout
    while not predicate():
        if asyncio.get_running_loop().time() >= deadline:
            raise AssertionError("Expected runtime state was not reached")
        await asyncio.sleep(.002)


@pytest.fixture
def fake_command(tmp_path):
    script = tmp_path / "fake_worker.py"
    script.write_text('''
import sys,time,signal,os
from pathlib import Path
sys.path.insert(0, ''' + repr(str(SOURCE_DIR)) + ''')
import worker

def load():
    if os.environ.get("FAKE_LOAD_ERROR"):
        if os.environ.get("FAKE_LOAD_CUDA"):
            raise worker.CudaUnavailable(os.environ["FAKE_LOAD_ERROR"])
        raise RuntimeError(os.environ["FAKE_LOAD_ERROR"])
    if os.environ.get("FAKE_IGNORE_TERM"):
        signal.signal(signal.SIGTERM, signal.SIG_IGN)

def transcribe(source, output):
    text=source.read_text()
    if text.startswith("sleep:"):
        time.sleep(float(text.split(":")[1]))
    if text == "bad":
        raise ValueError()
    return {"text":"synthetic", "language":"ru", "model":"fake", "duration_seconds":1}
worker.load_model=load
worker.decode_and_transcribe=transcribe
worker.main()
''')
    return [sys.executable, str(script)]


def runtime(tmp_path, fake_command, **kwargs):
    directory = tmp_path / "gpu"
    initialize(directory)
    return ModelRuntime(GpuState(directory, "whisper"), worker_command=fake_command,
                        idle_seconds=kwargs.pop("idle_seconds", .08), wait_seconds=.12,
                        poll_seconds=.01, stop_seconds=.2, **kwargs)


@pytest.mark.parametrize("cuda_failure", [False, True])
def test_load_failure_logs_bounded_correlated_diagnostic_and_frees_gpu(tmp_path, fake_command, monkeypatch, capsys, cuda_failure):
    from model_runtime import REQUEST_CONTEXT
    monkeypatch.setenv("PTS_ASR_ENGINE", "openai")
    monkeypatch.setenv("PTS_ASR_MODEL", "medium")
    monkeypatch.setenv("PTS_ASR_KEY", "isolated-secret")
    if cuda_failure:
        monkeypatch.setenv("FAKE_LOAD_CUDA", "1")
    monkeypatch.setenv("FAKE_LOAD_ERROR", "checkpoint checksum failed isolated-secret "
                       "https://user:password@example.test/model?token=hidden-query "
                       "Bearer hidden-bearer pts_hiddenkey " + "x" * 10000)
    async def scenario():
        manager = runtime(tmp_path, fake_command)
        await manager.open()
        token = REQUEST_CONTEXT.set({"request_id": "load-request", "recording_id": "load-recording"})
        try:
            with pytest.raises(ProcessingError, match="ASR_UNAVAILABLE"):
                await manager.transcribe(tmp_path / "unused.mp3", tmp_path / "unused.f32")
            assert manager.process is None
            assert manager.state.snapshot()["owner"] == "free"
        finally:
            REQUEST_CONTEXT.reset(token)
            await manager.close()
    asyncio.run(scenario())
    raw = capsys.readouterr().err
    events = [json.loads(line) for line in raw.splitlines()]
    failures = [event for event in events if event["event"] == "model_worker_failed"]
    assert len(failures) == 1
    failure = failures[0]
    assert failure["error_code"] == ("CUDA_UNAVAILABLE" if cuda_failure else "MODEL_LOAD_FAILED")
    assert failure["recording_id"] == "load-recording" and failure["level"] == "error"
    assert "request_id" not in failure and "load-request" not in raw
    assert failure["engine"] == "openai" and failure["model"] == "medium"
    assert failure["exception_type"] == ("CudaUnavailable" if cuda_failure else "RuntimeError")
    assert failure["exception_message"].startswith("checkpoint checksum failed")
    assert len(failure["exception_message"]) <= 2048
    assert failure["traceback"][-1]["function"] == "load"
    assert failure["traceback"][-1]["line"] > 0
    assert len(failure["traceback"]) <= 12
    for secret in ("isolated-secret", "user:password", "hidden-query", "hidden-bearer", "pts_hiddenkey"):
        assert secret not in raw
    assert REQUEST_CONTEXT.get() == {}


def test_lazy_load_idle_reuse_and_confirmed_exit_before_free(tmp_path, fake_command):
    async def scenario():
        manager = runtime(tmp_path, fake_command, idle_seconds=.15)
        await manager.open()
        assert manager.model_state == "unloaded" and manager.process is None
        source = tmp_path / "synthetic.mp3"; source.write_text("test")
        try:
            await manager.transcribe(source, tmp_path / "out")
            first = manager.process
            await asyncio.sleep(.02)
            await manager.transcribe(source, tmp_path / "out")
            assert manager.process is first and first.returncode is None
            assert manager.state.snapshot()["owner"] == "whisper"
            await eventually(lambda: manager.model_state == "unloaded")
            assert first.returncode is not None
            assert manager.process is None and manager.model_state == "unloaded"
            assert manager.state.snapshot()["owner"] == "free"
            await manager.transcribe(source, tmp_path / "out")
            assert manager.process is not first
        finally:
            await manager.close()
    asyncio.run(scenario())


def test_busy_foreign_owner_is_bounded_and_not_cleared(tmp_path, fake_command):
    async def scenario():
        manager = runtime(tmp_path, fake_command)
        await manager.open()
        owner = GpuState(tmp_path / "gpu", "llm").open(); lease = owner.try_acquire()
        source = tmp_path / "synthetic.mp3"; source.write_text("test")
        try:
            with pytest.raises(ProcessingError, match="GPU_BUSY"):
                await manager.transcribe(source, tmp_path / "out")
            assert owner.snapshot()["owner_instance_id"] == lease["owner_instance_id"]
            assert manager.process is None
        finally:
            owner.release(lease); owner.close()
            await manager.close()
    asyncio.run(scenario())


def test_force_kill_before_free_and_unload_boundary(tmp_path, fake_command, monkeypatch):
    monkeypatch.setenv("FAKE_IGNORE_TERM", "1")
    async def scenario():
        manager = runtime(tmp_path, fake_command, idle_seconds=.02)
        await manager.open()
        source = tmp_path / "synthetic.mp3"; source.write_text("test")
        try:
            await manager.transcribe(source, tmp_path / "out")
            first = manager.process
            await eventually(lambda: manager.model_state == "unloading")
            assert manager.state.snapshot()["owner"] == "whisper"
            await manager.transcribe(source, tmp_path / "out")
            assert first.returncode == -signal.SIGKILL
            assert manager.process is not first
        finally:
            await manager.close()
    asyncio.run(scenario())


def test_stale_own_marker_recovers_only_when_worker_guard_free(tmp_path, fake_command):
    async def scenario():
        manager = runtime(tmp_path, fake_command)
        old = GpuState(tmp_path / "gpu", "whisper").open(); old.try_acquire(); old.close()
        guard = os.open(tmp_path / "gpu" / "whisper.worker.lock", os.O_RDWR | os.O_CREAT, 0o666)
        fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
        try:
            await manager.open()
            assert manager.model_state == "recovery"
            assert manager.state.snapshot()["owner"] == "whisper"
            os.close(guard); guard = None
            manager._recover()
            assert manager.state.snapshot()["owner"] == "free"
        finally:
            if guard is not None: os.close(guard)
            await manager.close()
    asyncio.run(scenario())


def test_parent_death_kills_worker_and_guard_proves_exit(tmp_path, fake_command):
    directory = tmp_path / "gpu"; initialize(directory)
    script = tmp_path / "parent.py"
    script.write_text('''
import asyncio,sys
from pathlib import Path
sys.path.insert(0, ''' + repr(str(SOURCE_DIR)) + ''')
from model_runtime import ModelRuntime
from gpu_state import GpuState
async def main():
    m=ModelRuntime(GpuState(sys.argv[1],"whisper"),worker_command=''' + repr(fake_command) + ''',idle_seconds=1000)
    await m.open()
    await m.transcribe(Path(sys.argv[2]),Path(sys.argv[3]))
    print(m.process.pid,flush=True)
    await asyncio.sleep(1000)
asyncio.run(main())
''')
    source = tmp_path / "synthetic.mp3"; source.write_text("test")
    parent = subprocess.Popen([sys.executable, str(script), str(directory), str(source), str(tmp_path / "out")],
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    guard = None
    try:
        worker_pid = int(parent.stdout.readline())
        parent.kill(); parent.wait(timeout=5)
        guard = os.open(directory / "whisper.worker.lock", os.O_RDWR)
        deadline = time.monotonic() + 5
        while True:
            try:
                fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() > deadline:
                    pytest.fail("Orphan model worker retained GPU guard")
                time.sleep(.01)
        assert json.loads((directory / "state.json").read_text())["owner"] == "whisper"
        # A zombie has exited too; the kernel releases locks only on exit/close.
        proc = Path(f"/proc/{worker_pid}/stat")
        if proc.exists():
            assert proc.read_text().split()[2] == "Z"
    finally:
        if parent.poll() is None:
            parent.kill(); parent.wait(timeout=5)
        if guard is not None: os.close(guard)


def test_unconfirmed_stop_never_releases_owner(tmp_path, fake_command):
    class UnconfirmedProcess:
        returncode = None
        def terminate(self): pass
        def kill(self): pass
        async def wait(self): await asyncio.sleep(10)
    async def scenario():
        manager = runtime(tmp_path, fake_command)
        await manager.open()
        manager.lease = manager.state.try_acquire()
        manager.process = UnconfirmedProcess()
        try:
            assert await manager._stop() is False
            state = manager.state.snapshot()
            assert state["owner"] == "whisper" and state["phase"] == "recovery"
        finally:
            manager.state.close()
    asyncio.run(scenario())


def test_missing_handle_with_live_worker_guard_never_releases(tmp_path, fake_command):
    async def scenario():
        manager = runtime(tmp_path, fake_command)
        await manager.open()
        manager.lease = manager.state.try_acquire()
        guard = manager._guard()
        try:
            assert await manager._stop() is False
            assert manager.state.snapshot()["owner"] == "whisper"
        finally:
            os.close(guard)
            await manager.close()
    asyncio.run(scenario())


def test_corrupt_state_still_terminates_model_worker(tmp_path, fake_command):
    async def scenario():
        manager = runtime(tmp_path, fake_command, idle_seconds=1000)
        await manager.open()
        source = tmp_path / "synthetic.mp3"; source.write_text("test")
        await manager.transcribe(source, tmp_path / "out")
        process = manager.process
        (manager.state.directory / "state.json").write_text("corrupt")
        try:
            manager._cancel_idle(reason="test")
            assert await manager._stop() is False
            assert process.returncode is not None
            assert (manager.state.directory / "state.json").read_text() == "corrupt"
        finally:
            manager.state.close()
    asyncio.run(scenario())
