#!/usr/bin/env python3
"""Packaged CLI smoke: portable SQLite and AGENTS.md, using only temporary fixtures."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import uuid


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def run(app, project_base):
    require(app.is_absolute() and app.is_file(), "--app must be an existing absolute executable path")
    require(project_base.is_dir(), "--project-base must be an existing directory")
    with tempfile.TemporaryDirectory(prefix="pts-portable-data-", dir="/tmp") as data_tmp, \
            tempfile.TemporaryDirectory(prefix="portable-smoke-", dir=project_base) as project_tmp:
        data, fixtures = Path(data_tmp), Path(project_tmp).resolve()
        env = {**os.environ, "PTS_DATA_DIR": str(data)}
        command = [str(app), "--pts-cli"]

        def cli(action, *args, timeout=60):
            result = subprocess.run([*command, action, "--data-dir", str(data), *args],
                                    env=env, stdin=subprocess.DEVNULL, capture_output=True,
                                    text=True, timeout=timeout)
            require(result.returncode == 0, f"CLI {action} failed: {result.stderr.strip()[:500]}")
            return json.loads(result.stdout) if result.stdout.strip() else None

        context = None

        def request(method, **params):
            if context is not None and method != "database.get":
                params["expected_database"] = context
            return cli("request", "--method", method, "--params", json.dumps(params))

        def mutate(method, **params):
            return request(method, request_id=str(uuid.uuid4()), **params)

        def selected():
            nonlocal context
            info = request("database.get")
            require(info["available"], "Selected database is unavailable")
            context = info["context"]
            return info

        checks = []
        with (data / "smoke-service.log").open("w") as log:
            process = subprocess.Popen([*command, "service", "--data-dir", str(data)],
                                       env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
            try:
                deadline = time.monotonic() + 60
                while True:
                    require(process.poll() is None, "Fixture service exited before startup")
                    try:
                        status = cli("status", timeout=10)
                        require(status["data_dir"] == str(data), "Service data directory mismatch")
                        break
                    except (RuntimeError, subprocess.TimeoutExpired):
                        if time.monotonic() >= deadline:
                            raise RuntimeError("Fixture service startup timeout")
                        time.sleep(0.25)

                original = selected()
                project = fixtures / "project with spaces"
                project.mkdir()
                agents = project / "AGENTS.md"
                prefix = "# Existing project instructions\n\nPreserve this fixture verbatim.\n"
                agents.write_text(prefix)
                connected = mutate("projects.connect", path=str(project), name="Portable smoke")
                project_id = connected["project"]["id"]
                task = mutate("tasks.create", project_id=project_id, title="Portable fixture task",
                              description="Preserve description", planned_on="2027-01-02")["task"]
                marker = json.loads((project / ".pts-project.json").read_text())
                require(marker["project_id"] == project_id, "Project marker ID mismatch")
                require(not (project / ".tasks/tasks").exists(), "New tasks leaked into project folder")

                exported = fixtures / "portable copy.sqlite3"
                mutate("database.export", path=str(exported))
                require(selected()["context"] == original["context"], "Export switched the active database")
                mutate("database.open", path=str(exported))
                require(selected()["path"] == str(exported), "Exported database was not selected")
                require(request("tasks.get", project_id=project_id, task_id=task["id"])["task"] == task,
                        "Exported task differs from original")
                checks.append("export_open_preserves_task_and_marker")

                empty = fixtures / "new.sqlite3"
                mutate("database.create", path=str(empty))
                require(selected()["path"] == str(empty), "New database was not selected")
                require(not request("tasks.list")["tasks"], "New database contains old tasks")
                mutate("database.open", path=original["path"])
                require(selected()["context"] == original["context"], "Original database context was not restored")
                require(request("tasks.get", project_id=project_id, task_id=task["id"])["task"] == task,
                        "Original task was changed by database switching")
                checks.append("create_empty_reopen_original")

                def apply_status(state):
                    return mutate("instructions.apply", project_id=project_id,
                                  expected_file_etag=state["file_etag"],
                                  expected_template_etag=state["template_etag"])

                state = request("instructions.status", project_id=project_id)
                require(state["status"] == "missing", "Unmanaged existing file should allow append")
                require(apply_status(state)["status"] == "current", "First instructions append failed")
                first = agents.read_bytes()
                require(first.startswith(prefix.encode()), "Existing AGENTS prefix changed")
                require(apply_status(request("instructions.status", project_id=project_id))["status"] == "current",
                        "Repeated apply failed")
                require(agents.read_bytes() == first, "Repeated apply duplicated instructions")
                checks.append("agents_append_repeat_preserves_existing_content")

                settings = request("instructions.get")
                mutate("instructions.update", text="Global smoke instructions", expected_etag=settings["etag"])
                inherited = request("instructions.get", project_id=project_id)
                require(inherited["inherited"] and inherited["effective_text"] == "Global smoke instructions",
                        "Project did not inherit global template")
                state = request("instructions.status", project_id=project_id)
                require(state["status"] == "outdated", "Changed global template did not mark file outdated")
                apply_status(state)
                override = mutate("instructions.update", project_id=project_id, text="Project smoke override",
                                  expected_etag=inherited["etag"])
                require(not override["inherited"], "Project override was not saved")
                state = request("instructions.status", project_id=project_id)
                require(state["status"] == "outdated", "Override did not mark file outdated")
                require(apply_status(state)["status"] == "current", "Override apply failed")
                final = agents.read_text()
                require(final.startswith(prefix) and "Project smoke override" in final
                        and "Global smoke instructions" not in final,
                        "Override replacement changed prefix or retained old managed content")
                checks.append("global_inheritance_override_safe_update")
            finally:
                try:
                    if process.poll() is None:
                        cli("stop", timeout=30)
                        process.wait(timeout=15)
                finally:
                    if process.poll() is None:
                        process.terminate()  # Only the child this helper created.
                        process.wait(timeout=10)
        return {"ok": True, "mode": "packaged-cli-temp-fixtures", "checks": checks,
                "visual_acceptance": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__,
        epilog="Does not open a window or use user tasks. Supports APPIMAGE_EXTRACT_AND_RUN=1 when needed.")
    parser.add_argument("--app", required=True, type=Path, help="Absolute AppImage path")
    parser.add_argument("--project-base", type=Path, default=Path(__file__).resolve().parents[3] / ".local-stage2",
                        help="Existing directory for temporary project/database copies (default: .local-stage2)")
    args = parser.parse_args()
    try:
        print(json.dumps(run(args.app, args.project_base), ensure_ascii=False))
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Portable smoke failed: {error}\n")


if __name__ == "__main__":
    main()
