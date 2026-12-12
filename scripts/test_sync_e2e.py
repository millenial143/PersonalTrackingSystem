#!/usr/bin/env python3
"""Isolated real desktop/server E2E, split around the Android emulator upload.

No Docker mutations. Requires an empty test server and a state directory under
/tmp. Tokens are read from private files and are never printed or passed as text
in process arguments. This uses the same sync coordinator as the desktop UI.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import ssl
import stat
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

MARKER = "pts-isolated-sync-e2e-v1"


def identifier() -> str:
    return str(uuid.uuid4())


def write_private(path: Path, data: str) -> None:
    temporary = path.with_name(path.name + ".part")
    fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    temporary.replace(path)


def read_key(path: Path) -> str:
    meta = path.lstat()
    if not stat.S_ISREG(meta.st_mode) or stat.S_ISLNK(meta.st_mode) or meta.st_mode & 0o077 or meta.st_size > 16384:
        raise RuntimeError("Device key must be a private regular file (0600), at most 16 KiB")
    raw = path.read_text().strip()
    key = json.loads(raw)["key"] if raw.startswith("{") else raw
    if not isinstance(key, str) or not key or len(key) > 4096 or any(char.isspace() for char in key):
        raise RuntimeError("Invalid device key file")
    return key


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class Harness:
    def __init__(self, args: argparse.Namespace):
        self.args = args
        candidate = Path(args.state_dir).absolute()
        if candidate.is_symlink() or not candidate.resolve().is_relative_to(Path("/tmp").resolve()) or candidate.resolve() == Path("/tmp"):
            raise RuntimeError("E2E state must be a dedicated ordinary directory under /tmp")
        self.root = candidate.resolve()
        self.manifest_path = self.root / "state.json"
        if args.phase == "prepare":
            if self.root.exists() and any(self.root.iterdir()) and not self.manifest_path.is_file():
                raise RuntimeError("Refusing a nonempty directory without an E2E marker")
            self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
            if self.root.stat().st_mode & 0o077:
                raise RuntimeError("E2E directory must be private (0700)")
            self.state = json.loads(self.manifest_path.read_text()) if self.manifest_path.exists() else {"marker": MARKER, "run_id": identifier()}
            self.state.update(endpoint=args.endpoint.rstrip("/"), desktop_cli=str(Path(args.desktop_cli).resolve()))
            self.desktop_key = read_key(Path(args.desktop_key_file))
            self.mobile_key = read_key(Path(args.mobile_key_file))
            write_private(self.root / "desktop.key", self.desktop_key)
            write_private(self.root / "mobile.key", self.mobile_key)
            ca = Path(args.ca_file).read_text() if args.ca_file else ""
            if len(ca.encode()) > 65536:
                raise RuntimeError("CA certificate is too large")
            write_private(self.root / "root-ca.pem", ca)
        else:
            self.state = json.loads(self.manifest_path.read_text())
            self.desktop_key = read_key(self.root / "desktop.key")
            self.mobile_key = read_key(self.root / "mobile.key")
        if self.state.get("marker") not in (MARKER, "ltt-isolated-sync-e2e-v1"):
            raise RuntimeError("State marker mismatch")
        self.endpoint = self.state["endpoint"]
        url = urllib.parse.urlsplit(self.endpoint)
        if url.username or url.password or url.query or url.fragment or url.path or not url.hostname:
            raise RuntimeError("Endpoint must contain only scheme, hostname and port")
        if url.scheme != "https" and not (url.scheme == "http" and url.hostname in {"localhost", "127.0.0.1", "::1"}):
            raise RuntimeError("HTTPS required, except explicit localhost test HTTP")
        ca_path = self.root / "root-ca.pem"
        self.ca = ca_path.read_text()
        self.context = ssl.create_default_context(cafile=str(ca_path)) if self.ca else ssl.create_default_context()
        self.http = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect(), urllib.request.HTTPSHandler(context=self.context))
        self.data = self.root / "desktop-data"
        self.data.mkdir(mode=0o700, exist_ok=True)
        self.diary = self.root / "obsidian"
        self.diary.mkdir(mode=0o700, exist_ok=True)
        self.binary = Path(self.state["desktop_cli"])
        if not self.binary.is_file():
            raise RuntimeError("Build the desktop sync_client example first")

    def save_state(self) -> None:
        write_private(self.manifest_path, json.dumps(self.state, indent=2) + "\n")

    def http_json(self, method: str, path: str, body: dict | None = None, *, key: str | None = None, expected: int | None = None) -> dict:
        payload = None if body is None else json.dumps(body, ensure_ascii=False).encode()
        headers = {"Content-Type": "application/json", "Authorization": "Bearer " + (self.desktop_key if key is None else key)}
        request = urllib.request.Request(self.endpoint + path, data=payload, headers=headers, method=method)
        try:
            response = self.http.open(request, timeout=60)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            data = response.read(64 * 1024 * 1024 + 1)
            if len(data) > 64 * 1024 * 1024:
                raise RuntimeError("Server response exceeds fixture limit")
            result = json.loads(data)
            if expected is not None:
                if response.status != expected:
                    raise RuntimeError(f"Expected HTTP {expected}, got {response.status} for {method} {path}")
            elif response.status not in range(200, 300):
                raise RuntimeError(f"HTTP {response.status}: {result.get('error', {}).get('code', 'UNKNOWN')} for {method} {path}")
            return result

    def cli(self, method: str, params: dict | None = None, *, key: bool = False, expect_failure: bool = False) -> dict:
        parameter_file = self.root / "request.json"
        write_private(parameter_file, json.dumps(params or {}, ensure_ascii=False))
        args = [str(self.binary), "--data-dir", str(self.data), "--method", method, "--params-file", str(parameter_file)]
        if key:
            args += ["--key-file", str(self.root / "desktop.key")]
        result = subprocess.run(args, capture_output=True, text=True, timeout=120)
        if expect_failure:
            if result.returncode == 0:
                raise RuntimeError(f"Expected desktop {method} to reject untrusted TLS")
            return {"rejected": True}
        if result.returncode:
            diagnostic = result.stderr[-1500:]
            for secret in (self.desktop_key, self.mobile_key):
                diagnostic = diagnostic.replace(secret, "[redacted]")
            raise RuntimeError(f"Desktop {method} failed: {diagnostic}")
        return json.loads(result.stdout)

    def settings(self, ca: str | None = None) -> dict:
        return {"origin": self.endpoint, "ca_pem": self.ca if ca is None else ca, "diary_folder": str(self.diary), "allow_loopback_http": self.endpoint.startswith("http://")}

    def check_identity(self) -> dict:
        info = self.http_json("GET", "/v1/info")
        if info.get("server_id") != self.state["server_id"] or info.get("database_id") != self.state["database_id"]:
            raise RuntimeError("Test server/database identity changed; refusing fixture writes")
        return info

    def prepare(self) -> None:
        info = self.http_json("GET", "/v1/info")
        if self.state.get("prepared"):
            self.check_identity()
            self.print_prepared()
            return
        if info.get("database_id") is not None:
            raise RuntimeError("Preparation requires a fresh empty test server, never a user's database")
        self.state["server_id"] = info["server_id"]
        self.save_state()
        project_folder = self.root / "fixture-project"
        project_folder.mkdir(mode=0o700, exist_ok=True)
        connected = self.cli("storage.projects.connect", {"request_id": identifier(), "path": str(project_folder), "name": "Android E2E"})
        project_id = connected.get("project_id") or connected.get("project", {}).get("id")
        if project_id is None:
            raise RuntimeError("Desktop did not return a project ID")
        seed = self.cli("storage.tasks.create", {"request_id": identifier(), "project_id": project_id, "title": "Desktop E2E seed", "description": "Synthetic task; no user data", "due": None, "planned_on": None})
        seed_task = seed.get("task", seed)
        self.state.update(project_id=project_id, seed_task_id=seed_task["id"])
        self.cli("save", self.settings(), key=True)
        self.cli("test")
        self.cli("database")
        info = self.http_json("GET", "/v1/info")
        self.state["database_id"] = info["database_id"]
        projects = self.http_json("GET", "/v1/projects", key=self.mobile_key)["projects"]
        if not any(row["id"] == project_id for row in projects):
            raise RuntimeError("Desktop project did not reach the mobile project catalog")
        self.http_json("GET", "/v1/snapshot", key=self.mobile_key, expected=403)
        self.http_json("GET", "/v1/projects", key="invalid-test-key", expected=401)
        self.state["prepared"] = True
        self.save_state()
        self.print_prepared()

    def print_prepared(self) -> None:
        print(json.dumps({"prepared": True, "state_dir": str(self.root), "project_id": self.state["project_id"], "server_id": self.state["server_id"], "database_id": self.state["database_id"], "mobile_key_file": str(self.root / "mobile.key")}, indent=2), flush=True)

    def tasks(self) -> list[dict]:
        result = self.cli("storage.tasks.list", {"project_id": self.state["project_id"], "include_done": True, "include_deleted": True, "limit": 100})
        if result.get("next_cursor"):
            raise RuntimeError("Unexpected task pagination in isolated fixture")
        return [view.get("task", view) for view in result["tasks"]]

    def wait_recording(self, recording_id: str, expected: str = "ready") -> dict:
        deadline = time.monotonic() + self.args.timeout
        previous = None
        while time.monotonic() < deadline:
            record = self.http_json("GET", f"/v1/recordings/{recording_id}")["recording"]
            state = record["state"]
            if state != previous:
                print(f"Recording {recording_id}: {state}", flush=True)
                previous = state
            if state == expected:
                return record
            if state == "failed":
                raise RuntimeError(f"Processing failed: {(record.get('error') or {}).get('code', 'UNKNOWN')}")
            time.sleep(2)
        raise RuntimeError("Timed out waiting for real Whisper/LLM processing")

    def verify(self) -> None:
        self.check_identity()
        mobile = json.loads(Path(self.args.mobile_report).read_text())
        if not mobile.get("passed") or mobile.get("recordings", {}).get("project_id") != self.state["project_id"]:
            raise RuntimeError("Android E2E report is missing or belongs to another test project")
        task_record = self.wait_recording(mobile["recordings"]["task_recording_id"])
        diary_record = self.wait_recording(mobile["recordings"]["diary_recording_id"], "transcribed")
        if not task_record.get("transcript") or not diary_record.get("transcript"):
            raise RuntimeError("Synthetic speech produced an empty transcript")
        self.cli("database")
        tasks = self.tasks()
        matches = [task for task in tasks if task["id"] == task_record["task_id"]]
        assert len(matches) == 1, "Audio recording must create exactly one desktop task"
        assert matches[0]["description"] == task_record["result_description"], "Desktop description must match the validated processor output"
        assert matches[0]["title"] == task_record["result_title"]
        assert sum(task.get("extensions", {}).get("pts.voice_recording_id", task.get("extensions", {}).get("ltt.voice_recording_id")) == task_record["id"] for task in tasks) == 1
        assert len(tasks) == 2, "Fixture must contain only the original task and one voice task"
        assert matches[0].get("due") is None
        assert any(task["id"] == self.state["seed_task_id"] for task in tasks), "Existing desktop task was lost"
        self.cli("database")
        assert sum(task["id"] == task_record["task_id"] for task in self.tasks()) == 1
        self.verify_diary(diary_record)
        tls = self.verify_tls()
        report = {"passed": True, "server_id": self.state["server_id"], "database_id": self.state["database_id"], "project_id": self.state["project_id"], "task_id": task_record["task_id"], "task_count_for_recording": 1,
                  "transcript_sha256": hashlib.sha256(task_record["transcript"].encode()).hexdigest(), "diary_transcript_retained_without_processing": True, "tls": tls,
                  "desktop_path": "real owner sync coordinator (headless), not visual UI acceptance", "android_report": str(Path(self.args.mobile_report).resolve())}
        write_private(self.root / "result.json", json.dumps(report, indent=2) + "\n")
        print(json.dumps(report, indent=2), flush=True)

    def verify_diary(self, recording: dict) -> None:
        # Diary chains are pending: ASR must finish and retain the transcript,
        # without publishing invented Markdown or marking a diary recording ready.
        assert recording["state"] == "transcribed"
        assert recording.get("result_text") is None
        self.cli("diary")
        files = [file for file in self.http_json("GET", "/v1/diary/files")["files"] if file["recording_id"] == recording["id"]]
        assert files == [], "Unsupported diary processing must not publish files"
        current = self.http_json("GET", f"/v1/recordings/{recording['id']}")["recording"]
        assert current["transcript"] == recording["transcript"]
        assert current["state"] == "transcribed"

    def verify_tls(self) -> str:
        if not self.endpoint.startswith("https://"):
            return "not tested: explicit localhost HTTP endpoint"
        self.cli("test")
        wrong_ca = self.root / "wrong-ca.pem"
        result = subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=PTS E2E unrelated CA", "-keyout", str(self.root / "wrong-ca.key"), "-out", str(wrong_ca)], capture_output=True, timeout=30)
        if result.returncode:
            raise RuntimeError("Could not generate an unrelated test CA")
        try:
            self.cli("save", self.settings(wrong_ca.read_text()), key=True)
            self.cli("test", expect_failure=True)
        finally:
            self.cli("save", self.settings(), key=True)
        self.cli("test")
        return "desktop HTTPS accepted correct CA, rejected unrelated CA, restored correct trust"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=["prepare", "verify"])
    parser.add_argument("--state-dir", required=True)
    parser.add_argument("--desktop-cli")
    parser.add_argument("--endpoint")
    parser.add_argument("--desktop-key-file")
    parser.add_argument("--mobile-key-file")
    parser.add_argument("--ca-file")
    parser.add_argument("--mobile-report")
    parser.add_argument("--timeout", type=int, default=600)
    args = parser.parse_args()
    if args.phase == "prepare" and not all((args.desktop_cli, args.endpoint, args.desktop_key_file, args.mobile_key_file)):
        parser.error("prepare needs --desktop-cli, --endpoint and both key files")
    if args.phase == "verify" and not args.mobile_report:
        parser.error("verify needs --mobile-report")
    harness = Harness(args)
    if args.phase == "prepare": harness.prepare()
    else: harness.verify()


if __name__ == "__main__":
    try: main()
    except Exception as error:
        print(f"E2E failed: {error}", file=sys.stderr)
        sys.exit(1)
