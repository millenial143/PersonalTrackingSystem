"""Synthetic subprocess/control tests: no Docker, GPU, model or private content."""
from concurrent.futures import ThreadPoolExecutor
from functools import wraps
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import threading
import time
from uuid import uuid4

import pytest

sys.path.insert(0, str((Path(__file__).resolve().parents[3] / "services/llm-server")))
import ollama_supervisor as module
from ollama_supervisor import ResetFailed, Supervisor, identity, make_server


def isolated(function):
    # Subreaping/descendant termination must never act on the caller's pytest
    # process tree (other test fixtures may own independent subprocesses).
    @wraps(function)
    def run(*args, **kwargs):
        if os.environ.get("PTS_SUPERVISOR_TEST_CHILD") == "1":
            return function(*args, **kwargs)
        env = dict(os.environ, PTS_SUPERVISOR_TEST_CHILD="1")
        result = subprocess.run([sys.executable, "-m", "pytest", "-q",
                                 __file__ + "::" + function.__name__],
                                env=env, capture_output=True, text=True, timeout=30)
        assert result.returncode == 0, result.stdout + result.stderr
    return run


def command():
    return [sys.executable, "-c", "import time; time.sleep(120)"]


def wait(check):
    end = time.monotonic() + 3
    while time.monotonic() < end:
        value = check()
        if value:
            return value
        time.sleep(.01)
    raise AssertionError("synthetic process did not become ready")


@isolated
def test_restart_reaps_term_ignoring_descendants_in_different_session(tmp_path):
    path = tmp_path / "child.pid"
    child = "import signal,time; signal.signal(signal.SIGTERM,signal.SIG_IGN); time.sleep(120)"
    parent = (
        "import subprocess,sys,time,signal; "
        "signal.signal(signal.SIGTERM,signal.SIG_IGN); "
        f"p=subprocess.Popen([sys.executable,'-c',{child!r}],start_new_session=True); "
        f"open({str(path)!r},'w').write(str(p.pid)); time.sleep(120)"
    )
    state = Supervisor([sys.executable, "-c", parent], term_timeout=.1,
                       kill_timeout=1, ready_timeout=.1, probe=lambda: True)
    state.start()
    first = state.process.pid
    grandchild = wait(lambda: int(path.read_text()) if path.exists() and path.read_text() else None)
    old_identity = identity(grandchild)
    try:
        result = state.restart(str(uuid4()))
        assert result["stopped"] is True and result["ready"] is True
        assert identity(first) is None
        assert identity(grandchild) != old_identity
        assert state.process.pid != first
    finally:
        state.close()


@isolated
def test_reset_replay_never_restarts_current_process_and_rejects_stale_receipt():
    state = Supervisor(command(), term_timeout=.1, kill_timeout=1, probe=lambda: True)
    state.start()
    try:
        first_id = str(uuid4())
        result = state.restart(first_id)
        pid = state.process.pid
        assert state.restart(first_id) == result
        assert state.process.pid == pid
        state.restart(str(uuid4()))
        newer = state.process.pid
        with pytest.raises(ResetFailed, match="stale receipt"):
            state.restart(first_id)
        assert state.process.pid == newer
    finally:
        state.close()


@isolated
def test_libc_pidfd_fallback_when_python_omits_linux_wrappers(monkeypatch):
    monkeypatch.delattr(os, "pidfd_open", raising=False)
    monkeypatch.delattr(signal, "pidfd_send_signal", raising=False)
    state = Supervisor(command(), term_timeout=.1, kill_timeout=1, probe=lambda: True)
    state.start()
    previous = state.process.pid
    try:
        assert state.restart(str(uuid4()))["stopped"] is True
        assert identity(previous) is None
    finally:
        state.close()


@isolated
def test_failed_readiness_never_returns_release_proof_and_can_retry():
    ready = False
    state = Supervisor(command(), term_timeout=.1, kill_timeout=1,
                       ready_timeout=.05, probe=lambda: ready)
    state.start()
    try:
        ident = str(uuid4())
        with pytest.raises(ResetFailed):
            state.restart(ident)
        assert ident not in state.receipts
        ready = True
        assert state.restart(ident)["ready"] is True
    finally:
        state.close()


@isolated
def test_stop_failure_does_not_spawn_new_process(monkeypatch):
    state = Supervisor(command(), probe=lambda: True)
    state.start()
    pid = state.process.pid
    original = state._stop
    def fail():
        raise ResetFailed("still running")
    monkeypatch.setattr(state, "_stop", fail)
    try:
        with pytest.raises(ResetFailed):
            state.restart(str(uuid4()))
        assert state.process.pid == pid
        assert not state.receipts
    finally:
        monkeypatch.setattr(state, "_stop", original)
        state.close()


@isolated
def test_restarts_are_serialized_and_receipt_cap_fails_closed(monkeypatch):
    state = Supervisor(command(), term_timeout=.1, kill_timeout=1, probe=lambda: True)
    state.start()
    try:
        ident = str(uuid4())
        with ThreadPoolExecutor(max_workers=2) as pool:
            results = list(pool.map(state.restart, [ident, ident]))
        assert results[0] == results[1]
        assert len(state.receipts) == 1
        monkeypatch.setattr(module, "RECEIPT_LIMIT", 1)
        current = state.process.pid
        with pytest.raises(ResetFailed, match="capacity"):
            state.restart(str(uuid4()))
        assert state.process.pid == current
    finally:
        state.close()


@isolated
def test_control_http_auth_validation_and_no_arbitrary_command(capsys):
    import http.client
    state = Supervisor(command(), term_timeout=.1, kill_timeout=1, probe=lambda: True)
    state.start()
    server = None
    def request(path, body=None, key="private-control-key", method="POST"):
        conn = http.client.HTTPConnection(*server.server_address, timeout=3)
        encoded = json.dumps(body).encode() if isinstance(body, dict) else body
        headers = {"Content-Type": "application/json", "Authorization": "Bearer " + key}
        try:
            conn.request(method, path, body=encoded, headers=headers)
            response = conn.getresponse()
            return response.status, json.loads(response.read())
        finally:
            conn.close()
    try:
        server = make_server(state, "private-control-key", ("127.0.0.1", 0))
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        pid = state.process.pid
        assert request("/health", method="GET")[0] == 200
        assert request("/restart", {"request_id": str(uuid4())}, key="wrong")[0] == 401
        for value in ({"request_id": "invalid"}, {"request_id": str(uuid4()), "command": "bad"},
                      b'{"request_id":"a","request_id":"b"}', b"x" * 1025):
            assert request("/restart", value)[0] == 400
        assert state.process.pid == pid
        ident = str(uuid4())
        status, result = request("/restart", {"request_id": ident})
        assert status == 200 and result["request_id"] == ident
        assert request("/restart", {"request_id": ident}) == (200, result)
        assert request("/other", {"request_id": ident})[0] == 404
    finally:
        if server is not None:
            server.shutdown()
            server.server_close()
        state.close()
    lines = capsys.readouterr().err
    lifecycle = [event for line in lines.splitlines() if line.startswith("{")
                 and (event := json.loads(line))["event"] == "ollama_restart_completed"]
    assert len(lifecycle) == 1
    assert lifecycle[0]["service"] == "ollama-supervisor" and lifecycle[0]["level"] == "info"
    assert lifecycle[0]["timestamp"].endswith("Z") and "request_id" not in lifecycle[0]
    assert ident not in lines and lifecycle[0]["epoch"] == result["epoch"]
    assert "private-control-key" not in capsys.readouterr().err
