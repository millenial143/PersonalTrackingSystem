#!/usr/bin/env bash
set -euo pipefail

project_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
zensical="$project_root/.cache/docs-venv/bin/zensical"

if [[ ${1:-} == "-h" || ${1:-} == "--help" ]]; then
    printf '%s\n' "Использование: docs/docs.sh build | serve" \
        "  build   Строгая сборка в docs/.build-site" \
        "  serve   Локальный просмотр на http://127.0.0.1:8765" \
        "Подготовка окружения описана в specs/DOCUMENTATION.md."
    exit 0
fi
if [[ $# != 1 || ( $1 != build && $1 != serve ) ]]; then
    printf '%s\n' "Использование: docs/docs.sh build | serve. Подробности: docs/docs.sh --help." >&2
    exit 2
fi
if [[ ! -x "$zensical" ]]; then
    printf '%s\n' "Сначала создайте окружение документации по инструкции:" \
        "$project_root/specs/DOCUMENTATION.md" >&2
    exit 1
fi

cd -- "$project_root/docs"
case "$1" in
    build) exec "$zensical" build --config-file zensical.toml --strict ;;
    serve) exec "$zensical" serve --config-file zensical.toml --dev-addr 127.0.0.1:8765 ;;
esac
