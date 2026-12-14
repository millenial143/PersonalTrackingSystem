"""Prompt -> owned gateway HTTP call -> strict business result, via LangChain."""
import asyncio
import hashlib
import json
from pathlib import Path
import time
import httpx
from langchain_core.prompts import ChatPromptTemplate
from langchain_core.runnables import RunnableLambda
from langsmith import tracing_context
from pydantic import ValidationError
from .contracts import BODY_LIMIT, TEXT_LIMIT, GatewayOutput, TaskResult, ProcessOutput, ServiceError
from .events import log

# Safe, stable error codes only: never forward gateway exception/message content.
GATEWAY_ERRORS = {
    "SERVICE_BUSY": (503, True), "GPU_BUSY": (503, True), "GPU_STATE_INVALID": (503, True),
    "GPU_RECOVERY_REQUIRED": (503, True), "MODEL_TIMEOUT": (503, True),
    "MODEL_NOT_READY": (503, True), "MODEL_OOM": (503, True),
    "OLLAMA_UNAVAILABLE": (503, True), "CONTEXT_CHECK_UNAVAILABLE": (503, True),
    "CONTEXT_LIMIT": (413, False), "TEXT_TOO_LARGE": (413, False),
    "INVALID_MODEL_OUTPUT": (502, True),
}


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
        # The static prompt is a value, not a template; user braces remain data.
        template = ChatPromptTemplate.from_messages([("system", "{instructions}"), ("human", "{transcript}")]).partial(instructions=prompt)
        self.chain = template | RunnableLambda(self._generate) | RunnableLambda(self._parse)

    async def _generate(self, prompt, config):
        request_id = config["configurable"]["request_id"]
        messages = [{"role": {"system": "system", "human": "user", "ai": "assistant"}[message.type],
                     "content": message.content} for message in prompt.to_messages()]
        if sum(len(message["content"].encode()) for message in messages) > TEXT_LIMIT:
            raise ServiceError("TEXT_TOO_LARGE", 413, False)
        payload = {"request_id": request_id, "messages": messages,
                   "response_format": TaskResult.model_json_schema(), "options": {"temperature": 0.0}}
        began, status, outcome = time.monotonic(), None, "error"
        log("gateway_request_started", method="POST", route="/v1/generate")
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
            log("gateway_transport_closed")
            log("gateway_request_finished", method="POST", route="/v1/generate", status=status,
                outcome=outcome, duration_ms=int((time.monotonic() - began) * 1000))

    async def _parse(self, result):
        if result.done_reason != "stop":
            raise ServiceError("INVALID_MODEL_OUTPUT", 502)
        try:
            parsed = TaskResult.model_validate(strict_json(result.content))
        except (ValidationError, ValueError, UnicodeError):
            raise ServiceError("INVALID_MODEL_OUTPUT", 502) from None
        return ProcessOutput(**parsed.model_dump(), model=result.model, prompt_version=self.prompt_version)

    async def process(self, payload):
        if payload.mode != "task":
            raise ServiceError("MODE_NOT_SUPPORTED", 422, False)
        if len(payload.text.encode()) > TEXT_LIMIT:
            raise ServiceError("TEXT_TOO_LARGE", 413, False)
        # Explicit tracing disable also wins over operator telemetry env settings.
        with tracing_context(enabled=False):
            return await self.chain.ainvoke({"transcript": payload.text},
                       config={"configurable": {"request_id": payload.request_id, "recording_id": payload.recording_id}, "callbacks": []})
