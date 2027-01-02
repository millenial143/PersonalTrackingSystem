import asyncio
import json
import sys
from pathlib import Path
from uuid import uuid4
import httpx
import pytest
sys.path.insert(0, str((Path(__file__).resolve().parents[3] / "services/llm-server")))
from runner import OllamaRunner
from settings import Settings
from contracts import GenerateInput, ServiceError


def payload(**kwargs):
    return GenerateInput(request_id=str(uuid4()), messages=[{"role":"system","content":"generic instructions"},
                         {"role":"user","content":"input"}], **kwargs)


@pytest.mark.parametrize("reason", ["stop", "length"])
@pytest.mark.parametrize("schema", [None, {"type":"object"}])
def test_generic_wire_contract_raw_content_and_completion_reason(reason, schema):
    async def run():
        sent = []
        def handler(request):
            if request.url.path == "/api/ps": return httpx.Response(200, json={"models":[]})
            assert request.extensions["timeout"]["connect"] == 10
            sent.append(json.loads(request.content))
            return httpx.Response(200, text=json.dumps({"model":"phi4","message":{"role":"assistant","content":"unstructured raw text"},
                                  "done":True,"done_reason":reason})+"\n")
        runner = OllamaRunner(Settings(key="k", gpu_mode="dedicated"), httpx.MockTransport(handler))
        request = payload(response_format=schema)
        result = await runner.generate(request)
        assert result.content == "unstructured raw text" and result.done_reason == reason
        assert result.request_id == request.request_id
        assert len(sent) == 1
        data = sent[0]
        assert data["truncate"] is False and data["shift"] is False and data["stream"] is True
        assert data["options"] == {"temperature":0,"num_ctx":16384,"num_predict":4096}
        if schema is None:
            assert "format" not in data
        else:
            assert data["format"] == schema
        assert data["messages"] == [m.model_dump() for m in request.messages]
        await runner.close()
    asyncio.run(run())


def test_cancel_closes_httpx_stream():
    async def run():
        entered, closed = asyncio.Event(), asyncio.Event()
        class Endless(httpx.AsyncByteStream):
            async def __aiter__(self):
                entered.set()
                await asyncio.Event().wait()
                yield b"unreachable"
            async def aclose(self): closed.set()
        async def handler(request): return httpx.Response(200, stream=Endless())
        runner = OllamaRunner(Settings(key="k", gpu_mode="dedicated"), httpx.MockTransport(handler))
        task = asyncio.create_task(runner.generate(payload()))
        await asyncio.wait_for(entered.wait(), 3)
        task.cancel()
        with pytest.raises(asyncio.CancelledError): await task
        assert closed.is_set()
        await runner.close()
    asyncio.run(run())


@pytest.mark.parametrize("line", ["not-json", '{"done":true,"done_reason":"unknown","message":{"content":"x"}}',
    '{"done":false,"message":{"content":"unfinished"}}', '{"done":true,"done_reason":"stop","message":{"content":12}}'])
def test_malformed_stream_not_published(line):
    async def run():
        runner = OllamaRunner(Settings(key="k", gpu_mode="dedicated"), httpx.MockTransport(lambda request: httpx.Response(200,text=line+"\n")))
        with pytest.raises(ServiceError) as error: await runner.generate(payload())
        assert error.value.code == "INVALID_MODEL_OUTPUT"
        await runner.close()
    asyncio.run(run())


def test_control_restart_requires_authenticated_matching_stop_proof(capsys):
    async def run():
        sent = []
        request_id = str(uuid4()); epoch = str(uuid4())
        def handler(request):
            sent.append(request)
            assert request.url == 'http://ollama:11435/restart'
            assert request.headers['authorization'] == 'Bearer control-secret'
            assert json.loads(request.content) == {'request_id':request_id}
            assert request.extensions['timeout']['connect'] == 10
            return httpx.Response(200,json={'request_id':request_id,'stopped':True,'ready':True,'epoch':epoch})
        settings = Settings(key='k', control_url='http://ollama:11435',control_key='control-secret')
        runner = OllamaRunner(settings,httpx.MockTransport(handler))
        proof = await runner.restart_runtime(request_id)
        assert proof['epoch'] == epoch and len(sent)==1
        await runner.close()
    asyncio.run(run())
    logs = capsys.readouterr().err
    assert 'control-secret' not in logs and 'ollama_restart_request_finished' in logs


@pytest.mark.parametrize('bad', [None, [], {}, {'request_id':'wrong','stopped':True,'ready':True,'epoch':str(uuid4())},
    {'stopped':1,'ready':True,'epoch':str(uuid4())}, {'stopped':True,'ready':False,'epoch':str(uuid4())},
    {'stopped':True,'ready':True,'epoch':'bad'}, {'stopped':True,'ready':True,'epoch':str(uuid4()),'extra':True}])
def test_control_restart_rejects_missing_or_invalid_proof(bad):
    async def run():
        def handler(request):
            data = dict(bad) if isinstance(bad,dict) else bad
            if isinstance(data,dict): data.setdefault('request_id',json.loads(request.content)['request_id'])
            return httpx.Response(200,json=data)
        runner = OllamaRunner(Settings(key='k',control_url='http://ollama:11435',control_key='secret'),httpx.MockTransport(handler))
        with pytest.raises(ServiceError) as error: await runner.restart_runtime()
        assert error.value.code == 'OLLAMA_RESTART_FAILED'
        await runner.close()
    asyncio.run(run())


@pytest.mark.parametrize('status,body', [(503,b'{}'),(307,b'{}'),(200,b'bad'),(200,b'x'*65537),
    (200,b'{"request_id":"x","request_id":"y","stopped":true,"ready":true,"epoch":"bad"}')])
def test_control_restart_rejects_transport_status_and_untrusted_body(status,body):
    async def run():
        runner = OllamaRunner(Settings(key='k',control_url='http://ollama:11435',control_key='secret'),
            httpx.MockTransport(lambda request:httpx.Response(status,content=body)))
        with pytest.raises(ServiceError) as error: await runner.restart_runtime()
        assert error.value.code == 'OLLAMA_RESTART_FAILED'
        await runner.close()
    asyncio.run(run())


@pytest.mark.parametrize('changes', [dict(control_key='x'),dict(control_url='http://ollama:11435'),
    dict(control_url='http://public.example:11435',control_key='x'),
    dict(control_url='http://ollama:11434',control_key='x'),
    dict(control_url='http://ollama:bad',control_key='x'),
    dict(control_url='http://user:password@ollama:11435',control_key='x'),
    dict(control_url='http://ollama:11435/restart',control_key='x'),
    dict(control_url='http://ollama:11435?x=y',control_key='x'),
    dict(control_url='http://ollama:11435',control_key='x y'),dict(recovery_timeout=float('nan'))])
def test_control_settings_reject_partial_or_unsafe_endpoint(changes):
    with pytest.raises(ValueError): Settings(key='k',**changes)


def test_control_cancellation_closes_response_stream():
    async def run():
        entered,closed = asyncio.Event(),asyncio.Event()
        class Endless(httpx.AsyncByteStream):
            async def __aiter__(self):
                entered.set()
                await asyncio.Event().wait()
                yield b'no response'
            async def aclose(self): closed.set()
        runner = OllamaRunner(Settings(key='k',control_url='http://ollama:11435',control_key='secret'),
            httpx.MockTransport(lambda request:httpx.Response(200,stream=Endless())))
        task = asyncio.create_task(runner.restart_runtime())
        await asyncio.wait_for(entered.wait(),1)
        task.cancel()
        with pytest.raises(asyncio.CancelledError): await task
        assert closed.is_set()
        await runner.close()
    asyncio.run(run())


def test_control_transport_timeout_has_safe_specific_code():
    async def run():
        def handler(request): raise httpx.ReadTimeout('private transport details')
        runner = OllamaRunner(Settings(key='k',control_url='http://ollama:11435',control_key='secret'),httpx.MockTransport(handler))
        with pytest.raises(ServiceError) as error: await runner.restart_runtime()
        assert error.value.code == 'OLLAMA_RESTART_TIMEOUT'
        assert 'private' not in str(error.value)
        await runner.close()
    asyncio.run(run())
