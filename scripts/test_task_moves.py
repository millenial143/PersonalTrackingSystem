#!/usr/bin/env python3
"""Synthetic CLI integration with two desktop keys, a real server and a loopback ACK barrier."""
import argparse
from dataclasses import dataclass
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import time
import uuid


def identifier():
    return str(uuid.uuid4())


def private(path, data):
    fd = os.open(path, os.O_CREAT | os.O_WRONLY | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w") as stream:
        stream.write(data)


@dataclass
class Exchange:
    request: dict
    receipt: dict
    dropped: bool

    @property
    def kind(self):
        return self.request.get("move_v1", {}).get("kind", "ordinary")


class Proxy:
    def __init__(self, backend):
        self.backend = backend
        self.drop_next = None
        self.exchanges = []

    def replay_of(self, original):
        copies = [exchange for exchange in self.exchanges
                  if exchange.request["request_id"] == original.request["request_id"]]
        assert len(copies) == 2, copies
        assert copies[0].dropped and not copies[1].dropped
        assert copies[0].request == copies[1].request
        assert copies[0].receipt == copies[1].receipt
        return copies[1]

    def start(self):
        proxy = self

        class Request(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def forward(self):
                size = int(self.headers.get("Content-Length", 0))
                payload = self.rfile.read(size) if size else None
                headers = {k: v for k, v in self.headers.items()
                           if k.lower() not in ("host", "connection")}
                upstream = http.client.HTTPConnection("127.0.0.1", proxy.backend, timeout=15)
                try:
                    upstream.request(self.command, self.path, payload, headers)
                    response = upstream.getresponse()
                    data = response.read()
                    if self.command == "POST" and self.path == "/v1/sync":
                        exchange = Exchange(json.loads(payload), json.loads(data), False)
                        proxy.exchanges.append(exchange)
                        if proxy.drop_next == exchange.kind:
                            exchange.dropped = True
                            proxy.drop_next = None
                            self.connection.shutdown(socket.SHUT_RDWR)
                            self.close_connection = True
                            return
                    self.send_response(response.status)
                    self.send_header("Content-Type", response.getheader("Content-Type", "application/json"))
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    try:
                        self.wfile.write(data)
                    except (BrokenPipeError, ConnectionResetError):
                        pass
                finally:
                    upstream.close()

            do_POST = forward
            do_GET = forward

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Request)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.origin = f"http://127.0.0.1:{self.server.server_port}"

    def stop(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()


class Client:
    def __init__(self, name, root, binary, key, origin, environment):
        self.root = root / name
        self.root.mkdir(mode=0o700)
        self.binary = binary
        self.environment = environment
        self.key = self.root / "key"
        private(self.key, key)
        self.call("save", {"origin": origin, "allow_loopback_http": True}, key=True)
        self.call("test")

    def call(self, method, params=None, key=False, fail=False):
        request = self.root / "request.json"
        private(request, json.dumps(params or {}))
        args = [self.binary, "--data-dir", self.root, "--method", method, "--params-file", request]
        if key:
            args.extend(["--key-file", self.key])
        result = subprocess.run(args, timeout=25, capture_output=True, text=True, env=self.environment)
        if fail:
            assert result.returncode, f"{method} unexpectedly succeeded"
            return result.stderr
        assert result.returncode == 0, f"{method} failed: {result.stderr}"
        return json.loads(result.stdout)

    def sync(self, fail=False):
        return self.call("database", fail=fail)

    def project(self, name):
        folder = self.root / name
        folder.mkdir()
        return self.call("storage.projects.connect", {
            "request_id": identifier(), "name": name, "path": str(folder)
        })["project_id"]

    def task(self, project, title, parent=None):
        return self.call("storage.tasks.create", {
            "request_id": identifier(), "project_id": project, "parent_task_id": parent,
            "title": title, "due": None, "planned_on": None,
        })["task"]["id"]

    def contents(self, project):
        response = self.call("storage.tasks.list", {
            "project_id": project, "include_deleted": True, "include_done": True, "limit": 100
        })
        return {entry["task"]["id"]: entry for entry in response["tasks"]}

    def move(self, task, source, target, owner=None, after_native=None):
        params = {
            "request_id": identifier(), "project_id": source, "target_project_id": target,
            "task_id": task, "expected_etag": self.contents(source)[task]["etag"],
        }
        if owner is None:
            return self.call("storage.tasks.move", params)

        def owner_call(method, params, accepted=True):
            result = subprocess.run(
                [owner, "request", "--method", method, "--params", json.dumps(params),
                 "--data-dir", self.root], timeout=10, capture_output=True, text=True,
                env=self.environment,
            )
            assert (result.returncode == 0) == accepted, (method, result.stderr)
            return json.loads(result.stdout if accepted else result.stderr)

        args = [owner, "service", "--data-dir", self.root]
        with (self.root / "native.log").open("w") as log:
            process = subprocess.Popen(args, stdout=log, stderr=log, env=self.environment)
            try:
                for _ in range(100):
                    assert process.poll() is None, log.name + ": " + Path(log.name).read_text()[-2000:]
                    status = subprocess.run([owner, "status", "--data-dir", self.root],
                                            capture_output=True, timeout=5, env=self.environment)
                    if status.returncode == 0:
                        break
                    time.sleep(.025)
                context = owner_call("database.get", {})["context"]
                stale = owner_call("tasks.move", {**params, "expected_database": context + "stale"}, False)
                assert stale["code"] == "CONFLICT", stale
                result = owner_call("tasks.move", {**params, "expected_database": context})
                assert result["task"]["project_id"] == target
                print("PASS native owner IPC rejects stale database context and applies guarded move", flush=True)
                if after_native:
                    after_native()
                return result
            finally:
                if process.poll() is None:
                    try:
                        subprocess.run([owner, "stop", "--data-dir", self.root], capture_output=True,
                                       timeout=10, env=self.environment, check=True)
                    finally:
                        if process.poll() is None:
                            process.terminate()
                        process.wait(timeout=10)

    def rename(self, task, project, title):
        return self.call("storage.tasks.update", {
            "request_id": identifier(), "project_id": project, "task_id": task,
            "expected_etag": self.contents(project)[task]["etag"], "patch": {"title": title},
        })

    def restore(self):
        db = self.root / "restored.sqlite3"
        self.call("restore", {"path": str(db)})
        old = self.call("storage.database.get")["context"]
        self.call("storage.database.open", {
            "path": str(db), "request_id": identifier(), "expected_database": old,
        })


def snapshot(port, key):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        conn.request("GET", "/v1/snapshot?after_move_seq=0", headers={
            "X-PTS-Task-Move": "1", "Authorization": "Bearer " + key,
        })
        response = conn.getresponse()
        assert response.status == 200
        return json.load(response)
    finally:
        conn.close()


def assert_branch(client, root, child, projects, final, title):
    for project in projects:
        tasks = client.contents(project)
        if project == final:
            assert tasks[root]["task"]["title"] == title, tasks
            assert tasks[child]["task"]["parent_task_id"] == root
        else:
            assert root not in tasks and child not in tasks, tasks


def execute(args, root):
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
                assert process.poll() is None, "Isolated server exited"
                try:
                    snapshot(port, keys[0])
                    break
                except ConnectionRefusedError:
                    time.sleep(.025)
            assert snapshot(port, keys[0])["database_id"] is None
            proxy.start()
            a = Client("client-a", root, args.client, keys[0], proxy.origin, environment)
            source, middle, target = projects = tuple(a.project(name) for name in ("source", "middle", "target"))
            task = a.task(source, "Root task")
            child = a.task(source, "Child task", task)
            a.sync()
            b = Client("client-b", root, args.client, keys[1], proxy.origin, environment)
            b.restore()
            assert_branch(b, task, child, projects, source, "Root task")
            print("PASS restore + database.open on a second desktop key", flush=True)

            def await_background_move():
                deadline = time.monotonic() + 8
                while time.monotonic() < deadline:
                    if snapshot(port, keys[0])["move_seq"] == 1:
                        print("PASS native background sender committed the move", flush=True)
                        return
                    time.sleep(.025)
                raise AssertionError("Native background sync did not send the move")

            a.move(task, source, middle, owner=args.owner, after_native=await_background_move)
            sender_result = a.sync()
            peer_result = b.sync()
            try:
                assert_branch(b, task, child, projects, middle, "Root task")
                assert snapshot(port, keys[0])["move_seq"] == 1
            except AssertionError as error:
                raise AssertionError({
                    "assertion": str(error), "sender_result": sender_result, "peer_result": peer_result,
                    "server_move_seq": snapshot(port, keys[0])["move_seq"],
                    "move_responses": [x.receipt.get("move_result") for x in proxy.exchanges if x.kind == "move"],
                    "sender_conflicts": a.call("conflicts")["records"],
                    "peer_conflicts": b.call("conflicts")["records"],
                }) from error
            print("PASS clean peer applies source → middle atomically", flush=True)

            b.rename(task, middle, "Unsynchronized peer title")
            a.move(task, middle, target)
            a.sync()
            b.sync()
            assert_branch(b, task, child, projects, middle, "Unsynchronized peer title")
            conflicts = b.call("conflicts")["records"]
            assert len(conflicts) == 1 and conflicts[0]["kind"] == "move", conflicts
            group = conflicts[0]
            assert group["retry_allowed"] is False
            b.call("resolve", {"kind": "move", "id": group["id"], "local_hash": group["local_hash"],
                               "choice": "server", "confirm": True})
            assert_branch(b, task, child, projects, target, "Root task")
            conflicts = b.call("conflicts")
            assert conflicts["records"] == [] and "Unsynchronized peer title" in json.dumps(conflicts["archive"]), conflicts
            print("PASS dirty peer holds the whole branch, adoption archives local edits", flush=True)

            a.move(task, target, middle)
            a.rename(task, middle, "Edit between queued moves")
            a.move(task, middle, source)
            a.sync()
            b.sync()
            assert_branch(b, task, child, projects, source, "Edit between queued moves")
            journal = snapshot(port, keys[0])["moves"]
            assert [(e["from"],e["to"]) for e in journal][-2:] == [(target,middle),(middle,source)], journal
            print("PASS queued target → middle → source retains intervening edit", flush=True)

            a.move(task, source, middle)
            proxy.drop_next = "move"
            a.sync(fail=True)
            lost_move = proxy.exchanges[-1]
            assert lost_move.dropped and lost_move.receipt["move_result"]["seq"] == 5
            b.sync()
            b.move(task, middle, target)
            b.sync()
            assert snapshot(port, keys[0])["move_seq"] == 6
            a.sync()
            proxy.replay_of(lost_move)
            assert_branch(a, task, child, projects, target, "Edit between queued moves")
            assert a.call("conflicts")["records"] == []
            print("PASS lost ACK replay precedes newer server snapshot reconciliation", flush=True)

            a.rename(task, target, "Edit sent before the local move")
            proxy.drop_next = "ordinary"
            a.sync(fail=True)
            lost_ordinary = proxy.exchanges[-1]
            assert lost_ordinary.dropped and lost_ordinary.receipt["applied"]
            a.move(task, target, middle)
            a.sync()
            replay = proxy.replay_of(lost_ordinary)
            after_replay = proxy.exchanges[proxy.exchanges.index(replay) + 1:]
            latest_seq = snapshot(port, keys[0])["move_seq"]
            assert latest_seq == 7 and after_replay and after_replay[0].kind == "move", {
                "message": "Pending ordinary request settled, then a move must be sent",
                "server_move_seq": latest_seq,
                "post_kinds_after_replay": [exchange.kind for exchange in after_replay],
            }
            b.sync()
            assert_branch(b, task, child, projects, middle, "Edit sent before the local move")
            print("PASS previously pending ordinary receipt settles before sending the queued move", flush=True)

            current = middle
            initial_seq = snapshot(port, keys[0])["move_seq"]
            for _ in range(17):
                following = source if current == target else target
                a.move(task, current, following)
                current = following
            a.rename(task, current, "Edit after 17 queued moves")
            error = a.sync(fail=True)
            assert "retryable: true" in error and "подтвержд" in error.lower(), error
            assert snapshot(port, keys[0])["move_seq"] == initial_seq + 16
            a.sync()
            b.sync()
            assert snapshot(port, keys[0])["move_seq"] == initial_seq + 17
            assert_branch(b, task, child, projects, current, "Edit after 17 queued moves")
            print("PASS manual pass budget reports retry and preserves queued work", flush=True)
        finally:
            if hasattr(proxy, "server"):
                proxy.stop()
            process.terminate()
            process.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", type=Path, required=True, help="Built pts-service sync_client example")
    parser.add_argument("--server", type=Path, required=True, help="Built pts-sync-server binary")
    parser.add_argument("--owner", type=Path, help="Also test native owner IPC and automatic sync using a built pts binary")
    args = parser.parse_args()
    args.client, args.server = args.client.resolve(), args.server.resolve()
    if args.owner:
        args.owner = args.owner.resolve()
    with tempfile.TemporaryDirectory(prefix="pts-move-smoke-", dir="/tmp") as root:
        execute(args, Path(root))
