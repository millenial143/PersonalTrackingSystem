#!/usr/bin/env python3
"""Send one MP3 through the Android recording API; Python standard library only."""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import getpass
import hashlib
import http.client
import ipaddress
import json
import math
import os
from pathlib import Path
import re
import ssl
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

MAX_AUDIO = 128 * 1024 * 1024
MAX_RESPONSE = 8 * 1024 * 1024
STATES = {"accepted", "transcribing", "transcribed", "processing", "ready", "failed"}


class ClientError(Exception):
    def __init__(self, message, http_status=0, code=None):
        super().__init__(message)
        self.http_status = http_status
        self.code = code


def server_url(value: str, allow_http: bool = False) -> str:
    try:
        url = urllib.parse.urlsplit(value)
        port = url.port
    except ValueError:
        raise ClientError("Некорректный адрес сервера") from None
    if not url.hostname or url.username is not None or url.password is not None or url.query or url.fragment or any(c.isspace() or ord(c) < 32 for c in value):
        raise ClientError("Укажите URL сервера без ключей, query и fragment")
    loopback = url.hostname.lower() == "localhost"
    try:
        loopback = loopback or ipaddress.ip_address(url.hostname).is_loopback
    except ValueError:
        pass
    if url.scheme != "https" and not (url.scheme == "http" and allow_http and loopback):
        raise ClientError("Требуется HTTPS; --allow-http разрешает HTTP только на loopback")
    if port is not None and not 1 <= port <= 65535:
        raise ClientError("Некорректный порт сервера")
    return value.rstrip("/")


def device_key(path: Path | None) -> str:
    if path is not None:
        try:
            with path.open("rb") as stream:
                raw = stream.read(16385)
            if len(raw) > 16384:
                raise ValueError()
            value = raw.decode("utf-8").strip()
            if value.startswith("{"):
                value = json.loads(value)["key"]
        except (OSError, ValueError, KeyError, TypeError, RecursionError):
            raise ClientError("Не удалось прочитать файл ключа устройства") from None
    else:
        value = os.environ.get("PTS_MOBILE_KEY")
        if value is None:
            if not sys.stdin.isatty():
                raise ClientError("Задайте --key-file или PTS_MOBILE_KEY; скрытый ввод доступен только в терминале")
            value = getpass.getpass("Ключ устройства mobile (ввод скрыт): ")
    if not isinstance(value, str) or not value or len(value) > 4096 or any(ord(c) < 33 or ord(c) > 126 for c in value):
        raise ClientError("Некорректный ключ устройства mobile")
    return value


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise urllib.error.HTTPError(req.full_url, code, "Redirect refused", headers, fp)


class Client:
    def __init__(self, server: str, key: str, ca: Path | None = None):
        self.server = server
        self.key = key
        try:
            context = ssl.create_default_context()
            if ca is not None:
                context.load_verify_locations(cafile=str(ca))
        except (OSError, ValueError):
            raise ClientError("Не удалось загрузить публичный CA; TLS-проверка не отключалась") from None
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect(), urllib.request.HTTPSHandler(context=context))

    def request(self, method: str, path: str, audio: bytes | None = None, headers: dict | None = None, timeout: float = 60) -> dict:
        fields = {"Authorization": "Bearer " + self.key, "Accept": "application/json", **(headers or {})}
        if audio is not None:
            fields.setdefault("Content-Type", "audio/mpeg")
            fields["Content-Length"] = str(len(audio))
        request = urllib.request.Request(self.server + path, data=audio, headers=fields, method=method)
        try:
            with self.opener.open(request, timeout=timeout) as response:
                raw = response.read(MAX_RESPONSE + 1)
            if len(raw) > MAX_RESPONSE:
                raise ClientError("Ответ сервера превышает 8 МиБ")
            result = json.loads(raw)
            if not isinstance(result, dict):
                raise ValueError()
            return result
        except urllib.error.HTTPError as error:
            code = f"HTTP_{error.code}"
            try:
                raw = error.read(MAX_RESPONSE + 1)
                if len(raw) <= MAX_RESPONSE:
                    candidate = json.loads(raw).get("error", {}).get("code", "")
                    if isinstance(candidate, str) and re.fullmatch(r"[A-Z0-9_]{1,80}", candidate):
                        code = candidate
            except (OSError, ValueError, AttributeError, RecursionError):
                pass
            finally:
                error.close()
            raise ClientError(f"Сервер отклонил запрос: HTTP {error.code}, {code}", error.code, code) from None
        except (ssl.SSLError, urllib.error.URLError, TimeoutError, OSError, http.client.HTTPException):
            raise ClientError("Не удалось выполнить запрос; проверьте адрес, TLS и доступность сервера. Для upload повторите ту же команду с прежним state-файлом; для retry также используйте напечатанный --request-id") from None
        except (ValueError, UnicodeError, RecursionError):
            raise ClientError("Некорректный JSON-ответ сервера") from None


def read_state(path: Path, server: str) -> dict:
    try:
        if path.is_symlink():
            raise ValueError()
        with path.open("rb") as stream:
            raw = stream.read(16385)
        if len(raw) > 16384:
            raise ValueError()
        state = json.loads(raw)
        if state["schema_version"] != 1 or state["server"] != server or str(uuid.UUID(state["id"])) != state["id"]:
            raise ValueError()
        stamp = datetime.fromisoformat(state["created_at"].replace("Z", "+00:00"))
        if stamp.utcoffset() is None or state["kind"] not in {"task", "diary"} or not re.fullmatch("[0-9a-f]{64}", state["audio_sha256"]):
            raise ValueError()
        if type(state["audio_bytes"]) is not int or not 1 <= state["audio_bytes"] <= MAX_AUDIO or (state["kind"] == "task") != (state["project_id"] is not None):
            raise ValueError()
        # Version-1 receipts from older clients describe active tasks.
        state.setdefault("category", "active" if state["kind"] == "task" else None)
        if (state["kind"] == "task" and state["category"] not in {"active", "inactive", "idea"}) or (state["kind"] == "diary" and state["category"] is not None):
            raise ValueError()
        if state["project_id"] is not None:
            uuid.UUID(state["project_id"])
        return state
    except (OSError, ValueError, KeyError, TypeError, AttributeError, RecursionError):
        raise ClientError("Некорректный state-файл или другой сервер; сохраните прежний файл для проверки исходной записи") from None


def prepare_upload(path: Path, state_path: Path, server: str, kind: str, project: str | None, category: str | None = None) -> tuple[dict, bytes]:
    try:
        if not path.is_file():
            raise OSError()
        with path.open("rb") as stream:
            audio = stream.read(MAX_AUDIO + 1)
    except OSError:
        raise ClientError("Не удалось прочитать MP3-файл") from None
    if not 1 <= len(audio) <= MAX_AUDIO:
        raise ClientError("MP3 должен быть непустым и не превышать 128 МиБ")
    if kind == "task":
        category = category or "active"
        if category not in {"active", "inactive", "idea"}:
            raise ClientError("Некорректная категория задачи")
    elif category is not None:
        raise ClientError("diary не должна содержать категорию задачи")
    identity = {"server": server, "kind": kind, "project_id": project, "category": category, "audio_sha256": hashlib.sha256(audio).hexdigest(), "audio_bytes": len(audio)}
    if state_path.exists() or state_path.is_symlink():
        state = read_state(state_path, server)
        if any(state[key] != value for key, value in identity.items()):
            raise ClientError("MP3 или метаданные отличаются от state-файла; для намеренно новой записи укажите другой --state")
        return state, audio
    state = {"schema_version": 1, "id": str(uuid.uuid4()), "created_at": datetime.now(timezone.utc).isoformat(timespec="microseconds").replace("+00:00", "Z"), **identity}
    temporary = None
    try:
        descriptor, temporary = tempfile.mkstemp(prefix=".pts-upload-", dir=state_path.parent)
        with os.fdopen(descriptor, "w", encoding="utf-8") as stream:
            json.dump(state, stream, ensure_ascii=False, indent=2)
            stream.write("\n")
            stream.flush()
            os.fsync(stream.fileno())
        # Publish without replacing a concurrently created operation ID.
        os.link(temporary, state_path)
        directory = os.open(state_path.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
    except OSError:
        raise ClientError("Не удалось сохранить state-файл до отправки; сеть не использовалась. Проверьте путь и повторите команду") from None
    finally:
        if temporary is not None:
            Path(temporary).unlink(missing_ok=True)
    return state, audio


def recording(response: dict, expected_id: str) -> dict:
    row = response.get("recording")
    if not isinstance(row, dict) or row.get("id") != expected_id or (not isinstance(row.get("state"), str) or row["state"] not in STATES):
        raise ClientError("Ответ содержит другую запись или неизвестный статус")
    return row


def show(row: dict, show_text: bool) -> None:
    output = {"recording_id": row["id"], "state": row["state"]}
    if row.get("task_id"):
        output["task_id"] = row["task_id"]
    error = row.get("error")
    if isinstance(error, dict) and isinstance(error.get("code"), str) and re.fullmatch(r"[A-Z0-9_]{1,80}", error["code"]):
        output["error_code"] = error["code"]
    if show_text:
        for field in ("transcript", "result_text"):
            if isinstance(row.get(field), str):
                output[field] = row[field]
    print(json.dumps(output, ensure_ascii=False), flush=True)


def finish(client: Client, row: dict, wait: float, interval: float, show_text: bool, deadline: float | None = None) -> int:
    deadline = time.monotonic() + wait if deadline is None else deadline
    show(row, show_text)
    while row["state"] not in {"ready", "failed"} and wait > 0:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            print("Время ожидания истекло; это не отказ загрузки. Проверяйте status с прежним state-файлом", file=sys.stderr)
            return 3
        time.sleep(min(interval, remaining))
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            continue
        try:
            row = recording(client.request("GET", f"/v1/recordings/{row['id']}", timeout=min(60, remaining)), row["id"])
        except ClientError:
            if time.monotonic() >= deadline:
                print("Время ожидания истекло; проверьте status с прежним state-файлом", file=sys.stderr)
                return 3
            raise
        show(row, show_text)
    return 1 if row["state"] == "failed" else 0


def parser() -> argparse.ArgumentParser:
    result = argparse.ArgumentParser(description=__doc__)
    result.add_argument("--server", required=True, help="Базовый HTTPS URL sync-server")
    result.add_argument("--ca", type=Path, help="Публичный CA sync-server, не Whisper")
    result.add_argument("--key-file", type=Path, help="Файл mobile-ключа: plain text или JSON с полем key")
    result.add_argument("--allow-http", action="store_true", help="Только локальный loopback для изолированных тестов")
    commands = result.add_subparsers(dest="command", required=True)
    upload = commands.add_parser("upload", help="Отправить один MP3; повтор использует прежний UUID")
    upload.add_argument("file", type=Path)
    upload.add_argument("--kind", choices=("task", "diary"), default="task")
    upload.add_argument("--category", choices=("active", "inactive", "idea"), help="Категория task; по умолчанию active")
    upload.add_argument("--project", help="UUID проекта для task")
    upload.add_argument("--state", type=Path, help="По умолчанию <MP3>.pts-recording.json")
    status = commands.add_parser("status", help="Прочитать состояние без повторной загрузки MP3")
    status.add_argument("--state", required=True, type=Path)
    retry = commands.add_parser("retry", help="Повторить обработку существующей записи без загрузки MP3")
    retry.add_argument("--state", required=True, type=Path)
    retry.add_argument("--request-id", help="UUID операции; повторите прежний после потерянного ответа")
    commands.add_parser("projects", help="Получить доступные мобильному ключу проекты")
    for command in (upload, status, retry):
        command.add_argument("--wait", type=float, default=0, help="Ожидать ready/failed не более N секунд")
        command.add_argument("--interval", type=float, default=2, help="Интервал GET polling в секундах")
        command.add_argument("--show-text", action="store_true", help="Явно вывести transcript/result_text")
    return result


def main(argv: list[str] | None = None) -> int:
    arguments = parser()
    args = arguments.parse_args(argv)
    try:
        server = server_url(args.server, args.allow_http)
        if args.command in {"upload", "status", "retry"} and (not math.isfinite(args.wait) or args.wait < 0 or not math.isfinite(args.interval) or args.interval <= 0):
            arguments.error("--wait должен быть конечным >= 0, --interval — конечным > 0")
        if args.command == "upload":
            if args.kind == "task":
                if not args.project:
                    arguments.error("для task требуется --project UUID")
                try:
                    args.project = str(uuid.UUID(args.project))
                except ValueError:
                    arguments.error("--project должен быть UUID")
            elif args.project is not None or args.category is not None:
                arguments.error("diary не должна содержать --project или --category")
        if args.command == "retry":
            state = read_state(args.state, server)
            try:
                request_id = str(uuid.UUID(args.request_id)) if args.request_id else str(uuid.uuid4())
            except ValueError:
                arguments.error("--request-id должен быть UUID")
        key = device_key(args.key_file)
        client = Client(server, key, args.ca)
        if args.command == "projects":
            response = client.request("GET", "/v1/projects")
            projects = response.get("projects")
            if not isinstance(projects, list):
                raise ClientError("Некорректный список проектов")
            print(json.dumps({"projects": [{"id": project.get("id"), "name": project.get("name")} for project in projects if isinstance(project, dict)]}, ensure_ascii=False))
            return 0
        if args.command == "upload":
            state_path = args.state or Path(str(args.file) + ".pts-recording.json")
            state, audio = prepare_upload(args.file, state_path, server, args.kind, args.project, args.category)
            print(json.dumps({"recording_id": state["id"], "state_file": str(state_path)}, ensure_ascii=False), flush=True)
            if state["kind"] == "task" and state["category"] != "active":
                info = client.request("GET", "/v1/info")
                capabilities = info.get("capabilities")
                supported = capabilities.get("recording_task_categories") if isinstance(capabilities, dict) else None
                if not isinstance(supported, list) or state["category"] not in supported:
                    raise ClientError("Сервер не подтвердил поддержку выбранной категории; обновите sync-server и повторите с тем же state-файлом")
            query = urllib.parse.urlencode({"kind": state["kind"], **({"project_id": state["project_id"]} if state["project_id"] else {}), **({"category": state["category"]} if state["category"] not in {None, "active"} else {})})
            response = client.request("PUT", f"/v1/recordings/{state['id']}?{query}", audio, {"X-Audio-SHA256": state["audio_sha256"], "X-Created-At": state["created_at"]})
        elif args.command == "retry":
            print(json.dumps({"recording_id": state["id"], "request_id": request_id}, ensure_ascii=False), flush=True)
            started = time.monotonic()
            response = client.request("POST", f"/v1/recordings/{state['id']}/retry",
                                      json.dumps({"request_id": request_id}).encode(),
                                      {"Content-Type": "application/json"},
                                      timeout=min(60, args.wait) if args.wait else 60)
        else:
            state = read_state(args.state, server)
            started = time.monotonic()
            response = client.request("GET", f"/v1/recordings/{state['id']}", timeout=min(60, args.wait) if args.wait else 60)
        deadline = started + args.wait if args.command in {"status", "retry"} and args.wait else None
        return finish(client, recording(response, state["id"]), args.wait, args.interval, args.show_text, deadline)
    except ClientError as error:
        print(str(error), file=sys.stderr)
        return 1
    except (KeyboardInterrupt, EOFError):
        print("Операция прервана; сохраните state-файл для проверки и повтора", file=sys.stderr)
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
