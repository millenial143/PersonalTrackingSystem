"""Generic Ollama HTTP gateway with owned, cancellable streaming transport."""
import asyncio
import json
import time
from uuid import UUID, uuid4
import httpx
from contracts import BODY_LIMIT, ServiceError, GenerateOutput, resolved_options
from context_guard import check_context
from lifecycle import log
from output_log import rejected_output


class OllamaRunner:
    def __init__(self, settings, transport=None):
        self.settings = settings
        self.transport = transport
        self.on_active = lambda: None
        self.http = httpx.AsyncClient(base_url=settings.ollama_url, timeout=10, trust_env=False, transport=transport)

    async def _json(self, method, path, **kwargs):
        began, status, outcome = time.monotonic(), None, "error"
        log("ollama_request_started", method=method, route=path)
        try:
            response = await self.http.request(method, path, **kwargs)
            status = response.status_code
            if response.status_code == 404:
                raise ServiceError("MODEL_NOT_READY")
            response.raise_for_status()
            if len(response.content) > 2*1024*1024:
                raise ValueError("response too large")
            result = response.json()
            if not isinstance(result, dict):
                raise ValueError("bad object")
            outcome = "success"
            return result
        except ServiceError:
            raise
        except (httpx.HTTPError, ValueError):
            raise ServiceError("OLLAMA_UNAVAILABLE") from None
        finally:
            log("ollama_request_finished", method=method, route=path, status=status,
                outcome=outcome, duration_ms=int((time.monotonic()-began)*1000))

    async def preflight(self, payload):
        options = resolved_options(self.settings, payload)
        tags = (await self._json("GET", "/api/tags")).get("models")
        if not isinstance(tags, list):
            raise ServiceError("OLLAMA_UNAVAILABLE")
        name = self.settings.model if ":" in self.settings.model.rsplit("/",1)[-1] else self.settings.model + ":latest"
        tag = next((t for t in tags if isinstance(t,dict) and t.get("name") == name), None)
        if tag is None:
            raise ServiceError("MODEL_NOT_READY")
        shown = await self._json("POST", "/api/show", json={"model": self.settings.model})
        check_context(payload, options, tag, shown)

    async def generate(self, payload):
        body = {"model": self.settings.model,
                "messages": [message.model_dump() for message in payload.messages],
                "options": resolved_options(self.settings, payload),
                "keep_alive": int(self.settings.deadline+self.settings.idle+30),
                "stream": True, "truncate": False, "shift": False}
        if payload.response_format is not None:
            body["format"] = payload.response_format
        client = httpx.AsyncClient(base_url=self.settings.ollama_url, timeout=httpx.Timeout(self.settings.deadline, connect=10),
                                   trust_env=False, transport=self.transport)
        began, outcome = time.monotonic(), "error"
        log("model_request_started", request_id=payload.request_id, model=self.settings.model, route="/api/chat")
        pieces, content_bytes, wire_bytes = [], 0, 0
        pending = b""
        done_reason = None
        started = False

        def invalid_output(reason, fragment=None, candidate=None):
            # Only data returned by a successful Ollama stream is included.
            # Never substitute request messages or a non-200 HTTP error body.
            if pieces or candidate is not None:
                output, kind = "".join(pieces) + (candidate or ""), "model_text"
            else:
                output, kind = fragment, "wire_fragment"
            rejected_output(output, reason, output_kind=kind,
                            request_id=payload.request_id, model=self.settings.model,
                            stage="gateway", done_reason=done_reason if done_reason in ("stop", "length", None) else "invalid")
            return ServiceError("INVALID_MODEL_OUTPUT", 502)

        try:
            async with client.stream("POST", "/api/chat", json=body) as response:
                if response.status_code != 200:
                    if response.status_code == 404:
                        raise ServiceError("MODEL_NOT_READY")
                    if response.status_code == 400:
                        raise ServiceError("INVALID_REQUEST", 422, False)
                    raw = b""
                    async for part in response.aiter_bytes():
                        raw += part
                        if len(raw) > BODY_LIMIT:
                            break
                    code = "MODEL_OOM" if b"out of memory" in raw.lower() or b"cuda error" in raw.lower() else "OLLAMA_UNAVAILABLE"
                    raise ServiceError(code)
                async for part in response.aiter_bytes():
                    wire_bytes += len(part)
                    pending += part
                    if len(pending) > BODY_LIMIT or wire_bytes > 8*BODY_LIMIT:
                        raise invalid_output("stream_too_large", pending)
                    while b"\n" in pending:
                        line, pending = pending.split(b"\n", 1)
                        if not line.strip():
                            continue
                        candidate = None
                        reason = "malformed_chunk"
                        try:
                            chunk = json.loads(line)
                            reason = "invalid_chunk_shape"
                            if not isinstance(chunk, dict):
                                raise ValueError()
                            if "error" in chunk:
                                raw = str(chunk["error"]).lower()
                                raise ServiceError("MODEL_OOM" if "out of memory" in raw or "cuda error" in raw else "OLLAMA_UNAVAILABLE")
                            reason = "invalid_done_flag"
                            if type(chunk.get("done")) is not bool:
                                raise ValueError()
                            reason = "invalid_content"
                            content = chunk["message"]["content"]
                            if not isinstance(content, str):
                                raise ValueError()
                            candidate = content
                            reason = "invalid_utf8_content"
                            content_bytes += len(content.encode("utf-8"))
                            reason = "output_too_large"
                            if content_bytes > BODY_LIMIT:
                                raise ValueError()
                            pieces.append(content)
                            candidate = None
                            if chunk["done"]:
                                done_reason = chunk.get("done_reason")
                                reason = "unknown_done_reason"
                                if done_reason not in ("stop", "length"):
                                    raise ValueError()
                        except (ValueError, KeyError, TypeError):
                            raise invalid_output(reason, line, candidate) from None
                        if not started:
                            self.on_active()
                            started = True
                        if done_reason:
                            break
                    if done_reason:
                        break
            if done_reason is None:
                raise invalid_output("missing_completion", pending or None)
            result = GenerateOutput(request_id=payload.request_id, content="".join(pieces), model=self.settings.model,
                                    done_reason=done_reason)
            if len(result.model_dump_json().encode()) > BODY_LIMIT:
                raise invalid_output("response_too_large")
            try:
                for model in await self.running():
                    log("model_placement", model=model["name"], placement="unknown", size=model.get("size"), size_vram=model.get("size_vram"))
            except ServiceError:
                log("model_placement", model=self.settings.model, placement="unknown")
            outcome = "success"
            return result
        except asyncio.CancelledError:
            outcome = "cancelled"
            log("model_request_cancelled", request_id=payload.request_id, model=self.settings.model)
            raise
        except httpx.TimeoutException:
            raise ServiceError("MODEL_TIMEOUT") from None
        except httpx.HTTPError:
            raise ServiceError("OLLAMA_UNAVAILABLE") from None
        finally:
            await client.aclose()
            log("model_request_transport_closed", request_id=payload.request_id, model=self.settings.model)
            log("model_request_finished", request_id=payload.request_id, model=self.settings.model, outcome=outcome,
                duration_ms=int((time.monotonic()-began)*1000))

    async def running(self):
        data = await self._json("GET", "/api/ps")
        models = data.get("models")
        if not isinstance(models, list) or any(not isinstance(m,dict) or not isinstance(m.get("name"),str) or not m["name"] for m in models):
            raise ServiceError("OLLAMA_UNAVAILABLE")
        return models

    async def unload_all(self):
        models = await self.running()
        # Always unload configured model, including an in-flight load not yet in /ps.
        names = {self.settings.model, *(m["name"] for m in models)}
        for name in sorted(names):
            await self._json("POST", "/api/generate", json={"model": name, "keep_alive": 0, "stream": False})
        while await self.running():
            await asyncio.sleep(.2)

    async def restart_runtime(self, request_id=None):
        """The supervisor proves the previous owned process group is gone.

        A mere empty /api/ps cannot prove that a pending load has stopped. Only
        this authenticated control operation can authorize automatic recovery.
        """
        if not self.settings.control_url or not self.settings.control_key:
            raise ServiceError("GPU_RECOVERY_UNAVAILABLE")
        request_id = str(UUID(request_id)) if request_id else str(uuid4())
        began, status, outcome = time.monotonic(), None, "error"
        log("ollama_restart_request_started", recovery_request_id=request_id)
        def object_pairs(items):
            result = {}
            for key, value in items:
                if key in result:
                    raise ValueError("duplicate key")
                result[key] = value
            return result
        try:
            async with httpx.AsyncClient(base_url=self.settings.control_url.rstrip("/") + "/",
                    timeout=httpx.Timeout(self.settings.recovery_timeout, connect=10), trust_env=False,
                    follow_redirects=False, transport=self.transport) as client:
                async with client.stream("POST", "restart", json={"request_id": request_id},
                        headers={"Authorization": "Bearer " + self.settings.control_key}) as response:
                    status = response.status_code
                    if status != 200 or response.headers.get("content-length", "").isdigit() and int(response.headers["content-length"]) > 65536:
                        raise ServiceError("OLLAMA_RESTART_FAILED")
                    body = bytearray()
                    async for part in response.aiter_bytes():
                        body.extend(part)
                        if len(body) > 65536:
                            raise ServiceError("OLLAMA_RESTART_FAILED")
                    proof = json.loads(body, object_pairs_hook=object_pairs)
                    if (not isinstance(proof, dict) or set(proof) != {"request_id", "stopped", "ready", "epoch"}
                            or proof["request_id"] != request_id or proof["stopped"] is not True
                            or proof["ready"] is not True or not isinstance(proof["epoch"], str)):
                        raise ServiceError("OLLAMA_RESTART_FAILED")
                    UUID(proof["epoch"])
                    outcome = "success"
                    return proof
        except asyncio.CancelledError:
            outcome = "cancelled"
            raise
        except ServiceError:
            raise
        except httpx.TimeoutException:
            raise ServiceError("OLLAMA_RESTART_TIMEOUT") from None
        except (httpx.HTTPError, ValueError, UnicodeError, RecursionError):
            raise ServiceError("OLLAMA_RESTART_FAILED") from None
        finally:
            log("ollama_restart_request_finished", recovery_request_id=request_id,
                status=status, outcome=outcome, duration_ms=int((time.monotonic()-began)*1000))

    async def close(self):
        await self.http.aclose()
