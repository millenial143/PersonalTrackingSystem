#!/usr/bin/env bash
set -euo pipefail

project_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
site_dir="$project_root/site"

if [[ ${1:-} == "-h" || ${1:-} == "--help" ]]; then
    printf '%s\n' "Использование: docs/docs.sh build | serve" \
        "  build   Сборка сайта с документацией в site/dist" \
        "  serve   Локальный просмотр на http://127.0.0.1:8765/#/docs" \
        "Подготовка окружения описана в specs/DOCUMENTATION.md."
    exit 0
fi
if [[ $# != 1 || ( $1 != build && $1 != serve ) ]]; then
    printf '%s\n' "Использование: docs/docs.sh build | serve. Подробности: docs/docs.sh --help." >&2
    exit 2
fi
if ! command -v npm >/dev/null || [[ ! -x "$site_dir/node_modules/.bin/vite" ]]; then
    printf '%s\n' "Установите зависимости в site по инструкции:" \
        "$project_root/specs/DOCUMENTATION.md" >&2
    exit 1
fi

cd -- "$site_dir"
case "$1" in
    build) exec npm run build ;;
    serve) exec npm run dev -- --host 127.0.0.1 --port 8765 --strictPort ;;
esac
