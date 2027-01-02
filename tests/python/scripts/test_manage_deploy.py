import json
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import signal
import subprocess
import tarfile
import tempfile
import time
import unittest


SOURCE = Path(__file__).resolve().parents[3]
SECRET = "synthetic-secret-never-print"
EXPECTED = ("compose.yaml", ".env", "runtime.env", "Caddyfile")
FAKE_DOCKER = """#!/usr/bin/env python3
import json
import os
import pathlib
import sys
import time

args = sys.argv[1:]
with open(os.environ["CALLS"], "a") as log:
    log.write(json.dumps({"args": args, "cwd": os.getcwd()}) + "\\n")
if args[:2] == ["compose", "version"]:
    if os.environ.get("TEST_TIMEOUT"):
        time.sleep(20)
    print(os.environ.get("TEST_VERSION", "v2.30.5"))
elif args[:2] == ["context", "inspect"]:
    print(os.environ.get("TEST_ENDPOINT", "unix:///var/run/docker.sock"))
elif args[:1] == ["info"]:
    if os.environ.get("TEST_DAEMON_FAILURE"):
        print(os.environ["TEST_SECRET"], file=sys.stderr)
        sys.exit(1)
    if os.environ.get("TEST_CONFIG_RACE"):
        pathlib.Path("runtime.env").write_text(os.environ["TEST_SECRET"])
    print('{"runc": {}}')
elif args[-2:] == ["config", "--quiet"]:
    print(os.environ["TEST_SECRET"])
    print(os.environ["TEST_SECRET"], file=sys.stderr)
    sys.exit(1 if os.environ.get("TEST_COMPOSE_FAILURE") else 0)
else:
    sys.exit(99)
"""
FAKE_GENERATOR = """import json, os, pathlib, sys
assert all(stream.isatty() for stream in (sys.stdin, sys.stdout, sys.stderr))
assert not sys.argv[1:]
pathlib.Path('generator-proof.json').write_text(json.dumps({'cwd': os.getcwd()}))
failure = os.environ.get('TEST_GENERATOR', '')
if failure == 'cancel':
    sys.exit(0)
if failure == 'failed':
    sys.exit(22)
for filename in ('compose.yaml', '.env', 'runtime.env', 'Caddyfile'):
    if failure == 'partial' and filename == 'Caddyfile':
        continue
    path = pathlib.Path(filename)
    if failure == 'symlink' and filename == 'Caddyfile':
        path.symlink_to('compose.yaml')
    else:
        path.write_text(os.environ['TEST_SECRET'])
"""


class DeployTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="pts-deploy-test-")
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name)
        self.root = self.temp / "copied helper"
        self.role = self.root / "services" / "sync-server"
        self.role.mkdir(parents=True)
        (self.root / "scripts").mkdir()
        for name in ("deploy.sh", "scripts/manage_deploy.py"):
            source = SOURCE / name
            if source.is_file():
                shutil.copy2(source, self.root / name)
        for name in ("run.sh", "scripts/mobile.sh"):
            (self.root / name).touch()
        for name in ("Dockerfile", "Cargo.toml", "README.md"):
            (self.role / name).write_text("synthetic bundle\n")
        (self.role / "configure.py").write_text(FAKE_GENERATOR)
        self.bin = self.temp / "bin"
        self.bin.mkdir()
        (self.bin / "docker").write_text(FAKE_DOCKER)
        (self.bin / "docker").chmod(0o700)
        self.call_log = self.temp / "calls.jsonl"
        self.env = {**os.environ, "PATH": f"{self.bin}:/usr/bin:/bin",
                    "CALLS": str(self.call_log), "TEST_SECRET": SECRET}
        for key in ("DOCKER_CONTEXT", "DOCKER_HOST", "DOCKER_CONFIG", "COMPOSE_FILE", "COMPOSE_ENV_FILES"):
            self.env.pop(key, None)

    def cli(self, *args, root=None, **env):
        return subprocess.run([str((root or self.root) / "deploy.sh"), *args],
                              cwd=self.temp, env={**self.env, **env}, capture_output=True, text=True, timeout=12)

    def interactive(self, *args, **env):
        pid, fd = pty.fork()
        if pid == 0:
            try:
                os.chdir(self.temp)
                command = str(self.root / "deploy.sh")
                os.execve(command, [command, *args], {**self.env, **env})
            finally:
                os._exit(127)
        output = bytearray()
        try:
            end = time.monotonic() + 16
            while time.monotonic() < end:
                if select.select([fd], [], [], 0.1)[0]:
                    try:
                        chunk = os.read(fd, 8192)
                    except OSError:
                        break
                    if not chunk:
                        break
                    output.extend(chunk)
            else:
                os.kill(pid, signal.SIGKILL)
                os.waitpid(pid, 0)
                self.fail("interactive deploy helper did not exit")
            _, status = os.waitpid(pid, 0)
        finally:
            os.close(fd)
        return os.waitstatus_to_exitcode(status), output.decode(errors="replace")

    def calls(self):
        return [json.loads(line) for line in self.call_log.read_text().splitlines()] if self.call_log.exists() else []

    def config_calls(self):
        return [call for call in self.calls() if call["args"][-2:] == ["config", "--quiet"]]

    def test_plans_have_no_probes_and_show_the_per_role_entry_points(self):
        overview = self.cli()
        self.assertEqual(overview.returncode, 0, overview.stderr)
        self.assertIn("usage: deploy.sh", self.cli("--help").stdout)
        for role in ("desktop", "sync", "whisper", "llm", "android"):
            with self.subTest(role=role):
                self.assertEqual(self.cli("plan", role).returncode, 0)
                self.assertIn(role, overview.stdout)
        self.assertIn("run.sh", self.cli("plan", "desktop").stdout)
        self.assertIn(f"{shlex.quote(str(self.root / 'scripts/mobile.sh'))} build", self.cli("plan", "android").stdout)
        sync = self.cli("plan", "sync").stdout
        self.assertNotIn("git -C", sync)
        redirects = [line.strip() for line in sync.splitlines() if " > " in line]
        self.assertEqual(len(redirects), 3)
        for line in redirects:
            self.assertTrue(line.startswith("(set -C; "), line)
        self.assertEqual(self.calls(), [])

    def test_doctor_checks_local_daemon_without_exposing_errors(self):
        result = self.cli("doctor", "sync", TEST_DAEMON_FAILURE="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("[FAIL]", result.stdout)
        self.assertNotIn(SECRET, result.stdout + result.stderr)
        self.assertTrue(any(call["args"][0] == "info" for call in self.calls()))
        self.assertFalse(any((self.role / path).exists() for path in EXPECTED))

    def test_doctor_does_not_contact_remote_context_or_ambient_remote_host(self):
        remote = self.cli("doctor", "sync", TEST_ENDPOINT=f"ssh://{SECRET}")
        self.assertNotEqual(remote.returncode, 0)
        self.assertNotIn(SECRET, remote.stdout + remote.stderr)
        self.assertFalse(any(call["args"][0] == "info" for call in self.calls()))
        ambient = self.cli("doctor", "sync", DOCKER_HOST=f"tcp://{SECRET}:2375")
        self.assertNotEqual(ambient.returncode, 0)
        self.assertFalse(any(call["args"][0] == "info" for call in self.calls()))

    def test_old_compose_and_timeout_fail_without_writes_or_secret_output(self):
        old = self.cli("doctor", "sync", TEST_VERSION="v2.29.4")
        self.assertNotEqual(old.returncode, 0)
        start = time.monotonic()
        stalled = self.cli("doctor", "sync", TEST_TIMEOUT="1")
        self.assertNotEqual(stalled.returncode, 0)
        self.assertLess(time.monotonic() - start, 10)
        self.assertNotIn(SECRET, stalled.stdout + stalled.stderr)
        self.assertFalse((self.role / "generator-proof.json").exists())

    def test_knows_gpu_host_hints_are_not_container_proof(self):
        gpu = self.root / "services" / "whisper"
        gpu.mkdir()
        for name in ("Dockerfile", "app.py", "requirements.txt", "README.md", "configure.py"):
            (gpu / name).touch()
        (self.bin / "nvidia-smi").write_text(f"#!/bin/sh\nprintf '%s' '{SECRET}'\n")
        (self.bin / "nvidia-smi").chmod(0o700)
        result = self.cli("doctor", "whisper")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("[UNKNOWN]", result.stdout)
        self.assertIn("контейнер", result.stdout)
        self.assertNotIn(SECRET, result.stdout + result.stderr)

    def test_absolute_trusted_bundle_checks_and_tty_before_generator(self):
        wrong = self.cli("doctor", "llm", "--dir", str(self.role))
        self.assertNotEqual(wrong.returncode, 0)
        self.assertEqual(self.calls(), [])
        relative = self.cli("doctor", "sync", "--dir", "relative")
        self.assertNotEqual(relative.returncode, 0)
        self.assertEqual(self.calls(), [])
        no_tty = self.cli("configure", "sync", "--dir", str(self.role))
        self.assertNotEqual(no_tty.returncode, 0)
        self.assertIn("терминал", no_tty.stdout + no_tty.stderr)
        self.assertFalse((self.role / "generator-proof.json").exists())

    def test_configure_refuses_partial_or_symlink_artifacts_without_modifying_them(self):
        for name in ("runtime.env", "processor.env", "asr-ca.pem", "docker-compose.yml"):
            with self.subTest(name=name):
                artifact = self.role / name
                artifact.write_text(SECRET)
                code, output = self.interactive("configure", "sync")
                self.assertNotEqual(code, 0)
                self.assertEqual(artifact.read_text(), SECRET)
                self.assertNotIn(SECRET, output)
                self.assertIn("README.md", output)
                self.assertIn("configure.py", output)
                artifact.unlink()
        (self.role / "compose.yaml").symlink_to("missing.yml")
        code, output = self.interactive("configure", "sync")
        self.assertNotEqual(code, 0)
        self.assertIn("compose.yaml", output)
        self.assertTrue((self.role / "compose.yaml").is_symlink())
        self.assertEqual(self.calls(), [])

    def test_rechecks_files_after_preflight_before_running_generator(self):
        code, output = self.interactive("configure", "sync", TEST_CONFIG_RACE="1")
        self.assertNotEqual(code, 0)
        self.assertIn("runtime.env", output)
        self.assertFalse((self.role / "generator-proof.json").exists())
        self.assertEqual((self.role / "runtime.env").read_text(), SECRET)

    def test_configure_uses_pty_private_umask_scoped_compose_and_no_start(self):
        code, output = self.interactive("configure", "sync", "--dir", str(self.role), COMPOSE_FILE="/unrelated/compose.yaml")
        self.assertEqual(code, 0, output)
        self.assertIn("Конфигурация проверена", output)
        self.assertNotIn(SECRET, output)
        self.assertEqual(json.loads((self.role / "generator-proof.json").read_text())["cwd"], str(self.role))
        for filename in EXPECTED:
            self.assertEqual((self.role / filename).stat().st_mode & 0o077, 0)
        self.assertEqual(len(self.config_calls()), 1)
        self.assertEqual(self.config_calls()[0]["cwd"], str(self.role))
        self.assertIn("-f", self.config_calls()[0]["args"])
        self.assertTrue(all(not {"up", "pull", "run", "build"} & set(call["args"]) for call in self.calls()))
        code, output = self.interactive("configure", "sync")
        self.assertNotEqual(code, 0)
        self.assertEqual((self.role / "runtime.env").read_text(), SECRET)
        self.assertEqual(len(self.config_calls()), 1)

    def test_cancel_failure_partial_or_symlink_output_never_validate_or_claim_success(self):
        for mode in ("cancel", "failed", "partial", "symlink"):
            with self.subTest(mode=mode):
                code, output = self.interactive("configure", "sync", TEST_GENERATOR=mode)
                self.assertNotEqual(code, 0)
                if mode == "failed":
                    self.assertEqual(code, 22)
                self.assertNotIn("Конфигурация проверена", output)
                self.assertNotIn("docker compose up", output)
                self.assertNotIn(SECRET, output)
                self.assertEqual(self.config_calls(), [])
                for name in EXPECTED:
                    (self.role / name).unlink(missing_ok=True)

    def test_compose_failure_remains_quiet_and_leaves_generated_files(self):
        code, output = self.interactive("configure", "sync", TEST_COMPOSE_FAILURE="1")
        self.assertNotEqual(code, 0)
        self.assertNotIn(SECRET, output)
        self.assertNotIn("Конфигурация проверена", output)
        self.assertEqual(len(self.config_calls()), 1)
        self.assertEqual((self.role / "runtime.env").read_text(), SECRET)

    @unittest.skipUnless(shutil.which("git"), "git is needed to verify the portable archive")
    def test_printed_archive_is_allowlisted_and_extracted_helper_runs_without_git(self):
        def git(*args):
            return subprocess.run(["git", "-C", str(self.root), *args], env=self.env,
                                  stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, check=True)
        (self.root / "unrelated-secret.txt").write_text(SECRET)
        git("init", "--quiet")
        git("add", "deploy.sh", "scripts/manage_deploy.py", "services/sync-server", "unrelated-secret.txt")
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "--quiet", "-m", "fixture")
        (self.role / "runtime.env").write_text(SECRET)
        result = self.cli("plan", "sync")
        self.assertEqual(result.returncode, 0, result.stderr)
        command = next(line for line in result.stdout.splitlines()
                       if line.startswith("(set -C; git ") and " archive " in line)
        archive = self.temp / "pts-sync.tar"
        subprocess.run(["bash", "-c", command], cwd=self.temp, env=self.env, check=True, capture_output=True)
        before = archive.read_bytes()
        repeated = subprocess.run(["bash", "-c", command], cwd=self.temp, env=self.env, capture_output=True)
        self.assertNotEqual(repeated.returncode, 0)
        self.assertEqual(archive.read_bytes(), before)
        extracted = self.temp / "extracted folder"
        with tarfile.open(archive) as source:
            names = source.getnames()
            for item in source.getmembers():
                self.assertTrue(item.isdir() or item.isfile())
                self.assertTrue((extracted / item.name).resolve().is_relative_to(extracted))
            source.extractall(extracted)
        self.assertNotIn("unrelated-secret.txt", names)
        self.assertNotIn("services/sync-server/runtime.env", names)
        self.assertFalse((extracted / ".git").exists())
        copied_plan = self.cli("plan", "sync", root=extracted)
        self.assertEqual(copied_plan.returncode, 0)
        self.assertNotIn("git -C", copied_plan.stdout)
        copied_overview = self.cli(root=extracted)
        self.assertIn("plan sync", copied_overview.stdout)
        self.assertNotIn("run.sh", copied_overview.stdout)
        self.assertEqual(self.cli("doctor", "sync", root=extracted).returncode, 0)


if __name__ == "__main__":
    unittest.main()
