"""Local temporary filesystem/process ownership tests; never personal data/GPU."""
import json
from pathlib import Path
import subprocess
import sys
import time

import pytest
from gpu_state import GpuState, GpuStateInvalid, GpuInstanceBusy, initialize

SOURCE_DIR = Path(__file__).resolve().parents[3] / "services/whisper"


def test_ownership_generation_cas_and_lifetime(tmp_path):
    initialize(tmp_path)
    a = GpuState(tmp_path, "whisper").open()
    b = GpuState(tmp_path, "llm").open()
    try:
        with pytest.raises(GpuInstanceBusy):
            GpuState(tmp_path, "whisper").open()
        first = a.try_acquire()
        assert first["generation"] == 1 and b.try_acquire() is None
        assert a.set_phase(first, "idle")["phase"] == "idle"
        assert a.release(first)
        second = a.try_acquire()
        assert second["generation"] == 2
        assert not a.release(first)
        assert a.snapshot()["owner"] == "whisper"
        assert a.release(second)
        assert b.try_acquire()["owner"] == "llm"
        with pytest.raises(GpuInstanceBusy):
            initialize(tmp_path)
    finally:
        a.close(); b.close()


@pytest.mark.parametrize("corruption", [None, "{", '{}', '{"owner":"free"}', '[]'])
def test_invalid_missing_state_never_becomes_free(tmp_path, corruption):
    if corruption is not None:
        (tmp_path / "state.json").write_text(corruption)
    with pytest.raises(GpuStateInvalid):
        GpuState(tmp_path, "whisper").open()
    if corruption is not None:
        with pytest.raises(GpuStateInvalid):
            initialize(tmp_path)
        assert (tmp_path / "state.json").read_text() == corruption


@pytest.mark.parametrize("field,value", [("phase", "unknown"), ("phase", "active"), ("generation", True), ("owner_instance_id", "bad"), ("gpu_id", "other")])
def test_malformed_fields_fail_closed(tmp_path, field, value):
    initialize(tmp_path)
    data = json.loads((tmp_path / "state.json").read_text())
    data[field] = value
    (tmp_path / "state.json").write_text(json.dumps(data))
    with pytest.raises(GpuStateInvalid):
        GpuState(tmp_path, "whisper").snapshot()


def test_process_crash_keeps_marker_and_stable_lock_inode(tmp_path):
    initialize(tmp_path)
    inode = (tmp_path / "transition.lock").stat().st_ino
    code = "from gpu_state import GpuState; import sys,os; s=GpuState(sys.argv[1],'llm').open(); s.try_acquire(); os._exit(0)"
    subprocess.run([sys.executable, "-c", code, str(tmp_path)], cwd=SOURCE_DIR, check=True)
    a = GpuState(tmp_path, "whisper").open()
    b = GpuState(tmp_path, "llm").open()
    try:
        assert a.try_acquire() is None
        stale = b.snapshot()
        lease = b.adopt(stale["generation"])
        assert lease["phase"] == "recovery" and lease["generation"] > stale["generation"]
        assert b.release(lease)
        assert a.try_acquire()
        assert (tmp_path / "transition.lock").stat().st_ino == inode
    finally:
        a.close(); b.close()


def test_cross_process_roles_cannot_acquire_simultaneously(tmp_path):
    initialize(tmp_path)
    code = """
from gpu_state import GpuState
import sys,time
s=GpuState(sys.argv[1],sys.argv[2]).open()
print('ready',flush=True)
sys.stdin.readline()
lease=s.try_acquire()
print('owned' if lease else 'busy',flush=True)
sys.stdin.readline()
s.close()
"""
    processes = [subprocess.Popen([sys.executable, "-c", code, str(tmp_path), role], cwd=SOURCE_DIR,
                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) for role in ("whisper", "llm")]
    try:
        for process in processes:
            assert process.stdout.readline().strip() == "ready"
        for process in processes:
            process.stdin.write("go\n"); process.stdin.flush()
        assert sorted(process.stdout.readline().strip() for process in processes) == ["busy", "owned"]
    finally:
        for process in processes:
            process.communicate("stop\n", timeout=5)


@pytest.mark.parametrize("name", ["state.json", "transition.lock", "llm.instance.lock", "whisper.instance.lock", "whisper.worker.lock"])
def test_initializer_never_repairs_missing_existing_protocol_files(tmp_path, name):
    initialize(tmp_path)
    (tmp_path / name).unlink()
    with pytest.raises(GpuStateInvalid):
        initialize(tmp_path)
    assert not (tmp_path / name).exists()
