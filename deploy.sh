#!/usr/bin/env bash
set -euo pipefail
case "${BASH_SOURCE[0]}" in
    */*) project_root="${BASH_SOURCE[0]%/*}" ;;
    *) project_root=. ;;
esac
exec python3 "$project_root/scripts/manage_deploy.py" "$@"
