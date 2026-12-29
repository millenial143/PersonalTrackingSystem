"""Prompt -> owned gateway HTTP call -> strict business result, via LangChain."""
import asyncio
import hashlib
import json
from pathlib import Path
import re
import time
from uuid import uuid4
import httpx
from langchain_core.prompts import ChatPromptTemplate
from langchain_core.runnables import RunnableLambda
from langsmith import tracing_context
from pydantic import ValidationError
from .contracts import BODY_LIMIT, TEXT_LIMIT, GatewayOutput, TaskResult, ProcessOutput, ServiceError, CorrectedText, DiaryMetadata, DiaryOutput
from .events import log, model_output_fields

# Safe, stable error codes only: never forward gateway exception/message content.
GATEWAY_ERRORS = {
    "SERVICE_BUSY": (503, True), "GPU_BUSY": (503, True), "GPU_STATE_INVALID": (503, True),
    "GPU_RECOVERY_REQUIRED": (503, True), "MODEL_TIMEOUT": (503, True),
    "MODEL_NOT_READY": (503, True), "MODEL_OOM": (503, True),
    "OLLAMA_UNAVAILABLE": (503, True), "CONTEXT_CHECK_UNAVAILABLE": (503, True),
    "CONTEXT_LIMIT": (413, False), "TEXT_TOO_LARGE": (413, False),
    "INVALID_MODEL_OUTPUT": (502, True),
}

DIARY_METADATA_SCHEMA = {
    "type": "object",
    "properties": {
        "title": {"type": "string", "minLength": 1},
        "themes": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
    },
    "required": ["title", "themes"],
    "additionalProperties": False,
}
DIARY_WORD = re.compile(r"[^\W_]+(?:[-‐‑][^\W_]+)*")


def strict_json(raw):
    def pairs(items):
        result = {}
        for key, value in items:
            if key in result:
                raise ValueError("duplicate key")
            result[key] = value
        return result
    return json.loads(raw, object_pairs_hook=pairs, parse_constant=lambda _value: (_ for _ in ()).throw(ValueError("invalid number")))


class TaskChain:
    def __init__(self, settings, transport=None):
        self.settings = settings
        self.transport = transport
        self.verify = settings.tls_context()
        prompt = Path(settings.prompt_path).read_text()
        if not prompt.strip() or len(prompt.encode()) >= TEXT_LIMIT:
            raise ValueError("Invalid processor task prompt")
        self.prompt = prompt
        self.prompt_version = "sha256:" + hashlib.sha256(prompt.encode()).hexdigest()

    async def _generate(self, prompt, config):
        request_id = config["configurable"]["request_id"]
        messages = [{"role": {"system": "system", "human": "user", "ai": "assistant"}[message.type],
                     "content": message.content} for message in prompt.to_messages()]
        if sum(len(message["content"].encode()) for message in messages) > TEXT_LIMIT:
            raise ServiceError("TEXT_TOO_LARGE", 413, False)
        payload = {"request_id": request_id, "messages": messages, "options": {"temperature": 0.0}}
        schema = config["configurable"].get("schema", TaskResult.model_json_schema())
        if schema is not None:
            payload["response_format"] = schema
        began, status, outcome = time.monotonic(), None, "error"
        stage = config["configurable"].get("stage", "task")
        log("gateway_request_started", stage=stage, method="POST", route="/v1/generate")
        # A per-invocation client owns the actual connection. Cancellation closes
        # both response stream and pool before returning control to the caller.
        client = httpx.AsyncClient(base_url=self.settings.gateway_url.rstrip("/") + "/", verify=self.verify,
                                   timeout=httpx.Timeout(self.settings.deadline, connect=10), trust_env=False, follow_redirects=False,
                                   transport=self.transport)
        try:
            async with client.stream("POST", "v1/generate", json=payload,
                                     headers={"Authorization": "Bearer " + self.settings.gateway_key,
                                              "X-Recording-ID": config["configurable"]["recording_id"]}) as response:
                status = response.status_code
                if status in (401, 403):
                    raise ServiceError("UNAUTHORIZED", 401, False)
                if status in (400, 422):
                    raise ServiceError("INVALID_REQUEST", 422, False)
                body = bytearray()
                async for part in response.aiter_bytes():
                    body.extend(part)
                    if len(body) > BODY_LIMIT:
                        if status == 413:
                            raise ServiceError("TEXT_TOO_LARGE", 413, False)
                        raise ServiceError("INVALID_GATEWAY_RESPONSE", 502)
                try:
                    data = strict_json(bytes(body))
                except (ValueError, UnicodeError):
                    if status == 413:
                        raise ServiceError("TEXT_TOO_LARGE", 413, False) from None
                    if status != 200:
                        raise ServiceError("LLM_GATEWAY_UNAVAILABLE") from None
                    raise ServiceError("INVALID_GATEWAY_RESPONSE", 502) from None
                if status != 200:
                    code = data.get("error", {}).get("code") if isinstance(data, dict) and isinstance(data.get("error"), dict) else None
                    if isinstance(code, str) and code in GATEWAY_ERRORS:
                        raise ServiceError(code, *GATEWAY_ERRORS[code])
                    if status == 413:
                        raise ServiceError("TEXT_TOO_LARGE", 413, False)
                    raise ServiceError("LLM_GATEWAY_UNAVAILABLE")
                try:
                    result = GatewayOutput.model_validate(data)
                except (ValidationError, ValueError):
                    raise ServiceError("INVALID_GATEWAY_RESPONSE", 502) from None
                if result.request_id != request_id:
                    raise ServiceError("INVALID_GATEWAY_RESPONSE", 502)
                outcome = "success"
                return result
        except asyncio.CancelledError:
            outcome = "cancelled"
            raise
        except httpx.TimeoutException:
            raise ServiceError("MODEL_TIMEOUT") from None
        except httpx.HTTPError:
            raise ServiceError("LLM_GATEWAY_UNAVAILABLE") from None
        finally:
            await client.aclose()
            log("gateway_transport_closed", stage=stage)
            log("gateway_request_finished", stage=stage, method="POST", route="/v1/generate", status=status,
                outcome=outcome, duration_ms=int((time.monotonic() - began) * 1000))

    async def _stage(self, instructions, text, schema, payload, stage):
        template = ChatPromptTemplate.from_messages([("system", "{instructions}"), ("human", "{transcript}")])
        pipeline = template | RunnableLambda(self._generate)
        try:
            result = await pipeline.ainvoke({"instructions": instructions, "transcript": text}, config={"configurable": {
                "request_id": payload.request_id, "recording_id": payload.recording_id,
                "schema": schema.model_json_schema(), "stage": stage}, "callbacks": []})
        except ServiceError as error:
            if error.code == "INVALID_MODEL_OUTPUT":
                log("model_output_rejected", stage=stage, attempt=1, gateway_request_id=payload.request_id,
                    error_code=error.code, reason="upstream_invalid_model_output", **model_output_fields(None))
            raise
        if result.done_reason != "stop":
            log("model_output_rejected", stage=stage, attempt=1, gateway_request_id=payload.request_id,
                error_code="INVALID_MODEL_OUTPUT", reason="output_truncated", **model_output_fields(result.content))
            raise ServiceError("INVALID_MODEL_OUTPUT", 502)
        try:
            value = strict_json(result.content)
        except (ValueError, UnicodeError):
            log("model_output_rejected", stage=stage, attempt=1, gateway_request_id=payload.request_id,
                error_code="INVALID_MODEL_OUTPUT", reason="invalid_json", **model_output_fields(result.content))
            raise ServiceError("INVALID_MODEL_OUTPUT", 502) from None
        try:
            parsed = schema.model_validate(value)
        except (ValidationError, ValueError, UnicodeError):
            log("model_output_rejected", stage=stage, attempt=1, gateway_request_id=payload.request_id,
                error_code="INVALID_MODEL_OUTPUT", reason="invalid_schema", **model_output_fields(result.content))
            raise ServiceError("INVALID_MODEL_OUTPUT", 502) from None
        return parsed, result.model

    async def _diary_stage(self, instructions, payload, stage, parse, schema=None):
        # Completed earlier stages remain in this request while only malformed
        # output is retried. Transport/configuration errors belong to sync's queue.
        template = ChatPromptTemplate.from_messages([("human", "{instructions}")])
        pipeline = template | RunnableLambda(self._generate)
        for attempt in range(1, 4):
            log("diary_stage_started", stage=stage, attempt=attempt, max_attempts=3)
            result = None
            gateway_request_id = str(uuid4())
            try:
                result = await pipeline.ainvoke({"instructions": instructions}, config={"configurable": {
                    "request_id": gateway_request_id, "recording_id": payload.recording_id,
                    "schema": schema, "stage": stage}, "callbacks": []})
                if result.done_reason != "stop":
                    raise ValueError("unfinished output")
                parsed = parse(result.content)
            except (ValidationError, ValueError, UnicodeError, RecursionError):
                log("diary_stage_output_rejected", stage=stage, attempt=attempt,
                    error_code="INVALID_MODEL_OUTPUT", retry_scheduled=attempt < 3,
                    gateway_request_id=gateway_request_id,
                    reason=diary_rejection_reason(stage, result),
                    **model_output_fields(result.content if result is not None else None))
                if attempt == 3:
                    log("diary_stage_exhausted", stage=stage, attempts=3,
                        error_code="INVALID_MODEL_OUTPUT", queue_retry_required=True)
                    raise ServiceError("INVALID_MODEL_OUTPUT", 502) from None
            except ServiceError as error:
                # Gateway can reject truncated/model output before business parsing.
                if error.code != "INVALID_MODEL_OUTPUT":
                    raise
                log("diary_stage_output_rejected", stage=stage, attempt=attempt,
                    error_code=error.code, retry_scheduled=attempt < 3,
                    gateway_request_id=gateway_request_id,
                    reason="upstream_invalid_model_output", **model_output_fields(None))
                if attempt == 3:
                    log("diary_stage_exhausted", stage=stage, attempts=3,
                        error_code=error.code, queue_retry_required=True)
                    raise
            else:
                log("diary_stage_finished", stage=stage, attempt=attempt, outcome="success")
                return parsed, result.model

    async def process(self, payload):
        if payload.mode not in ("task", "diary"):
            raise ServiceError("MODE_NOT_SUPPORTED", 422, False)
        if len(payload.text.encode()) > TEXT_LIMIT:
            raise ServiceError("TEXT_TOO_LARGE", 413, False)
        with tracing_context(enabled=False):
            if payload.mode == "task":
                prompt = payload.prompts["task"] if payload.prompts else self.prompt
                parsed, model = await self._stage(prompt, payload.text, TaskResult, payload, "task")
                version = "sha256:" + hashlib.sha256(prompt.encode()).hexdigest()
                return ProcessOutput(**parsed.model_dump(), model=model, prompt_version=version)
            # Snapshot all prompts before any call. The selected type is user data,
            # never an LLM classification result. Defaults support older callers.
            prompts = dict(payload.prompts) if payload.prompts else {
                stage: (Path(__file__).parent.parent / "prompts" / f"fidelity-{stage}.txt").read_text(encoding="utf-8")
                for stage in ("correct", "metadata")}
            if any(not prompt.strip() or "{text}" not in prompt or len(prompt.encode()) >= TEXT_LIMIT for prompt in prompts.values()):
                raise ServiceError("INVALID_REQUEST", 422, False)
            version = "sha256:" + hashlib.sha256(json.dumps(prompts, sort_keys=True, ensure_ascii=False).encode()).hexdigest()
            fidelity = "metadata" in prompts
            category = payload.diary_type if fidelity else None
            corrected, correction_model = await self._diary_stage(
                render_diary_prompt(prompts["correct"], payload.text, category=category),
                payload, "diary_correct", parse_fidelity_correction if fidelity else parse_correction)
            source_words = len(DIARY_WORD.findall(payload.text))
            if source_words <= 30:
                corrected_words = len(DIARY_WORD.findall(corrected))
                if corrected_words - source_words >= 5 and 2 * corrected_words > 3 * source_words:
                    corrected = payload.text
            known_themes = list(payload.known_themes or [])
            metadata_template = prompts["metadata" if fidelity else "themes"]
            metadata_prompt = render_diary_prompt(metadata_template, corrected, known_themes, category=category)
            # Suggestions are auxiliary. Never shorten the source or correction.
            while known_themes and len(metadata_prompt.encode()) > TEXT_LIMIT:
                known_themes.pop()
                metadata_prompt = render_diary_prompt(metadata_template, corrected, known_themes, category=category)
            if fidelity:
                metadata, model = await self._diary_stage(
                    metadata_prompt, payload, "diary_metadata", parse_metadata, DIARY_METADATA_SCHEMA)
                if model != correction_model:
                    raise ServiceError("INVALID_GATEWAY_RESPONSE", 502)
                return DiaryOutput(**metadata.model_dump(), text=corrected, model=model, prompt_version=version)
            themes, themes_model = await self._diary_stage(metadata_prompt, payload, "diary_themes", parse_themes)
            # Old Actuarius adds the selected type before asking for a title.
            title_prompt = render_diary_prompt(prompts["title"], f"#### Type: #{payload.diary_type}\n\n" + corrected)
            title, model = await self._diary_stage(title_prompt, payload, "diary_title", parse_title)
            if model != correction_model or themes_model != correction_model:
                raise ServiceError("INVALID_GATEWAY_RESPONSE", 502)
            return DiaryOutput(title=title, themes=themes, text=corrected, model=model, prompt_version=version)


def render_diary_prompt(template, text, themes=(), *, category=None):
    # Replace placeholders only in the template, never in user-provided text.
    # The original Actuarius theme separator is intentionally preserved.
    if category is None:
        values = {"text": text, "themes": "".join(theme + ", /n" for theme in themes)}
    else:
        values = {"text": text, "themes": "\n".join(themes), "category": category}
    return re.sub(r"\{(text|themes|category)\}", lambda match: values.get(match.group(1), match.group()), template)


def diary_rejection_reason(stage, result):
    if result is None:
        return "output_unavailable"
    if result.done_reason != "stop":
        return "output_truncated"
    if stage == "diary_themes":
        themes = re.findall(r"<theme>(.*?)</theme>", result.content, re.DOTALL)
        if not themes or not any(theme.strip() for theme in themes):
            return "no_themes"
        if any("<" in theme or ">" in theme for theme in themes):
            return "nested_theme_tags"
        return "invalid_themes"
    if stage == "diary_title":
        return "invalid_title"
    if stage == "diary_metadata":
        return "invalid_metadata"
    return "invalid_corrected_text"


def parse_correction(raw):
    return CorrectedText(text=raw).text


def parse_fidelity_correction(raw):
    return parse_correction(raw.strip())


def parse_metadata(raw):
    metadata = DiaryMetadata.model_validate(strict_json(raw))
    themes = [theme.strip() for theme in metadata.themes]
    if any("<" in theme or ">" in theme for theme in themes):
        raise ValueError("theme contains tags")
    return DiaryMetadata(title=parse_title(metadata.title), themes=themes)


def parse_themes(raw):
    themes = re.findall(r"<theme>(.*?)</theme>", raw, re.DOTALL)
    if any("<" in theme or ">" in theme for theme in themes):
        raise ValueError("nested theme tags")
    return DiaryMetadata(title="validation", themes=[theme.strip() for theme in themes]).themes


def parse_title(raw):
    if "/" in raw or "\\" in raw:
        raise ValueError("slash in title")
    # Surrounding whitespace is formatting; embedded newlines remain invalid.
    return DiaryMetadata(title=raw.strip(), themes=["validation"]).title
