"""План установки PTS и первая настройка отдельного серверного комплекта."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import fcntl
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import stat
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
PROBE_TIMEOUT = 4
COMPOSE_TIMEOUT = 15
CONFIG_FILES = ("compose.yaml", ".env", "runtime.env", "Caddyfile")
OTHER_COMPOSE_FILES = (
    "compose.yml", "docker-compose.yml", "docker-compose.yaml",
    "compose.override.yml", "compose.override.yaml", "docker-compose.override.yml",
    "docker-compose.override.yaml",
)
GPU_GUIDE = (
    "Для одной GPU выберите shared в Whisper, LLM и sync. Обоим API задайте один GPU ID, "
    "общий локальный каталог состояния и одинаковый UID:GID. "
    "Первый конфигуратор предлагает создать состояние, второй использует его."
)
CA_PATH = "/data/caddy/pki/authorities/local/root.crt"


@dataclass(frozen=True)
class Service:
    folder: str
    title: str
    files: tuple[str, ...]
    ca_file: str
    gpu: bool = False
    extra_config: tuple[str, ...] = ()


SERVICES = {
    "sync": Service("sync-server", "Обмен на сервере sync", ("Cargo.toml",), "root-ca.crt",
                    extra_config=("processor.env", "asr-ca.pem", "llm-ca.pem")),
    "whisper": Service("whisper", "Распознавание на GPU-хосте", ("app.py", "requirements.txt"),
                       "whisper-ca.crt", gpu=True),
    "llm": Service("llm-server", "Обработка текста на GPU-хосте",
                   ("Dockerfile.ollama", "ollama_supervisor.py", "app.py", "requirements.lock"),
                   "llm-ca.crt", gpu=True),
}


class DeployError(Exception):
    pass


def service_path(service):
    return ROOT / "services" / service.folder


def shell_path(path):
    return shlex.quote(str(path))


def tell_desktop():
    if not (ROOT / "run.sh").is_file():
        print("Для desktop используйте полную копию репозитория со скриптами run.sh и build.sh.")
        return
    print("ПК с Linux")
    print(f"  Запустите готовую сборку: {shell_path(ROOT / 'run.sh')}")
    print(f"  Если её нет, подготовьте зависимости по README.md, затем выполните {shell_path(ROOT / 'build.sh')}.")
    print("  Для задач на одном ПК сервер не требуется.")


def tell_android():
    if not (ROOT / "scripts/mobile.sh").is_file():
        print("Для сборки Android используйте полную копию репозитория и apps/mobile/README.md.")
        return
    print("Android после первого обмена базы с ПК")
    print(f"  Android-инструменты: {shell_path(ROOT / 'scripts/prepare-android.sh')} check")
    print(f"  Сборка клиента: {shell_path(ROOT / 'scripts/mobile.sh')} build")
    print("  APK: artifacts/mobile/PersonalTrackingSystem-debug.apk. Подготовка SDK и установка описаны в apps/mobile/README.md.")
    print("  Подключите HTTPS-адрес sync с его публичным CA и отдельным ключом mobile, затем обновите проекты.")


def tell_start(role, service, directory):
    print(f"Следующие команды выполняет оператор в {shell_path(directory)}:")
    print("  Перед запуском проверьте локальный контекст: docker context show")
    print("  docker compose up -d --build")
    if role == "llm":
        print("  Модель готовится отдельно. Например, для phi4: docker compose exec ollama ollama pull phi4")
        print("  При подключённой папке готовых моделей используйте docker compose exec ollama ollama list.")
    print("  docker compose ps")
    print("  Для TLS internal экспортируйте только публичный CA:")
    print(f"  (set -C; docker compose exec -T caddy cat {CA_PATH} > {service.ca_file})")
    if role == "sync":
        print("  Сохраните отдельный ключ для каждого устройства в приватный файл:")
        print("  (set -C; umask 077; docker compose exec -T sync pts-sync-server key desktop desktop-pc > desktop-key.json)")
        print("  (set -C; umask 077; docker compose exec -T sync pts-sync-server key mobile android-phone > mobile-key.json)")
        print("  В desktop задайте HTTPS-адрес, ключ desktop и CA sync, затем проверьте подключение и сначала синхронизируйте базу.")
        print("  Whisper и LLM необязательны. Для обработки укажите их HTTPS-адреса, ключи и отдельные публичные CA в configure.py.")
    else:
        print("  Передайте на sync доступный HTTPS-адрес, ключ из приватного runtime.env и публичный CA этого сервиса.")
        if role == "llm":
            print("  Доступность API ещё не подтверждает, что модель готова к запросам.")
    print("  Если файл для экспорта уже существует, выберите новое имя.")
    print(f"  Подробности и обновление установки: {shell_path(directory / 'README.md')}.")


def tell_plan(role):
    command = shell_path(ROOT / "deploy.sh")
    if role == "desktop":
        tell_desktop()
    elif role == "android":
        tell_android()
    elif role in SERVICES:
        service = SERVICES[role]
        print(service.title)
        checkout = (ROOT / ".git").exists()
        if checkout:
            print("Для чистого комплекта с закоммиченными исходниками:")
            print(f"(set -C; git -C {shell_path(ROOT)} archive --format=tar HEAD -- deploy.sh scripts/manage_deploy.py services/{service.folder} > pts-{role}.tar)")
            print("Архив содержит только содержимое HEAD по этим путям. Если имя уже занято, выберите другое.")
            print("Проверьте состав до передачи и не переносите рабочие ключи и конфигурацию.")
            print("На целевой машине распакуйте архив в новую папку. Git там не требуется.")
            print(f"  ./deploy.sh doctor {role}")
            print(f"  ./deploy.sh configure {role}")
        else:
            print("Подготовьте целую папку комплекта на целевой машине, затем выполните:")
            print(f"  {command} doctor {role}")
            print(f"  {command} configure {role}")
        print("Для уже скопированного комплекта можно передать --dir с абсолютным путём к его папке.")
        if service.gpu:
            print("На GPU-хосте нужны драйвер NVIDIA и NVIDIA Container Toolkit.")
            print(GPU_GUIDE)
        directory = Path("services") / service.folder if checkout else service_path(service)
        tell_start(role, service, directory)
    elif not (ROOT / "run.sh").is_file():
        print("Подготовка серверного комплекта PTS")
        for name, service in SERVICES.items():
            if (service_path(service) / "configure.py").is_file():
                print(f"  {command} plan {name}   # {service.title}")
        print("Для desktop и сборки Android нужна полная копия репозитория.")
    else:
        print("Развёртывание Personal Tracking System")
        tell_desktop()
        print("По желанию добавьте голосовую обработку, затем сервер обмена и телефон:")
        print(f"  {command} plan whisper   # распознавание на GPU-хосте")
        print(f"  {command} plan llm       # обработка текста и подготовка модели")
        print(f"  {command} plan sync      # сервер обмена работает и без Whisper и LLM")
        print(f"  {command} plan android   # после первой синхронизации с ПК")
        print("После запуска sync сначала подключите desktop, затем Android.")
        print("Для просмотра журналов нескольких машин доступен отдельный services/dozzle/README.md.")


def regular_file(path):
    try:
        return stat.S_ISREG(path.lstat().st_mode)
    except FileNotFoundError:
        return False


def checked_directory(role, service, requested):
    if requested is not None and not requested.is_absolute():
        raise DeployError("--dir должен быть абсолютным путём к скопированному комплекту.")
    directory = requested or service_path(service)
    if directory.is_symlink():
        raise DeployError("Укажите фактическую папку комплекта, без символической ссылки.")
    directory = directory.resolve()
    for name in ("configure.py", "README.md", "Dockerfile", *service.files):
        if not regular_file(directory / name):
            raise DeployError(f"Комплект {role} не найден или неполон в {shell_path(directory)}. Нужен обычный файл {name}.")
    return directory


@dataclass(frozen=True)
class Probe:
    output: str = ""
    error: str | None = None


def probe(command, directory, env, *, quiet=False, timeout=PROBE_TIMEOUT):
    try:
        result = subprocess.run(
            command, cwd=directory, env=env, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL if quiet else subprocess.PIPE, stderr=subprocess.DEVNULL,
            encoding="utf-8", errors="replace", timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        return Probe(error="истекло время проверки")
    except OSError:
        return Probe(error="команда недоступна")
    if result.returncode:
        return Probe(error="команда завершилась с ошибкой")
    return Probe(output=(result.stdout or "").strip())


def report(state, subject, detail):
    print(f"[{state}] {subject} — {detail}", flush=True)


def local_docker(directory, env):
    docker = shutil.which("docker")
    if not docker:
        report("FAIL", "Docker", "установите Docker CLI и Compose по инструкции для своей ОС.")
        return None
    endpoint = env.get("DOCKER_HOST", "") if not env.get("DOCKER_CONTEXT") else ""
    if not endpoint:
        context = [docker, "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"]
        endpoint = probe(context, directory, env).output
    if not re.fullmatch(r"unix:///[^\r\n]+", endpoint):
        report("FAIL", "Контекст Docker", "локальный Unix-сокет не подтверждён. Выберите локальный контекст на целевой машине.")
        return None

    env.pop("DOCKER_CONTEXT", None)
    env["DOCKER_HOST"] = endpoint
    version = probe([docker, "compose", "version", "--short"], directory, env)
    match = re.fullmatch(r"v?(\d{1,4})\.(\d{1,4})(?:\.\d+)?(?:[-+][\w.+-]+)?", version.output)
    if not match or tuple(map(int, match.groups())) < (2, 30):
        report("FAIL", "Compose", f"{version.error or 'подходящая версия не подтверждена'}. Установите Compose 2.30 или новее.")
        return None
    report("OK", "Compose", f"{match[1]}.{match[2]} соответствует минимуму 2.30.")

    daemon = probe([docker, "info", "--format", "{{json .Runtimes}}"], directory, env)
    if daemon.error:
        report("FAIL", "Локальный daemon Docker", f"{daemon.error}. Проверьте запуск Docker и доступ к локальному сокету.")
        return None
    report("OK", "Локальный daemon Docker", "доступ подтверждён.")
    return docker, daemon.output


def report_gpu(directory, env, runtime_output):
    smi = shutil.which("nvidia-smi")
    driver = probe([smi, "-L"], directory, env, quiet=True) if smi else Probe(error="nvidia-smi недоступен")
    if driver.error:
        report("UNKNOWN", "Драйвер NVIDIA", f"{driver.error}. Проверьте драйвер на GPU-хосте.")
    else:
        report("OK", "Драйвер NVIDIA", "nvidia-smi ответил на хосте.")
    try:
        runtimes = json.loads(runtime_output)
    except ValueError:
        runtimes = {}
    if isinstance(runtimes, dict) and "nvidia" in runtimes:
        report("OK", "NVIDIA Container Toolkit", "daemon объявляет runtime nvidia.")
    else:
        report("UNKNOWN", "NVIDIA Container Toolkit", "runtime nvidia не объявлен. Проверьте настройку Toolkit или CDI.")
    report("UNKNOWN", "GPU в контейнере", "доступ GPU и готовность модели проверяются после запуска по README.md.")


def preflight(service, directory, env):
    report("OK", "Python", f"{sys.version_info.major}.{sys.version_info.minor}.")
    report("OK", "Комплект", shell_path(directory))
    tools = local_docker(directory, env)
    if tools is None:
        return None
    docker, runtime_output = tools
    if service.gpu:
        report_gpu(directory, env, runtime_output)
    return docker


def require_fresh(service, directory):
    existing = [name for name in (*CONFIG_FILES, *OTHER_COMPOSE_FILES, *service.extra_config)
                if os.path.lexists(directory / name)]
    if not existing:
        return
    generator = shell_path(directory / "configure.py")
    readme = shell_path(directory / "README.md")
    raise DeployError(f"Папка уже настроена или содержит части конфигурации: {', '.join(existing)}. "
                      f"Для осознанного обновления используйте {readme} и команду python3 {generator}.")


def configure(role, service, directory, env):
    require_fresh(service, directory)
    if not all(stream.isatty() for stream in (sys.stdin, sys.stdout, sys.stderr)):
        raise DeployError("Для первой настройки нужен интерактивный терминал со скрытым вводом ключей.")

    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise DeployError("Для этой папки уже выполняется настройка.") from None
        docker = preflight(service, directory, env)
        if docker is None:
            return 1
        require_fresh(service, directory)
        print("Открываем штатный конфигуратор. Дождитесь отдельной проверки Compose перед запуском.", flush=True)
        result = subprocess.run([sys.executable, str(directory / "configure.py")], cwd=directory, umask=0o077)
        if result.returncode:
            print("Настройка не завершена. Проверьте результат конфигуратора и README.md.", file=sys.stderr)
            return result.returncode if result.returncode > 0 else 128 - result.returncode
        missing = [name for name in CONFIG_FILES if not regular_file(directory / name)]
        if missing:
            raise DeployError(f"Настройка не завершена: отсутствуют или небезопасны файлы {', '.join(missing)}. "
                              "Откройте README.md, чтобы проверить получившиеся файлы.")
        if any(os.path.lexists(directory / name) and not regular_file(directory / name)
               for name in service.extra_config):
            raise DeployError("Дополнительная конфигурация содержит файл неподходящего типа. Проверьте её по README.md.")
        validated = probe([docker, "compose", "--project-directory", str(directory), "--env-file", ".env",
                           "-f", "compose.yaml", "config", "--quiet"], directory, env, quiet=True, timeout=COMPOSE_TIMEOUT)
        if validated.error:
            raise DeployError(f"Проверка Compose не пройдена: {validated.error}. "
                              "Созданные файлы сохранены. Проверьте их по README.md перед запуском.")
        print("Конфигурация проверена через docker compose config --quiet.")
        tell_start(role, service, directory)
        return 0
    finally:
        os.close(fd)


def main():
    if sys.version_info < (3, 10):
        print("Нужен Python 3.10 или новее.", file=sys.stderr)
        return 1
    parser = argparse.ArgumentParser(prog="deploy.sh", description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest="action")
    plan = commands.add_parser("plan", help="показать команды и порядок установки")
    plan.add_argument("role", nargs="?", choices=("desktop", *SERVICES, "android"))
    for action, description in (("doctor", "проверить комплект и локальное окружение"),
                                ("configure", "запустить первую настройку комплекта")):
        command = commands.add_parser(action, help=description, allow_abbrev=False)
        command.add_argument("role", choices=SERVICES)
        command.add_argument("--dir", type=Path, metavar="ABS", help="абсолютный путь к локальному комплекту")
    args = parser.parse_args()
    if args.action in (None, "plan"):
        tell_plan(getattr(args, "role", None))
        return 0
    service = SERVICES[args.role]
    try:
        directory = checked_directory(args.role, service, args.dir)
        env = {key: value for key, value in os.environ.items() if not key.startswith("COMPOSE_")}
        if args.action == "doctor":
            return 0 if preflight(service, directory, env) else 1
        return configure(args.role, service, directory, env)
    except DeployError as error:
        print(f"[FAIL] {error}", file=sys.stderr)
    except (OSError, RuntimeError):
        print("[FAIL] Не удалось открыть выбранный комплект или запустить локальную проверку.", file=sys.stderr)
    except KeyboardInterrupt:
        print("\nНастройка прервана. Проверьте комплект перед новой попыткой.", file=sys.stderr)
        return 130
    return 1


if __name__ == "__main__":
    sys.exit(main())
