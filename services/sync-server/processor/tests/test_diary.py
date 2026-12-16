import asyncio
import json
from uuid import uuid4
import httpx
import pytest
from test_processor import settings, payload, response, post
from pts_processor.api import create_app
from pts_processor.chain import TaskChain


def diary(**changes):
    return payload(mode="diary", diary_type="custom", known_themes=["Память"], **changes)


@pytest.mark.parametrize("metadata_prompt,expected_status", [("Metadata instructions", 200), ("m" * 12000, 413)])
def test_diary_budgets_auxiliary_unicode_themes_after_full_correction(metadata_prompt, expected_status):
    async def run():
        sent = []
        corrected = "я" * 28000
        themes = [f"Тема {index} " + "ж" * 100 for index in range(100)]
        def handler(request):
            data = json.loads(request.content)
            sent.append(data)
            content = {"text": corrected} if len(sent) == 1 else {"title": "Заголовок", "themes": []}
            return response(request, json.dumps(content, ensure_ascii=False))
        config = settings()
        chain = TaskChain(config, httpx.MockTransport(handler))
        body = diary(prompts={"correct": "Correct", "metadata": metadata_prompt})
        body["known_themes"] = themes
        result = await post(config, chain, body)
        assert result.status_code == expected_status
        if expected_status == 200:
            assert len(sent) == 2 and result.json()["text"] == corrected
            metadata = json.loads(sent[1]["messages"][-1]["content"])
            assert metadata["text"] == corrected
            assert 0 < len(metadata["known_themes"]) < len(themes)
            assert metadata["known_themes"] == themes[:len(metadata["known_themes"])]
            assert sum(len(message["content"].encode()) for message in sent[1]["messages"]) <= 65536
        else:
            assert len(sent) == 1
            assert result.json()["error"]["code"] == "TEXT_TOO_LARGE"
        assert body["known_themes"] == themes
    asyncio.run(run())


def test_diary_two_sequential_calls_corrected_text_schema_snapshot_and_safe_logs(capsys):
    async def run():
        sent = []
        def handler(request):
            data = json.loads(request.content)
            sent.append(data)
            content = {"text": "Полный исправленный текст. 12 файлов не удалять."} if len(sent) % 2 else {"title": "Не удалять файлы", "themes": ["Память"]}
            return response(request, json.dumps(content, ensure_ascii=False))
        config = settings(); chain = TaskChain(config, httpx.MockTransport(handler))
        body = diary(prompts={"correct": "Исправление {данные}", "metadata": "Темы и название"})
        first = await post(config, chain, body)
        assert first.status_code == 200
        result = first.json()
        assert set(result) == {"mode", "title", "text", "themes", "model", "prompt_version", "mock"}
        assert result["text"] == "Полный исправленный текст. 12 файлов не удалять."
        assert result["mode"] == "diary" and result["mock"] is False
        assert len(sent) == 2
        assert sent[0]["messages"][-1]["content"] == body["text"]
        assert json.loads(sent[1]["messages"][-1]["content"]) == {"text": result["text"], "known_themes": ["Память"]}
        assert sent[0]["messages"][0]["content"] == body["prompts"]["correct"]
        assert sent[1]["messages"][0]["content"] == body["prompts"]["metadata"]
        assert all(item["response_format"]["additionalProperties"] is False for item in sent)
        body["prompts"]["metadata"] = "Новые инструкции"
        second = await post(config, chain, body)
        assert second.status_code == 200 and second.json()["prompt_version"] != result["prompt_version"]
        body["prompts"]["correct"] = "Другая коррекция"
        third = await post(config, chain, body)
        assert third.json()["prompt_version"] != second.json()["prompt_version"]
    asyncio.run(run())
    logs = capsys.readouterr().err
    assert '"stage": "diary_correct"' in logs and '"stage": "diary_metadata"' in logs
    assert "recording_id" in logs and "request_id" in logs
    for secret in ("Полный исправленный", "Исправление", "Темы и название", "gateway-test", "processor-test"):
        assert secret not in logs


@pytest.mark.parametrize("stage,bad", [(0, '{"text":"ok","type":"diary"}'), (0,'{"text":""}'),
    (0,'{"text":"a","text":"b"}'), (1,'{"title":"a","themes":"x"}'),
    (1,'{"title":"a\\nb","themes":[]}'), (1,json.dumps({"title":"x", "themes":["a"]*101})),
    (1,json.dumps({"title":"x", "themes":["a", "a"]})),
    (1,json.dumps({"title":"x", "themes":["x\u0085y"]})),
    (1,json.dumps({"title":"x", "themes":["x\ud800"]})),
    (1,'{"title":"x","themes":[],"type":"idea"}')])
def test_diary_invalid_stage_output_never_becomes_result(stage, bad):
    async def run():
        sent=[]
        def handler(request):
            index=len(sent); sent.append(request)
            return response(request, bad if index == stage else '{"text":"Полный текст"}')
        config=settings(); chain=TaskChain(config,httpx.MockTransport(handler))
        result=await post(config,chain,diary())
        assert result.status_code == 502 and result.json()["error"]["code"] == "INVALID_MODEL_OUTPUT"
        assert len(sent) == stage+1
    asyncio.run(run())


@pytest.mark.parametrize("change", [{"diary_type":None}, {"diary_type":"Bad"}, {"known_themes":["x"]*101},
    {"prompts":{"task":"wrong"}}, {"prompts":{"correct":"x","metadata":" "}}, {"known_themes":[12]}])
def test_diary_bad_metadata_rejected_before_gateway(change):
    async def run():
        config=settings(); chain=TaskChain(config,httpx.MockTransport(lambda request: pytest.fail("gateway called")))
        body=diary(); body.update(change)
        result=await post(config,chain,body)
        assert result.status_code == 422
    asyncio.run(run())


def test_diary_metadata_cancellation_closes_owned_gateway_stream():
    async def run():
        closed=asyncio.Event(); calls=[]
        class Endless(httpx.AsyncByteStream):
            async def __aiter__(self):
                await asyncio.Event().wait()
                yield b""
            async def aclose(self): closed.set()
        def handler(request):
            calls.append(request)
            return response(request,'{"text":"Исправленный текст"}') if len(calls)==1 else httpx.Response(200,stream=Endless())
        config=settings(deadline=.2); chain=TaskChain(config,httpx.MockTransport(handler))
        result=await post(config,chain,diary())
        assert result.json()["error"]["code"] == "MODEL_TIMEOUT"
        assert len(calls)==2 and closed.is_set()
    asyncio.run(run())


def test_task_override_changes_prompt_and_version_without_diary_calls():
    async def run():
        sent=[]
        def handler(request): sent.append(json.loads(request.content)); return response(request)
        config=settings(); chain=TaskChain(config,httpx.MockTransport(handler))
        result=await post(config,chain,payload(prompts={"task":"Новый промпт задачи"}))
        assert result.status_code==200 and result.json()["mode"]=="task"
        assert result.json()["prompt_version"] != chain.prompt_version
        assert len(sent)==1 and sent[0]["messages"][0]["content"]=="Новый промпт задачи"
    asyncio.run(run())


def test_duplicate_input_keys_rejected_without_gateway():
    async def run():
        config=settings(); chain=TaskChain(config,httpx.MockTransport(lambda request: pytest.fail("gateway called")))
        app=create_app(config,chain)
        async with app.router.lifespan_context(app):
            async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app),base_url="http://processor.test") as client:
                body=json.dumps(diary())[:-1]+',"mode":"task"}'
                result=await client.post("/v2/process",content=body,headers={"Authorization":"Bearer processor-test","Content-Type":"application/json"})
                assert result.status_code==422 and result.json()["error"]["code"]=="INVALID_REQUEST"
    asyncio.run(run())
