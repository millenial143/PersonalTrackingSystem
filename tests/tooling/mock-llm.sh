#!/usr/bin/env bash
set -euo pipefail
project_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
project_name="${PTS_MOCK_PROJECT:-${LTT_MOCK_PROJECT:-pts-mock-llm}}"
mock_dir="$project_root/tests/tooling/mock-llm"
compose=(docker compose --project-name "$project_name" --file "$project_root/tests/tooling/compose.mock-llm.yaml")
if [[ $# != 1 ]]; then
  echo "Usage: $0 {build|up|down|status|check|unit|local-check|live-check}" >&2
  exit 2
fi
case "$1" in
  build) exec "${compose[@]}" build ;;
  up) exec "${compose[@]}" up --no-build --pull never --detach --wait ;;
  down) exec "${compose[@]}" down ;;
  status) exec "${compose[@]}" ps ;;
  live-check) exec python3 "$mock_dir/smoke.py" --live ;;
  check) exec "${compose[@]}" run --rm --no-deps --pull never mock-llm python smoke.py --self-host ;;
  unit|local-check)
    python_bin="$project_root/.cache/mobile-tools/services-venv/bin/python"
    if [[ ! -x "$python_bin" ]]; then
      echo "Services venv missing. Run tests/tooling/prepare-services.sh install first (see specs/MOCK_LLM.md)." >&2
      exit 1
    fi
    if [[ "$1" == unit ]]; then
      exec "$python_bin" "$project_root/tests/python/run.py" --unittest mock_llm -p test_app.py -v
    fi
    exec "$python_bin" "$mock_dir/smoke.py" --self-host
    ;;
  *) echo "Unknown command: $1" >&2; exit 2 ;;
esac
