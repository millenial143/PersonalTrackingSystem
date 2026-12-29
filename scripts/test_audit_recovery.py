#!/usr/bin/env python3
"""Verify diary path conflicts and task graph recovery with disposable processes."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import sys
import tempfile
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request
from uuid import uuid4

sys.dont_write_bytecode = True
from test_recurrence_roundtrip import Desktop, Server


def isolated_environment(root):
    env = {"PATH": os.defpath, "LANG": "C.UTF-8"}
    for name in ("HOME", "TMPDIR", "XDG_DATA_HOME", "XDG_CONFIG_HOME",
                 "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
        directory = root / name.lower()
        directory.mkdir(mode=0o700)
        env[name] = str(directory)
    return env


def asset_request(server, key, method, route, data=None):
    request = Request(
        server.origin + route, method=method, data=data,
        headers={"Authorization": f"Bearer {key.read_text()}"},
    )
    try:
        with server.http.open(request, timeout=3) as response:
            return response.status, response.read()
    except HTTPError as error:
        with error:
            return error.code, error.read()


def asset_upload_route(route, path):
    return f"{route}?{urlencode({'path': path, 'request_id': str(uuid4()), 'base_revision': 0})}"


def verify_diary(args, root, env):
    server = Server(args.server, root, env)
    key = server.issue_key("diary")
    listing = "/v1/diary/assets"
    child, parent = str(uuid4()), str(uuid4())
    child_route, parent_route = f"{listing}/{child}", f"{listing}/{parent}"
    child_path = "sample/note.md"
    content = b"# Original diary note\n"
    parent_upload = asset_upload_route(parent_route, "sample")
    with server.online(key):
        status, body = asset_request(
            server, key, "PUT", asset_upload_route(child_route, child_path), content,
        )
        assert status == 200, f"child upload returned HTTP {status}"
        original = json.loads(body)["file"]
        assert original["id"] == child and original["path"] == child_path and not original["deleted"]
        before = server.get(listing, key)["files"]
        assert original in before, "uploaded child is missing from listing"

        for _ in range(2):
            status, body = asset_request(server, key, "PUT", parent_upload, b"incompatible parent")
            response = json.loads(body)
            code = response.get("error", {}).get("code")
            assert (status, code) == (409, "PATH_CONFLICT"), (
                f"parent upload returned HTTP {status} {code}, expected HTTP 409 PATH_CONFLICT"
            )
            assert response["current"] == original, "conflict did not identify the blocking child"
        assert server.get(listing, key)["files"] == before, "listing changed after rejected upload"
        assert asset_request(server, key, "GET", parent_route)[0] == 404, "rejected parent is readable"

        uri = (root / "server" / "sync.sqlite3").as_uri() + "?mode=ro"
        with closing(sqlite3.connect(uri, uri=True)) as db:
            for table in ("diary_assets", "diary_asset_versions", "diary_asset_projection"):
                assert db.execute(f"SELECT count(*) FROM {table} WHERE id=?", (parent,)).fetchone() == (0,), (
                    f"rejected parent was committed to {table}"
                )
        assert asset_request(server, key, "GET", child_route) == (200, content), "original blob changed"

    with server.online(key):
        assert server.get(listing, key)["files"] == before, "listing changed after server restart"
        assert asset_request(server, key, "GET", child_route) == (200, content), (
            "original blob changed after server restart"
        )
    print("PASS diary: prefix conflict preserves metadata, blob, listing and server restart")


def task_state(tasks):
    return {task["id"]: (task["title"], task["parent_task_id"]) for task in tasks}


def server_tasks(snapshot):
    return task_state(
        row["value"] for row in snapshot["records"]
        if row["kind"] == "task" and not row["deleted"]
    )


def pending_count(desktop):
    uri = (desktop.data / "tasks.sqlite3").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        return db.execute("SELECT count(*) FROM sync_pending").fetchone()[0]


def choose(desktop, row, choice):
    result = desktop.sync(
        "resolve", kind=row["kind"], id=row["id"], local_hash=row["local_hash"], choice=choice,
    )
    assert result["resolved"] is True, f"could not select {choice} version of {row['id']}"


def verify_graph(args, root, env):
    server = Server(args.server, root, env)
    a, b, fresh = (Desktop(args.app, args.sync_client, server, name, env) for name in ("a", "b", "fresh"))
    with a.service():
        project = a.request("projects.list")["personal_project_id"]
        x, y, anchor = (
            a.request("tasks.create", request_id=str(uuid4()), project_id=project, title=title)["task"]["id"]
            for title in ("X", "Y", "Anchor")
        )
    with server.online(a.key):
        a.configure()
        assert a.sync()["conflicts"] == 0
        b.restore()

    with a.service():
        a.update(project, x, title="A edited X", parent_task_id=y)
    with b.service():
        b.update(project, y, parent_task_id=x)

    x_id, y_id = f"{project}/{x}", f"{project}/{y}"
    b_state = {x: ("X", None), y: ("Y", x), anchor: ("Anchor", None)}
    with server.online(a.key):
        assert b.sync()["conflicts"] == 0, "valid B edit was rejected"
        accepted = server.get("/v1/snapshot", b.key)
        assert server_tasks(accepted) == b_state, "B edit is missing from the server"
        result = a.sync()
        assert result["conflicts"] > 0, "cyclic proposal did not acknowledge a conflict"
        assert pending_count(a) == 0, "acknowledged proposal remains pending"
        rejected = server.get("/v1/snapshot", a.key)
        assert (rejected["revision"], rejected["records"]) == (accepted["revision"], accepted["records"]), (
            "cyclic proposal changed the server snapshot"
        )
        conflicts = {row["id"]: row for row in a.sync("conflicts")["records"] if row["kind"] == "task"}
        assert x_id in conflicts, "rejected A edit is missing from the conflict list"
        draft = conflicts[x_id]["local"]
        assert (draft["title"], draft["parent_task_id"]) == ("A edited X", y), "A draft was lost"
        assert conflicts[x_id]["remote"]["value"]["parent_task_id"] is None

    with a.service():
        a.update(project, x, parent_task_id=anchor)
        assert task_state(a.tasks(project))[x] == ("A edited X", anchor), "owner edit lost the local title"

    expected = {**b_state, x: ("A edited X", anchor)}
    with server.online(a.key):
        conflicts = {row["id"]: row for row in a.sync("conflicts")["records"] if row["kind"] == "task"}
        corrected = conflicts[x_id]
        assert (corrected["local"]["title"], corrected["local"]["parent_task_id"]) == expected[x]
        assert corrected["local_hash"], "owner edit has no fresh selection token"
        choose(a, corrected, "local")
        conflicts = {row["id"]: row for row in a.sync("conflicts")["records"] if row["kind"] == "task"}
        if y_id in conflicts:
            assert conflicts[y_id]["remote"]["value"]["parent_task_id"] == x
            choose(a, conflicts[y_id], "server")
        assert a.sync()["conflicts"] == 0, "A repair did not converge"
        assert pending_count(a) == 0, "successful repair remains pending"
        assert b.sync()["conflicts"] == 0, "B failed to receive the repair"
        assert server_tasks(server.get("/v1/snapshot", a.key)) == expected, "repaired server graph differs"

    with server.online(fresh.key):
        fresh.restore()
        assert fresh.sync()["conflicts"] == 0
        assert not a.sync("conflicts")["records"], "A conflicts survived recovery"
        assert server_tasks(server.get("/v1/snapshot", fresh.key)) == expected, "server restart lost the repair"
    for desktop in (a, b, fresh):
        with desktop.service():
            assert task_state(desktop.tasks(project)) == expected, f"{desktop.data.name} graph differs after restart"
    print("PASS graph: cyclic proposal acknowledged, draft repaired by owner and restored after restart")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path, help="AppImage or pts CLI")
    parser.add_argument("--sync-client", required=True, type=Path, help="pts-service sync_client example")
    parser.add_argument("--server", required=True, type=Path, help="pts-sync-server binary")
    parser.add_argument("--case", choices=("diary", "graph", "all"), default="all")
    args = parser.parse_args()
    for name in ("app", "sync_client", "server"):
        path = getattr(args, name).resolve()
        if not path.is_file() or not os.access(path, os.X_OK):
            parser.error(f"{name} is not an executable file: {path}")
        setattr(args, name, path)
    if not __debug__:
        parser.error("this test requires Python assertions")
    for case, verify in (("diary", verify_diary), ("graph", verify_graph)):
        if args.case in (case, "all"):
            with tempfile.TemporaryDirectory(prefix=f"pts-{case}-", dir="/tmp") as work:
                root = Path(work)
                verify(args, root, isolated_environment(root))


if __name__ == "__main__":
    main()
