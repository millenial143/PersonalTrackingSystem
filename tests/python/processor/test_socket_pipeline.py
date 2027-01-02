"""Opt-in real TCP processor -> actual gateway -> fake Ollama cancellation.

No model/GPU/Docker. Only gateway model metadata preflight is stubbed;
HTTP, LangChain processor, gateway inference transport/lifecycle are real.
"""
import asyncio
from contextlib import suppress
import importlib.util
import json
import os
from pathlib import Path
import socket
import sys
from uuid import uuid4
import httpx
import pytest
import uvicorn
from pts_processor.api import create_app
from pts_processor.settings import Settings as ProcessorSettings

pytestmark = pytest.mark.skipif(os.environ.get("PTS_TEST_LOCAL_SOCKETS") != "1", reason="Explicit isolated loopback integration")


@pytest.mark.parametrize("trigger", ["deadline", "disconnect"])
def test_processor_cancel_closes_gateway_ollama_then_releases_gpu(tmp_path, trigger):
    gateway_path = Path(__file__).resolve().parents[3] / "services/llm-server"
    if not (gateway_path / "app.py").is_file():
        pytest.skip("Full repository with services/llm-server is required for the TCP pipeline test")
    sys.path.insert(0, str(gateway_path))
    from runner import OllamaRunner
    from settings import Settings as GatewaySettings
    from lifecycle import Lifecycle
    from gpu_state import initialize
    spec = importlib.util.spec_from_file_location("socket_gateway_app", gateway_path / "app.py")
    gateway_app_module = importlib.util.module_from_spec(spec); spec.loader.exec_module(gateway_app_module)

    async def run():
        events, handlers, serving = [], set(), []
        chat_started, chat_closed = asyncio.Event(), asyncio.Event()
        async def ollama(reader, writer):
            task = asyncio.current_task(); handlers.add(task)
            try:
                headers = await reader.readuntil(b"\r\n\r\n")
                path = headers.split(b" ")[1].decode()
                length = next((int(line.split(b":", 1)[1]) for line in headers.split(b"\r\n") if line.lower().startswith(b"content-length:")), 0)
                data = json.loads(await reader.readexactly(length)) if length else {}
                if path == "/api/chat":
                    assert data["messages"][-1]["content"] == "Не удалять 12 синтетических файлов."
                    assert data["truncate"] is False and data["shift"] is False
                    events.append("chat_started"); chat_started.set()
                    writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nTransfer-Encoding: chunked\r\n\r\n")
                    chunk=b'{"model":"phi4","message":{"role":"assistant","content":""},"done":false}\n'
                    writer.write(f"{len(chunk):x}\r\n".encode()+chunk+b"\r\n")
                    await writer.drain()
                    assert await asyncio.wait_for(reader.read(), 8) == b""
                    events.append("ollama_connection_closed"); chat_closed.set()
                    return
                if path == "/api/generate":
                    assert data["keep_alive"] == 0
                    await asyncio.wait_for(chat_closed.wait(), 3)
                    events.append("unload_received")
                    body=b'{"done":true,"done_reason":"unload"}'
                else:
                    assert path == "/api/ps"
                    body=b'{"models":[]}'
                writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: "+str(len(body)).encode()+b"\r\n\r\n"+body)
                await writer.drain()
            finally:
                writer.close()
                with suppress(ConnectionError): await writer.wait_closed()
                handlers.discard(task)
        fake = await asyncio.start_server(ollama, "127.0.0.1", 0)
        fake_port = fake.sockets[0].getsockname()[1]
        initialize(tmp_path / "gpu")
        gateway_settings = GatewaySettings(key="gateway-test", gpu_directory=str(tmp_path / "gpu"),
                            ollama_url=f"http://127.0.0.1:{fake_port}", deadline=6, cleanup_timeout=3)
        runner = OllamaRunner(gateway_settings)
        async def checked_preflight(_payload): pass
        runner.preflight = checked_preflight
        lifecycle = Lifecycle(gateway_settings, runner)

        async def serve(app):
            sock = socket.socket(); sock.bind(("127.0.0.1", 0)); sock.listen(); sock.setblocking(False)
            port = sock.getsockname()[1]
            server = uvicorn.Server(uvicorn.Config(app, host="127.0.0.1", port=port, log_level="critical", access_log=False, lifespan="on", timeout_graceful_shutdown=3))
            task = asyncio.create_task(server.serve(sockets=[sock]))
            serving.append((server, task, sock))
            deadline = asyncio.get_running_loop().time() + 5
            while not server.started:
                if task.done(): task.result()
                assert asyncio.get_running_loop().time() < deadline
                await asyncio.sleep(.01)
            return port

        try:
            gateway_port = await serve(gateway_app_module.create_app(gateway_settings, runner, lifecycle))
            config = ProcessorSettings(key="processor-test", gateway_url=f"http://127.0.0.1:{gateway_port}", gateway_key="gateway-test", allow_http=True,
                                       deadline=.5 if trigger == "deadline" else 5)
            processor_port = await serve(create_app(config))
            async with httpx.AsyncClient(trust_env=False, timeout=8) as client:
                task = asyncio.create_task(client.post(f"http://127.0.0.1:{processor_port}/v2/process",
                    json={"mode":"task","text":"Не удалять 12 синтетических файлов.","recording_id":str(uuid4()),"request_id":str(uuid4())},
                    headers={"Authorization":"Bearer processor-test"}))
                await asyncio.wait_for(chat_started.wait(), 4)
                if trigger == "disconnect":
                    task.cancel()
                    with pytest.raises(asyncio.CancelledError): await task
                else:
                    result = await task
                    assert result.status_code == 503 and result.json()["error"]["code"] == "MODEL_TIMEOUT"
                await asyncio.wait_for(chat_closed.wait(), 4)
                deadline = asyncio.get_running_loop().time() + 4
                while lifecycle.snapshot()["owner"] != "free":
                    assert asyncio.get_running_loop().time() < deadline
                    await asyncio.sleep(.01)
                assert events.index("ollama_connection_closed") < events.index("unload_received")
                assert not lifecycle.recovery
        finally:
            for server, _, _ in reversed(serving): server.should_exit = True
            for _, task, sock in reversed(serving):
                try:
                    await asyncio.wait_for(task, 6)
                finally:
                    sock.close()
            fake.close(); await fake.wait_closed()
            if handlers:
                await asyncio.wait_for(asyncio.gather(*handlers), 5)
    asyncio.run(run())
