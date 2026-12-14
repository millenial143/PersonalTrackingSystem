#!/usr/bin/env python3
"""Standalone Dozzle server/agent configuration, Python standard library only."""
import argparse
import getpass
import ipaddress
import json
import os
from pathlib import Path
import re
import shutil
import ssl
import subprocess
import tempfile
from datetime import datetime, timezone
import uuid

ROOT = Path(__file__).resolve().parent
IMAGE = "amir20/dozzle:v11.6.2"
SETUP_PROJECT = "pts-dozzle-setup"
SETUP_SERVICE = "auth-generator"
GENERATED = ("compose.yaml", "Caddyfile", "users.yml", "configuration.json",
             "certs/dozzle_cert.pem", "certs/dozzle_key.pem")


def docker_preflight():
    """Check prerequisites before collecting settings or a password; never pull or start."""
    if not shutil.which("docker"):
        raise ValueError("Команда docker не найдена. Установите Docker с Compose v2 и повторите настройку")
    commands = (["docker", "info", "--format", "{{.ServerVersion}}"],
                ["docker", "compose", "version", "--short"])
    for command in commands:
        try:
            result = subprocess.run(command, capture_output=True, timeout=15, check=False)
        except subprocess.TimeoutExpired:
            raise ValueError("Docker не ответил за 15 секунд. Проверьте docker info в этом терминале и повторите настройку") from None
        except OSError:
            raise ValueError("Не удалось запустить docker. Проверьте установку командой docker info и повторите настройку") from None
        if not result.returncode:
            continue
        # Interpret diagnostics but never print subprocess output, which may contain
        # arbitrary values from the user's Docker endpoint or environment.
        diagnostic = (result.stdout + result.stderr).decode("utf-8", errors="replace").lower()
        if "permission denied" in diagnostic or "operation not permitted" in diagnostic or "access is denied" in diagnostic:
            raise ValueError("Нет доступа к Docker (permission denied). Проверьте docker info в этом терминале и права доступа к выбранному Docker endpoint")
        if any(text in diagnostic for text in ("cannot connect", "connection refused", "is the docker daemon running", "error during connect", "no such file or directory")):
            raise ValueError("Docker daemon недоступен. Запустите Docker, проверьте docker info в этом терминале и повторите настройку")
        if command[1] == "compose":
            raise ValueError("Docker Compose недоступен. Установите Compose v2 или новее и проверьте docker compose version")
        raise ValueError("Не удалось проверить Docker daemon. Проверьте docker info в этом терминале и повторите настройку")


def host(value):
    """A bare hostname or IP; never a URL, port or Caddy syntax."""
    try:
        return str(ipaddress.ip_address(value))
    except ValueError:
        if not value or len(value) > 253:
            raise ValueError("Укажите IP или DNS-имя без схемы и порта")
        labels = value.split(".")
        if not all(re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?", x) for x in labels):
            raise ValueError("Укажите IP или DNS-имя без схемы и порта")
        return value.lower()


def bind_ip(value):
    try:
        return str(ipaddress.ip_address(value))
    except ValueError as exc:
        raise ValueError("Для bind нужен IP, например 127.0.0.1 или 0.0.0.0") from exc


def port(value):
    if not re.fullmatch(r"[0-9]{1,5}", str(value)) or not 1 <= int(value) <= 65535:
        raise ValueError("Порт должен быть от 1 до 65535")
    return int(value)


def choice(*values):
    def validate(value):
        if value not in values:
            raise ValueError("Допустимо: " + ", ".join(values))
        return value
    return validate


def identifier(value):
    if not re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,62}", value):
        raise ValueError("Используйте строчные латинские буквы, цифры, _ и -")
    return value


def username(value):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,63}", value):
        raise ValueError("Логин: латинские буквы, цифры, _, . и -; до 64 символов")
    return value


def endpoint(value):
    if value.startswith("["):
        match = re.fullmatch(r"\[([^]]+)\]:([0-9]+)", value)
    else:
        match = re.fullmatch(r"([^:]+):([0-9]+)", value)
    if not match:
        raise ValueError("Агент: host:port или [IPv6]:port, без https://")
    address, number = host(match[1]), port(match[2])
    return f"{bracket(address)}:{number}"


def agents(value):
    if not value.strip() or value.strip() == "-":
        return ""
    return ",".join(dict.fromkeys(endpoint(x.strip()) for x in value.split(",")))


def bracket(address):
    return f"[{address}]" if ":" in address else address


def ask(label, default, validate=str):
    while True:
        value = input(f"{label} [{default}]: ").strip() or str(default)
        try:
            return validate(value)
        except ValueError as exc:
            print(f"Ошибка: {exc}. Повторите ввод.")


def yes_no(value):
    if value.lower() in ("y", "yes", "д", "да"):
        return True
    if value.lower() in ("n", "no", "н", "нет"):
        return False
    raise ValueError("Введите y или n")


def confirm_overwrite(root):
    existing = [x for x in GENERATED if (root / x).exists()]
    if not existing:
        return True
    print("Будут обновлены файлы конфигурации; текущие версии сохранятся в backups/.")
    # This intentionally requires literal y; Enter, yes and other text do not authorize a write.
    return input("Продолжить? Введите y: ").strip().lower() == "y"


def settings(root, mode):
    previous_path = root / "configuration.json"
    previous = json.loads(previous_path.read_text()) if previous_path.exists() else {}
    if previous.get("mode") != mode:
        previous = {}
    result = {"mode": mode}
    result["project"] = ask("Имя Compose-проекта", previous.get("project", "pts-dozzle" if mode == "server" else "pts-dozzle-agent"), identifier)
    result["bind"] = ask("IP для публикации (LAN IP или 0.0.0.0 для доступа по сети)", previous.get("bind", "127.0.0.1"), bind_ip)
    print("Actions разрешает start/stop/restart, а также remove/update/rollback/cleanup; shell всегда выключен.")
    result["actions"] = ask("Разрешить actions? y/n", "y" if previous.get("actions", True) else "n", yes_no)
    if mode == "agent":
        result["agent_port"] = ask("Внешний TLS-порт агента", previous.get("agent_port", 17007), port)
        return result
    result["address"] = ask("IP/DNS-имя HTTPS-интерфейса", previous.get("address", "localhost"), host)
    result["tls"] = ask("TLS: internal (локальный CA) или public (публичный домен)", previous.get("tls", "internal"), choice("internal", "public"))
    if result["tls"] == "public":
        while True:
            try:
                public_address(result["address"])
                break
            except ValueError as exc:
                print(f"Ошибка: {exc}")
                result["address"] = ask("Публичный домен", "logs.example.com", host)
    result["https_port"] = ask("Внешний HTTPS-порт", previous.get("https_port", 18003), port)
    result["http_port"] = 80
    if result["tls"] == "public":
        while True:
            result["http_port"] = ask("Внешний HTTP-порт (ACME требует доступ с Internet на 80)", previous.get("http_port", 80), port)
            if result["http_port"] != result["https_port"]:
                break
            print("Ошибка: HTTP и HTTPS должны использовать разные порты.")
    result["local_socket"] = ask("Показывать Docker-контейнеры этой машины? y/n", "y" if previous.get("local_socket", True) else "n", yes_no)
    while True:
        result["agents"] = ask("Удалённые агенты через запятую (host:port), '-' = убрать все", previous.get("agents", ""), agents)
        if result["local_socket"] or result["agents"]:
            break
        print("Ошибка: выберите локальный Docker socket или хотя бы один агент.")
    result["username"] = ask("Логин администратора", previous.get("username", "admin"), username)
    return result


def public_address(address):
    try:
        ipaddress.ip_address(address)
    except ValueError:
        if "." in address and not address.endswith((".localhost", ".local", ".internal", ".test", ".invalid")):
            return address
    raise ValueError("Для public нужен публичный DNS-домен, доступный ACME на 80/443")


def render(config, templates=ROOT):
    mode = choice("server", "agent")(config["mode"])
    project = identifier(config["project"])
    binding = bracket(bind_ip(config["bind"]))
    if not isinstance(config["actions"], bool):
        raise ValueError("actions должен быть bool")
    compose = json.loads((templates / f"compose.{mode}.yaml").read_text())
    compose["name"] = project
    service = compose["services"]["dozzle" if mode == "server" else "dozzle-agent"]
    service["environment"]["DOZZLE_ENABLE_ACTIONS"] = str(config["actions"]).lower()
    files = {}
    if mode == "agent":
        service["ports"] = [f"{binding}:{port(config['agent_port'])}:7007"]
    else:
        address = host(config["address"])
        tls = choice("internal", "public")(config["tls"])
        https_port = port(config["https_port"])
        remote = agents(config["agents"])
        if not config["local_socket"] and not remote:
            raise ValueError("Нужен локальный socket или удалённый агент")
        if not config["local_socket"]:
            service["volumes"] = [v for v in service["volumes"] if not isinstance(v, dict) or v["target"] != "/var/run/docker.sock"]
        if remote:
            service["environment"]["DOZZLE_REMOTE_AGENT"] = remote
        caddy = compose["services"]["caddy"]
        caddy["ports"] = [f"{binding}:{https_port}:443"]
        global_options = "  auto_https disable_redirects\n"
        if tls == "internal":
            try:
                ipaddress.ip_address(address)
                global_options += f"  default_sni {address}\n"
            except ValueError:
                pass
        else:
            public_address(address)
            http_port = port(config["http_port"])
            if http_port == https_port:
                raise ValueError("HTTP и HTTPS должны использовать разные порты")
            caddy["ports"].append(f"{binding}:{http_port}:80")
        caddyfile = "{\n" + global_options + "}\n" + f"https://{bracket(address)}:443 {{\n"
        if tls == "internal":
            caddyfile += "  tls internal\n"
        caddyfile += "  reverse_proxy dozzle:8080\n}\n"
        files["Caddyfile"] = caddyfile.encode()
    files["compose.yaml"] = (json.dumps(compose, ensure_ascii=False, indent=2) + "\n").encode()
    files["configuration.json"] = (json.dumps(config, ensure_ascii=False, indent=2) + "\n").encode()
    return files


def generate_users(login, password):
    """Dozzle bcrypt generator reads stdin. Neither argv nor environment contains password."""
    username(login)
    if len(password) < 12 or len(password.encode()) > 72 or "\n" in password or "\r" in password:
        raise ValueError("Пароль: от 12 символов, максимум 72 UTF-8 байта, без перевода строки")
    command = ["docker", "compose", "-f", str(ROOT / "compose.setup.yaml"), "-p", SETUP_PROJECT,
               "run", "--rm", "--no-deps", "-T", "--pull", "missing", SETUP_SERVICE,
               "generate", login, "--user-roles", "actions,download"]
    print(f"Для создания хеша пароля в users.yml нужен образ {IMAGE}. Docker Compose использует локальную копию, а если её нет — скачает образ сейчас. Первая загрузка может занять несколько минут.", flush=True)
    try:
        result = subprocess.run(command, input=(password + "\n").encode(), capture_output=True, check=False)
    except OSError:
        raise ValueError("Не удалось запустить генератор через Docker Compose. Проверьте docker info и docker compose version; затем повторите настройку") from None
    if result.returncode:
        # Do not echo external output: keep a password out of diagnostics even on failure.
        diagnostic = (result.stdout + result.stderr).decode("utf-8", errors="replace").lower()
        if any(text in diagnostic for text in ("pull access denied", "failed to resolve", "failed to fetch", "dial tcp", "i/o timeout", "tls handshake", "no such host", "too many requests")):
            raise ValueError(f"Не удалось загрузить {IMAGE} через Docker Compose. Проверьте доступ Docker к registry (Интернет, DNS, лимит загрузок) и повторите настройку")
        if "permission denied" in diagnostic or "operation not permitted" in diagnostic:
            raise ValueError("Генератору недоступен Docker (permission denied). Проверьте docker info в этом терминале и повторите настройку")
        if "unknown flag" in diagnostic:
            raise ValueError("Docker Compose не поддерживает параметры генератора. Обновите Compose и повторите настройку")
        raise ValueError("Не удалось создать users.yml через Docker Compose. Проверьте docker info, docker compose version и доступ Docker к registry; затем повторите настройку")
    if password.encode() in result.stdout or not result.stdout.lstrip().startswith(b"users:") or not re.search(rb"\$2[aby]\$\d\d\$[./A-Za-z0-9]{53}", result.stdout):
        raise ValueError("Dozzle вернул неожиданный формат users.yml")
    return result.stdout


def credentials(root, config):
    existing = root / "users.yml"
    same_user = False
    if (root / "configuration.json").exists():
        same_user = json.loads((root / "configuration.json").read_text()).get("username") == config["username"]
    if existing.is_file() and same_user and not ask("Заменить пароль? y/n", "n", yes_no):
        return existing.read_bytes()
    while True:
        password = getpass.getpass("Пароль администратора (12+ символов, не отображается): ")
        repeat = getpass.getpass("Повторите пароль: ")
        if password != repeat:
            print("Пароли не совпадают. Повторите ввод.")
            continue
        try:
            return generate_users(config["username"], password)
        except ValueError as exc:
            if len(password) < 12 or len(password.encode()) > 72 or "\n" in password or "\r" in password:
                print(f"Ошибка: {exc}")
                continue
            raise


def check_pair(cert, key):
    try:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.load_cert_chain(str(cert), str(key), password=lambda: "")
        result = subprocess.run(["openssl", "x509", "-in", str(cert), "-checkend", "0", "-noout"],
                                capture_output=True, check=False)
        if result.returncode:
            raise ValueError("Сертификат просрочен или неверен")
    except (OSError, ssl.SSLError) as exc:
        raise ValueError("Нужны PEM-сертификат и соответствующий незашифрованный приватный ключ") from exc


def certificate_files(root, mode):
    names = ("certs/dozzle_cert.pem", "certs/dozzle_key.pem")
    cert, key = (root / name for name in names)
    if cert.exists() != key.exists():
        raise ValueError("Неполная существующая пара cert/key: восстановите оба файла из backup")
    if cert.is_file() and key.is_file():
        check_pair(cert, key)
        print("Сохранена текущая пара сертификат/ключ для связи с агентами.")
    elif mode == "agent":
        print("Импортируйте ТОЧНУЮ пару cert/key с центрального сервера; новую для агента создавать нельзя.")
        while True:
            cert = Path(input("Путь к dozzle_cert.pem: ").strip()).expanduser()
            key = Path(input("Путь к dozzle_key.pem: ").strip()).expanduser()
            try:
                check_pair(cert, key)
                break
            except ValueError as exc:
                print(f"Ошибка: {exc}. Повторите ввод.")
    else:
        with tempfile.TemporaryDirectory(prefix=".configure-certs-", dir=root) as temporary:
            cert, key = Path(temporary) / "cert.pem", Path(temporary) / "key.pem"
            result = subprocess.run(["openssl", "req", "-x509", "-newkey", "ed25519", "-nodes", "-days", "3650",
                                     "-subj", "/CN=dozzle-private", "-out", str(cert), "-keyout", str(key)],
                                    capture_output=True, check=False)
            if result.returncode:
                raise ValueError("Не удалось создать пару сертификат/ключ; нужен OpenSSL с Ed25519")
            check_pair(cert, key)
            return dict(zip(names, (cert.read_bytes(), key.read_bytes())))
    return dict(zip(names, (cert.read_bytes(), key.read_bytes())))


def install_files(root, files):
    # Apply restrictive creation defaults where supported. No chmod/stat-mode gate:
    # NTFS/Windows ACLs may not expose Unix modes. Restore the caller's umask.
    previous_umask = os.umask(0o077)
    try:
        return _install_files(root, files)
    finally:
        os.umask(previous_umask)


def _install_files(root, files):
    """Stage all files, back up old versions, replace; restore old bytes if replacement fails."""
    root = Path(root)
    for name in GENERATED:
        path = root / name
        if path.is_symlink() or (path.exists() and not path.is_file()):
            raise ValueError(f"Ожидался обычный файл: {name}")
    if (root / "certs").is_symlink() or (root / "backups").is_symlink():
        raise ValueError("certs/ и backups/ не должны быть символьными ссылками")
    previous = {name: (root / name).read_bytes() for name in files if (root / name).exists()}
    backup = None
    if previous:
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:8]
        backup = root / "backups" / stamp
        for name, data in previous.items():
            destination = backup / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(data)
    with tempfile.TemporaryDirectory(prefix=".configure-stage-", dir=root) as temporary:
        staging = Path(temporary)
        for name, data in files.items():
            path = staging / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        changed = []
        try:
            for name in files:
                destination = root / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                os.replace(staging / name, destination)
                changed.append(name)
        except OSError:
            for name in reversed(changed):
                if name in previous:
                    (root / name).write_bytes(previous[name])
                else:
                    (root / name).unlink()
            raise
    return backup


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", nargs="?", choices=("server", "agent"))
    args = parser.parse_args(argv)
    try:
        if not confirm_overwrite(ROOT):
            print("Отменено; файлы не изменены.")
            return 0
        mode = args.mode or ask("Роль", "server", choice("server", "agent"))
        docker_preflight()
        config = settings(ROOT, mode)
        if (ROOT / "configuration.json").exists():
            previous = json.loads((ROOT / "configuration.json").read_text())
            if previous.get("mode") != mode or previous.get("project") != config["project"]:
                raise ValueError("Не меняйте роль/имя существующего проекта в этой папке: используйте отдельную копию папки")
        files = render(config)
        files.update(certificate_files(ROOT, mode))
        if mode == "server":
            files["users.yml"] = credentials(ROOT, config)
        backup = install_files(ROOT, files)
        if backup:
            print("Резервная копия: " + str(backup))
        print("Сохранён compose.yaml. Рабочие сервисы не запускались.")
        if mode == "server":
            print(f"Интерфейс после запуска: https://{bracket(config['address'])}:{config['https_port']}")
            print("Скопируйте certs/dozzle_cert.pem и certs/dozzle_key.pem на каждый агент по защищённому каналу.")
        else:
            print(f"На центральном сервере добавьте адрес этой машины с портом {config['agent_port']} в список агентов.")
        print("Проверка: docker compose -f compose.yaml config --quiet")
        print("Запуск: docker compose -f compose.yaml up -d")
        return 0
    except (ValueError, OSError, EOFError, KeyboardInterrupt) as exc:
        print("Настройка остановлена: " + (str(exc) or "прерван ввод"))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
