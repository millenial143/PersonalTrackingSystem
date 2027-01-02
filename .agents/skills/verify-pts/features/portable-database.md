# Portable database

## Sub-features

Export a copy, open it, create a fresh database, and reopen the original.

## How to get to it (user POV)

Open **Настройки приложения**, then **Данные**. Use **Сохранить копию**, **Открыть базу**, or **Создать базу**.

## Driving it with the portable CLI harness

Run from the repository root:

```bash
set -e -o pipefail
proof=$(mktemp -d /tmp/pts-portable-proof.XXXXXX)
(cd apps/desktop && cargo build --locked --offline -p pts-service --bin pts)
"$PWD/target/debug/pts" --pts-cli --version
python3 tests/python/scripts/verify_portable.py --app "$PWD/target/debug/pts" --project-base /tmp \
  | tee "$proof/portable.json"
python3 - "$proof/portable.json" <<'PY'
import json
import sys
with open(sys.argv[1]) as report:
    proof = json.load(report)
assert proof["ok"]
assert {"export_open_preserves_task_and_marker", "create_empty_reopen_original"} <= set(proof["checks"])
PY
```

Stop if the build or version check fails. The harness connects a temporary project and creates a task. It verifies that the copy preserves the task and project marker, that the new database is empty, and that reopening the original restores the previous task. The JSON report remains after fixture cleanup.

## Gotchas

The CLI check uses the same service as the desktop. It does not open the native file chooser. If checking the chooser itself, drive it through the private window and capture its result separately.
