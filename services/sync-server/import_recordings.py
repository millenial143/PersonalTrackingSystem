#!/usr/bin/env python3
"""Import legacy WAV/MP3/M4A without modifying originals; standard-library CLI + FFmpeg."""
from __future__ import annotations

import argparse
from contextlib import contextmanager
from datetime import date, datetime, timezone
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import shutil
import subprocess
import sys
import tempfile
import urllib.parse
import uuid

from test_client import Client, ClientError, MAX_AUDIO, device_key, recording, server_url

MAX_SOURCE = 2 * 1024**3
MAX_JOURNAL = 32 * 1024**2


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            value.update(chunk)
    return value.hexdigest()


def stamp(value):
    try:
        parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
        if parsed.utcoffset() is None:
            raise ValueError()
        return parsed
    except (ValueError, AttributeError):
        raise ClientError("--created-at требует дату и время ISO 8601 с часовым поясом") from None


def sync_directory(path):
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def save(path, state):
    serialized = json.dumps(state, ensure_ascii=False, indent=2) + "\n"
    if len(serialized.encode()) > MAX_JOURNAL:
        raise ClientError("Журнал превышает 32 МиБ; разделите импорт на несколько партий")
    temporary = None
    try:
        descriptor, temporary = tempfile.mkstemp(prefix=".pts-import-", dir=path.parent)
        with os.fdopen(descriptor, "w", encoding="utf-8") as stream:
            stream.write(serialized); stream.flush(); os.fsync(stream.fileno())
        os.replace(temporary, path)
        sync_directory(path.parent)
    finally:
        if temporary is not None:
            Path(temporary).unlink(missing_ok=True)


@contextmanager
def exclusive(path):
    if not path.parent.is_dir() or path.is_symlink():
        raise ClientError("Для журнала нужна существующая папка и обычный файл")
    descriptor = os.open(str(path) + ".lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        try:
            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise ClientError("Этот журнал уже используется другим импортом") from None
        yield
    finally:
        os.close(descriptor)


def sources(paths, stage):
    result = set()
    for path in paths:
        if path.is_symlink():
            raise ClientError("Символические ссылки не поддерживаются")
        if path.is_dir():
            candidates = path.rglob("*")
        elif path.is_file():
            candidates = [path]
        else:
            raise ClientError("Исходный файл или папка недоступны")
        for item in candidates:
            if item.suffix.lower() not in {".wav", ".mp3", ".m4a"} or stage.resolve() in item.resolve().parents:
                continue
            if item.is_symlink() or not item.is_file():
                raise ClientError("Источник должен быть обычным WAV/MP3/M4A без символической ссылки")
            result.add(str(item.resolve()))
    if not result or len(result) > 10000:
        raise ClientError("Нужно от 1 до 10000 WAV/MP3/M4A файлов")
    return sorted(result)


def source_info(path):
    if path.is_symlink() or not path.is_file():
        raise ClientError("Исходный файл недоступен или заменён ссылкой")
    before = path.stat()
    if not 1 <= before.st_size <= MAX_SOURCE:
        raise ClientError("Размер исходника должен быть от 1 байта до 2 ГиБ")
    result = {"source_sha256": digest(path), "source_bytes": before.st_size, "mtime_ns": before.st_mtime_ns}
    after = path.stat()
    if (before.st_size, before.st_mtime_ns, before.st_ino) != (after.st_size, after.st_mtime_ns, after.st_ino):
        raise ClientError("Исходник изменился во время чтения; повторите проверку")
    return result


def load(path):
    try:
        if path.is_symlink() or path.stat().st_size > MAX_JOURNAL:
            raise ValueError()
        state = json.loads(path.read_text())
        if state["schema_version"] != 1 or not isinstance(state["entries"], list) or not 1 <= len(state["entries"]) <= 10000:
            raise ValueError()
        ids = set()
        for entry in state["entries"]:
            ident = str(uuid.UUID(entry["id"]))
            if ident != entry["id"] or ident in ids or not re.fullmatch("[0-9a-f]{64}", entry["source_sha256"]):
                raise ValueError()
            ids.add(ident)
            stamp(entry["created_at"]); date.fromisoformat(entry["diary_date"])
            if entry.get("audio_sha256") is not None and not re.fullmatch("[0-9a-f]{64}", entry["audio_sha256"]):
                raise ValueError()
            if type(entry["ack"]) is not bool or type(entry["attempted"]) is not bool:
                raise ValueError()
            if entry.get("retry_request_id") is not None:
                uuid.UUID(entry["retry_request_id"])
        return state
    except (OSError, ValueError, KeyError, TypeError, AttributeError, RecursionError, ClientError):
        raise ClientError("Некорректный журнал импорта; сохраните его для диагностики, не удаляйте UUID") from None


def plan(args, paths):
    if args.journal.exists() or args.journal.is_symlink():
        state = load(args.journal)
        expected = {"server": args.server, "diary_type": args.diary_type, "created_at_override": args.created_at, "date_override": args.date}
        if any(state.get(key) != value for key, value in expected.items()) or [entry["source"] for entry in state["entries"]] != paths:
            raise ClientError("Сервер, тип, дата или набор файлов отличаются от журнала. Для намеренно нового импорта укажите другой --journal")
        for entry in state["entries"]:
            if any(entry[key] != value for key, value in source_info(Path(entry["source"])).items()):
                raise ClientError("Исходник изменился. Для намеренно нового импорта укажите другой --journal")
        return state
    entries = []
    for source in paths:
        info = source_info(Path(source))
        original_time = datetime.fromtimestamp(info["mtime_ns"] / 1e9).astimezone()
        created = stamp(args.created_at) if args.created_at else original_time
        entries.append({"source": source, **info, "id": str(uuid.uuid4()),
                        "created_at": created.astimezone(timezone.utc).isoformat(timespec="microseconds").replace("+00:00", "Z"),
                        "diary_date": args.date or created.date().isoformat(), "audio_sha256": None,
                        "audio_bytes": None, "attempted": False, "ack": False, "state": "preparing", "retry_request_id": None})
    return {"schema_version": 1, "server": args.server, "server_id": None, "database_id": None,
            "diary_type": args.diary_type, "created_at_override": args.created_at, "date_override": args.date, "entries": entries}


def prepared_file(stage, entry):
    if stage.is_symlink():
        raise ClientError("Папка подготовленных копий не должна быть ссылкой")
    result = stage / (str(uuid.UUID(entry["id"])) + ".mp3")
    if result.is_symlink():
        raise ClientError("Подготовленная MP3 заменена ссылкой")
    return result


def encode(source, target, ffmpeg):
    # Hard output limit prevents a malformed/very long audio from exhausting disk.
    def output_limit():
        resource.setrlimit(resource.RLIMIT_FSIZE, (MAX_AUDIO + 1, MAX_AUDIO + 1))
    try:
        result = subprocess.run([ffmpeg, "-nostdin", "-hide_banner", "-loglevel", "error", "-n", "-i", str(source),
                                 "-vn", "-ac", "1", "-ar", "16000", "-codec:a", "libmp3lame", "-b:a", "48k", "-threads", "1", str(target)],
                                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                timeout=600, preexec_fn=output_limit)
    except (OSError, subprocess.SubprocessError):
        raise ClientError("Не удалось конвертировать WAV/M4A: проверьте FFmpeg, свободное место и длительность файла") from None
    if result.returncode != 0:
        raise ClientError("FFmpeg не смог подготовить WAV/M4A в пределах ресурсов; исходник сохранён")


def prepare(args, state, stage):
    if stage.exists() and (stage.is_symlink() or not stage.is_dir()):
        raise ClientError("Некорректная папка подготовленных копий")
    stage.mkdir(mode=0o700, exist_ok=True)
    save(args.journal, state)  # UUIDs, dates and source hashes exist before conversion or HTTP.
    for entry in state["entries"]:
        target = prepared_file(stage, entry)
        if entry["audio_sha256"] is not None:
            if not target.is_file() or target.stat().st_size != entry["audio_bytes"] or digest(target) != entry["audio_sha256"]:
                raise ClientError("Подготовленная MP3 изменена или утрачена; журнал и UUID сохранены")
            continue
        # An interrupted conversion can be replaced; an attempted upload cannot.
        temporary = stage / (entry["id"] + ".part.mp3")
        if temporary.is_symlink():
            raise ClientError("Временная MP3 заменена ссылкой")
        temporary.unlink(missing_ok=True)
        try:
            source = Path(entry["source"])
            if shutil.disk_usage(stage).free < min(entry["source_bytes"], MAX_AUDIO) + 8 * 1024**2:
                raise ClientError("Недостаточно места для подготовленной MP3")
            if source.suffix.lower() == ".mp3":
                if entry["source_bytes"] > MAX_AUDIO:
                    raise ClientError("MP3 превышает 128 МиБ")
                with source.open("rb") as original, temporary.open("xb") as output:
                    copied = 0
                    for chunk in iter(lambda: original.read(1024 * 1024), b""):
                        copied += len(chunk)
                        if copied > MAX_AUDIO:
                            raise ClientError("Исходная MP3 выросла сверх 128 МиБ; отправки не было")
                        output.write(chunk)
            else:
                encode(source, temporary, args.ffmpeg)
            if not temporary.is_file() or not 1 <= temporary.stat().st_size <= MAX_AUDIO:
                raise ClientError("Подготовленная MP3 пуста или превышает 128 МиБ; исходник сохранён")
            if any(entry[key] != value for key, value in source_info(source).items()):
                raise ClientError("Исходник изменился во время подготовки; отправки не было")
            with temporary.open("rb") as stream:
                os.fsync(stream.fileno())
            os.replace(temporary, target); sync_directory(stage)
            entry.update(audio_sha256=digest(target), audio_bytes=target.stat().st_size, state="prepared")
            save(args.journal, state)
        finally:
            temporary.unlink(missing_ok=True)


def acknowledge(response, entry, diary_type):
    row = recording(response, entry["id"])
    try:
        valid = (row.get("kind") == "diary" and row.get("project_id") is None and row.get("category") is None
                 and row.get("audio_sha256") == entry["audio_sha256"] and type(row.get("audio_bytes")) is int
                 and row["audio_bytes"] == entry["audio_bytes"] and row.get("diary_type") == diary_type
                 and row.get("diary_date") == entry["diary_date"] and stamp(row.get("created_at")) == stamp(entry["created_at"]))
    except ClientError:
        valid = False
    if not valid:
        raise ClientError("Подтверждение не соответствует UUID, аудио, типу или дате. Копии и журнал сохранены")
    return row


def send(args, state, stage, client):
    info = client.request("GET", "/v1/info")
    try:
        server_id = str(uuid.UUID(info["server_id"]))
        database_id = str(uuid.UUID(info["database_id"])) if info.get("database_id") else None
        if info.get("api_version") != 1:
            raise ValueError()
    except (KeyError, ValueError, TypeError, AttributeError):
        raise ClientError("Сервер вернул некорректную идентичность API") from None
    first_binding = (state["server_id"] == server_id and state["database_id"] is None and database_id is not None)
    if state["server_id"] is not None and (state["server_id"], state["database_id"]) != (server_id, database_id) and not first_binding:
        raise ClientError("Это другой сервер или база. Для нового импорта явно выберите другой --journal")
    if not isinstance(info.get("capabilities"), dict) or info["capabilities"].get("diary_types") is not True:
        raise ClientError("Для сохранения типа и даты старых файлов требуется сервер с diary_types; отправки не было")
    if first_binding:
        # A fresh server accepts diary before its first desktop database sync.
        # Verify the whole attempted batch before adopting that first binding:
        # never upload another entry after a missing ACKed row or changed metadata.
        for entry in state["entries"]:
            if entry["ack"] or entry["attempted"]:
                try:
                    acknowledge(client.request("GET", "/v1/recordings/" + entry["id"]), entry, state["diary_type"])
                except ClientError as error:
                    if error.http_status != 404 or entry["ack"]:
                        raise
    state.update(server_id=server_id, database_id=database_id)
    save(args.journal, state)  # Freeze verified remote identity before any PUT/POST.
    failed = False
    for entry in state["entries"]:
        row = None
        if entry["ack"] or entry["attempted"]:
            try:
                row = acknowledge(client.request("GET", "/v1/recordings/" + entry["id"]), entry, state["diary_type"])
            except ClientError as error:
                if error.http_status != 404 or entry["ack"]:
                    raise
        if row is None:
            target = prepared_file(stage, entry)
            audio = target.read_bytes()
            if len(audio) != entry["audio_bytes"] or hashlib.sha256(audio).hexdigest() != entry["audio_sha256"]:
                raise ClientError("Подготовленная MP3 изменилась перед отправкой")
            entry["attempted"] = True; save(args.journal, state)
            query = urllib.parse.urlencode({"kind": "diary", "diary_type": state["diary_type"], "diary_date": entry["diary_date"]})
            row = acknowledge(client.request("PUT", f"/v1/recordings/{entry['id']}?{query}", audio,
                              {"X-Audio-SHA256": entry["audio_sha256"], "X-Created-At": entry["created_at"]}), entry, state["diary_type"])
        if entry["retry_request_id"] is not None or (args.retry_failed and row["state"] == "failed"):
            entry["retry_request_id"] = entry["retry_request_id"] or str(uuid.uuid4()); save(args.journal, state)
            row = acknowledge(client.request("POST", f"/v1/recordings/{entry['id']}/retry",
                              json.dumps({"request_id": entry["retry_request_id"]}).encode(), {"Content-Type": "application/json"}), entry, state["diary_type"])
            entry["retry_request_id"] = None
        entry.update(ack=True, state=row["state"]); save(args.journal, state)
        print(json.dumps({"recording_id": entry["id"], "state": entry["state"], "diary_type": state["diary_type"], "diary_date": entry["diary_date"]}), flush=True)
        failed |= entry["state"] == "failed"
    return 1 if failed else 0


def parser():
    result = argparse.ArgumentParser(description=__doc__)
    result.add_argument("sources", nargs="+", type=Path, help="WAV/MP3/M4A или папки (включая вложенные)")
    result.add_argument("--server", required=True)
    result.add_argument("--journal", required=True, type=Path, help="Постоянный журнал; повторяйте с прежним путём")
    result.add_argument("--diary-type", required=True, help="Явно выбранный стабильный ID типа")
    result.add_argument("--date", help="Дата дневника YYYY-MM-DD вместо локальной даты mtime")
    result.add_argument("--created-at", help="Время ISO 8601 с часовым поясом вместо mtime; также задаёт дату, если нет --date")
    result.add_argument("--dry-run", action="store_true", help="Предпросмотр без записи файлов и сети; новые UUID предварительные")
    result.add_argument("--prepare-only", action="store_true", help="Подготовить копии и журнал без сети")
    result.add_argument("--retry-failed", action="store_true", help="Повторить обработку принятых failed с durable request_id")
    result.add_argument("--ffmpeg", default="ffmpeg", help="Путь к FFmpeg для WAV/M4A")
    result.add_argument("--ca", type=Path)
    result.add_argument("--key-file", type=Path)
    result.add_argument("--allow-http", action="store_true", help="Только изолированный loopback")
    return result


def main(argv=None):
    args = parser().parse_args(argv)
    try:
        args.server = server_url(args.server, args.allow_http)
        args.journal = args.journal.absolute()
        stage = Path(str(args.journal) + ".audio")
        if not re.fullmatch(r"[a-z][a-z0-9_-]{0,47}", args.diary_type):
            raise ClientError("Некорректный ID типа дневника")
        if args.created_at:
            stamp(args.created_at)
        if args.date:
            try:
                if date.fromisoformat(args.date).isoformat() != args.date:
                    raise ValueError()
            except ValueError:
                raise ClientError("--date требует YYYY-MM-DD") from None
        paths = sources(args.sources, stage)
        if args.dry_run:
            state = plan(args, paths)
            print(json.dumps({"dry_run": True, "provisional_ids": not args.journal.exists(), "entries": [
                {"source": item["source"], "recording_id": item["id"], "created_at": item["created_at"], "diary_date": item["diary_date"], "diary_type": state["diary_type"]} for item in state["entries"]]}, ensure_ascii=False))
            return 0
        with exclusive(args.journal):
            state = plan(args, paths)
            prepare(args, state, stage)
            if args.prepare_only:
                print(json.dumps({"prepared": len(state["entries"]), "journal": str(args.journal)}))
                return 0
            client = Client(args.server, device_key(args.key_file), args.ca)
            return send(args, state, stage, client)
    except ClientError as error:
        print(str(error), file=sys.stderr)
        return 1
    except (OSError, ValueError, OverflowError, RecursionError):
        print("Не удалось выполнить импорт; проверьте файлы, журнал и свободное место. Сохраните журнал для повтора", file=sys.stderr)
        return 1
    except (KeyboardInterrupt, EOFError):
        print("Импорт прерван. Повторите с тем же журналом: UUID и принятые записи сохраняются", file=sys.stderr)
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
