"""Authenticated bounded internal API. Sync owns persistence and retries."""
import asyncio
from contextlib import asynccontextmanager, suppress
import hmac
import time
from uuid import uuid4
from fastapi import FastAPI, Request, Depends
from fastapi.exceptions import RequestValidationError
from fastapi.responses import JSONResponse
from fastapi.security import HTTPBearer
from .chain import TaskChain, strict_json
from .contracts import BODY_LIMIT, ProcessInput, ProcessOutput, DiaryOutput, ServiceError
from .events import context, log
from .settings import Settings


def failure(error, request_id):
    return JSONResponse({"error": {"code": error.code, "message": error.code,
                         "retryable": error.retryable}, "request_id": request_id}, status_code=error.status)


async def cancel_and_join(task):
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
    """Pure ASGI: preserves disconnect events after buffering the bounded body."""
    def __init__(self, app, get_settings):
        self.app, self.get_settings = app, get_settings

    async def __call__(self, scope, receive, send):
        if scope["type"] != "http":
            return await self.app(scope, receive, send)
        request_id = str(uuid4())
        scope.setdefault("state", {})["request_id"] = request_id
        token = context.set({"request_id": request_id})
        route = scope["path"] if scope["path"] in ("/health", "/v2/process", "/docs", "/openapi.json") else "unknown"
        began, status = time.monotonic(), 503
        log("http_request_started", method=scope["method"], route=route)
        async def send_logged(message):
            nonlocal status
            if message["type"] == "http.response.start":
                status = message["status"]
            await send(message)
        try:
            if scope["path"] == "/v2/process":
                headers = dict(scope["headers"])
                expected = ("Bearer " + self.get_settings().key).encode()
                if not hmac.compare_digest(headers.get(b"authorization", b""), expected):
                    return await failure(ServiceError("UNAUTHORIZED", 401, False), request_id)(scope, receive, send_logged)
                if headers.get(b"content-type", b"").split(b";", 1)[0].strip().lower() != b"application/json":
                    return await failure(ServiceError("INVALID_REQUEST", 422, False), request_id)(scope, receive, send_logged)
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
                try:
                    strict_json(bytes(body))
                except (ValueError, UnicodeError, RecursionError):
                    return await failure(ServiceError("INVALID_REQUEST", 422, False), request_id)(scope, receive, send_logged)
                replayed = False
                async def replay():
                    nonlocal replayed
                    if not replayed:
                        replayed = True
                        return {"type": "http.request", "body": bytes(body), "more_body": False}
                    return await receive()
                await self.app(scope, replay, send_logged)
            else:
                await self.app(scope, receive, send_logged)
        except asyncio.CancelledError:
            status = 499
            raise
        finally:
            log("http_request_finished", method=scope["method"], route=route, status=status,
                outcome="success" if status < 400 else "error", duration_ms=int((time.monotonic() - began) * 1000))
            context.reset(token)


def create_app(settings=None, chain=None):
    @asynccontextmanager
    async def lifespan(_app):
        nonlocal settings, chain
        settings = settings or Settings.from_env()
        chain = chain or TaskChain(settings)
        yield

    api = FastAPI(title="PTS sync processor", version="2.0.0", lifespan=lifespan)
    api.add_middleware(Boundary, get_settings=lambda: settings)
    documented_bearer = HTTPBearer(auto_error=False)

    @api.exception_handler(ServiceError)
    async def service_error(request, error):
        return failure(error, request.state.request_id)

    @api.exception_handler(RequestValidationError)
    async def validation_error(request, _error):
        return failure(ServiceError("INVALID_REQUEST", 422, False), request.state.request_id)

    @api.get("/health")
    async def health():
        return {"status": "ok", "capabilities": {"diary": True}}

    @api.post("/v2/process", response_model=ProcessOutput | DiaryOutput, dependencies=[Depends(documented_bearer)])
    async def process(payload: ProcessInput, request: Request):
        request.state.request_id = payload.request_id
        token = context.set({"request_id": payload.request_id, "recording_id": payload.recording_id})
        began, outcome = time.monotonic(), "error"
        log("chain_started", mode=payload.mode if payload.mode in ("task", "diary") else "unsupported")
        task = asyncio.create_task(chain.process(payload))
        async def disconnected():
            while True:
                if await request.is_disconnected():
                    return
                await asyncio.sleep(.05)
        watcher = asyncio.create_task(disconnected())
        try:
            done, _ = await asyncio.wait((task, watcher), timeout=settings.deadline, return_when=asyncio.FIRST_COMPLETED)
            if task not in done:
                await cancel_and_join(task)
                raise ServiceError("MODEL_TIMEOUT")
            result = await task
            if len(result.model_dump_json().encode()) > BODY_LIMIT:
                raise ServiceError("INVALID_MODEL_OUTPUT", 502)
            outcome = "success"
            return result
        except asyncio.CancelledError:
            outcome = "cancelled"
            await cancel_and_join(task)
            raise
        except ServiceError as error:
            log("chain_failed", error_code=error.code)
            raise
        except Exception:
            await cancel_and_join(task)
            log("chain_failed", error_code="PROCESSOR_UNAVAILABLE")
            raise ServiceError("PROCESSOR_UNAVAILABLE") from None
        finally:
            await cancel_and_join(watcher)
            log("chain_finished", outcome=outcome, duration_ms=int((time.monotonic() - began) * 1000))
            context.reset(token)

    return api
