#!/usr/bin/env python3
"""Generate a standalone sync deployment; never start Docker or install models."""
from __future__ import annotations

import argparse
import getpass
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import stat
import ssl
import sys
import tempfile
import urllib.parse

ROOT = Path(__file__).resolve().parent


def ask(label: str, default: str) -> str:
    return input(f"{label} [{default}]: ").strip() or default


def validated_input(label, default, validate, *, prompt=True, secret=False, allow_empty=False):
    """Retry only validation, never deployment writes; EOF/interrupt propagate."""
    while True:
        value = default
        if prompt:
            value = getpass.getpass(label + ": ") if secret else (input(label + ": ").strip() if allow_empty else ask(label, str(default)))
        try:
            return validate(value)
        except (ValueError, OSError):
            # Never include rejected values or exception text (keys/URL credentials).
            print(f"Некорректное значение: {label}. Повторите ввод.")
            prompt = True


def choice(value, options):
    if value not in options:
        raise ValueError("Недопустимый вариант")
    return value


def positive_integer(value, maximum=None):
    try:
        number = int(value)
    except (ValueError, TypeError) as error:
        raise ValueError("Требуется целое число") from error
    if number < 1 or (maximum is not None and number > maximum):
        raise ValueError("Число вне допустимого диапазона")
    return number


def public_address(value):
    value = server_address(value)
    try:
        ipaddress.ip_address(value)
    except ValueError:
        if value != "localhost":
            return value
    raise ValueError("Для public требуется публичный домен")


def read_ca(source, label):
    source = Path(source)
    details = source.lstat()
    if not stat.S_ISREG(details.st_mode) or details.st_size > 65536:
        raise ValueError(f"CA {label} должен быть обычным PEM-файлом не более 64 KiB")
    ca = source.read_bytes()
    if not ca or b"-----BEGIN CERTIFICATE-----" not in ca:
        raise ValueError(f"Файл CA {label} не содержит PEM-сертификат")
    try:
        ssl.create_default_context(cadata=ca.decode("ascii"))
    except (UnicodeDecodeError, ssl.SSLError) as error:
        raise ValueError(f"Некорректный PEM-сертификат CA {label}") from error
    return ca


def origin(value: str, allow_http: bool) -> str:
    value = value.strip().rstrip("/")
    url = urllib.parse.urlsplit(value)
    try:
        port = url.port
    except ValueError as error:
        raise ValueError("Некорректный порт сервиса обработки") from error
    if not url.hostname or url.username or url.password or url.query or url.fragment:
        raise ValueError("URL обработки должен содержать схему, хост, порт и необязательный префикс пути")
    loopback = url.hostname in {"localhost", "127.0.0.1", "::1"}
    if url.scheme != "https" and not (url.scheme == "http" and (allow_http or loopback)):
        raise ValueError("Для обработки требуется HTTPS; HTTP можно явно разрешить только для доверенной сети")
    if port is not None and not 1 <= port <= 65535:
        raise ValueError("Порт должен быть от 1 до 65535")
    if any(char.isspace() or ord(char) < 32 or ord(char) == 127 for char in value):
        raise ValueError("URL не должен содержать пробелы или управляющие символы")
    return value


def server_address(value: str) -> str:
    value = value.strip()
    if value.startswith("[") and value.endswith("]"):
        value = value[1:-1]
    try:
        ipaddress.ip_address(value)
        return value
    except ValueError:
        if len(value) > 253 or not all(re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?", label) for label in value.split(".")):
            raise ValueError("Укажите домен или IP без протокола, пути и порта")
        return value.lower()


def token(value: str) -> str:
    if not value or len(value.encode("utf-8")) > 4096 or any(char.isspace() or ord(char) < 32 or ord(char) == 127 for char in value):
        raise ValueError("Ключ обработки должен содержать 1–4096 символов без пробелов")
    return value


def write_new(path: Path, data: bytes) -> None:
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o666)
    try:
        with os.fdopen(descriptor, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
    except BaseException:
        path.unlink(missing_ok=True)
        raise


def publish_configuration(directory: Path, files: dict[str, bytes], overwrite: set[str]) -> None:
    staging = Path(tempfile.mkdtemp(prefix=".configure-", dir=directory))
    backup = staging / "previous"
    backup.mkdir()
    installed: list[Path] = []
    saved: list[Path] = []
    cleanup = True
    try:
        # Prepare every new file before moving any existing configuration.
        for name, data in files.items():
            write_new(staging / name, data)
        for name, data in files.items():
            target = directory / name
            if target.is_symlink() or (target.exists() and not target.is_file()):
                raise ValueError(f"{name} должен быть обычным файлом")
            if target.exists():
                if name not in overwrite:
                    raise FileExistsError(f"{name} появился во время настройки; повторите генерацию")
                os.replace(target, backup / name)
                saved.append(target)
                os.replace(staging / name, target)
            else:
                # O_EXCL also protects new destinations from concurrent writers.
                write_new(target, data)
            installed.append(target)
        descriptor = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(descriptor)
        finally:
            os.close(descriptor)
    except BaseException:
        failures = []
        for target in reversed(installed):
            try:
                target.unlink(missing_ok=True)
            except OSError:
                failures.append(target.name)
        for target in reversed(saved):
            try:
                os.replace(backup / target.name, target)
            except OSError:
                failures.append(target.name)
        if failures:
            cleanup = False
            raise OSError(f"Не удалось полностью восстановить конфигурацию. Прежние файлы сохранены в {backup}") from None
        raise
    finally:
        if cleanup:
            shutil.rmtree(staging, ignore_errors=True)


def existing_project(directory: Path) -> str | None:
    """Keep the deployed volume namespace when regenerating old configurations."""
    names = set()
    compose = directory / "compose.yaml"
    if compose.is_file() and not compose.is_symlink():
        try:
            value = json.loads(compose.read_text()).get("name")
        except (json.JSONDecodeError, AttributeError):
            value = None  # Handwritten YAML may still identify its project in .env.
        if isinstance(value, str) and value:
            names.add(value)
    dotenv = directory / ".env"
    if dotenv.is_file() and not dotenv.is_symlink():
        for line in dotenv.read_text().splitlines():
            if line.startswith("COMPOSE_PROJECT_NAME="):
                value = line.split("=", 1)[1].strip().strip("\"'")
                if value:
                    names.add(value)
    if len(names) > 1:
        raise ValueError("Имя проекта в compose.yaml и .env различается; явно укажите --project")
    if compose.is_file() and not compose.is_symlink() and not names:
        raise ValueError("Не удалось определить имя существующего Compose-проекта; явно укажите --project, чтобы сохранить тома")
    return next(iter(names), None)


def processing_key(name: str) -> str:
    # A present empty PTS variable deliberately overrides a legacy value.
    return os.environ.get(name, os.environ.get(name.replace("PTS_", "LTT_", 1), ""))


def processor_key(directory):
    """Retain the private inter-container credential across regeneration."""
    path = directory / "runtime.env"
    if path.exists() or path.is_symlink():
        if path.is_symlink() or not path.is_file() or path.stat().st_size > 65536:
            raise ValueError("runtime.env должен быть обычным файлом не более 64 KiB")
        values = [line.split("=", 1)[1] for line in path.read_text().splitlines() if line.startswith("PTS_PROCESSOR_KEY=")]
        if len(values) > 1:
            raise ValueError("Дублирующий PTS_PROCESSOR_KEY в runtime.env")
        if values and values[0]:
            return token(values[0])
    return secrets.token_urlsafe(32)


def gateway_origin(value, allow_http):
    value = origin(value, allow_http)
    parsed = urllib.parse.urlsplit(value)
    if parsed.path or (parsed.scheme == "http" and not allow_http):
        raise ValueError("Gateway URL: HTTPS без пути; HTTP требует --allow-processing-http")
    return value


def generate(args: argparse.Namespace) -> None:
    directory = args.output.resolve()
    if not directory.is_dir() or not (directory / "Dockerfile").is_file() or not (directory / "Cargo.toml").is_file():
        raise ValueError("Запустите генератор в скопированной папке sync-server; --output должен указывать на эту самостоятельную папку")
    if args.project is None:
        deployed = existing_project(directory)
        args.project = deployed or "pts-sync"
        if deployed:
            print(f"Сохранено имя существующего Compose-проекта: {deployed} (его тома данных)")
    args.llm_protocol = getattr(args, "llm_protocol", None) or "processor"
    if args.llm_protocol != "processor":
        raise ValueError("Прямые LLM-протоколы удалены. Используйте processor: --llm-url задаёт LLM gateway, новый runtime.env подключает внутренний processor. Сохраните прежнее имя Compose-проекта и том данных.")
    args.llm_timeout_seconds = getattr(args, "llm_timeout_seconds", 1800)
    args.gpu_mode = getattr(args, "gpu_mode", "dedicated")
    def field(name, label, validate, prompt=False):
        value = getattr(args, name)
        result = validate(value) if args.non_interactive else validated_input(label, value, validate, prompt=prompt)
        setattr(args, name, result)
        return result

    address = field("address", "Домен или IP сервера", server_address, True)
    field("bind", "IP интерфейса для входящих соединений", lambda value: str(ipaddress.ip_address(value)), True)
    # Repair an invalid non-prompted HTTP argument before checking port collisions.
    field("http_port", "HTTP-порт (1–65535)", lambda value: positive_integer(value, 65535))
    def https_port(value):
        value = positive_integer(value, 65535)
        if value == args.http_port:
            raise ValueError("HTTP и HTTPS должны использовать разные порты")
        return value
    field("https_port", "HTTPS-порт (1–65535, отличается от HTTP)", https_port, True)
    field("tls", "Сертификат: internal (IP/локальная сеть) или public (публичный домен)", lambda value: choice(value, ("internal", "public")), True)
    if args.tls == "public":
        address = field("address", "Публичный домен для сертификата (не IP/localhost)", public_address)
    def project_name(value):
        if not re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,50}", value):
            raise ValueError("Имя Compose-проекта: строчные латинские буквы, цифры, дефис или подчёркивание")
        return value
    field("project", "Имя Compose-проекта", project_name)
    field("asr_url", "Whisper URL, пусто — без распознавания", lambda value: origin(value, args.allow_processing_http) if value.strip() else "", True)
    field("llm_url", "LLM gateway URL, пусто — без обработки текста", lambda value: gateway_origin(value, args.allow_processing_http) if value.strip() else "", True)
    use_processor = bool(args.llm_url)
    if use_processor:
        if not (directory / "processor" / "Dockerfile").is_file():
            raise ValueError("Для processor скопируйте всю папку sync-server, включая processor/Dockerfile")
        internal_key = processor_key(directory)
    field("gpu_mode", "GPU Whisper и LLM: shared (одна GPU) или dedicated", lambda value: choice(value, ("shared", "dedicated")), bool(args.llm_url))
    def sync_timeout(value):
        value = positive_integer(value)
        if use_processor and value <= 30:
            raise ValueError("Для processor таймаут sync должен превышать 30 секунд")
        return value
    field("llm_timeout_seconds", "Таймаут LLM, секунд (для processor > 30)", sync_timeout, bool(args.llm_url))
    for stage, label in (("asr", "Whisper"), ("llm", "LLM")):
        if not hasattr(args, f"{stage}_ca"):
            setattr(args, f"{stage}_ca", None)
        if (not args.non_interactive and getattr(args, f"{stage}_url").strip()
                and getattr(args, f"{stage}_ca") is None and not getattr(args, "processing_ca", None)):
            def ca_source(value):
                if value:
                    read_ca(value, label)
                    return Path(value)
                return ""
            source = validated_input(f"Публичный CA {label} на компьютере (пусто — системные CA; подключится автоматически)", "", ca_source, allow_empty=True)
            setattr(args, f"{stage}_ca", source)
    args.asr_url = args.asr_url.strip()
    args.llm_url = args.llm_url.strip()
    asr_key = llm_key = ""
    if args.asr_url:
        args.asr_url = origin(args.asr_url, args.allow_processing_http)
        if args.non_interactive:
            asr_key = processing_key("PTS_ASR_KEY")
        else:
            asr_key = validated_input("Ключ Whisper (ввод скрыт)", "", token, secret=True)
        asr_key = token(asr_key)
    if args.llm_url:
        args.llm_url = origin(args.llm_url, args.allow_processing_http)
        if args.non_interactive:
            llm_key = processing_key("PTS_LLM_KEY")
        else:
            llm_key = validated_input("Ключ LLM (ввод скрыт)", "", token, secret=True)
        llm_key = token(llm_key)
    legacy_ca = getattr(args, "processing_ca", None)
    if legacy_ca and not (args.asr_url or args.llm_url):
        raise ValueError("Дополнительный CA нужен только при подключённой обработке")
    certificates = {}
    for stage, label in (("asr", "Whisper"), ("llm", "LLM")):
        explicit = getattr(args, f"{stage}_ca")
        source = explicit if explicit is not None else legacy_ca
        if explicit and not getattr(args, f"{stage}_url"):
            raise ValueError(f"CA {label} нужен только при подключённом сервисе")
        if not source or not getattr(args, f"{stage}_url"):
            continue
        if args.non_interactive:
            certificates[stage] = read_ca(source, label)
        else:
            def certificate(value):
                return read_ca(value, label) if value else None
            ca = validated_input(f"Публичный CA {label}: путь к PEM (пусто — системные CA)", source, certificate, prompt=False, allow_empty=True)
            if ca is not None:
                certificates[stage] = ca
    names = ["compose.yaml", ".env", "runtime.env", "Caddyfile"]
    if use_processor:
        names.append("processor.env")
    names.extend(f"{stage}-ca.pem" for stage in certificates)
    existing = set()
    for name in names:
        path = directory / name
        if path.is_symlink() or (path.exists() and not path.is_file()):
            raise ValueError(f"{name} должен быть обычным файлом")
        if path.exists():
            existing.add(name)
    if existing:
        print("Внимание: будут перезаписаны файлы конфигурации: " + ", ".join(name for name in names if name in existing))
        print("Прежние настройки подключения и ключи обработки будут заменены новыми значениями.")
        try:
            confirmed = input("Для перезаписи введите y: ").strip().lower() == "y"
        except EOFError:
            confirmed = False
        if not confirmed:
            print("Настройка отменена. Существующие файлы сохранены.")
            return
    # format:raw preserves $, # and quotes in tokens. Nothing is interpolated.
    values = {"PTS_ASR_URL": args.asr_url, "PTS_ASR_KEY": asr_key,
              "PTS_PROCESSOR_URL": "", "PTS_PROCESSOR_KEY": "",
              "PTS_LLM_TIMEOUT_SECONDS": args.llm_timeout_seconds,
              "PTS_GPU_MODE": args.gpu_mode,
              "PTS_PROCESSING_ALLOW_HTTP": str(args.allow_processing_http).lower(),
              "PTS_ASR_CA_FILE": "/config/asr-ca.pem" if "asr" in certificates else ""}
    if use_processor:
        values.update({"PTS_PROCESSOR_URL": "http://processor:8000", "PTS_PROCESSOR_KEY": internal_key})
    env = "".join(f"{key}={value}\n" for key, value in values.items()).encode()
    sync = {"image": "pts-sync-server:local", "build": {"context": ".", "dockerfile": "Dockerfile"},
            "env_file": [{"path": "runtime.env", "format": "raw"}],
            "volumes": ["sync-data:/data"], "read_only": True, "tmpfs": ["/tmp:size=32m"],
            "cap_drop": ["ALL"], "security_opt": ["no-new-privileges:true"], "restart": "unless-stopped"}
    for stage in certificates:
        if use_processor and stage == "llm":
            continue
        sync["volumes"].append(f"./{stage}-ca.pem:/config/{stage}-ca.pem:ro")
    binding = f"[{args.bind}]" if ":" in args.bind else args.bind
    caddy = {"image": "caddy:2.10.2-alpine", "ports": [f"{binding}:{args.https_port}:443"],
             "volumes": ["./Caddyfile:/etc/caddy/Caddyfile:ro", "caddy-data:/data", "caddy-config:/config"],
             "depends_on": {"sync": {"condition": "service_healthy"}}, "restart": "unless-stopped"}
    if args.tls == "public":
        caddy["ports"].append(f"{binding}:{args.http_port}:80")
    host = f"[{address}]" if ":" in address else address
    if args.tls == "internal":
        # Clients connecting to an IP commonly omit SNI. Select the configured
        # IP certificate explicitly for those handshakes, including IPv6.
        try:
            default_sni = f"    default_sni {ipaddress.ip_address(address)}\n"
        except ValueError:
            default_sni = ""
        caddyfile = f"{{\n    admin off\n    auto_https disable_redirects\n{default_sni}}}\n{host}:443 {{\n    tls internal\n    reverse_proxy sync:8000\n}}\n"
    else:
        caddyfile = f"{{\n    admin off\n}}\n{host} {{\n    reverse_proxy sync:8000\n}}\n"
    compose = {"name": args.project, "services": {"sync": sync, "caddy": caddy},
               "volumes": {"sync-data": {}, "caddy-data": {}, "caddy-config": {}}}
    if use_processor:
        processor = {"image": "pts-sync-processor:local", "build": {"context": "./processor"},
                     "env_file": [{"path": "processor.env", "format": "raw"}],
                     "volumes": ["./processor/prompts:/app/prompts:ro"], "read_only": True,
                     "tmpfs": ["/tmp:size=32m"], "cap_drop": ["ALL"],
                     "security_opt": ["no-new-privileges:true"], "restart": "unless-stopped",
                     "stop_grace_period": "40s",
                     "healthcheck": {"test": ["CMD", "python", "-c", "import urllib.request; urllib.request.urlopen('http://127.0.0.1:8000/health', timeout=3)"], "interval": "10s", "timeout": "5s", "retries": 3}}
        if "llm" in certificates:
            processor["volumes"].append("./llm-ca.pem:/config/llm-ca.pem:ro")
        compose["services"]["processor"] = processor
    files = {"runtime.env": env, ".env": f"COMPOSE_PROJECT_NAME={args.project}\n".encode(),
             "compose.yaml": (json.dumps(compose, indent=2) + "\n").encode(), "Caddyfile": caddyfile.encode()}
    if use_processor:
        settings = {"PTS_PROCESSOR_KEY": internal_key, "PTS_LLM_GATEWAY_URL": args.llm_url,
                    "PTS_LLM_GATEWAY_KEY": llm_key,
                    "PTS_LLM_GATEWAY_CA_FILE": "/config/llm-ca.pem" if "llm" in certificates else "",
                    "PTS_LLM_GATEWAY_ALLOW_HTTP": str(args.allow_processing_http).lower(),
                    "PTS_PROCESSOR_TIMEOUT_SECONDS": min(1770, max(1, args.llm_timeout_seconds - 30))}
        files["processor.env"] = "".join(f"{key}={value}\n" for key,value in settings.items()).encode()
    for stage, ca in certificates.items():
        files[f"{stage}-ca.pem"] = ca
    publish_configuration(directory, files, existing)
    print(f"Созданы compose.yaml, .env, runtime.env и Caddyfile в {directory}")
    if use_processor:
        print("Также создан processor.env; внутренний ключ processor сохранён при повторной генерации. Processor запускается в этом Compose без внешнего порта.")
    print("Запуск: docker compose up -d --build")
    print(f"Адрес: https://{host}:{args.https_port}")
    if args.tls == "internal":
        print("Внутренний CA: экспортируйте публичный root.crt и добавьте его в настройки клиентов (см. README.md)")
    if args.asr_url and args.llm_url:
        print("Обработка подключена через внутренний processor; Whisper и LLM gateway остаются удалёнными")
    elif args.asr_url:
        print("Предупреждение: LLM не подключена. Whisper сохраняет расшифровки; готовые задачи и файлы дневника ждут подключения LLM. Синхронизация работает.")
    elif args.llm_url:
        print("Предупреждение: Whisper не подключён. LLM обрабатывает ранее сохранённые расшифровки; новые аудиозаписи ждут подключения Whisper. Синхронизация работает.")
    else:
        print("Предупреждение: обработка выключена. Режим только синхронизации: аудио сохраняется и ждёт подключения Whisper/LLM.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT, help="Скопированная самостоятельная папка sync-server (по умолчанию папка скрипта)")
    parser.add_argument("--non-interactive", action="store_true", help="Использовать аргументы; ключи обработки читать из PTS_ASR_KEY/PTS_LLM_KEY")
    parser.add_argument("--address", default="localhost", help="Домен или IP сервера без протокола/порта")
    parser.add_argument("--bind", default="127.0.0.1", help="IP интерфейса: 0.0.0.0 для внешнего доступа")
    parser.add_argument("--https-port", type=int, default=18000)
    parser.add_argument("--http-port", type=int, default=18080, help="HTTP-порт для public/ACME")
    parser.add_argument("--project", default=None, help="Стабильное имя Compose-проекта/томов")
    parser.add_argument("--tls", choices=("internal", "public"), default="internal")
    parser.add_argument("--asr-url", default="", help="Базовый HTTPS URL Whisper, без /v1/transcribe")
    parser.add_argument("--llm-url", default="", help="HTTPS origin LLM gateway без пути; используется внутренним processor")
    parser.add_argument("--llm-protocol", choices=("processor",), default="processor", help="Совместимый аргумент; поддерживается только processor")
    parser.add_argument("--llm-timeout-seconds", type=int, default=1800)
    parser.add_argument("--gpu-mode", choices=("shared", "dedicated"), default="dedicated", help="shared: конечный пакет ASR, затем конечный пакет LLM")
    parser.add_argument("--allow-processing-http", action="store_true", help="Разрешить HTTP обработки в доверенной сети")
    ca_path = lambda value: Path(value) if value else ""
    parser.add_argument("--asr-ca", type=ca_path, help="Публичный CA Whisper на компьютере: импорт и read-only подключение в контейнер автоматически; пустая строка — системные CA")
    parser.add_argument("--llm-ca", type=ca_path, help="Публичный CA LLM на компьютере: импорт и read-only подключение в контейнер автоматически; пустая строка — системные CA")
    parser.add_argument("--processing-ca", type=Path, help="Устаревший общий CA; импортируется отдельно для каждого подключённого сервиса, если его --asr-ca/--llm-ca не задан")
    generate(parser.parse_args())


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, EOFError, KeyboardInterrupt) as error:
        print(f"Ошибка настройки: {error}", file=sys.stderr)
        raise SystemExit(1)
