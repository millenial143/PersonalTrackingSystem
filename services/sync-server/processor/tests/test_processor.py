import asyncio
import json
from uuid import uuid4
import httpx
import pytest
from pts_processor.api import create_app
from pts_processor.chain import TaskChain
from pts_processor.contracts import BODY_LIMIT, TEXT_LIMIT, ProcessInput, ServiceError
from pts_processor.settings import Settings


def settings(**overrides):
    return Settings(**dict({"key":"processor-test", "gateway_url":"https://gateway.test", "gateway_key":"gateway-test"}, **overrides))


def payload(**overrides):
    return dict({"mode":"task", "text":"Не удалять 12 файлов. Проверить 2 отчёта, срок не назначать.",
                 "request_id":str(uuid4()), "recording_id":str(uuid4())}, **overrides)


def response(request, content=None, **overrides):
    data = json.loads(request.content)
    content = content if content is not None else json.dumps({"title":"Не удалять файлы", "description":data["messages"][-1]["content"]})
    return httpx.Response(200, json=dict({"request_id":data["request_id"], "content":content,
                "model":"phi4", "done_reason":"stop", "mock":False}, **overrides))


async def post(configuration, chain, body, headers=None):
    app = create_app(configuration, chain)
    async with app.router.lifespan_context(app):
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://processor.test") as client:
            return await client.post("/v2/process", json=body, headers=headers if headers is not None else {"Authorization":"Bearer processor-test"})


def test_chain_sends_verbatim_data_schema_and_preserves_returned_description(monkeypatch, capsys):
    monkeypatch.setenv("LANGSMITH_TRACING", "true")
    sent = []
    def handler(request):
        sent.append(request)
        return response(request)
    async def run():
        config = settings(gateway_url="https://gateway.test/")
        chain = TaskChain(config, httpx.MockTransport(handler))
        body = payload(text='Не удалять 12 файлов. {Срок} не назначать. "А" и "Б".')
        result = await post(config, chain, body)
        assert result.status_code == 200
        assert result.json()["description"] == body["text"]
        assert result.json()["prompt_version"] == chain.prompt_version
        assert result.json()["mode"] == "task" and result.json()["mock"] is False
        assert len(sent) == 1 and sent[0].url.path == "/v1/generate"
        data = json.loads(sent[0].content)
        assert data["messages"] == [{"role":"system", "content":chain.prompt}, {"role":"user", "content":body["text"]}]
        assert "отрицания, числа" in chain.prompt and "Не придумывай" in chain.prompt
        assert data["response_format"]["additionalProperties"] is False
        assert data["options"] == {"temperature":0.0}
        assert sent[0].headers["Authorization"] == "Bearer gateway-test"
        assert sent[0].headers["X-Recording-ID"] == body["recording_id"]
        assert data["request_id"] == body["request_id"]
        assert "recording_id" not in data
        assert sent[0].extensions["timeout"]["connect"] == 10
    asyncio.run(run())
    logs = capsys.readouterr().err
    assert "gateway_transport_closed" in logs
    assert "processor-test" not in logs and "gateway-test" not in logs and "Не удалять" not in logs


@pytest.mark.parametrize("content", ['not json', '{"title":"x","description":"y","extra":1}',
    '{"title":"x","title":"second","description":"y"}', '{"title":"x\\ny","description":"y"}',
    '{"title":"x","description":" "}', '{"title":12,"description":"y"}',
    json.dumps({"title":"a"*301,"description":"y"}), json.dumps({"title":"x","description":"я"*32769})])
def test_business_output_rejected_without_clipping(content):
    async def run():
        config = settings(); chain = TaskChain(config, httpx.MockTransport(lambda request: response(request, content)))
        result = await post(config, chain, payload())
        assert result.status_code == 502 and result.json()["error"]["code"] == "INVALID_MODEL_OUTPUT"
    asyncio.run(run())


@pytest.mark.parametrize("overrides,code", [({"done_reason":"length"},"INVALID_MODEL_OUTPUT"),
    ({"mock":True},"INVALID_GATEWAY_RESPONSE"), ({"mock":0},"INVALID_GATEWAY_RESPONSE"), ({"request_id":str(uuid4())},"INVALID_GATEWAY_RESPONSE"),
    ({"extra":1},"INVALID_GATEWAY_RESPONSE")])
def test_gateway_contract_validation(overrides, code):
    async def run():
        config = settings(); chain = TaskChain(config, httpx.MockTransport(lambda request: response(request, **overrides)))
        result = await post(config, chain, payload())
        assert result.status_code == 502 and result.json()["error"]["code"] == code
    asyncio.run(run())


def test_auth_diary_limits_invalid_ids_fail_without_gateway_calls():
    def no_call(_request): raise AssertionError("Gateway must not be called")
    async def run():
        config = settings(); chain = TaskChain(config, httpx.MockTransport(no_call))
        assert (await post(config, chain, payload(), headers={})).status_code == 401
        for body, code in [(payload(mode="unsupported"),"MODE_NOT_SUPPORTED"), (payload(request_id="bad"),"INVALID_REQUEST"),
                           (payload(text=" "),"INVALID_REQUEST"), (payload(text="x"*TEXT_LIMIT),"TEXT_TOO_LARGE")]:
            result = await post(config, chain, body)
            assert result.json()["error"]["code"] == code
        app = create_app(config, chain)
        async with app.router.lifespan_context(app):
            async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
                health = await client.get("/health")
                assert health.json() == {"status":"ok", "capabilities":{"diary":True}}
                result = await client.post("/v2/process", content=b"x"*(BODY_LIMIT+1), headers={"Authorization":"Bearer processor-test","Content-Type":"application/json"})
                assert result.status_code == 413
                result = await client.post("/v2/process", content=b"private text", headers={"Authorization":"Bearer processor-test","Content-Type":"application/json"})
                assert result.status_code == 422 and "private text" not in result.text
    asyncio.run(run())


@pytest.mark.parametrize("status,body,code,retry", [(401,b"secret","UNAUTHORIZED",False),(403,b"secret","UNAUTHORIZED",False),
    (422,b"secret","INVALID_REQUEST",False),(413,b"secret","TEXT_TOO_LARGE",False),
    (413,b'{"error":{"code":"CONTEXT_LIMIT"}}',"CONTEXT_LIMIT",False),
    (503,b'{"error":{"code":"SERVICE_BUSY","message":"secret"}}',"SERVICE_BUSY",True),
    (503,b'{"error":{"code":"secret","message":"secret"}}',"LLM_GATEWAY_UNAVAILABLE",True),
    (503,b"secret","LLM_GATEWAY_UNAVAILABLE",True)])
def test_safe_errors_no_retry_or_payload_leak(status, body, code, retry, capsys):
    calls=[]
    def handler(_request):
        calls.append(True)
        return httpx.Response(status, content=body)
    async def run():
        config=settings(); chain=TaskChain(config,httpx.MockTransport(handler))
        result=await post(config,chain,payload())
        assert result.json()["error"]["code"] == code and result.json()["error"]["retryable"] is retry
        assert "secret" not in result.text
        assert len(calls)==1
    asyncio.run(run())
    assert "secret" not in capsys.readouterr().err


def test_deadline_closes_gateway_stream_before_returning():
    async def run():
        closed=asyncio.Event()
        class Endless(httpx.AsyncByteStream):
            async def __aiter__(self):
                await asyncio.Event().wait()
                yield b""
            async def aclose(self): closed.set()
        config=settings(deadline=.05)
        chain=TaskChain(config,httpx.MockTransport(lambda _request:httpx.Response(200,stream=Endless())))
        result=await post(config,chain,payload())
        assert result.json()["error"]["code"] == "MODEL_TIMEOUT"
        assert closed.is_set()
    asyncio.run(run())


def test_gateway_response_size_and_redirect_never_followed():
    async def run():
        for status, body in [(200,b"x"*(BODY_LIMIT+1)),(307,b"")]:
            calls=[]
            def handler(request):
                calls.append(request.url)
                return httpx.Response(status,content=body,headers={"Location":"https://other.invalid/private"})
            config=settings(); chain=TaskChain(config,httpx.MockTransport(handler))
            result=await post(config,chain,payload())
            assert result.status_code >= 500 and len(calls)==1
    asyncio.run(run())


@pytest.mark.parametrize("changes", [{"gateway_url":"http://gateway.test"},{"gateway_url":"https://user:pass@gateway.test"},
    {"gateway_url":"https://gateway.test/prefix"},{"gateway_url":"https://gateway.test/?secret=x"},{"gateway_url":"https://gateway.test/#secret"},
    {"key":"bad key"},{"deadline":float("nan")},{"deadline":0}])
def test_invalid_settings(changes):
    with pytest.raises(ValueError): settings(**changes)


def test_separate_ca_file_and_verified_tls(tmp_path):
    config=settings()
    context=config.tls_context()
    assert context.check_hostname
    invalid=tmp_path/"ca.pem"; invalid.write_text("not a certificate")
    import ssl
    with pytest.raises(ssl.SSLError): settings(gateway_ca_file=str(invalid)).tls_context()


@pytest.mark.parametrize("raw,done_reason,reason", [
    ("INVALID_OUTPUT\nsecond line", "stop", "invalid_json"),
    ('{"title":"invalid","description":"x","unexpected":true}', "stop", "invalid_schema"),
    ("INCOMPLETE_OUTPUT", "length", "output_truncated"),
])
def test_invalid_task_logs_only_rejected_output_and_fixed_reason(raw, done_reason, reason, capsys):
    body = payload(text="PRIVATE_INPUT_DO_NOT_LOG", prompts={"task":"PRIVATE_PROMPT_DO_NOT_LOG"})
    async def run():
        config = settings()
        chain = TaskChain(config, httpx.MockTransport(lambda req: response(req, raw, done_reason=done_reason)))
        result = await post(config, chain, body)
        assert result.json()["error"]["code"] == "INVALID_MODEL_OUTPUT"
        assert raw not in result.text
    asyncio.run(run())
    lines = capsys.readouterr().err.splitlines()
    events = [json.loads(line) for line in lines]
    rejected = [event for event in events if event["event"] == "model_output_rejected"]
    assert len(rejected) == 1
    event = rejected[0]
    assert event["model_output"] == raw
    assert event["model_output_bytes"] == len(raw.encode())
    assert event["model_output_truncated"] is False and event["output_available"] is True
    assert event["reason"] == reason and event["stage"] == "task" and event["attempt"] == 1
    assert event["recording_id"] == body["recording_id"] and event["level"] == "error"
    assert list(event)[:5] == ["timestamp", "level", "service", "event", "message"]
    assert event["timestamp"].endswith("Z") and event["service"] == "processor"
    assert not any(key.endswith("request_id") for key in event)
    assert body["request_id"] not in "\n".join(lines)
    for private in ("PRIVATE_INPUT_DO_NOT_LOG", "PRIVATE_PROMPT_DO_NOT_LOG", "gateway-test", "processor-test"):
        assert private not in "\n".join(lines)


def test_invalid_task_upstream_error_logs_unavailable_without_http_error_body(capsys):
    async def run():
        config = settings()
        def handler(req):
            return httpx.Response(502, json={"error":{"code":"INVALID_MODEL_OUTPUT", "message":"PRIVATE_HTTP_BODY"}})
        chain = TaskChain(config, httpx.MockTransport(handler))
        result = await post(config, chain, payload())
        assert result.json()["error"]["code"] == "INVALID_MODEL_OUTPUT"
    asyncio.run(run())
    text = capsys.readouterr().err
    event = next(json.loads(line) for line in text.splitlines() if json.loads(line)["event"] == "model_output_rejected")
    assert event["model_output"] is None and event["model_output_bytes"] is None
    assert event["output_available"] is False and event["reason"] == "upstream_invalid_model_output"
    assert "PRIVATE_HTTP_BODY" not in text


def test_model_output_diagnostics_cap_multibyte_and_sanitize_surrogates(capsys):
    from pts_processor.events import MODEL_OUTPUT_LOG_LIMIT, log, model_output_fields
    raw = "я" * (MODEL_OUTPUT_LOG_LIMIT // 2 + 1)
    log("synthetic_rejection", **model_output_fields(raw))
    log("synthetic_rejection", **model_output_fields("bad\ud800\nline"))
    lines = capsys.readouterr().err.splitlines()
    assert len(lines) == 2
    large, malformed = [json.loads(line) for line in lines]
    assert len(large["model_output"].encode()) == MODEL_OUTPUT_LOG_LIMIT
    assert large["model_output_bytes"] == len(raw.encode())
    assert large["model_output_truncated"] is True
    assert malformed["model_output"] == "bad?\nline"
    assert malformed["model_output_bytes"] == len("bad?\nline".encode())
