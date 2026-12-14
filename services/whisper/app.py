"""Private selectable Whisper CUDA API. No audio/transcript logging."""
import asyncio
from contextlib import asynccontextmanager
import hmac
import os
from pathlib import Path
import subprocess
import tempfile
import time
import uuid

from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse
from gpu_state import GpuState, GpuStateInvalid
from model_runtime import ModelRuntime, ProcessingError, log, REQUEST_CONTEXT

MAX_BYTES = 128 * 1024 * 1024
MAX_SECONDS = 7200
RUNTIME = None
ENGINE = "openai"
MODEL_NAME = "medium"
ENGINES = ("openai", "faster")
MODELS = ("tiny", "base", "small", "medium", "large-v3")
LOCK = asyncio.Lock()


def setting(name: str, default: str = "") -> str:
    return os.environ.get(name, os.environ.get(name.replace("PTS_", "LTT_", 1), default))


def error(status, code, message):
    log("asr_request_failed", error_code=code, status=status)
    return JSONResponse(status_code=status, content={"error": {"code": code, "message": message, "retryable": status == 503}})


def positive_setting(name, default):
    value = float(setting(name, str(default)))
    if not 0 < value < 86400:
        raise RuntimeError(f"{name} must be positive and below one day")
    return value


@asynccontextmanager
async def lifespan(_app):
    global ENGINE, MODEL_NAME, RUNTIME, LOCK
    if not setting("PTS_ASR_KEY"):
        raise RuntimeError("PTS_ASR_KEY is required")
    ENGINE, MODEL_NAME = setting("PTS_ASR_ENGINE", "openai"), setting("PTS_ASR_MODEL", "medium")
    if ENGINE not in ENGINES:
        raise RuntimeError("PTS_ASR_ENGINE must be openai or faster")
    if MODEL_NAME not in MODELS:
        raise RuntimeError("PTS_ASR_MODEL must be tiny, base, small, medium or large-v3")
    mode = setting("PTS_GPU_MODE", "dedicated")
    if mode not in ("dedicated", "shared"):
        raise RuntimeError("PTS_GPU_MODE must be dedicated or shared")
    state = GpuState(setting("PTS_GPU_STATE_DIR", "/gpu-state"), "whisper", setting("PTS_GPU_ID", "0")) if mode == "shared" else None
    RUNTIME = ModelRuntime(state, idle_seconds=positive_setting("PTS_GPU_IDLE_SECONDS", 10),
                           wait_seconds=positive_setting("PTS_GPU_WAIT_SECONDS", 30),
                           stop_seconds=positive_setting("PTS_GPU_STOP_SECONDS", 30))
    LOCK = asyncio.Lock()
    await RUNTIME.open()
    try:
        yield
    finally:
        close = asyncio.create_task(RUNTIME.close())
        while not close.done():
            try:
                await asyncio.shield(close)
            except asyncio.CancelledError:
                pass
        close.result()
        RUNTIME = None


app = FastAPI(lifespan=lifespan, docs_url=None, redoc_url=None, openapi_url=None)


@app.get("/health")
async def health():
    return {"status": "ok", "model_state": RUNTIME.model_state if RUNTIME else "unloaded",
            "model": MODEL_NAME, "engine": ENGINE, "device": "cuda"}


@app.post("/v1/transcribe")
async def transcribe(request: Request):
    identifiers = {"request_id": str(uuid.uuid4())}
    for header, field in (("x-request-id", "request_id"), ("x-recording-id", "recording_id")):
        try:
            identifiers[field] = str(uuid.UUID(request.headers.get(header, "")))
        except ValueError:
            pass
    context = REQUEST_CONTEXT.set(identifiers)
    started, status = time.monotonic(), 503
    log("http_request_started", method="POST", route="/v1/transcribe")
    try:
        result = await _transcribe(request)
        status = getattr(result, "status_code", 200)
        return result
    except asyncio.CancelledError:
        status = 499
        raise
    finally:
        log("http_request_finished", method="POST", route="/v1/transcribe", status=status,
            duration_ms=round((time.monotonic() - started) * 1000),
            outcome="success" if status == 200 else "error")
        REQUEST_CONTEXT.reset(context)


async def _transcribe(request: Request):
    expected = setting("PTS_ASR_KEY")
    if not expected or not hmac.compare_digest(request.headers.get("authorization", "").encode(), ("Bearer " + expected).encode()):
        return error(401, "UNAUTHORIZED", "Valid ASR key required")
    if request.headers.get("content-type", "").split(";")[0] != "audio/mpeg":
        return error(422, "INVALID_AUDIO", "Expected MP3 audio")
    if LOCK.locked():
        return error(503, "BUSY", "Speech service is busy")
    async with LOCK:
        with tempfile.TemporaryDirectory(prefix="pts-asr-") as temporary:
            source, output = Path(temporary) / "input.mp3", Path(temporary) / "decoded.f32"
            size = 0
            try:
                with source.open("wb") as stream:
                    async for chunk in request.stream():
                        size += len(chunk)
                        if size > MAX_BYTES:
                            return error(413, "TOO_LARGE", "Audio exceeds 128 MiB")
                        stream.write(chunk)
                if not size:
                    return error(422, "INVALID_AUDIO", "Empty audio")
                # Keep the lock and temporary files until GPU work finishes even
                # if the requesting client disconnects/cancels its coroutine.
                if RUNTIME is None:
                    raise ProcessingError("ASR_UNAVAILABLE")
                inference = asyncio.create_task(RUNTIME.transcribe(source, output))
                cancelled = False
                while not inference.done():
                    try:
                        await asyncio.shield(inference)
                    except asyncio.CancelledError:
                        cancelled = True
                if cancelled:
                    # Even repeated cancellation cannot free temp files or
                    # admit another request before the GPU operation finishes.
                    try:
                        inference.result()
                    finally:
                        raise asyncio.CancelledError()
                return inference.result()
            except GpuStateInvalid:
                return error(503, "GPU_STATE_INVALID", "GPU state requires operator recovery")
            except ProcessingError as failure:
                if failure.code == "INVALID_AUDIO":
                    return error(422, failure.code, "Unable to decode recording")
                return error(503, failure.code, "GPU is busy" if failure.code == "GPU_BUSY" else "Speech processing failed")
            except (ValueError, subprocess.TimeoutExpired):
                return error(422, "INVALID_AUDIO", "Unable to decode the recording within audio limits")
            except Exception:
                return error(503, "ASR_UNAVAILABLE", "Speech processing failed")
