#!/usr/bin/env python3
"""Exercise instruction modules through real owner IPC and loopback synchronization."""
import argparse
from contextlib import closing, contextmanager
from copy import deepcopy
import http.client
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time

from test_task_moves import Client, Proxy, identifier


def rpc_http(port, key, *, modules):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    headers = {"Authorization": f"Bearer {key}", "X-PTS-Task-Move": "1"}
    if modules:
        headers["X-PTS-Instruction-Modules"] = "1"
    try:
        connection.request("GET", "/v1/snapshot", headers=headers)
        response = connection.getresponse()
        return response.status, json.load(response)
    finally:
        connection.close()


@contextmanager
def owner_session(binary, client):
    def command(*args):
        return subprocess.run(
            [binary, *args, "--data-dir", client.root],
            env=client.environment, timeout=10, capture_output=True, text=True,
        )

    def request(method, params, *, expected=True):
        result = command("request", "--method", method, "--params", json.dumps(params))
        assert (result.returncode == 0) == expected, (method, result.stderr)
        return json.loads(result.stdout if expected else result.stderr)

    with (client.root / "owner.log").open("w") as log:
        process = subprocess.Popen(
            [binary, "service", "--data-dir", client.root],
            stdout=log, stderr=log, env=client.environment,
        )
        try:
            for _ in range(100):
                assert process.poll() is None, Path(log.name).read_text()[-2000:]
                if command("status").returncode == 0:
                    break
                time.sleep(.025)
            context = request("database.get", {})["context"]

            def call(method, params=None, *, expected=True):
                return request(method, {**(params or {}), "expected_database": context},
                               expected=expected)

            yield call
        finally:
            if process.poll() is None:
                command("stop")
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.terminate()
                    process.wait(timeout=5)


def legacy_update(client, text, project=None):
    scope = {} if project is None else {"project_id": project}
    prior = client.call("storage.instructions.get", scope)
    return client.call("storage.instructions.update", {
        **scope, "text": text, "expected_etag": prior["etag"], "request_id": identifier(),
    })


def save(owner, value, *, project=None, source=None):
    scope = {} if project is None else {"project_id": project}
    current = owner("instructions.v2.get", scope)
    return owner("instructions.v2.save", {
        **scope, "value": value, "request_id": identifier(), "expected_etag": current["etag"],
        **({"source_global_etag": source} if source is not None else {}),
    })


def settings_and_files(owner, root, source, target, legacy_text):
    author_file = root / "source" / "AGENTS.md"
    prefix, suffix = b"# Author prefix\r\n\r\n", b"\r\n# Author suffix\r\n"
    author_file.write_bytes(prefix)
    current = owner("instructions.v2.get")
    book = current["value"]["book"]
    legacy = next(module for module in book["modules"] if module["kind"] == "legacy")
    assert legacy["enabled"] and legacy["text"] == legacy_text
    custom = {
        "id": identifier(), "kind": "custom", "enabled": True,
        "title": "Synthetic module", "text": "Only this managed text may be cleared.",
    }
    legacy["enabled"] = False
    book["modules"].append(custom)
    common = save(owner, {"scope": "global", "book": book})
    assert author_file.read_bytes() == prefix

    # An inherited protected target is excluded independently of saved Own.
    own = deepcopy(book)
    own["modules"][-1]["text"] = "Independent saved Own content"
    policy = {
        "scope": "project", "mode": "inherit", "own": own, "protected": True,
    }
    direct = {"project_id": source, "intent": {"kind": "direct"}}
    bulk = {"project_id": source, "intent": {"kind": "bulk", "global_etag": common["etag"]}}
    former_bulk_ticket = owner("instructions.v2.inspect", bulk)["ticket"]
    assert former_bulk_ticket is not None
    saved_policy = save(owner, policy, project=source, source=common["etag"])
    assert saved_policy["value"] == policy
    skipped = owner("instructions.v2.inspect", bulk)
    assert skipped["status"] == "excluded" and skipped["protected"] and skipped["ticket"] is None
    withheld = owner("instructions.v2.publish", {
        "ticket": former_bulk_ticket, "request_id": identifier(),
    }, expected=False)
    assert withheld["code"] == "CONFLICT", withheld
    assert author_file.read_bytes() == prefix

    to_apply = owner("instructions.v2.inspect", direct)
    assert to_apply["action"] == "write"
    owner("instructions.v2.publish", {"ticket": to_apply["ticket"], "request_id": identifier()})
    applied = author_file.read_bytes()
    assert applied.startswith(prefix) and custom["text"].encode() in applied
    author_file.write_bytes(applied + suffix)

    book["modules"][-1]["enabled"] = False
    common = save(owner, {"scope": "global", "book": book})
    assert author_file.read_bytes() == applied + suffix
    to_clear = owner("instructions.v2.inspect", direct)
    assert to_clear["action"] == "clear"
    clear = {"ticket": to_clear["ticket"], "request_id": identifier()}
    receipt = owner("instructions.v2.publish", clear)
    cleared = author_file.read_bytes()
    assert cleared.startswith(prefix) and cleared.endswith(suffix)
    assert custom["text"].encode() not in cleared and b"<!-- pts:instructions " in cleared
    assert owner("instructions.v2.publish", clear) == receipt
    assert author_file.read_bytes() == cleared

    missing = root / "target" / "AGENTS.md"
    inspect_missing = owner("instructions.v2.inspect", {"project_id": target, "intent": {"kind": "direct"}})
    assert inspect_missing["action"] == "none"
    owner("instructions.v2.publish", {"ticket":inspect_missing["ticket"],"request_id":identifier()})
    assert not missing.exists()
    missing.write_bytes(prefix + suffix)
    inspected = owner("instructions.v2.inspect", {"project_id": target, "intent": {"kind": "direct"}})
    assert inspected["action"] == "none"
    owner("instructions.v2.publish", {"ticket":inspected["ticket"],"request_id":identifier()})
    assert missing.read_bytes() == prefix + suffix
    old_method = owner("instructions.update", {
        "text":"Old draft", "expected_etag":common["etag"], "request_id":identifier(),
    }, expected=False)
    assert old_method["code"] == "CONFLICT", old_method
    print("PASS owner IPC saves modules and protection, writes directly, and clears only a signed block", flush=True)
    return common["value"], policy


def exercise(args, root, port, keys, proxy, environment):
    a = Client("client-a", root, args.client, keys[0], proxy.origin, environment)
    source, target, conflict_project = (a.project(name) for name in ("source", "target", "conflict"))
    task = a.task(source, "Synthetic task")
    original = "Opaque legacy\r\n"
    legacy_update(a, original)
    legacy_update(a, "Initial own legacy text", conflict_project)
    a.sync()
    status, legacy = rpc_http(port, keys[1], modules=False)
    assert status == 200 and legacy["requires_instruction_modules"] is False
    assert any(row["kind"] == "template" and row["value"] == {"text": original}
               for row in legacy["records"])
    b = Client("client-b", root, args.client, keys[1], proxy.origin, environment)
    b.restore()

    latest_legacy = "Edited legacy\r\nPreserve trailing space  \r\n"
    legacy_update(a, latest_legacy)
    proxy.drop_next = "ordinary"
    a.sync(fail=True)
    lost = proxy.exchanges[-1]
    assert lost.dropped and lost.receipt["applied"] and lost.receipt["requires_instruction_modules"] is False
    # The owner daemon should perform the offline saves before the manual sync.
    binding = a.call("get")["server_id"]
    a.call("reset_binding", {"confirm": True, "expected_server_id": binding})
    with owner_session(args.owner, a) as owner:
        common, policy = settings_and_files(owner, a.root, source, target, latest_legacy)
        local = owner("instructions.v2.get", {"project_id": conflict_project})["value"]
        local["protected"] = True
        save(owner, local, project=conflict_project)
    chosen_text = "Concurrent own legacy\r\nKeep this opaque.  \r\n"
    legacy_update(b, chosen_text, conflict_project)
    b.sync()
    a.sync()
    replay = proxy.replay_of(lost)
    followup = proxy.exchanges[proxy.exchanges.index(replay) + 1:]
    assert followup and followup[0].request["requires_instruction_modules"] is True
    assert followup[0].receipt["requires_instruction_modules"] is True
    assert any(reply.request.get("requires_instruction_modules") and
               {row["id"] for row in reply.receipt["applied"] if row["kind"] == "template"}
               == {"global", source} for reply in followup)
    print("PASS exact pending legacy receipt followed by structured sync in one manual exchange", flush=True)

    conflict = next(row for row in a.call("conflicts")["records"]
                    if row["kind"] == "template" and row["id"] == conflict_project)
    a.call("resolve", {"kind": "template", "id": conflict_project, "choice": "server",
                       "local_hash": conflict["local_hash"]})
    a.sync()
    chosen = a.call("storage.instructions.v2.get", {"project_id": conflict_project})["value"]
    assert chosen["mode"] == "own" and chosen["protected"] is False
    inherited_legacy = next(module for module in chosen["own"]["modules"] if module["kind"] == "legacy")
    assert inherited_legacy["enabled"] and inherited_legacy["text"] == chosen_text
    conflicts = a.call("conflicts")
    assert conflicts["records"] == []
    assert any(row["id"] == conflict_project and row["resolution"] == "server"
               for row in conflicts["archive"])
    print("PASS explicit server choice republishes concurrent opaque legacy text as an Own book", flush=True)

    status, old = rpc_http(port, keys[1], modules=False)
    assert status == 409 and old["error"]["code"] == "INSTRUCTION_MODULES_UPGRADE_REQUIRED"
    status, upgraded = rpc_http(port, keys[1], modules=True)
    assert status == 200 and upgraded["requires_instruction_modules"] is True
    restored_path = b.root / "modules.sqlite3"
    b.call("restore", {"path": str(restored_path)})
    b.call("storage.database.open", {
        "path": str(restored_path), "request_id": identifier(),
        "expected_database": b.call("storage.database.get")["context"],
    })
    assert b.call("storage.instructions.v2.get")["value"] == common
    restored = b.call("storage.instructions.v2.get", {"project_id": source})
    assert restored["value"] == policy and restored["global"]["book"] == common["book"]
    assert b.call("storage.instructions.v2.get", {"project_id": conflict_project})["value"] == chosen
    assert not (b.root / "AGENTS.md").exists()
    print("PASS upgraded second client restores catalogue, unchecked text, protected inheritance and saved Own", flush=True)

    before_schema = a.call("storage.database.get")["path"]
    a.move(task, source, target)
    a.sync()
    b.sync()
    assert task not in b.contents(source) and task in b.contents(target)
    assert b.call("storage.instructions.v2.get", {"project_id": source})["value"] == policy
    for database in [before_schema, b.call("storage.database.get")["path"]]:
        with closing(sqlite3.connect(Path(database).as_uri() + "?mode=ro", uri=True)) as db:
            assert db.execute("PRAGMA user_version").fetchone()[0] == 3
    print("PASS task move after activation keeps both clients at SQLite format 3", flush=True)


def run(args, root):
    environment = {
        "PATH": os.environ["PATH"], "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1",
        **{f"XDG_{kind}_HOME": str(root / kind.lower()) for kind in ("CONFIG", "DATA", "CACHE", "STATE")},
    }
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    server_env = {
        **environment, "PTS_SERVER_DATA": str(root / "server"),
        "PTS_SERVER_BIND": f"127.0.0.1:{port}",
    }
    keys = [json.loads(subprocess.check_output(
        [args.server, "key", "desktop", name], env=server_env, timeout=10,
    ))["key"] for name in ("source", "peer")]
    with (root / "server.log").open("w") as log:
        process = subprocess.Popen([args.server, "serve"], stdout=log, stderr=log, env=server_env)
        proxy = Proxy(port)
        try:
            for _ in range(100):
                assert process.poll() is None, Path(log.name).read_text()[-2000:]
                try:
                    status, initial = rpc_http(port, keys[0], modules=False)
                    break
                except ConnectionRefusedError:
                    time.sleep(.025)
            else:
                raise RuntimeError("The test server did not start")
            assert status == 200 and initial["database_id"] is None
            proxy.start()
            exercise(args, root, port, keys, proxy, environment)
        finally:
            if hasattr(proxy, "server"):
                proxy.stop()
            process.terminate()
            process.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", type=Path, required=True, help="Built pts-service sync_client example")
    parser.add_argument("--server", type=Path, required=True, help="Built pts-sync-server")
    parser.add_argument("--owner", type=Path, required=True, help="Built pts CLI")
    args = parser.parse_args()
    args.client, args.owner, args.server = (path.resolve() for path in (args.client, args.owner, args.server))
    with tempfile.TemporaryDirectory(prefix="pts-instruction-modules-", dir="/tmp") as work:
        run(args, Path(work))
