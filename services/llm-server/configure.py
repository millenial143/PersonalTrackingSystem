#!/usr/bin/env python3
"""Generate standalone LLM HTTPS deployment; never start Docker or install drivers."""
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
import sys
import tempfile

ROOT = Path(__file__).resolve().parent




def ask(label: str, default: str) -> str:
    return input(f"{label} [{default}]: ").strip() or default


def ask_valid(label, default, validator):
    while True:
        value = ask(label, str(default))
        try:
            return validator(value)
        except (ValueError, OSError) as error:
            print(f"Некорректное значение: {error}. Повторите ввод.")


def number(value, lower, upper=None):
    try:
        result = int(value)
    except ValueError:
        raise ValueError("нужно целое число") from None
    if result < lower or (upper is not None and result > upper):
        raise ValueError(f"допустимо {lower}–{upper}" if upper is not None else f"минимум {lower}")
    return result


def matches(value, pattern, message):
    if not re.fullmatch(pattern, value):
        raise ValueError(message)
    return value


def choice(value, options):
    if value not in options:
        raise ValueError("выберите " + "/".join(options))
    return value


def absolute_directory(value):
    path = Path(value)
    if not path.is_absolute() or any(c in value for c in "\r\n$"):
        raise ValueError("нужен абсолютный путь без переводов строк и $")
    return path


def models_directory(value):
    if value in ("", "-"):
        return ""
    path = absolute_directory(value)
    if not all((path/sub).is_dir() and any((path/sub).iterdir()) for sub in ("blobs", "manifests")):
        raise ValueError("нужна папка моделей с непустыми blobs и manifests")
    return str(path)


def tls_mode(value, address):
    choice(value, ("internal", "public"))
    if value == "public":
        try:
            ipaddress.ip_address(address)
        except ValueError:
            if address == "localhost" or "." not in address:
                raise ValueError("public требует публичный домен; для локального адреса выберите internal")
        else:
            raise ValueError("для IP выберите internal")
    return value


def shared_gpu_directory(args):
    from gpu_state import initialize, GpuState, GpuStateInvalid
    protocol = ("state.json", "transition.lock", "llm.instance.lock", "whisper.instance.lock", "whisper.worker.lock")
    while True:
        try:
            gpu = absolute_directory(args.gpu_directory)
            fresh = not any(os.path.lexists(gpu/name) for name in protocol)
            if gpu.exists() and not gpu.is_dir():
                raise ValueError("путь GPU указывает на файл, нужен каталог")
            if gpu.exists() and not os.access(gpu, os.R_OK | os.W_OK | os.X_OK):
                raise PermissionError("нет доступа на чтение и запись каталога GPU")
            if fresh and gpu.exists() and any(gpu.iterdir()):
                raise ValueError("каталог GPU не пуст, но не содержит протокол; для первой инициализации выберите отдельный пустой каталог")
            if not fresh:
                missing = [name for name in protocol if not os.path.lexists(gpu/name)]
                if missing:
                    raise ValueError("неполное существующее состояние GPU: отсутствуют " + ", ".join(missing) + "; автоматическое восстановление запрещено")
                if any((gpu/name).is_symlink() or not (gpu/name).is_file() for name in protocol):
                    raise ValueError("state.json и lock-файлы GPU должны быть обычными файлами, не symlink или каталогами")
                if not all(os.access(gpu/name, os.R_OK | (os.W_OK if name != "state.json" else 0)) for name in protocol):
                    raise PermissionError("нет доступа к state.json или стабильным lock-файлам GPU")
            initialize_requested = args.init_gpu_state
            if fresh and not args.non_interactive and not initialize_requested:
                initialize_requested = input("Каталог GPU ещё не инициализирован. Обработчики должны быть остановлены. Создать состояние? Введите y: ").strip().lower() == "y"
                if not initialize_requested:
                    raise ValueError("инициализация отменена; укажите уже настроенный общий каталог или другой новый путь")
            if initialize_requested:
                initialize(gpu, args.gpu_device)
            else:
                if fresh:
                    raise ValueError("новый каталог GPU ещё не инициализирован; выполните первую настройку с --init-gpu-state")
                GpuState(gpu, "llm", args.gpu_device).snapshot()
            return gpu
        except (ValueError, OSError, RuntimeError) as error:
            if isinstance(error, GpuStateInvalid):
                error = ValueError("state.json повреждён или несовместим с выбранным GPU ID; проверьте исходное общее хранилище, не сбрасывайте его")
            message = (f"Каталог GPU недоступен или его состояние некорректно: {error}. "
                       "Укажите тот же каталог и GPU ID, что у Whisper, с доступом текущему пользователю. "
                       "Для нового каталога используйте --init-gpu-state; существующие state.json и lock-файлы не удаляйте и не сбрасывайте.")
            if args.non_interactive:
                raise ValueError(message) from None
            print(message)
            args.gpu_directory = str(ask_valid("Общий абсолютный каталог GPU", args.gpu_directory, absolute_directory))


def server_address(value: str) -> str:
    value = value.strip()
    if value.startswith("[") and value.endswith("]"):
        value = value[1:-1]
    try:
        ipaddress.ip_address(value)
        return value
    except ValueError:
        if all(part.isdigit() for part in value.split(".")):
            raise ValueError("Некорректный IP-адрес")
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


def supervised_ollama(service: dict, control_key: str) -> dict:
    """Change only the owned Ollama launcher, retaining GPU/model mounts."""
    service = dict(service)
    environment = service.get("environment", {})
    if not isinstance(environment, dict):
        raise ValueError("Для обновления нужен environment Ollama в JSON-формате объекта")
    service.pop("image", None)
    service["build"] = {"context": ".", "dockerfile": "Dockerfile.ollama"}
    # Compose interpolates environment values before handing them to the
    # container. runtime.env uses raw format; the direct value needs escaping.
    service["environment"] = dict(environment, PTS_OLLAMA_CONTROL_KEY=control_key.replace("$", "$$"))
    return service


def upgrade_recovery(args):
    """Narrow migration of generated deployments, without resetting inputs."""
    directory = args.output.resolve()
    for name in ("compose.yaml", "runtime.env", "Dockerfile.ollama", "ollama_supervisor.py"):
        path = directory / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"Для обновления нужен обычный файл {name}")
    try:
        compose = json.loads((directory / "compose.yaml").read_text())
    except (ValueError, UnicodeError):
        raise ValueError("Обновление поддерживает сгенерированный compose.yaml в JSON-формате") from None
    if not isinstance(compose, dict) or not isinstance(compose.get("services"), dict):
        raise ValueError("Некорректная структура Compose")
    if not existing_project(directory):
        raise ValueError("Не найдено стабильное имя Compose-проекта")
    api, ollama = (compose["services"].get(name) for name in ("api", "ollama"))
    if not isinstance(api, dict) or not isinstance(ollama, dict):
        raise ValueError("Для обновления нужны сервисы api и ollama")
    if any(service.get("network_mode") for service in (api, ollama)):
        raise ValueError("Внутреннее управление требует обычной сети Compose без network_mode")
    if ollama.get("ports"):
        raise ValueError("Уберите опубликованные порты Ollama перед включением внутреннего управления")
    if ollama.get("entrypoint") is not None or ollama.get("command") is not None:
        raise ValueError("Нестандартные entrypoint/command Ollama требуют отдельной проверки")
    image = ollama.get("image")
    build = ollama.get("build")
    if not ((image == "ollama/ollama:0.13.5" and build is None)
            or (image is None and build == {"context": ".", "dockerfile": "Dockerfile.ollama"})):
        raise ValueError("Обновляется только собственный Ollama 0.13.5 или уже настроенный supervisor")
    api_files = api.get("env_file", [])
    if (not isinstance(api_files, list) or len(api_files) != 1
            or not isinstance(api_files[0], dict) or api_files[0].get("path") != "runtime.env"
            or api_files[0].get("format") != "raw"):
        raise ValueError("API должен использовать единственный локальный runtime.env с format: raw")
    api_environment = api.get("environment", {})
    if (not isinstance(api_environment, dict)
            or any(key in api_environment for key in ("OLLAMA_HOST", "PTS_OLLAMA_CONTROL_URL", "PTS_OLLAMA_CONTROL_KEY", "PTS_LLM_RECOVERY_SECONDS"))):
        raise ValueError("Параметры управления API не должны переопределяться вне runtime.env")
    if not isinstance(ollama.get("environment"), dict) or ollama["environment"].get("OLLAMA_HOST") not in ("0.0.0.0:11434", "http://0.0.0.0:11434"):
        raise ValueError("Ollama должен слушать внутренний порт 11434")
    raw = (directory / "runtime.env").read_bytes()
    try:
        original = raw.decode("utf-8")
    except UnicodeError:
        raise ValueError("runtime.env должен быть UTF-8") from None
    previous = {}
    for line in original.splitlines():
        if line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        if key in previous:
            raise ValueError("runtime.env содержит повторяющиеся переменные")
        previous[key] = value
    if previous.get("OLLAMA_HOST") != "http://ollama:11434":
        raise ValueError("Автовосстановление требует собственного Ollama по http://ollama:11434")
    token(previous.get("PTS_LLM_KEY", ""))
    old_control = previous.get("PTS_OLLAMA_CONTROL_URL", "")
    if old_control not in ("", "http://ollama:11435"):
        raise ValueError("Настроен другой адрес управления Ollama; автоматическая замена запрещена")
    control_key = token(previous.get("PTS_OLLAMA_CONTROL_KEY") or secrets.token_urlsafe(32))
    if control_key == previous["PTS_LLM_KEY"]:
        raise ValueError("Ключ управления Ollama должен отличаться от ключа API")
    values = {"PTS_OLLAMA_CONTROL_URL": "http://ollama:11435",
              "PTS_OLLAMA_CONTROL_KEY": control_key,
              "PTS_LLM_RECOVERY_SECONDS": previous.get("PTS_LLM_RECOVERY_SECONDS", "75")}
    try:
        if not 1 <= float(values["PTS_LLM_RECOVERY_SECONDS"]) <= 3600:
            raise ValueError()
    except ValueError:
        raise ValueError("Некорректный таймаут восстановления") from None
    updated = []
    for line in original.splitlines(keepends=True):
        key = line.split("=", 1)[0] if "=" in line else ""
        if key in values:
            ending = "\r\n" if line.endswith("\r\n") else "\n"
            updated.append(f"{key}={values.pop(key)}{ending}")
        else:
            updated.append(line)
    content = "".join(updated)
    if values and content and not content.endswith("\n"):
        content += "\n"
    content += "".join(f"{key}={value}\n" for key, value in values.items())
    compose["services"]["ollama"] = supervised_ollama(ollama, control_key)
    print("Будут обновлены только запуск Ollama и настройки автоматического восстановления.")
    print("Ключ API, модель, лимиты, порты, сертификаты, имя проекта и тома сохраняются.")
    if input("Для перезаписи compose.yaml и runtime.env введите y: ").strip().lower() != "y":
        print("Отменено")
        return
    publish_configuration(directory, {
        "compose.yaml": (json.dumps(compose, indent=2) + "\n").encode(),
        "runtime.env": content.encode(),
    }, {"compose.yaml", "runtime.env"})
    print("Автовосстановление настроено. compose.yaml и runtime.env содержат секреты; не публикуйте их.")
    print("Применение: docker compose up -d --build api ollama")


def generate(args):
    if getattr(args, "upgrade_recovery", False):
        return upgrade_recovery(args)
    directory = args.output.resolve()
    if not all((directory / f).is_file() for f in ("Dockerfile", "Dockerfile.ollama", "ollama_supervisor.py", "app.py", "requirements.lock")):
        raise ValueError("Укажите самостоятельную папку llm-server")
    names = ("compose.yaml", "runtime.env", ".env", "Caddyfile")
    existing = {n for n in names if (directory / n).exists()}
    previous = {}
    if (directory / "runtime.env").is_file():
        previous = dict(line.split("=", 1) for line in (directory / "runtime.env").read_text().splitlines() if "=" in line)
    if existing:
        print("Внимание: конфигурация будет перезаписана; ключ и имя проекта сохраняются.")
        if input("Для перезаписи введите y: ").strip().lower() != "y":
            print("Отменено")
            return
    args.project = args.project or existing_project(directory) or "pts-llm"
    args.model = args.model or previous.get("PTS_LLM_MODEL", "phi4")
    if args.context is None:
        args.context = int(previous.get("PTS_LLM_CONTEXT", 16384))
    if args.output_tokens is None:
        args.output_tokens = int(previous.get("PTS_LLM_OUTPUT_TOKENS", 1024 if args.context < 16384 else 4096))
    if args.models_directory is None:
        args.models_directory = previous.get("PTS_OLLAMA_HOST_MODELS_DIR", "")
    if not args.non_interactive:
        args.address = ask_valid("Домен/IP сертификата", args.address, server_address)
        args.bind = ask_valid("IP входящего интерфейса", args.bind, lambda v: str(ipaddress.ip_address(v)))
        args.https_port = ask_valid("HTTPS порт", args.https_port, lambda v: number(v, 1, 65535))
        def http_port(value):
            value = number(value, 1, 65535)
            if value == args.https_port:
                raise ValueError("HTTP и HTTPS порты должны различаться")
            return value
        args.http_port = ask_valid("HTTP порт", args.http_port, http_port)
        args.tls = ask_valid("TLS internal/public", args.tls, lambda v: tls_mode(v, args.address))
        args.project = ask_valid("Имя Compose проекта", args.project, lambda v: matches(v, r"[a-z0-9][a-z0-9_-]{0,50}", "строчные латинские буквы, цифры, дефис или подчёркивание"))
        args.model = ask_valid("Модель Ollama", args.model, lambda v: matches(v, r"[A-Za-z0-9][A-Za-z0-9._:/-]{0,180}", "некорректное имя модели"))
        args.gpu_mode = ask_valid("GPU shared/dedicated", args.gpu_mode, lambda v: choice(v, ("shared", "dedicated")))
        args.gpu_device = ask_valid("GPU device", args.gpu_device, lambda v: matches(v, r"(?:[0-9]+|(?:GPU|MIG)-[A-Za-z0-9/-]{1,120})", "индекс GPU либо GPU-/MIG-UUID"))
        if args.gpu_mode == "shared":
            args.gpu_directory = str(ask_valid("Общий абсолютный каталог GPU", args.gpu_directory, absolute_directory))
        args.context = ask_valid("Контекст", args.context, lambda v: number(v, 128, 16384))
        args.output_tokens = ask_valid("Резерв ответа", args.output_tokens, lambda v: number(v, 1, args.context-1))
        args.timeout = ask_valid("Deadline секунд", args.timeout, lambda v: number(v, 1))
        args.models_directory = ask_valid("Папка уже скачанных моделей Ollama; Enter — сохранить, '-' — Docker volume", args.models_directory or "-", models_directory)
    address = server_address(args.address)
    ipaddress.ip_address(args.bind)
    if args.tls not in ("internal", "public") or args.gpu_mode not in ("shared", "dedicated"):
        raise ValueError("Некорректный TLS/GPU режим")
    if not re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,50}", args.project):
        raise ValueError("Некорректное имя Compose проекта")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._:/-]{0,180}", args.model):
        raise ValueError("Некорректное имя модели")
    if not re.fullmatch(r"(?:[0-9]+|(?:GPU|MIG)-[A-Za-z0-9/-]{1,120})", args.gpu_device):
        raise ValueError("Некорректный GPU device")
    if not 1 <= args.https_port <= 65535 or not 1 <= args.http_port <= 65535 or args.http_port == args.https_port:
        raise ValueError("Некорректные порты")
    if args.tls == "public":
        try:
            ipaddress.ip_address(address)
        except ValueError:
            if address == "localhost" or "." not in address:
                raise ValueError("public требует публичный домен")
        else:
            raise ValueError("Для IP используйте internal")
    supplied = os.environ.get("PTS_LLM_KEY")
    if not args.non_interactive:
        while True:
            candidate = getpass.getpass("Ключ LLM (пусто — сохранить/создать): ") or supplied or previous.get("PTS_LLM_KEY") or secrets.token_urlsafe(32)
            try:
                key = token(candidate)
                break
            except ValueError as error:
                print(f"Некорректный ключ: {error}. Введите ключ повторно.")
    else:
        key = token(supplied or previous.get("PTS_LLM_KEY") or secrets.token_urlsafe(32))
    if not 128 <= args.context <= 16384 or not 1 <= args.output_tokens < args.context or args.timeout <= 0:
        raise ValueError("Некорректный контекст/резерв ответа/deadline")
    mounts = []
    control_key = token(previous.get("PTS_OLLAMA_CONTROL_KEY") or secrets.token_urlsafe(32))
    if control_key == key:
        raise ValueError("Ключ управления Ollama должен отличаться от ключа API")
    env = {"PTS_LLM_KEY": key, "PTS_LLM_MODEL": args.model, "OLLAMA_HOST": "http://ollama:11434",
           "PTS_OLLAMA_CONTROL_URL": "http://ollama:11435", "PTS_OLLAMA_CONTROL_KEY": control_key,
           "PTS_LLM_RECOVERY_SECONDS": 75,
           "PTS_GPU_MODE": args.gpu_mode, "PTS_GPU_STATE_DIR": "/gpu-state", "PTS_GPU_ID": args.gpu_device,
           "PTS_LLM_CONTEXT": args.context, "PTS_LLM_OUTPUT_TOKENS": args.output_tokens,
           "PTS_LLM_TIMEOUT_SECONDS": args.timeout, "PTS_LLM_CLEANUP_SECONDS": 30,
           "PTS_GPU_WAIT_SECONDS": 30, "PTS_LLM_IDLE_SECONDS": 10, "PTS_LLM_WATCHDOG_SECONDS": 60}
    env["PTS_OLLAMA_HOST_MODELS_DIR"] = args.models_directory
    ollama_mounts = ["ollama-data:/root/.ollama"]
    if args.models_directory:
        model_directory = Path(args.models_directory)
        if not model_directory.is_absolute() or any(c in str(model_directory) for c in "\r\n$"):
            raise ValueError("Папка моделей должна быть абсолютной, без переводов строк и $")
        if not all((model_directory / sub).is_dir() and any((model_directory / sub).iterdir()) for sub in ("blobs", "manifests")):
            raise ValueError("Папка моделей должна содержать непустые каталоги blobs и manifests")
        # Reuse the store without copying, chown, deletion or runtime writes to host models.
        ollama_mounts.append({"type": "bind", "source": str(model_directory.resolve()),
                              "target": "/root/.ollama/models", "read_only": True,
                              "bind": {"create_host_path": False}})
    if args.gpu_mode == "shared":
        gpu = shared_gpu_directory(args)
        mounts.append({"type": "bind", "source": str(gpu), "target": "/gpu-state", "bind": {"create_host_path": False}})
    api = {"build": ".", "user": f"{os.getuid()}:{os.getgid()}",
           "env_file": [{"path": "runtime.env", "format": "raw"}], "volumes": mounts,
           "read_only": True, "tmpfs": ["/tmp"], "cap_drop": ["ALL"],
           "security_opt": ["no-new-privileges:true"], "restart": "unless-stopped",
           "depends_on": ["ollama"], "stop_grace_period": "40s"}
    ollama = {"image": "ollama/ollama:0.13.5", "volumes": ollama_mounts,
              "environment": {"OLLAMA_HOST": "0.0.0.0:11434", "OLLAMA_NUM_PARALLEL": "1",
                              "OLLAMA_MAX_LOADED_MODELS": "1", "OLLAMA_NO_CLOUD": "1"},
              "restart": "unless-stopped", "deploy": {"resources": {"reservations": {"devices": [
                  {"driver": "nvidia", "device_ids": [args.gpu_device], "capabilities": ["gpu"]}]}}}}
    ollama = supervised_ollama(ollama, control_key)
    bind = f"[{args.bind}]" if ":" in args.bind else args.bind
    caddy = {"image": "caddy:2.10.2-alpine", "ports": [f"{bind}:{args.https_port}:443"],
             "volumes": ["./Caddyfile:/etc/caddy/Caddyfile:ro", "caddy-data:/data", "caddy-config:/config"],
             "depends_on": ["api"], "restart": "unless-stopped"}
    if args.tls == "public":
        caddy["ports"].append(f"{bind}:{args.http_port}:80")
    host = f"[{address}]" if ":" in address else address
    sni = f"    default_sni {address}\n" if args.tls == "internal" else ""
    tls = "    tls internal\n" if args.tls == "internal" else ""
    caddyfile = f"{{\n    admin off\n    auto_https disable_redirects\n{sni}}}\n{host}:443 {{\n{tls}    reverse_proxy api:8000\n}}\n"
    compose = {"name": args.project, "services": {"api": api, "ollama": ollama, "caddy": caddy},
               "volumes": {"ollama-data": {}, "caddy-data": {}, "caddy-config": {}}}
    publish_configuration(directory, {"compose.yaml": (json.dumps(compose, indent=2)+"\n").encode(),
                          ".env": f"COMPOSE_PROJECT_NAME={args.project}\n".encode(),
                          "runtime.env": "".join(f"{k}={v}\n" for k,v in env.items()).encode(),
                          "Caddyfile": caddyfile.encode()}, existing)
    print("Конфигурация создана; runtime.env и compose.yaml содержат секреты. Не публикуйте их.")
    print("Запуск: docker compose up -d --build")
    if args.models_directory:
        print("Используется существующая папка моделей read-only; скачивания и копирования нет.")
        print("Проверка доступных моделей: docker compose exec ollama ollama list")
    else:
        print("Модели хранятся в постоянном Docker volume, не в слое контейнера.")
        print(f"Явная подготовка модели: docker compose exec ollama ollama pull {args.model}")
    print(f"Документация: https://{host}:{args.https_port}/docs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT)
    parser.add_argument("--non-interactive", action="store_true")
    parser.add_argument("--upgrade-recovery", action="store_true", help="Обновить только запуск Ollama и автоматическое восстановление, сохранив текущие настройки")
    parser.add_argument("--init-gpu-state", action="store_true", help="Явная первая инициализация GPU до запуска обработчиков; не сбрасывает существующее состояние")
    parser.add_argument("--models-directory", default=None, help="Существующий Ollama models с blobs/manifests; пусто — Docker volume")
    for name, default in (("address", "localhost"), ("bind", "0.0.0.0"), ("tls", "internal"),
                          ("project", None), ("model", None), ("gpu-mode", "shared"),
                          ("gpu-directory", str(Path.home()/".local/share/pts-gpu0")), ("gpu-device", "0")):
        parser.add_argument("--"+name, default=default)
    for name, default in (("https-port",18002), ("http-port",80), ("context",None), ("output-tokens",None), ("timeout",1740)):
        parser.add_argument("--"+name, type=int, default=default)
    try:
        generate(parser.parse_args())
    except (EOFError, KeyboardInterrupt):
        print("\nНастройка отменена. Файлы конфигурации не записаны.")
        return 130
    except (ValueError, OSError, RuntimeError) as error:
        print(f"Ошибка настройки: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
