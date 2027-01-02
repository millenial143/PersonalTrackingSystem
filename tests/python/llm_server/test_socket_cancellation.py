"""Opt-in real loopback transport test; no Ollama/model/GPU required."""
import asyncio
import json
import os
import sys
from pathlib import Path
from uuid import uuid4
import pytest
sys.path.insert(0, str((Path(__file__).resolve().parents[3] / "services/llm-server")))
from runner import OllamaRunner
from settings import Settings
from lifecycle import Lifecycle
from contracts import GenerateInput, ServiceError
from gpu_state import initialize

pytestmark = pytest.mark.skipif(os.environ.get("PTS_TEST_LOCAL_SOCKETS") != "1", reason="Explicit isolated loopback test")


def test_actual_socket_closed_before_unload_and_free(tmp_path):
    async def run():
        events = []
        closed = asyncio.Event()
        handlers = set()
        async def handler(reader, writer):
            current = asyncio.current_task()
            handlers.add(current)
            try:
                headers = await reader.readuntil(b"\r\n\r\n")
                path = headers.split(b" ")[1].decode()
                length = next((int(line.split(b":",1)[1]) for line in headers.split(b"\r\n") if line.lower().startswith(b"content-length:")), 0)
                data = json.loads(await reader.readexactly(length)) if length else {}
                if path == "/api/chat":
                    events.append("chat_started")
                    assert data["truncate"] is False and data["shift"] is False
                    writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nTransfer-Encoding: chunked\r\n\r\n")
                    chunk = b'{"model":"phi4","message":{"role":"assistant","content":""},"done":false}\n'
                    writer.write(f"{len(chunk):x}\r\n".encode()+chunk+b"\r\n")
                    await writer.drain()
                    assert await asyncio.wait_for(reader.read(), 5) == b""
                    events.append("chat_connection_closed")
                    closed.set()
                    return
                if path == "/api/generate":
                    assert data["keep_alive"] == 0
                    await asyncio.wait_for(closed.wait(), 2)
                    events.append("unload_received")
                    body = b'{"done":true,"done_reason":"unload"}'
                else:
                    assert path == "/api/ps"
                    body = b'{"models":[]}'
                    events.append("ps_received")
                writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: "+str(len(body)).encode()+b"\r\n\r\n"+body)
                await writer.drain()
            finally:
                writer.close()
                await writer.wait_closed()
                handlers.discard(current)
        server = await asyncio.start_server(handler, "127.0.0.1", 0)
        port = server.sockets[0].getsockname()[1]
        initialize(tmp_path)
        settings = Settings(key="test", gpu_directory=str(tmp_path), ollama_url=f"http://127.0.0.1:{port}", deadline=.5)
        runner = OllamaRunner(settings)
        async def checked_preflight(text): pass
        runner.preflight = checked_preflight  # This test concerns cancellation, not model metadata.
        lifecycle = Lifecycle(settings, runner)
        try:
            await lifecycle.start()
            payload = GenerateInput(messages=[{"role":"user","content":"artificial"}], request_id=str(uuid4()))
            with pytest.raises(ServiceError) as error:
                await lifecycle.process(payload)
            assert error.value.code == "MODEL_TIMEOUT"
            assert closed.is_set()
            assert events.index("chat_connection_closed") < events.index("unload_received")
            assert lifecycle.snapshot()["owner"] == "free"
        finally:
            await lifecycle.close()
            server.close()
            await server.wait_closed()
            if handlers:
                await asyncio.gather(*handlers)
    asyncio.run(run())
