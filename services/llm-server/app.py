"""Standalone authenticated model inference HTTP API."""
import asyncio
from contextlib import asynccontextmanager, suppress
import hmac
import json
import time
from uuid import UUID, uuid4
from fastapi import FastAPI, Request, Depends
from fastapi.security import HTTPBearer
from fastapi.exceptions import RequestValidationError
from fastapi.responses import JSONResponse
from contracts import BODY_LIMIT, TEXT_LIMIT, GenerateInput, GenerateOutput, RecoveryInput, ServiceError, resolved_options
from lifecycle import Lifecycle, log, REQUEST_CONTEXT
from settings import Settings
from output_log import rejected_output


def failure(error, request_id):
    return JSONResponse({"error": {"code": error.code, "message": error.code,
                         "retryable": error.retryable}, "request_id": request_id}, status_code=error.status)


async def cancel_and_join(task):
    """Cancel once; repeated parent cancellation must not interrupt GPU cleanup."""
    if not task.done():
        task.cancel()
    while not task.done():
        try:
            await asyncio.shield(task)
        except asyncio.CancelledError:
            pass
        except Exception:
            break
    with suppress(asyncio.CancelledError, Exception):
        task.result()


class Boundary:
    """Pure ASGI: buffer bounded input once, then forward real disconnect events."""
    def __init__(self, app, get_settings):
        self.app, self.get_settings = app, get_settings

    async def __call__(self, scope, receive, send):
        if scope["type"] != "http":
            return await self.app(scope, receive, send)
        request_id = str(uuid4())
        identifiers = {"request_id": request_id}
        headers = dict(scope["headers"])
        try:
            identifiers["recording_id"] = str(UUID(headers.get(b"x-recording-id", b"").decode("latin-1")))
        except ValueError:
            # Optional correlation metadata follows Whisper's UUID-only policy.
            pass
        context = REQUEST_CONTEXT.set(identifiers)
        state = scope.setdefault("state", {})
        state["request_id"] = request_id
        known = ("/health", "/docs", "/openapi.json", "/v1/generate", "/v2/admin/gpu-state", "/v2/admin/recover-gpu")
        route = scope["path"] if scope["path"] in known else "unknown"
        began, status = time.monotonic(), 503
        log("http_request_started", request_id=request_id, route=route, method=scope["method"])
        async def send_logged(message):
            nonlocal status
            if message["type"] == "http.response.start":
                status = message["status"]
            await send(message)
        try:
            if route.startswith(("/v1/", "/v2/")):
                if not hmac.compare_digest(headers.get(b"authorization", b""), ("Bearer " + self.get_settings().key).encode()):
                    return await failure(ServiceError("UNAUTHORIZED", 401, False), request_id)(scope, receive, send_logged)
                body = bytearray()
                while True:
                    message = await receive()
                    if message["type"] == "http.disconnect":
                        status = 499
                        return
                    part = message.get("body", b"")
                    if len(body) + len(part) > BODY_LIMIT:
                        return await failure(ServiceError("TEXT_TOO_LARGE", 413, False), request_id)(scope, receive, send_logged)
                    body.extend(part)
                    if not message.get("more_body", False):
                        break
                replayed = False
                async def replay():
                    nonlocal replayed
                    if not replayed:
                        replayed = True
                        return {"type":"http.request", "body":bytes(body), "more_body":False}
                    return await receive()
                await self.app(scope, replay, send_logged)
            else:
                await self.app(scope, receive, send_logged)
        except asyncio.CancelledError:
            status = 499
            raise
        finally:
            log("http_request_finished", request_id=request_id, client_request_id=state["request_id"], route=route,
                status=status, duration_ms=int((time.monotonic()-began)*1000))
            REQUEST_CONTEXT.reset(context)


def create_app(settings=None, runner=None, lifecycle=None):
    @asynccontextmanager
    async def lifespan(app):
        nonlocal settings, runner, lifecycle
        settings = settings or Settings.from_env()
        if runner is None:
            from runner import OllamaRunner
            runner = OllamaRunner(settings)
        lifecycle = lifecycle or Lifecycle(settings, runner)
        await lifecycle.start()
        try:
            yield
        finally:
            await lifecycle.close()

    api = FastAPI(title="PTS model gateway", version="1.0.0", lifespan=lifespan)
    documented_bearer = HTTPBearer(auto_error=False)

    api.add_middleware(Boundary, get_settings=lambda: settings)

    @api.exception_handler(ServiceError)
    async def service_error(request, error):
        return failure(error, request.state.request_id)

    @api.exception_handler(RequestValidationError)
    async def validation_error(request, error):
        return failure(ServiceError("INVALID_REQUEST", 422, False), request.state.request_id)

    @api.get("/health")
    async def health():
        return {"status": "ok", "model_loaded": "not_checked", "gpu_recovery_required": lifecycle.recovery}

    @api.post("/v1/generate", response_model=GenerateOutput, dependencies=[Depends(documented_bearer)])
    async def generate(payload: GenerateInput, request: Request):
        request.state.request_id = payload.request_id
        REQUEST_CONTEXT.set({**REQUEST_CONTEXT.get(), "request_id": payload.request_id})
        if sum(len(message.content.encode("utf-8")) for message in payload.messages) > TEXT_LIMIT:
            raise ServiceError("TEXT_TOO_LARGE", 413, False)
        resolved_options(settings, payload)
        log("generation_started", request_id=payload.request_id, model=settings.model)
        began = time.monotonic()
        task = asyncio.create_task(lifecycle.process(payload))
        try:
            # A disconnected processor must not leave detached generation running.
            while not task.done():
                await asyncio.sleep(.1)
                if await request.is_disconnected():
                    await cancel_and_join(task)
                    raise ServiceError("MODEL_TIMEOUT")
            result = await task
            output = result
            if len(output.model_dump_json().encode()) > BODY_LIMIT:
                rejected_output(output.content, "response_too_large", stage="gateway_response",
                                request_id=payload.request_id, model=output.model,
                                done_reason=output.done_reason)
                raise ServiceError("INVALID_MODEL_OUTPUT", 502)
            log("generation_finished", request_id=payload.request_id, outcome="success", duration_ms=int((time.monotonic()-began)*1000))
            return output
        except ServiceError as error:
            log("generation_finished", request_id=payload.request_id, outcome="error", error_code=error.code,
                duration_ms=int((time.monotonic()-began)*1000))
            raise
        except asyncio.CancelledError:
            await cancel_and_join(task)
            raise
        except Exception:
            await cancel_and_join(task)
            log("generation_finished", request_id=payload.request_id, outcome="error", error_code="OLLAMA_UNAVAILABLE")
            raise ServiceError("OLLAMA_UNAVAILABLE") from None

    @api.get("/v2/admin/gpu-state", dependencies=[Depends(documented_bearer)])
    async def gpu_state():
        return lifecycle.snapshot()

    @api.post("/v2/admin/recover-gpu", dependencies=[Depends(documented_bearer)])
    async def recover(payload: RecoveryInput, request: Request):
        request.state.request_id = payload.request_id
        return await lifecycle.recover(payload)

    return api


app = create_app()
