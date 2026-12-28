#!/usr/bin/env python3
"""Opt-in Docker integration smoke; only reads logs bearing a unique test label.

Requires the pinned Dozzle and fixture images already present (never pulls).
Two Dozzle host IDs simulate local/remote views of the SAME test Docker engine.
This verifies protocol behavior, not a deployment on separate machines or UI QA.
"""
import argparse
import http.cookiejar
import json
import secrets
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path


def docker(*args, input=None, timeout=40, check=True):
    result = subprocess.run(["docker", *args], input=input, text=True,
                            capture_output=True, timeout=timeout)
    if check and result.returncode:
        # Never include command arguments or stdin, which can contain credentials.
        raise RuntimeError(f"Docker operation failed: {result.stderr.strip()}")
    return result


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", default="amir20/dozzle:v11.6.2")
    parser.add_argument("--fixture-image", default="caddy:2.10.2-alpine")
    parser.add_argument("--docker-socket", default="/var/run/docker.sock")
    args = parser.parse_args()
    for image in (args.image, args.fixture_image):
        docker("image", "inspect", image)
    require(Path(args.docker_socket).is_socket(), "Docker socket must exist")
    run_id = uuid.uuid4().hex
    prefix = f"pts-dozzle-smoke-{run_id}"
    label = f"pts.dozzle.smoke={run_id}"
    owned = []
    network_created = False
    password = secrets.token_urlsafe(32)
    recording = str(uuid.uuid4())
    with tempfile.TemporaryDirectory(prefix="pts-dozzle-smoke-") as temporary:
        temporary = Path(temporary)
        def start(suffix, image, options=(), command=()):
            name = prefix + "-" + suffix
            # Record before creation, so a response lost after successful creation
            # still leaves an exact owned name for cleanup.
            owned.append(name)
            docker("run", "--pull=never", "-d", "--name", name,
                   "--label", label, "--network", prefix,
                   *options, image, *command)
            return name

        def pair(directory):
            directory.mkdir()
            name = prefix + "-cert-" + directory.name
            owned.append(name)
            docker("run", "--pull=never", "--rm", "--name", name, "--label", label, "--network", "none",
                   "--mount", f"type=bind,src={directory},dst=/out",
                   "--env", "DOZZLE_NO_ANALYTICS=true", args.image,
                   "generate-certs", "--cert-out", "/out/cert.pem",
                   "--key-out", "/out/key.pem")

        def tls_options(directory):
            return ["--mount", f"type=bind,src={directory / 'cert.pem'},dst=/dozzle_cert.pem,readonly",
                    "--mount", f"type=bind,src={directory / 'key.pem'},dst=/dozzle_key.pem,readonly"]

        common = ["--env", "DOZZLE_ENABLE_ACTIONS=false", "--env", "DOZZLE_ENABLE_SHELL=false",
                  "--env", "DOZZLE_NO_ANALYTICS=true", "--env", f"DOZZLE_FILTER=label={label}"]
        socket_mount = ["--mount", f"type=bind,src={args.docker_socket},dst=/var/run/docker.sock,readonly"]
        try:
            docker("network", "create", "--label", label, prefix)
            network_created = True
            pair(temporary / "good")
            pair(temporary / "wrong")
            generator = prefix + "-users"
            owned.append(generator)
            users = docker("run", "--pull=never", "--rm", "--name", generator, "--label", label, "-i", "--network", "none",
                           "--env", "DOZZLE_NO_ANALYTICS=true", args.image,
                           "generate", "smoke", "--user-roles", "none",
                           "--user-filter", f"label={label}", input=password + "\n").stdout
            require("password:" in users and password not in users, "Password must be hashed")
            users_file = temporary / "users.yml"
            users_file.write_text(users)
            users_file.chmod(0o600)
            for index in (1, 2):
                marker = json.dumps({"recording_id": recording, "marker": f"fixture-{index}"})
                start(f"fixture-{index}", args.fixture_image,
                      ["--entrypoint", "/bin/sh"],
                      ["-c", 'printf "%s\\n" "$1"; sleep 600', "fixture", marker])
            agent = start("agent", args.image,
                          common + socket_mount + tls_options(temporary / "good") +
                          ["--env", "DOZZLE_HOST_ID=smoke-remote"], ["agent"])
            wrong_agent = start("wrong-agent", args.image,
                                common + socket_mount + tls_options(temporary / "wrong") +
                                ["--env", "DOZZLE_HOST_ID=smoke-wrong"], ["agent"])
            # A healthy wrong-pair agent makes absence from the hub meaningful.
            for name in (agent, wrong_agent):
                deadline = time.monotonic() + 30
                while True:
                    if docker("exec", name, "/dozzle", "healthcheck", check=False).returncode == 0:
                        break
                    require(time.monotonic() < deadline, "Test agent did not become healthy")
                    time.sleep(.5)
            for suffix, target, expected in (("good", agent, True), ("wrong", wrong_agent, False)):
                probe = prefix + "-probe-" + suffix
                owned.append(probe)
                result = docker("run", "--pull=never", "--rm", "--name", probe,
                                "--label", label, "--network", prefix,
                                *tls_options(temporary / "good"),
                                "--env", "DOZZLE_NO_ANALYTICS=true", args.image,
                                "--timeout", "3s", "agent-test", f"{target}:7007", check=False)
                require((result.returncode == 0) == expected,
                        "Native agent-test custom certificate result was unexpected")
            hub = start("hub", args.image,
                        common + socket_mount + tls_options(temporary / "good") +
                        ["--env", "DOZZLE_HOST_ID=smoke-local",
                         "--env", "DOZZLE_AUTH_PROVIDER=simple",
                         "--env", f"DOZZLE_REMOTE_AGENT={agent}:7007,{wrong_agent}:7007",
                         "--mount", f"type=bind,src={users_file},dst=/data/users.yml,readonly",
                         "-p", "127.0.0.1::8080"])
            port = docker("port", hub, "8080/tcp").stdout.strip().rsplit(":", 1)[1]
            base = f"http://127.0.0.1:{port}"
            opener = urllib.request.build_opener(
                urllib.request.ProxyHandler({}),
                urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

            def request(path, form=None):
                data = None if form is None else urllib.parse.urlencode(form, doseq=True).encode()
                return opener.open(urllib.request.Request(base + path, data=data), timeout=15)

            deadline = time.monotonic() + 50
            while True:
                try:
                    with request("/healthcheck") as response:
                        if response.status == 200:
                            break
                except (OSError, urllib.error.URLError):
                    pass
                require(time.monotonic() < deadline, "Hub did not become ready")
                time.sleep(.5)
            try:
                request("/api/events/stream")
            except urllib.error.HTTPError as error:
                require(error.code == 401, "Anonymous API should return 401")
            else:
                raise AssertionError("Anonymous API was accepted")
            try:
                request("/api/token", {"username": "smoke", "password": "wrong"})
            except urllib.error.HTTPError as error:
                require(error.code == 401, "Wrong password should return 401")
            else:
                raise AssertionError("Wrong password was accepted")
            with request("/api/token", {"username": "smoke", "password": password}) as response:
                require(response.status == 200, "Native login failed")
            deadline = time.monotonic() + 50
            while True:
                containers = None
                with request("/api/events/stream") as response:
                    event = ""
                    for raw in response:
                        line = raw.decode().strip()
                        if line.startswith("event:"):
                            event = line[6:].strip()
                        if event == "containers-changed" and line.startswith("data:"):
                            containers = json.loads(line[5:])
                            break
                require(isinstance(containers, list), "Missing container discovery event")
                # Only own fixture names/IDs are retained or printed; user logs
                # are never requested even if a filter regression exposes a list.
                fixtures = [item for item in containers if item["name"].startswith(prefix + "-fixture-")]
                hosts = {item["host"] for item in fixtures}
                if "smoke-local" in hosts and "smoke-remote" in hosts:
                    break
                require(time.monotonic() < deadline,
                        "Expected local and authenticated custom TLS remote host")
                time.sleep(.5)
            require("smoke-wrong" not in hosts, "Wrong custom certificate was accepted")
            local = next(item for item in fixtures if item["host"] == "smoke-local" and item["name"].endswith("fixture-1"))
            remote = next(item for item in fixtures if item["host"] == "smoke-remote" and item["name"].endswith("fixture-2"))
            form = {"container": [f"{item['host']}/{item['id']}" for item in (local, remote)],
                    "stdout": "true", "stderr": "true", "format": "jsonl"}

            def fetch_logs(filter_text):
                with request("/api/containers/logs", {**form, "filter": filter_text}) as response:
                    return [json.loads(line)["m"] for line in response if line.strip()]

            merged = fetch_logs(recording)
            require(len(merged) == 2 and
                    {event.get("marker") for event in merged} == {"fixture-1", "fixture-2"} and
                    all(event.get("recording_id") in {recording, f"\ue000{recording}\ue001"} for event in merged),
                    "Merged search did not return both synthetic recording markers")
            require(not fetch_logs(str(uuid.uuid4())), "Nonmatching recording search returned log events")
            print("PASS: stdin bcrypt generation, anonymous/wrong-password rejection, native login")
            print("PASS: custom TLS agent connection, healthy wrong-pair agent rejected")
            print("PASS: synthetic two-host-view merged recording_id search and negative filter")
        finally:
            failed = []
            for name in reversed(owned):
                # -v removes only anonymous volumes attached to this exact test
                # container (some fixture images declare them), never named data.
                result = docker("rm", "-f", "-v", name, check=False)
                if result.returncode and "No such container" not in result.stderr:
                    failed.append(name)
            if network_created and docker("network", "rm", prefix, check=False).returncode:
                failed.append(prefix)
            require(not failed, "Cleanup failed for owned resources: " + ", ".join(failed))


if __name__ == "__main__":
    main()
