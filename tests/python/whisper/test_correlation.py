"""Request correlation checks without GPU, audio decoding, or NumPy."""
import asyncio
import httpx
import importlib.util
from pathlib import Path
import sys

SOURCE_DIR = Path(__file__).resolve().parents[3] / "services/whisper"
sys.path.insert(0, str(SOURCE_DIR))
SPEC = importlib.util.spec_from_file_location("pts_whisper_correlation", SOURCE_DIR.joinpath("app.py"))
app = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(app)

def test_recording_correlation_in_runtime_and_errors_is_cleared(monkeypatch, capsys):
    from datetime import datetime
    import json
    from uuid import uuid4
    monkeypatch.setenv("PTS_ASR_KEY", "isolated-test-key")
    seen = []
    class Runtime:
        async def transcribe(self, _source, _output):
            seen.append(dict(app.REQUEST_CONTEXT.get()))
            app.log("test_runtime_processing")
            return {"text":"private transcript"}
    monkeypatch.setattr(app, "RUNTIME", Runtime())
    request_id, recording_id = str(uuid4()), str(uuid4())
    headers = {"Authorization":"Bearer isolated-test-key", "Content-Type":"audio/mpeg",
               "X-Request-ID":request_id, "X-Recording-ID":recording_id}
    async def post(content, headers):
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app.app), base_url="http://test") as client:
            return await client.post("/v1/transcribe", content=content, headers=headers)
    assert asyncio.run(post(b"private audio", headers)).status_code == 200
    assert asyncio.run(post(b"", headers)).status_code == 422
    correlated = [json.loads(line) for line in capsys.readouterr().err.splitlines()]
    assert seen == [{"request_id": request_id, "recording_id": recording_id}]
    assert {e["event"] for e in correlated} >= {"test_runtime_processing", "asr_request_failed"}
    for event in correlated:
        assert list(event)[:5] == ["timestamp", "level", "service", "event", "message"]
        assert event["recording_id"] == recording_id and request_id not in json.dumps(event)
        assert "request_id" not in event and event["service"] == "whisper"
        assert event["timestamp"].endswith("Z") and datetime.fromisoformat(event["timestamp"]).utcoffset().total_seconds() == 0
    assert {e["status"]: e["level"] for e in correlated if e["event"] == "http_request_finished"} == {200: "info", 422: "error"}
    headers.update({"X-Request-ID":"private invalid id", "X-Recording-ID":"private invalid id"})
    assert asyncio.run(post(b"", headers)).status_code == 422
    raw = capsys.readouterr().err
    assert "private invalid id" not in raw
    for event in map(json.loads, raw.splitlines()):
        assert "recording_id" not in event and "request_id" not in event
    assert app.REQUEST_CONTEXT.get() == {}
    assert "private audio" not in str(correlated) and "private transcript" not in str(correlated)


def test_load_diagnostic_does_not_change_public_error(monkeypatch):
    from model_runtime import ProcessingError
    monkeypatch.setenv("PTS_ASR_KEY", "isolated-test-key")
    class Runtime:
        async def transcribe(self, _source, _output):
            app.log("model_worker_failed", error_code="MODEL_LOAD_FAILED",
                    exception_type="RuntimeError", exception_message="private diagnostic")
            raise ProcessingError("ASR_UNAVAILABLE")
    monkeypatch.setattr(app, "RUNTIME", Runtime())
    async def post():
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app.app), base_url="http://test") as client:
            return await client.post("/v1/transcribe", content=b"synthetic audio", headers={
                "Authorization": "Bearer isolated-test-key", "Content-Type": "audio/mpeg"})
    response = asyncio.run(post())
    assert response.status_code == 503
    assert response.json() == {"error": {"code": "ASR_UNAVAILABLE", "message": "Speech processing failed", "retryable": True}}
    assert "private diagnostic" not in response.text and "MODEL_LOAD_FAILED" not in response.text
