import asyncio
import json
import sys
from pathlib import Path
from uuid import uuid4
sys.path.insert(0, str((Path(__file__).resolve().parents[3] / "services/llm-server")))
import httpx
from app import create_app
from contracts import GenerateOutput
from settings import Settings
from lifecycle import REQUEST_CONTEXT, log


def test_response_schema_requires_finite_valid_json():
    import pytest
    from contracts import GenerateInput
    with pytest.raises(ValueError):
        GenerateInput(request_id=str(uuid4()), messages=[{"role":"user","content":"input"}], response_format={"default":float("nan")})


class FakeRunner:
    def __init__(self):
        self.calls = 0
        self.closed = False
    async def preflight(self, payload): pass
    async def generate(self, payload):
        self.calls += 1
        return GenerateOutput(request_id=payload.request_id, content=payload.messages[-1].content, model="phi4", done_reason="stop")
    async def unload_all(self): pass
    async def running(self): return []
    async def close(self): self.closed = True


def test_oversized_generated_envelope_logs_bounded_output_not_input(capsys):
    raw = "REJECTED_ENVELOPE\n" + "Я" * 300000
    recording_id = str(uuid4())
    ident = str(uuid4())
    async def run():
        class LargeRunner(FakeRunner):
            async def generate(self, payload):
                return GenerateOutput(request_id=payload.request_id, content=raw,
                                      model="phi4", done_reason="stop")
        api = create_app(Settings(key="PRIVATE_TEST_KEY", gpu_mode="dedicated"), LargeRunner())
        async with api.router.lifespan_context(api), httpx.AsyncClient(
                transport=httpx.ASGITransport(app=api), base_url="http://test") as client:
            response = await client.post("/v1/generate", json={"request_id": ident,
                "messages": [{"role": "user", "content": "PRIVATE_INPUT_VALUE"}]},
                headers={"Authorization": "Bearer PRIVATE_TEST_KEY", "X-Recording-ID": recording_id})
            assert response.status_code == 502
            assert response.json()["error"]["code"] == "INVALID_MODEL_OUTPUT"
            assert response.json()["request_id"] == ident
            assert "REJECTED_ENVELOPE" not in response.text
    asyncio.run(run())
    lines = [json.loads(line) for line in capsys.readouterr().err.splitlines()]
    rejected = [line for line in lines if line["event"] == "model_output_rejected"]
    assert len(rejected) == 1
    event = rejected[0]
    assert event["model_output"].startswith("REJECTED_ENVELOPE\n")
    assert len(event["model_output"].encode()) <= 65536
    assert event["model_output_bytes"] == len(raw.encode())
    assert event["model_output_truncated"] is True
    assert event["reason"] == "response_too_large" and event["stage"] == "gateway_response"
    assert event["recording_id"] == recording_id and "request_id" not in event
    assert event["level"] == "error" and event["service"] == "llm-gateway"
    assert ident not in json.dumps(lines)
    assert "PRIVATE_INPUT_VALUE" not in json.dumps(lines) and "PRIVATE_TEST_KEY" not in json.dumps(lines)


def payload(**updates):
    return {"request_id": str(uuid4()), "messages": [{"role":"user","content":"Не удалять 12 файлов."}], **updates}


def test_contract_and_auth(capsys):
    asyncio.run(contract_and_auth())
    logs = capsys.readouterr().err
    assert "test-key" not in logs and "Не удалять 12 файлов" not in logs


async def contract_and_auth():
    runner = FakeRunner()
    app = create_app(Settings(key="test-key", gpu_mode="dedicated"), runner)
    async with app.router.lifespan_context(app), httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
        assert (await client.get("/health")).status_code == 200
        assert (await client.get("/openapi.json")).status_code == 200
        assert (await client.post("/v1/generate", json=payload())).status_code == 401
        client.headers["Authorization"] = "Bearer test-key"
        data = payload()
        response = await client.post("/v1/generate", json=data)
        assert response.status_code == 200, response.text
        assert response.json() == {"request_id":data["request_id"],"content":"Не удалять 12 файлов.","model":"phi4","done_reason":"stop","mock":False}
        for data in (payload(extra=1), payload(request_id="bad"), payload(messages=[]), payload(messages=[{"role":"tool","content":"x"}]),
                     payload(options={"num_ctx":32768}), payload(options={"num_predict":8192}), payload(options={"temperature":3}),
                     payload(options={"num_ctx":128,"num_predict":128}), payload(response_format=[]), payload(model="other")):
            assert (await client.post("/v1/generate", json=data)).status_code == 422
        assert (await client.post("/v2/process", json={"mode":"task"})).status_code == 404
        assert (await client.post("/v1/generate", json=payload(messages=[{"role":"user","content":"я"*32769}]))).status_code == 413
        assert (await client.post("/v1/generate", content=b"x"*524289)).status_code == 413
        assert runner.calls == 1
    assert runner.closed


def test_http_disconnect_reaches_generation_before_deadline():
    import json
    async def run():
        entered, closed = asyncio.Event(), asyncio.Event()
        class WaitingRunner(FakeRunner):
            async def generate(self, payload):
                entered.set()
                try:
                    await asyncio.Event().wait()
                finally:
                    closed.set()
        runner = WaitingRunner()
        app = create_app(Settings(key="k", gpu_mode="dedicated", deadline=6), runner)
        incoming, sent = asyncio.Queue(), []
        body = json.dumps(payload()).encode()
        await incoming.put({"type":"http.request", "body":body, "more_body":False})
        async def receive(): return await incoming.get()
        async def send(message): sent.append(message)
        scope = {"type":"http", "asgi":{"version":"3.0"}, "http_version":"1.1", "method":"POST",
                 "path":"/v1/generate", "raw_path":b"/v1/generate", "query_string":b"", "scheme":"http",
                 "headers":[(b"authorization",b"Bearer k"),(b"content-type",b"application/json")],
                 "server":("test",80), "client":("test",123)}
        async with app.router.lifespan_context(app):
            request = asyncio.create_task(app(scope, receive, send))
            await asyncio.wait_for(entered.wait(), 1)
            await incoming.put({"type":"http.disconnect"})
            await asyncio.wait_for(closed.wait(), .5)
            await asyncio.wait_for(request, 1)
            assert next(m["status"] for m in sent if m["type"] == "http.response.start") == 503
    asyncio.run(run())


def test_repeated_parent_cancellation_does_not_cancel_cleanup():
    from app import cancel_and_join
    async def run():
        active, cleanup, finish = asyncio.Event(), asyncio.Event(), asyncio.Event()
        completed = []
        async def operation():
            active.set()
            try:
                await asyncio.Event().wait()
            finally:
                cleanup.set()
                await finish.wait()
                completed.append(True)
        worker = asyncio.create_task(operation())
        await active.wait()
        join = asyncio.create_task(cancel_and_join(worker))
        await cleanup.wait()
        join.cancel()
        await asyncio.sleep(0)
        join.cancel()
        await asyncio.sleep(0)
        assert not worker.done()
        finish.set()
        await asyncio.wait_for(join, 1)
        assert completed == [True]
    asyncio.run(run())


def test_recording_correlation_covers_generation_transport_errors_and_clears(capsys):
    from contracts import ServiceError
    async def run():
        class LoggingRunner(FakeRunner):
            async def generate(self, payload):
                log("test_runner_processing")
                if payload.messages[-1].content == "private error text":
                    raise ServiceError("MODEL_OOM")
                return await super().generate(payload)
        app = create_app(Settings(key="private-key", gpu_mode="dedicated", idle=.01), LoggingRunner())
        recording = str(uuid4())
        async with app.router.lifespan_context(app), httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
            for content, status in [("private success text", 200), ("private error text", 503)]:
                data = payload(messages=[{"role":"user", "content":content}])
                result = await client.post("/v1/generate", json=data,
                    headers={"Authorization":"Bearer private-key", "X-Recording-ID":recording.upper()})
                assert result.status_code == status
                assert "recording_id" not in result.json()
                assert REQUEST_CONTEXT.get() == {}
                if status == 200:
                    await asyncio.sleep(.03)
            await asyncio.sleep(.03)
            await client.get("/health")
        return recording
    recording = asyncio.run(run())
    raw = capsys.readouterr().err
    events = [json.loads(line) for line in raw.splitlines()]
    for event in events:
        if event["event"] in ("generation_started", "generation_finished", "test_runner_processing") or event.get("route") == "/v1/generate":
            assert event["recording_id"] == recording
        if event.get("route") == "/health":
            assert "recording_id" not in event
    assert any(e.get("phase") == "unloading" and "recording_id" not in e for e in events)
    assert {e["outcome"] for e in events if e["event"] == "generation_finished"} == {"success", "error"}
    assert "private-key" not in raw and "private success text" not in raw and "private error text" not in raw


def test_optional_recording_header_is_uuid_only_and_backwards_compatible(capsys):
    async def run():
        app = create_app(Settings(key="k", gpu_mode="dedicated"), FakeRunner())
        async with app.router.lifespan_context(app), httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
            for value in (None, "private-malformed-header", "x"*1000):
                headers = {"Authorization":"Bearer k"}
                if value is not None:
                    headers["X-Recording-ID"] = value
                assert (await client.post("/v1/generate", json=payload(), headers=headers)).status_code == 200
    asyncio.run(run())
    raw = capsys.readouterr().err
    assert "private-malformed-header" not in raw
    assert all("recording_id" not in json.loads(line) for line in raw.splitlines())


def test_concurrent_requests_keep_recording_context_isolated(capsys):
    async def run():
        entered, finish = asyncio.Event(), asyncio.Event()
        class BlockingRunner(FakeRunner):
            async def generate(self, payload):
                entered.set()
                await finish.wait()
                log("test_runner_after_wait")
                return await super().generate(payload)
        app = create_app(Settings(key="k", gpu_mode="dedicated"), BlockingRunner())
        first, second = payload(), payload()
        recordings = [str(uuid4()), str(uuid4())]
        async with app.router.lifespan_context(app), httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
            request = asyncio.create_task(client.post("/v1/generate", json=first,
                headers={"Authorization":"Bearer k", "X-Recording-ID":recordings[0]}))
            await asyncio.wait_for(entered.wait(), 1)
            try:
                rejected = await client.post("/v1/generate", json=second,
                    headers={"Authorization":"Bearer k", "X-Recording-ID":recordings[1]})
                assert rejected.status_code == 503 and rejected.json()["error"]["code"] == "SERVICE_BUSY"
                assert rejected.json()["request_id"] == second["request_id"]
            finally:
                finish.set()
            response = await request
            assert response.status_code == 200 and response.json()["request_id"] == first["request_id"]
            assert REQUEST_CONTEXT.get() == {}
        return {first["request_id"]: recordings[0], second["request_id"]: recordings[1]}
    expected = asyncio.run(run())
    events = [json.loads(line) for line in capsys.readouterr().err.splitlines()]
    generation = [e for e in events if e["event"] in ("generation_started", "generation_finished", "test_runner_after_wait")]
    assert len(generation) == 5
    first, second = expected.values()
    assert [(e["event"], e["recording_id"]) for e in generation] == [
        ("generation_started", first), ("generation_started", second),
        ("generation_finished", second), ("test_runner_after_wait", first), ("generation_finished", first),
    ]
    assert not any(key in json.dumps(events) for key in expected)
    assert all(not any(key.endswith("request_id") for key in event) for event in events)
