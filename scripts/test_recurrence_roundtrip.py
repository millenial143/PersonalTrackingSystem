#!/usr/bin/env python3
"""Exercise recurring tasks through isolated desktop storage and the loopback sync server."""

import argparse
from contextlib import contextmanager
from datetime import date, datetime, timedelta
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from uuid import uuid4


START = "2024-02-29"
RULE = "pts.recurrence"
RUN = "pts.recurrence_occurrence"


def command(args, root, env):
    return subprocess.run(
        args, cwd=root, env=env, stdin=subprocess.DEVNULL, capture_output=True,
        text=True, timeout=60,
    )


def payload(result, operation):
    if result.returncode:
        raise RuntimeError(f"{operation} failed ({result.returncode}): {result.stderr[-2000:]}")
    return json.loads(result.stdout)


@contextmanager
def running(args, root, env, log_path, stop=None):
    with log_path.open("w") as log:
        process = subprocess.Popen(
            args, cwd=root, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
            start_new_session=True,
        )
        try:
            yield process
        finally:
            try:
                if process.poll() is None and stop is not None:
                    stop()
                    process.wait(timeout=10)
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGTERM)
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait(timeout=5)


def ready(process, probe, log_path):
    deadline = time.monotonic() + 60
    while process.poll() is None and time.monotonic() < deadline:
        if probe():
            return
        time.sleep(0.1)
    raise RuntimeError(f"{log_path.name} did not become ready: {log_path.read_text()[-2000:]}")


class Server:
    def __init__(self, path, root, env):
        self.path = path
        self.root = root
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        self.origin = f"http://127.0.0.1:{port}"
        self.env = {**env, "PTS_SERVER_DATA": str(root / "server"), "PTS_SERVER_BIND": f"127.0.0.1:{port}"}
        self.log = root / "server.log"
        self.server_id = self.cli("init")["server_id"]
        self.http = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def cli(self, *args):
        return payload(command([self.path, *args], self.root, self.env), args[0])

    def issue_key(self, name):
        key = self.cli("key", "desktop", name)["key"]
        path = self.root / f"{name}.key"
        with os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as stream:
            stream.write(key)
        return path

    def get(self, path, key_file):
        request = urllib.request.Request(
            self.origin + path, headers={"Authorization": f"Bearer {key_file.read_text()}"},
        )
        with self.http.open(request, timeout=3) as response:
            return json.load(response)

    @contextmanager
    def online(self, key_file):
        def probe():
            try:
                return self.get("/v1/info", key_file)["server_id"] == self.server_id
            except (urllib.error.URLError, TimeoutError):
                return False

        with running([self.path, "serve"], self.root, self.env, self.log) as process:
            ready(process, probe, self.log)
            yield


class Desktop:
    def __init__(self, app, client, server, name, env):
        self.root = server.root
        self.data = self.root / name
        self.data.mkdir(mode=0o700)
        self.app = app
        self.client = client
        self.env = {**env, "PTS_DATA_DIR": str(self.data), "APPIMAGE_EXTRACT_AND_RUN": "1"}
        self.key = server.issue_key(name)
        self.origin = server.origin
        self.params_path = self.root / f"{name}-request.json"
        self.log = self.root / f"{name}-service.log"

    def app_args(self, action, *args):
        return [self.app, "--pts-cli", action, "--data-dir", self.data, *args]

    @contextmanager
    def service(self):
        def probe():
            result = command(self.app_args("status"), self.root, self.env)
            if result.returncode:
                return False
            assert payload(result, "status")["data_dir"] == str(self.data)
            return True

        def stop():
            command(self.app_args("stop"), self.root, self.env)

        with running(self.app_args("service"), self.root, self.env, self.log, stop) as process:
            ready(process, probe, self.log)
            yield

    def request(self, method, **params):
        args = self.app_args("request", "--method", method, "--params", json.dumps(params))
        return payload(command(args, self.root, self.env), method)

    def sync(self, method="database", **params):
        self.params_path.write_text(json.dumps(params))
        args = [self.client, "--data-dir", self.data, "--method", method, "--params-file", self.params_path]
        if method == "save":
            args += ["--key-file", self.key]
        return payload(command(args, self.root, self.env), method)

    def configure(self):
        self.sync("save", origin=self.origin, allow_loopback_http=True)

    def restore(self):
        self.configure()
        path = str(self.root / f"{self.data.name}-restored.sqlite3")
        restored = self.sync("restore", path=path)
        assert restored["path"] == path
        opened = self.sync("storage.database.open", path=path, request_id=str(uuid4()))
        assert opened["database_id"] == restored["database_id"]

    def create_series(self, project, title):
        view = self.request(
            "tasks.create", request_id=str(uuid4()), project_id=project, title=title,
            extensions={RULE: {"kind": "interval", "every_days": 1, "start_on": START, "timezone": "Etc/UTC"}},
        )
        assert view["task"]["planned_on"] == START
        return view["task"]["id"]

    def update(self, project, series, **patch):
        view = self.request("tasks.get", project_id=project, task_id=series)
        self.request(
            "tasks.update", request_id=str(uuid4()), project_id=project, task_id=series,
            expected_etag=view["etag"], patch=patch,
        )

    def tasks(self, project):
        result = self.request("tasks.list", project_id=project, include_done=True, limit=100)
        assert not result.get("next_cursor")
        return [row["task"] for row in result["tasks"]]


def master(tasks, series):
    matches = [task for task in tasks if task["id"] == series]
    assert len(matches) == 1, (f"expected one series {series}", tasks)
    return matches[0]


def history(tasks, series):
    return [task for task in tasks if task["extensions"].get(RUN, {}).get("series_id") == series]


def assert_completed(tasks, series, outcome):
    runs = history(tasks, series)
    assert len(runs) == 1, (series, runs)
    run = runs[0]
    assert run["status"] == "done" and run["outcome"] == outcome, run
    assert run["extensions"][RUN]["scheduled_on"] == START, run
    next_day = datetime.fromisoformat(run["completed_at"]).date() + timedelta(days=1)
    current = master(tasks, series)
    assert current["status"] == "todo" and date.fromisoformat(current["planned_on"]) == next_day, current
    return run


def assert_pending(tasks, series, title):
    current = master(tasks, series)
    assert current["title"] == title and current["planned_on"] == START, current
    assert not history(tasks, series), series


def snapshot(server, client):
    value = server.get("/v1/snapshot", client.key)
    assert value["capabilities"]["recurrence_fence_v1"] is True
    return [row["value"] for row in value["records"] if row["kind"] == "task" and not row["deleted"]]


def resolve(client, project, series, choice, local_run, remote_title, remote_run=None):
    state = client.sync("conflicts")
    family_id = f"{project}/{series}"
    matches = [row for row in state["records"] if row["id"] == family_id]
    assert len(matches) == 1 and matches[0]["kind"] == "recurrence", state["records"]
    group = matches[0]
    master_key = f"task:{family_id}"
    assert group["remote"]["value"][master_key]["title"] == remote_title, group
    assert history(group["local"].values(), series) == [local_run], group
    assert history(group["remote"]["value"].values(), series) == ([] if remote_run is None else [remote_run]), group
    result = client.sync("resolve", kind="recurrence", id=family_id, local_hash=group["local_hash"], choice=choice)
    assert result["resolved"] is True, result


def assert_archived(client, project, series, choice, local_run, remote_title):
    state = client.sync("conflicts")
    family_id = f"{project}/{series}"
    assert not state["records"], state["records"]
    entries = [row for row in state["archive"] if row["id"] == family_id and row.get("resolution") == choice]
    assert entries, state["archive"]
    entry = entries[0]
    assert entry["archive_id"] and history(entry["local"].values(), series) == [local_run], entry
    assert entry["remote"]["value"][f"task:{family_id}"]["title"] == remote_title, entry


def verify(args, root):
    env = {name: value for name, value in os.environ.items()
           if not name.startswith(("PTS_", "LTT_")) and name.lower() not in {"http_proxy", "https_proxy", "all_proxy"}}
    server = Server(args.server, root, env)
    a, b, fresh = (Desktop(args.app, args.sync_client, server, name, env) for name in ("a", "b", "fresh"))
    with a.service():
        project = a.request("projects.list")["personal_project_id"]
        keep = a.create_series(project, "Keep local completion")
        discard = a.create_series(project, "Keep server rename")
        concurrent = a.create_series(project, "Concurrent completion")

    with server.online(a.key):
        a.configure()
        a.sync()
        b.restore()
        assert_pending(snapshot(server, b), keep, "Keep local completion")
    with a.service():
        for series, outcome in [(keep, "A local result"), (discard, "A archived result"), (concurrent, "A competing result")]:
            a.update(project, series, status="done", outcome=outcome)
        local_tasks = a.tasks(project)
        keep_run = assert_completed(local_tasks, keep, "A local result")
        discard_run = assert_completed(local_tasks, discard, "A archived result")
        losing_run = assert_completed(local_tasks, concurrent, "A competing result")
    with b.service():
        b.update(project, keep, title="B rename for local choice")
        b.update(project, discard, title="B rename for server choice")
        b.update(project, concurrent, status="done", outcome="B published result")
        winning_run = assert_completed(b.tasks(project), concurrent, "B published result")
        assert winning_run["id"] != losing_run["id"]

    with server.online(a.key):
        b.sync()
        a.sync()
        actual = snapshot(server, b)
        assert_pending(actual, keep, "B rename for local choice")
        assert_pending(actual, discard, "B rename for server choice")
        assert assert_completed(actual, concurrent, "B published result") == winning_run
        resolve(a, project, keep, "local", keep_run, "B rename for local choice")
        resolve(a, project, discard, "server", discard_run, "B rename for server choice")
        resolve(a, project, concurrent, "local", losing_run, "Concurrent completion", winning_run)
        a.sync()
        a.sync()
        b.sync()

    with server.online(fresh.key):
        fresh.restore()
        fresh.sync()
        assert_archived(a, project, keep, "local", keep_run, "B rename for local choice")
        assert_archived(a, project, discard, "server", discard_run, "B rename for server choice")
        assert_archived(a, project, concurrent, "local", losing_run, "Concurrent completion")

    for desktop in (a, b, fresh):
        with desktop.service():
            tasks = desktop.tasks(project)
        assert master(tasks, keep)["title"] == "Keep local completion"
        assert assert_completed(tasks, keep, "A local result") == keep_run
        assert_pending(tasks, discard, "B rename for server choice")
        assert assert_completed(tasks, concurrent, "B published result") == winning_run

    print("PASS: grouped conflicts, both choices, archived alternatives, one concurrent run, fresh restore and restart")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path, help="AppImage or pts CLI")
    parser.add_argument("--sync-client", required=True, type=Path, help="pts-service sync_client example")
    parser.add_argument("--server", required=True, type=Path, help="pts-sync-server binary")
    args = parser.parse_args()
    for key, path in vars(args).items():
        path = path.resolve()
        if not path.is_file() or not os.access(path, os.X_OK):
            parser.error(f"{key} is not an executable file: {path}")
        setattr(args, key, path)
    with tempfile.TemporaryDirectory(prefix="pts-recurrence-sync-", dir="/tmp") as work:
        verify(args, Path(work))


if __name__ == "__main__":
    main()
