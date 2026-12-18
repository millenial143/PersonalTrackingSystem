#!/usr/bin/env python3
"""Opt-in isolated Rust sync -> real Python processor -> fixture gateway smoke.

Run with the processor virtualenv's Python:
  python test_diary_pipeline.py --server-binary /absolute/path/to/pts-sync-server

Requires installed processor dependencies, builds/installs nothing, and uses only
temporary data and ephemeral loopback listeners. Audio/model responses are fixtures;
this verifies contracts and persistence, not speech/model quality or the desktop UI.
"""
from __future__ import annotations

import argparse
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

HERE = Path(__file__).resolve().parent
RAW = b"ID3 synthetic diary pipeline fixture\x00\xff"
TRANSCRIPT = "Исходный синтетический текст."
CORRECTED = "Исправленный синтетический текст."
REPROCESSED = "Повторно исправленный синтетический текст."
CORRECT_PROMPT = "PIPELINE_CORRECTION_SENTINEL {text}"
THEMES_PROMPT = "PIPELINE_THEMES_SENTINEL {text} {themes}"
TITLE_PROMPT = "PIPELINE_TITLE_SENTINEL {text}"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def request(origin, path, key=None, method="GET", body=None, headers=None):
    values = dict(headers or {})
    if key:
        values["Authorization"] = "Bearer " + key
    if isinstance(body, dict):
        body = json.dumps(body, ensure_ascii=False).encode()
        values["Content-Type"] = "application/json"
    req = urllib.request.Request(origin + path, data=body, headers=values, method=method)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(req, timeout=5) as response:
        data = response.read(2 * 1024 * 1024)
        if response.headers.get_content_type() == "application/json":
            return json.loads(data)
        return data


def wait_for(check, processes=(), timeout=30):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if any(process.poll() is not None for process in processes):
            raise AssertionError("An isolated child process exited before readiness")
        try:
            result = check()
            if result:
                return result
        except (urllib.error.URLError, TimeoutError, ConnectionError):
            pass
        time.sleep(.1)
    raise AssertionError("Isolated pipeline did not reach the expected state in time")


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


@contextmanager
def child(command, env, log):
    process = subprocess.Popen(command, env=env, stdin=subprocess.DEVNULL,
                               stdout=log, stderr=log)
    try:
        yield process
    finally:
        if process.poll() is None:
            process.send_signal(signal.SIGINT)
            try:
                process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)


def processor_child(port):
    sys.path.insert(0, str(HERE / "processor"))
    import uvicorn
    from pts_processor.api import create_app
    from pts_processor.settings import Settings
    settings = Settings(key=os.environ["PTS_PROCESSOR_KEY"],
                        gateway_url=os.environ["PTS_LLM_GATEWAY_URL"],
                        gateway_key=os.environ["PTS_LLM_GATEWAY_KEY"],
                        allow_http=True, deadline=45)
    uvicorn.run(create_app(settings), host="127.0.0.1", port=port,
                log_level="critical", access_log=False)


def smoke(binary):
    # Fail before creating processes if the caller's chosen interpreter lacks deps.
    sys.path.insert(0, str(HERE / "processor"))
    import uvicorn  # noqa: F401
    from pts_processor.chain import TaskChain  # noqa: F401

    processor_key, asr_key, gateway_key = (secrets.token_urlsafe(24) for _ in range(3))
    calls, asr_calls, fixture_errors = [], [], []

    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            try:
                data = self.rfile.read(int(self.headers.get("Content-Length", "0")))
                if self.path == "/v1/transcribe":
                    assert self.headers["Authorization"] == "Bearer " + asr_key
                    assert self.headers["Content-Type"] == "audio/mpeg"
                    assert data == RAW
                    asr_calls.append(True)
                    result = {"text": TRANSCRIPT}
                else:
                    assert self.path == "/v1/generate"
                    assert self.headers["Authorization"] == "Bearer " + gateway_key
                    value = json.loads(data)
                    calls.append(value)
                    assert "response_format" not in value
                    cycle, stage = divmod(len(calls) - 1, 3)
                    assert cycle in (0, 1)
                    corrected = REPROCESSED if cycle else CORRECTED
                    if stage == 0:
                        # Reprocessing must still use the original ASR transcript.
                        assert value["messages"] == [
                            {"role": "user", "content": CORRECT_PROMPT.replace("{text}", TRANSCRIPT)}]
                        content = corrected
                    elif stage == 1:
                        known = "C#, /nПамять, /n" if cycle else ""
                        assert value["messages"] == [{"role": "user", "content":
                            THEMES_PROMPT.replace("{text}", corrected).replace("{themes}", known)}]
                        content = "<theme>Память</theme><theme>C#</theme>"
                    else:
                        assert value["messages"] == [{"role": "user", "content":
                            TITLE_PROMPT.replace("{text}", "#### Type: #diary\n\n" + corrected)}]
                        content = "Повторная обработка" if cycle else "Проверка конвейера"
                    result = {"request_id": value["request_id"],
                              "content": content,
                              "model": "synthetic-contract-fixture", "done_reason": "stop", "mock": False}
                encoded = json.dumps(result, ensure_ascii=False).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(encoded)))
                self.end_headers()
                self.wfile.write(encoded)
            except Exception as error:
                fixture_errors.append(type(error).__name__)
                self.send_error(500, "Fixture contract assertion failed")

    with tempfile.TemporaryDirectory(prefix="pts-diary-pipeline-") as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(("PTS_", "LTT_"))}
        fake = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
        thread = threading.Thread(target=fake.serve_forever, daemon=True)
        thread.start()
        fixture_origin = f"http://127.0.0.1:{fake.server_port}"
        processor_port, sync_port = free_port(), free_port()
        processor_origin = f"http://127.0.0.1:{processor_port}"
        sync_origin = f"http://127.0.0.1:{sync_port}"
        env.update(PTS_SERVER_DATA=str(root / "sync"), PTS_SERVER_BIND=f"127.0.0.1:{sync_port}",
                   PTS_ASR_URL=fixture_origin, PTS_ASR_KEY=asr_key,
                   PTS_PROCESSOR_URL=processor_origin, PTS_PROCESSOR_KEY=processor_key,
                   PTS_LLM_GATEWAY_URL=fixture_origin, PTS_LLM_GATEWAY_KEY=gateway_key,
                   PTS_LLM_TIMEOUT_SECONDS="60")
        # Administrative CLI output is captured in memory; no generated key goes in argv/logs.
        def issue(role):
            output = subprocess.run([str(binary), "key", role, "isolated-pipeline"], env=env,
                                    capture_output=True, check=True, timeout=15)
            return json.loads(output.stdout)["key"]
        desktop, mobile = issue("desktop"), issue("mobile")
        try:
            log_path = root / "children.log"
            descriptor = os.open(log_path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
            with os.fdopen(descriptor, "wb") as log:
                with child([sys.executable, str(Path(__file__).resolve()), "--processor-child", str(processor_port)], env, log) as processor:
                    wait_for(lambda: request(processor_origin, "/health"), [processor])
                    edited_meta = None
                    for restart in range(2):
                        with child([str(binary), "serve"], env, log) as server:
                            wait_for(lambda: request(sync_origin, "/v1/info", desktop), [server, processor])
                            if restart:
                                assets = request(sync_origin, "/v1/diary/assets", desktop)["files"]
                                assert assets == processed_assets
                                persisted = next(meta for meta in assets if meta["id"] == archive_meta["id"])
                                assert request(sync_origin, f"/v1/diary/assets/{persisted['id']}", desktop) == edited_bytes
                                assert (root / "sync" / "diary" / persisted["path"]).read_bytes() == edited_bytes
                                # A lost acknowledgement replay stays idempotent even
                                # after completion and a complete server restart.
                                assert request(sync_origin, reprocess_route, desktop, "POST", reprocess_body) == queued
                                time.sleep(1)
                                assert ready() and len(calls) == 6 and len(asr_calls) == 1
                                assert request(sync_origin, "/v1/diary/assets", desktop)["files"] == assets
                                break
                            config = request(sync_origin, "/v1/processing/config", desktop)
                            diary = next(item for item in config["config"]["diary_types"] if item["id"] == "diary")
                            diary.update(correct_prompt=CORRECT_PROMPT, themes_prompt=THEMES_PROMPT, title_prompt=TITLE_PROMPT)
                            request(sync_origin, "/v1/processing/config", desktop, "PUT", {
                                "request_id": str(uuid.uuid4()), "expected_etag": config["etag"], "config": config["config"]})
                            ident = str(uuid.uuid4())
                            route = f"/v1/recordings/{ident}?kind=diary&diary_type=diary&diary_date=2026-12-10"
                            headers = {"Content-Type": "audio/mpeg", "X-Audio-SHA256": sha(RAW),
                                       "X-Created-At": "2026-12-10T10:00:00Z"}
                            request(sync_origin, route, mobile, "PUT", RAW, headers)
                            def ready():
                                if fixture_errors:
                                    raise AssertionError("Fixture rejected the real pipeline contract")
                                recording = request(sync_origin, f"/v1/recordings/{ident}", mobile)["recording"]
                                assert recording["state"] != "failed", "Synthetic recording processing failed"
                                return recording if recording["state"] == "ready" else None
                            wait_for(ready, [server, processor])
                            assert len(calls) == 3
                            assets = request(sync_origin, "/v1/diary/assets", desktop)["files"]
                            assert len(assets) == 5 and not any(meta["deleted"] for meta in assets)
                            contents = {}
                            for meta in assets:
                                data = request(sync_origin, f"/v1/diary/assets/{meta['id']}?revision={meta['revision']}", desktop)
                                assert len(data) == meta["size"] and sha(data) == meta["sha256"]
                                contents[meta["path"]] = data
                            assert contents[f"Recordings/{ident}.mp3"] == RAW
                            assert contents[f"Texts/{ident}.txt"].decode() == TRANSCRIPT
                            note_meta = next(meta for meta in assets if meta["kind"] == "note")
                            note = contents[note_meta["path"]].decode()
                            assert "10.12.2026" in note_meta["path"]
                            for fragment in ("#### Type: #diary", CORRECTED, "#### Links:", "[[Память]]",
                                             f"Audio File name: {ident}.mp3", f"Text File name: {ident}.txt", "Date: 10.12.2026"):
                                assert fragment in note
                            links = [data.decode() for path, data in contents.items() if path.startswith("Links/")]
                            assert len(links) == 2 and all("[[Проверка конвейера" in text for text in links)
                            request(sync_origin, route, mobile, "PUT", RAW, headers)
                            assert request(sync_origin, "/v1/diary/assets", desktop)["files"] == assets
                            assert len(calls) == 3
                            edited_bytes = note.encode() + b"\r\nUser edit preserved byte-for-byte in archive.\r\n"
                            query = urllib.parse.urlencode({"request_id": str(uuid.uuid4()), "base_revision": note_meta["revision"], "path": "Notes/User renamed note.md"})
                            edit_route = f"/v1/diary/assets/{note_meta['id']}?{query}"
                            edit_headers = {"Content-Type": "application/octet-stream"}
                            edited_meta = request(sync_origin, edit_route, desktop, "PUT", edited_bytes, edit_headers)["file"]
                            assert request(sync_origin, edit_route, desktop, "PUT", edited_bytes, edit_headers)["file"] == edited_meta
                            assert request(sync_origin, f"/v1/diary/assets/{edited_meta['id']}", desktop) == edited_bytes
                            reprocess_route = f"/v1/recordings/{ident}/reprocess"
                            reprocess_body = {"request_id": str(uuid.uuid4())}
                            queued = request(sync_origin, reprocess_route, desktop, "POST", reprocess_body)
                            assert queued["recording"]["state"] == "transcribed"
                            assert queued["recording"]["transcript"] == TRANSCRIPT
                            assert request(sync_origin, reprocess_route, desktop, "POST", reprocess_body) == queued
                            wait_for(ready, [server, processor])
                            assert len(calls) == 6 and len(asr_calls) == 1
                            current = request(sync_origin, f"/v1/recordings/{ident}", mobile)["recording"]
                            assert current["transcript"] == TRANSCRIPT and current["result_text"] == REPROCESSED
                            processed_assets = request(sync_origin, "/v1/diary/assets", desktop)["files"]
                            assert len(processed_assets) == 6
                            archives = [meta for meta in processed_assets if meta["kind"] == "archive"]
                            assert len(archives) == 1
                            archive_meta = archives[0]
                            assert archive_meta["path"].startswith("Old_pages/")
                            assert "User renamed note" in archive_meta["path"]
                            assert archive_meta["sha256"] == sha(edited_bytes)
                            assert archive_meta["size"] == len(edited_bytes)
                            assert request(sync_origin, f"/v1/diary/assets/{archive_meta['id']}", desktop) == edited_bytes
                            assert (root / "sync" / "diary" / archive_meta["path"]).read_bytes() == edited_bytes
                            assert not (root / "sync" / "diary" / "Notes/User renamed note.md").exists()
                            replacement = next(meta for meta in processed_assets if meta["id"] == note_meta["id"])
                            assert replacement["path"].startswith("Notes/Повторная обработка")
                            replacement_bytes = request(sync_origin, f"/v1/diary/assets/{replacement['id']}", desktop)
                            assert REPROCESSED in replacement_bytes.decode() and "User edit preserved" not in replacement_bytes.decode()
                            assert request(sync_origin, reprocess_route, desktop, "POST", reprocess_body) == queued
                            assert request(sync_origin, "/v1/diary/assets", desktop)["files"] == processed_assets
                    assert not fixture_errors and len(calls) == 6 and len(asr_calls) == 1
        finally:
            fake.shutdown()
            fake.server_close()
            thread.join(timeout=5)
    print("PASS: Rust sync + Python processor, six gateway calls, original transcript reprocess, exact archive, replay and restart persistence")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server-binary", type=Path, help="Explicit already-built Rust sync-server binary")
    parser.add_argument("--processor-child", type=int, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.processor_child is not None:
        processor_child(args.processor_child)
        return
    if args.server_binary is None or not args.server_binary.is_absolute() or not args.server_binary.is_file():
        parser.error("--server-binary must be an absolute path to an already-built binary")
    smoke(args.server_binary)


if __name__ == "__main__":
    main()
