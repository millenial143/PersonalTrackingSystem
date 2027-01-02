"""Rejected output is explicit diagnostics; successful/private input stays absent."""
import asyncio
import json
import sys
from pathlib import Path
from uuid import uuid4

import httpx
import pytest

sys.path.insert(0, str((Path(__file__).resolve().parents[3] / "services/llm-server")))
from contracts import GenerateInput, ServiceError
from lifecycle import REQUEST_CONTEXT
from output_log import OUTPUT_LOG_LIMIT, rejected_output
from runner import OllamaRunner
from settings import Settings


def events(capsys):
    return [json.loads(line) for line in capsys.readouterr().err.splitlines()]


def request():
    return GenerateInput(request_id=str(uuid4()), messages=[
        {"role": "system", "content": "PRIVATE_INPUT_PROMPT"},
        {"role": "user", "content": "PRIVATE_INPUT_TRANSCRIPT"}])


async def generate(raw, *, status=200):
    runner = OllamaRunner(Settings(key="PRIVATE_API_KEY", gpu_mode="dedicated"),
        httpx.MockTransport(lambda req: httpx.Response(status, content=raw)))
    payload = request()
    try:
        with pytest.raises(ServiceError) as error:
            await runner.generate(payload)
        return payload, error.value
    finally:
        await runner.close()


@pytest.mark.parametrize("raw,expected,kind,reason", [
    (b"not-json\n", "not-json", "wire_fragment", "malformed_chunk"),
    (b'{"done":false,"message":{"content":"partial\\noutput"}}\n',
        "partial\noutput", "model_text", "missing_completion"),
    (b'{"done":true,"done_reason":"bad","message":{"content":"rejected"}}\n',
        "rejected", "model_text", "unknown_done_reason"),
    (b'{"done":true,"done_reason":"stop","message":{"content":12}}\n',
        '{"done":true,"done_reason":"stop","message":{"content":12}}', "wire_fragment", "invalid_content"),
])
def test_rejected_output_is_correlated_and_one_json_event(raw, expected, kind, reason, capsys):
    recording_id = str(uuid4())
    token = REQUEST_CONTEXT.set({"recording_id": recording_id})
    try:
        payload, error = asyncio.run(generate(raw))
    finally:
        REQUEST_CONTEXT.reset(token)
    logs = events(capsys)
    rejected = [item for item in logs if item["event"] == "model_output_rejected"]
    assert len(rejected) == 1 and error.code == "INVALID_MODEL_OUTPUT"
    event = rejected[0]
    assert event["model_output"] == expected
    assert event["model_output_bytes"] == len(expected.encode())
    assert event["output_kind"] == kind and event["reason"] == reason
    assert event["recording_id"] == recording_id and "request_id" not in event
    assert event["timestamp"].endswith("Z") and event["level"] == "error"
    assert payload.request_id not in json.dumps(logs)
    assert event["output_available"] is True and event["model_output_truncated"] is False
    assert "PRIVATE_INPUT" not in json.dumps(logs) and "PRIVATE_API_KEY" not in json.dumps(logs)


def test_success_and_non200_error_bodies_are_never_diagnostic_output(capsys):
    async def run():
        def handler(req):
            if req.url.path == "/api/ps":
                return httpx.Response(200, json={"models": []})
            return httpx.Response(200, text=json.dumps({"done": True, "done_reason": "stop",
                "message": {"content": "PRIVATE_SUCCESS_OUTPUT"}}) + "\n")
        runner = OllamaRunner(Settings(key="key", gpu_mode="dedicated"), httpx.MockTransport(handler))
        try:
            assert (await runner.generate(request())).content == "PRIVATE_SUCCESS_OUTPUT"
        finally:
            await runner.close()
        await generate(b"PRIVATE_HTTP_ERROR_BODY", status=503)
    asyncio.run(run())
    logs = events(capsys)
    assert not any(item["event"] == "model_output_rejected" for item in logs)
    assert "PRIVATE_" not in json.dumps(logs)


def test_unicode_cap_full_byte_count_and_missing_output(capsys):
    raw = "Я🙂\n" * 20000
    rejected_output(raw, "example")
    rejected_output(None, "unavailable")
    logged = events(capsys)
    assert logged[0]["model_output_bytes"] == len(raw.encode())
    assert len(logged[0]["model_output"].encode()) <= OUTPUT_LOG_LIMIT
    assert raw.startswith(logged[0]["model_output"])
    assert logged[0]["model_output_truncated"] is True
    assert logged[1]["model_output"] is None and logged[1]["model_output_bytes"] is None
    assert logged[1]["output_available"] is False


def test_invalid_unicode_still_produces_valid_json(capsys):
    rejected_output("bad\ud800reply", "invalid_utf8_content")
    rejected_output(b"\xff" * 30000, "malformed_chunk", output_kind="wire_fragment")
    logged = events(capsys)
    assert all(item["model_output_encoding_replaced"] for item in logged)
    assert len(logged[1]["model_output"].encode()) <= OUTPUT_LOG_LIMIT
    assert logged[1]["model_output_truncated"] is True


def test_partial_text_not_previous_call_is_logged_on_malformed_chunk(capsys):
    asyncio.run(generate(b'{"done":false,"message":{"content":"actual partial"}}\nnot-json\n'))
    event = next(item for item in events(capsys) if item["event"] == "model_output_rejected")
    assert event["model_output"] == "actual partial" and event["reason"] == "malformed_chunk"


def test_wire_size_limit_logs_bounded_response_only(capsys):
    asyncio.run(generate(b"unexpected model wire" * 30000))
    event = next(item for item in events(capsys) if item["event"] == "model_output_rejected")
    assert event["reason"] == "stream_too_large" and event["output_kind"] == "wire_fragment"
    assert event["model_output_truncated"] is True
    assert len(event["model_output"].encode()) <= OUTPUT_LOG_LIMIT
