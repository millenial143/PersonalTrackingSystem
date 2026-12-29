#!/usr/bin/env python3
"""Read-only evidence for retiring pre-migration Docker backups."""
import argparse
import collections
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys

PAIRS = [(Path('/var/lib') / (n + '.pts-before-migration'), Path('/var/lib') / n) for n in ('docker', 'containerd')]
IMAGE = '/home/treadonme/HDD/Docker/pts-docker.ext4'


def command(*args):
    p = subprocess.run(args, text=True, capture_output=True, timeout=60)
    if p.returncode:
        raise RuntimeError(f'Команда {args[0]} завершилась с кодом {p.returncode}')
    return p.stdout


def digest(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as f:
        before = os.fstat(f.fileno())
        if not stat.S_ISREG(before.st_mode):
            raise RuntimeError(f'Не обычный файл: {path}')
        h = hashlib.sha256()
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            h.update(chunk)
        after = os.fstat(f.fileno())
        if (before.st_size, before.st_mtime_ns, before.st_ctime_ns) != (after.st_size, after.st_mtime_ns, after.st_ctime_ns):
            raise RuntimeError(f'Файл изменился во время чтения: {path}')
        return h.digest()


def compare(old, new, mounts=()):
    counts = collections.Counter()
    samples = []
    def issue(kind, path):
        counts[kind] += 1
        if len(samples) < 30:
            samples.append((kind, str(path)))
    def visit(a, b):
        if (a != old or b != new) and (str(a) in mounts or str(b) in mounts):
            issue('вложенное монтирование, пропущено', a)
            return
        sa = a.lstat()
        try:
            sb = b.lstat()
        except FileNotFoundError:
            issue('нет на HDD', a)
            return
        if stat.S_IFMT(sa.st_mode) != stat.S_IFMT(sb.st_mode):
            issue('разный тип', a)
        elif stat.S_ISLNK(sa.st_mode):
            if os.readlink(a) != os.readlink(b):
                issue('разная ссылка', a)
        elif stat.S_ISDIR(sa.st_mode):
            for name in sorted(os.listdir(a)):
                visit(a / name, b / name)
        elif stat.S_ISREG(sa.st_mode):
            counts['проверено файлов'] += 1
            if sa.st_size != sb.st_size or digest(a) != digest(b):
                issue('разное содержимое', a)
            if counts['проверено файлов'] % 10000 == 0:
                print(f"Проверено {counts['проверено файлов']} файлов…", file=sys.stderr, flush=True)
        else:
            issue('специальный файл, не проверен', a)
    visit(old, new)
    return counts, samples


def under(path, root):
    return path == str(root) or path.startswith(str(root) + '/')


def main():
    argparse.ArgumentParser(description='Проверка Docker после переноса. Только чтение, без удаления и остановки служб.').parse_args()
    if os.geteuid() != 0:
        print('Запустите через sudo python3 scripts/check_docker_storage.py', file=sys.stderr)
        return 2
    try:
        print('Только чтение. SHA-256 всех старых файлов может занять продолжительное время.', flush=True)
        mount_data = json.loads(command('findmnt', '--json', '--list', '-o', 'TARGET,SOURCE'))['filesystems']
        mounts = {m['target']: m['source'] for m in mount_data}
        docker = ('docker', '-H', 'unix:///var/run/docker.sock')
        root = command(*docker, 'info', '--format', '{{.DockerRootDir}}').strip()
        if root != '/var/lib/docker':
            raise RuntimeError(f'Неожиданный DockerRootDir: {root}')
        for old, new in PAIRS:
            if old.is_symlink() or new.is_symlink() or not old.is_dir() or not new.is_dir():
                raise RuntimeError(f'Ожидались обычные каталоги: {old}, {new}')
            source = mounts.get(str(new), '')
            device = source.split('[')[0]
            if not device.startswith('/dev/loop') or not source.endswith(f'[/{new.name}]'):
                raise RuntimeError(f'{new} не смонтирован с loop-образа: {source}')
            backing = Path('/sys/class/block') / Path(device).name / 'loop/backing_file'
            if '/' + backing.read_text().strip().lstrip('/') != IMAGE:
                raise RuntimeError(f'Неожиданный образ для {new}')
            if str(old) in mounts or old.stat().st_dev == new.stat().st_dev:
                raise RuntimeError(f'Старый каталог не отделён от рабочего хранилища: {old}')
            print(f'Рабочее хранилище: {new} ← {IMAGE}')
        for service in ('docker', 'containerd'):
            deps = command('systemctl', 'show', service, '-p', 'Requires', '-p', 'After')
            for line in deps.splitlines():
                if any(unit not in line.split('=', 1)[-1].split() for unit in ('var-lib-docker.mount', 'var-lib-containerd.mount')):
                    raise RuntimeError(f'Нет зависимостей монтирования {service}: {line}')
        ids = command(*docker, 'ps', '-aq').split()
        volumes = command(*docker, 'volume', 'ls', '-q').split()
        containers = json.loads(command(*docker, 'inspect', *ids)) if ids else []
        vs = json.loads(command(*docker, 'volume', 'inspect', *volumes)) if volumes else []
        sources = [m['Source'] for c in containers for m in c.get('Mounts', [])]
        sources += [v['Mountpoint'] for v in vs]
        for source in sources:
            if any(under(source, old) or under(os.path.realpath(source), old) for old, _ in PAIRS):
                raise RuntimeError(f'Контейнер/том использует старые данные: {source}')
        print(f'Проверены подключения: {len(containers)} контейнеров, {len(vs)} томов.')
        for old, new in PAIRS:
            print(f'Сравнение {old} → {new}', flush=True)
            if new.name == 'docker':
                old_volumes, new_volumes = old / 'volumes', new / 'volumes'
                if old_volumes.is_symlink() or new_volumes.is_symlink():
                    raise RuntimeError('Каталог volumes оказался символической ссылкой')
                for name in sorted(os.listdir(old_volumes)):
                    if stat.S_ISDIR((old_volumes / name).lstat().st_mode) and not os.path.lexists(new_volumes / name):
                        print(f'ОТСУТСТВУЕТ СТАРЫЙ ТОМ: {name}')
            counts, samples = compare(old, new, mounts)
            print(json.dumps(dict(counts), ensure_ascii=False))
            for kind, path in samples:
                print(f'  {kind}: {path}')
        print('ИТОГ: требуется разбор отчёта. Рабочие данные могут меняться; различия не доказывают потерю при переносе.')
        print('Это не разрешение на удаление: не проверены открытые файлы всех процессов, ACL/xattr и согласованность БД. Ничего не удалено.')
        return 1
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as e:
        print(f'ПРОВЕРКА НЕ ЗАВЕРШЕНА: {e}. Удаление не подтверждено.', file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
