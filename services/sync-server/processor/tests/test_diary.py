import asyncio
import json
from uuid import uuid4
import httpx
import pytest
from test_processor import settings, payload, response, post
from pts_processor.api import create_app
from pts_processor.chain import TaskChain, render_diary_prompt


def diary(**changes):
    changes.setdefault("prompts", {"correct": "Correct {text}", "themes": "Themes {text} {themes}", "title": "Title {text}"})
    return payload(mode="diary", diary_type="custom", known_themes=["Память"], **changes)


def fixture_reply(request, stage):
    return response(request, ["Полный исправленный текст. 12 файлов не удалять.",
                              "<theme>Память</theme>", "Не удалять файлы"][stage])


def test_default_diary_edits_then_requests_structured_metadata():
    async def run():
        sent = []

        def handler(request):
            sent.append(json.loads(request.content))
            content = "  Исправленная запись о чтении.\n" if len(sent) == 1 else '{"title":"Чтение","themes":["Книги"]}'
            return response(request, content)

        config = settings()
        chain = TaskChain(config, httpx.MockTransport(handler))
        body = diary(prompts=None, text="Сырая запись {category} {themes}")
        body["known_themes"] = ["Память", "Книги"]
        result = await post(config, chain, body)
        assert result.status_code == 200
        assert result.json()["text"] == "Исправленная запись о чтении."
        assert result.json()["title"] == "Чтение" and result.json()["themes"] == ["Книги"]
        assert len(sent) == 2 and sent[0]["request_id"] != sent[1]["request_id"]
        correct, metadata = sent
        assert "response_format" not in correct
        assert correct["messages"][0]["role"] == metadata["messages"][0]["role"] == "user"
        assert "«custom»" in correct["messages"][0]["content"]
        assert body["text"] in correct["messages"][0]["content"]
        assert "Память" not in correct["messages"][0]["content"]
        assert "Память\nКниги\nЗаметка:\nИсправленная запись о чтении." in metadata["messages"][0]["content"]
        assert body["text"] not in metadata["messages"][0]["content"]
        assert metadata["response_format"]["required"] == ["title", "themes"]
        assert metadata["response_format"]["additionalProperties"] is False

    asyncio.run(run())


@pytest.mark.parametrize("fidelity", [True, False])
@pytest.mark.parametrize("source,edited_words,fallback", [
    ("Раз, два, три. Проверка звука с наушников.", 324, True),
    ("Раз, два, три. Проверка звука с наушников.", 11, False),
    ("\nРаз, два, три — проверка звука с USB‑наушников.\n", 12, True),
    ("слово " * 10, 15, False),
    ("слово " * 30, 46, True),
    ("слово " * 31, 47, False),
])
def test_diary_correction_expansion_guard(fidelity, source, edited_words, fallback):
    async def run():
        corrected = " ".join(["редактура"] * edited_words)
        replies = [corrected] + (['{"title":"Проверка","themes":["Звук"]}'] if fidelity
                                 else ["<theme>Звук</theme>", "Проверка"])
        requests = []

        def handler(request):
            requests.append(json.loads(request.content)["messages"][0]["content"])
            return response(request, replies[len(requests) - 1])

        config = settings()
        chain = TaskChain(config, httpx.MockTransport(handler))
        body = diary(text=source, **({"prompts": None} if fidelity else {}))
        result = await post(config, chain, body)
        expected = source if fallback else corrected
        assert result.status_code == 200
        assert result.json()["text"] == expected
        assert len(requests) == len(replies)
        assert all(expected in prompt for prompt in requests[1:])
        if fallback:
            assert all(corrected not in prompt for prompt in requests[1:])

    asyncio.run(run())


@pytest.mark.parametrize("bad", [
    '{"title":"a","title":"b","themes":["x"]}',
    '{"title":"a","themes":["x"],"text":"not allowed"}',
    '{"title":"a/b","themes":["x"]}',
    '{"title":"a","themes":[]}',
    '{"title":"a","themes":["<theme>x</theme>"]}',
    '{"title":"a","themes":["x"," x "]}',
    '```json\n{"title":"a","themes":["x"]}\n```',
])
def test_fidelity_rejects_malformed_metadata_and_retries_only_metadata(bad):
    async def run():
        sent = []

        def handler(request):
            sent.append(json.loads(request.content))
            return response(request, "Correction" if len(sent) == 1 else bad)

        config = settings()
        chain = TaskChain(config, httpx.MockTransport(handler))
        result = await post(config, chain, diary(prompts={
            "correct": "Fix {category}: {text}",
            "metadata": "Name {category}: {text}\n{themes}",
        }))
        assert result.status_code == 502
        assert result.json()["error"]["code"] == "INVALID_MODEL_OUTPUT"
        assert result.json()["error"]["retryable"] is True
        assert len(sent) == 4 and len({request["request_id"] for request in sent}) == 4
        assert all(request["messages"][0]["content"] == "Name custom: Correction\nПамять" for request in sent[1:])

    asyncio.run(run())


def test_diary_three_calls_plain_outputs_actuarius_order_and_safe_logs(capsys):
    async def run():
        sent = []
        def handler(request):
            sent.append(json.loads(request.content))
            return fixture_reply(request, (len(sent)-1) % 3)
        config = settings(); chain = TaskChain(config, httpx.MockTransport(handler))
        body = diary(prompts={"correct": "Исправление {text}", "themes": "Темы {text} {themes}", "title": "Название {text}"})
        first = await post(config, chain, body)
        assert first.status_code == 200
        result = first.json()
        assert set(result) == {"mode", "title", "text", "themes", "model", "prompt_version", "mock"}
        assert result["text"] == "Полный исправленный текст. 12 файлов не удалять."
        assert result["themes"] == ["Память"]
        assert result["mode"] == "diary" and result["mock"] is False
        assert len(sent) == 3
        assert sent[0]["messages"] == [{"role": "user", "content": "Исправление " + body["text"]}]
        assert sent[1]["messages"] == [{"role": "user", "content": "Темы " + result["text"] + " Память, /n"}]
        assert sent[2]["messages"] == [{"role": "user", "content": "Название #### Type: #custom\n\n" + result["text"]}]
        assert all("response_format" not in item for item in sent)
        assert len({item["request_id"] for item in sent}) == 3
        body["prompts"]["themes"] = "Новые инструкции {text} {themes}"
        second = await post(config, chain, body)
        assert second.status_code == 200 and second.json()["prompt_version"] != result["prompt_version"]
        body["prompts"]["title"] = "Другое название {text}"
        third = await post(config, chain, body)
        assert third.json()["prompt_version"] != second.json()["prompt_version"]
    asyncio.run(run())
    logs = capsys.readouterr().err
    events = [json.loads(line) for line in logs.splitlines()]
    assert {event.get("stage") for event in events} >= {"diary_correct", "diary_themes", "diary_title"}
    assert any("recording_id" in event for event in events)
    assert all(not any(key.endswith("request_id") for key in event) for event in events)
    for secret in ("Полный исправленный", "Исправление", "Новые инструкции", "gateway-test", "processor-test"):
        assert secret not in logs


@pytest.mark.parametrize("stage,bad", [(0, ""), (0, " "),
    (1, ""), (1, "[]"), (1, "<theme></theme>"),
    (1, "<theme>a</theme><theme>a</theme>"), (1, "<theme>x\u0085y</theme>"),
    (1, "<theme>x\ud800</theme>"), (1, "<theme><theme>x</theme></theme>"),
    (1, "<theme>" + "x"*121 + "</theme>"), (2, "title\nsecond"),
    (2, "bad/name"), (2, "x"*301), (2, " ")])
def test_diary_invalid_stage_three_attempts_preserve_prior_stages(stage, bad, capsys):
    async def run():
        sent=[]
        def handler(request):
            index=len(sent); sent.append(request)
            return response(request, bad) if index >= stage else fixture_reply(request, index)
        config=settings(); chain=TaskChain(config,httpx.MockTransport(handler))
        result=await post(config,chain,diary())
        assert result.status_code == 502 and result.json()["error"]["code"] == "INVALID_MODEL_OUTPUT"
        assert result.json()["error"]["retryable"] is True
        assert len(sent) == stage+3
    asyncio.run(run())
    events = [json.loads(line) for line in capsys.readouterr().err.split("\n") if line]
    assert [event["attempt"] for event in events if event["event"] == "diary_stage_output_rejected"] == [1, 2, 3]
    exhausted = [event for event in events if event["event"] == "diary_stage_exhausted"]
    assert len(exhausted) == 1 and exhausted[0]["queue_retry_required"]


def test_diary_retries_only_invalid_theme_then_continues_title():
    async def run():
        sent=[]
        def handler(request):
            index=len(sent); sent.append(json.loads(request.content))
            if index == 1: return response(request, "no themes")
            return fixture_reply(request, [0,1,1,2][index])
        config=settings(); chain=TaskChain(config,httpx.MockTransport(handler))
        result=await post(config,chain,diary())
        assert result.status_code == 200 and len(sent)==4
        assert sent[1]["messages"] == sent[2]["messages"]
        assert sent[1]["request_id"] != sent[2]["request_id"]
    asyncio.run(run())


def test_diary_themes_ignore_surrounding_explanations_without_retry():
    async def run():
        sent = []
        def handler(request):
            stage = len(sent); sent.append(request)
            if stage == 1:
                return response(request, "Выбранные темы:\n<theme>Память</theme>\nПояснение.\n<theme>Работа</theme>\nКонец ответа.")
            return fixture_reply(request, stage)
        config = settings(); chain = TaskChain(config, httpx.MockTransport(handler))
        result = await post(config, chain, diary())
        assert result.status_code == 200 and len(sent) == 3
        assert result.json()["themes"] == ["Память", "Работа"]
    asyncio.run(run())


def test_diary_retries_gateway_invalid_output_and_length():
    async def run():
        calls=[]
        def handler(request):
            calls.append(request)
            if len(calls)==1: return httpx.Response(502,json={"error":{"code":"INVALID_MODEL_OUTPUT"}})
            if len(calls)==2: return response(request,"truncated",done_reason="length")
            return fixture_reply(request,len(calls)-3)
        config=settings(); chain=TaskChain(config,httpx.MockTransport(handler))
        result=await post(config,chain,diary())
        assert result.status_code==200 and len(calls)==5
    asyncio.run(run())


@pytest.mark.parametrize("change", [{"diary_type":None}, {"diary_type":"Bad"}, {"known_themes":["x"]*101},
    {"prompts":{"task":"wrong"}}, {"prompts":{"correct":"x","metadata":"legacy"}},
    {"prompts":{"correct":"x","themes":" ","title":"x"}}, {"known_themes":[12]}])
def test_diary_bad_metadata_rejected_before_gateway(change):
    async def run():
        config=settings(); chain=TaskChain(config,httpx.MockTransport(lambda request: pytest.fail("gateway called")))
        body=diary(); body.update(change)
        result=await post(config,chain,body)
        assert result.status_code == 422
    asyncio.run(run())


@pytest.mark.parametrize("missing", ["correct", "themes", "title"])
def test_diary_prompt_cannot_drop_transcript(missing):
    async def run():
        config=settings(); chain=TaskChain(config,httpx.MockTransport(lambda request: pytest.fail("gateway called")))
        prompts={"correct":"Correct {text}","themes":"Themes {text} {themes}","title":"Title {text}"}
        prompts[missing]="Instructions without transcript placeholder"
        result=await post(config,chain,diary(prompts=prompts))
        assert result.status_code==422 and result.json()["error"]["code"]=="INVALID_REQUEST"
    asyncio.run(run())


def test_diary_theme_cancellation_closes_owned_gateway_stream():
    async def run():
        closed=asyncio.Event(); calls=[]
        class Endless(httpx.AsyncByteStream):
            async def __aiter__(self):
                await asyncio.Event().wait()
                yield b""
            async def aclose(self): closed.set()
        def handler(request):
            calls.append(request)
            return response(request,"Исправленный текст") if len(calls)==1 else httpx.Response(200,stream=Endless())
        config=settings(deadline=.2); chain=TaskChain(config,httpx.MockTransport(handler))
        result=await post(config,chain,diary())
        assert result.json()["error"]["code"] == "MODEL_TIMEOUT"
        assert len(calls)==2 and closed.is_set()
    asyncio.run(run())


@pytest.mark.parametrize("status,body,code", [(503,{"error":{"code":"MODEL_OOM"}},"MODEL_OOM"),
    (401,{},"UNAUTHORIZED"), (413,{"error":{"code":"CONTEXT_LIMIT"}},"CONTEXT_LIMIT")])
def test_diary_transport_configuration_errors_do_not_burn_local_attempts(status,body,code):
    async def run():
        calls=[]
        def handler(request):
            calls.append(request)
            return httpx.Response(status,json=body)
        config=settings(); chain=TaskChain(config,httpx.MockTransport(handler))
        result=await post(config,chain,diary())
        assert result.json()["error"]["code"]==code and len(calls)==1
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
        assert "response_format" in sent[0]
    asyncio.run(run())


def test_rendering_never_replaces_template_syntax_inside_user_text():
    assert render_diary_prompt("{text} and {themes}", "{themes} {text}", ["{text}"]) == "{themes} {text} and {text}, /n"


@pytest.mark.parametrize("prompt_size,status", [(0,200),(12000,413)])
def test_diary_budgets_auxiliary_themes_without_truncating_correction(prompt_size,status):
    async def run():
        sent=[]
        corrected="я"*28000
        themes=[f"Тема {index} " + "ж"*100 for index in range(100)]
        def handler(request):
            data=json.loads(request.content); sent.append(data)
            content=[corrected,"<theme>Память</theme>","Заголовок"][len(sent)-1]
            return response(request,content)
        config=settings(); chain=TaskChain(config,httpx.MockTransport(handler))
        body=diary(prompts={"correct":"{text}","themes":"m"*prompt_size+"{text} <themes>{themes}</themes>","title":"{text}"})
        body["known_themes"]=themes
        result=await post(config,chain,body)
        assert result.status_code==status
        if status==200:
            assert len(sent)==3 and result.json()["text"]==corrected
            content=sent[1]["messages"][0]["content"]
            assert content.startswith(corrected)
            assert "Тема 0 " in content and themes[-1] not in content
            assert len(content.encode()) <= 65536
        else:
            assert len(sent)==1 and result.json()["error"]["code"]=="TEXT_TOO_LARGE"
        assert body["known_themes"]==themes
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


def test_rejected_output_is_per_attempt_and_not_reused_for_upstream_failure(capsys):
    sent = []
    recordings = []
    bad = "INVALID_THEME_OUTPUT\nsecond line"
    async def run():
        def handler(req):
            sent.append(json.loads(req.content))
            recordings.append(req.headers["X-Recording-ID"])
            call = len(sent)
            if call == 1: return response(req, "PRIVATE_CORRECTION_SUCCESS")
            if call == 2: return response(req, bad)
            if call == 3:
                return httpx.Response(502, json={"error":{"code":"INVALID_MODEL_OUTPUT", "message":"PRIVATE_ERROR_BODY"}})
            if call == 4: return response(req, "<theme>PRIVATE_SUCCESS_THEME</theme>")
            return response(req, "PRIVATE_SUCCESS_TITLE")
        config = settings(); chain = TaskChain(config, httpx.MockTransport(handler))
        body = diary(text="PRIVATE_DIARY_INPUT", prompts={key:"PRIVATE_PROMPT {text}" for key in ("correct","themes","title")})
        result = await post(config, chain, body)
        assert result.status_code == 200 and len(sent) == 5
    asyncio.run(run())
    text = capsys.readouterr().err
    events = [json.loads(line) for line in text.splitlines()]
    rejected = [event for event in events if event["event"] == "diary_stage_output_rejected"]
    assert len(rejected) == 2
    first, second = rejected
    assert first["model_output"] == bad and first["attempt"] == 1
    assert first["reason"] == "no_themes" and first["stage"] == "diary_themes"
    assert first["recording_id"] == recordings[1]
    assert second["attempt"] == 2 and second["model_output"] is None
    assert second["model_output_bytes"] is None and second["output_available"] is False
    assert second["reason"] == "upstream_invalid_model_output"
    assert second["recording_id"] == recordings[2]
    assert sent[1]["request_id"] != sent[2]["request_id"]
    assert all(obj["request_id"] not in text for obj in sent)
    for private in ("PRIVATE_DIARY_INPUT", "PRIVATE_PROMPT", "PRIVATE_CORRECTION_SUCCESS",
                    "PRIVATE_ERROR_BODY", "PRIVATE_SUCCESS_THEME", "PRIVATE_SUCCESS_TITLE", "gateway-test", "processor-test"):
        assert private not in text


@pytest.mark.parametrize("stage,bad,reason", [
    (0, " ", "invalid_corrected_text"),
    (1, "", "no_themes"),
    (1, "<theme><theme>nested</theme></theme>", "nested_theme_tags"),
    (2, "bad/title", "invalid_title"),
])
def test_diary_rejection_diagnostics_include_reason_and_each_attempt(stage, bad, reason, capsys):
    async def run():
        count = 0
        def handler(req):
            nonlocal count
            current = count; count += 1
            return response(req, bad) if current >= stage else fixture_reply(req, current)
        config = settings(); chain = TaskChain(config, httpx.MockTransport(handler))
        result = await post(config, chain, diary())
        assert result.json()["error"]["code"] == "INVALID_MODEL_OUTPUT"
    asyncio.run(run())
    rejected = [event for line in capsys.readouterr().err.splitlines()
                if (event := json.loads(line))["event"] == "diary_stage_output_rejected"]
    assert [event["attempt"] for event in rejected] == [1,2,3]
    assert all(event["model_output"] == bad and event["reason"] == reason for event in rejected)
    assert len({event["recording_id"] for event in rejected}) == 1
    assert all(event["level"] == "error" and not any(key.endswith("request_id") for key in event) for event in rejected)
