"""Bounded deployment tests: temporary files, no live Docker API or user logs."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SOURCE_DIR = Path(__file__).resolve().parents[3] / "services/dozzle"
SPEC = importlib.util.spec_from_file_location("configure_dozzle", SOURCE_DIR.joinpath("configure.py"))
CONFIG = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CONFIG)


class ConfigureTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="pts-dozzle-config-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        for name in ("compose.server.yaml", "compose.agent.yaml", "compose.setup.yaml", "configure.py"):
            shutil.copyfile(SOURCE_DIR.joinpath(name), self.root / name)

    def config(self, mode="server", **overrides):
        result = dict(mode=mode, project="test-dozzle", bind="127.0.0.1", actions=True)
        if mode == "server":
            result.update(address="localhost", tls="internal", https_port=18003, http_port=80,
                          local_socket=True, agents="", username="admin")
        else:
            result.update(agent_port=17007)
        result.update(overrides)
        return result

    def render(self, **overrides):
        return CONFIG.render(self.config(**overrides), templates=self.root)

    def test_isolated_copy_and_help(self):
        result = subprocess.run([sys.executable, str(self.root / "configure.py"), "--help"],
                                capture_output=True, text=True, check=True, cwd=self.root)
        self.assertIn("server,agent", result.stdout)
        self.assertFalse((self.root / "compose.yaml").exists())

    def test_preflight_missing_cli_stops_without_running_commands(self):
        with patch.object(CONFIG.shutil, "which", return_value=None), patch.object(CONFIG.subprocess, "run") as run:
            with self.assertRaisesRegex(ValueError, "Команда docker не найдена"):
                CONFIG.docker_preflight()
        run.assert_not_called()

    def test_preflight_daemon_access_and_missing_compose_have_safe_actionable_errors(self):
        success = subprocess.CompletedProcess([], 0, b"docker-version", b"")
        for error, expected, missing_compose in (
                (b"permission denied at unix socket: SECRET", "Нет доступа к Docker", False),
                (b"Cannot connect to the Docker daemon: SECRET", "Docker daemon недоступен", False),
                (b"dial unix /var/run/docker.sock: connect: no such file or directory SECRET", "Docker daemon недоступен", False),
                (b"docker: 'compose' is not a docker command: SECRET", "docker compose version", True),
                (b"unexpected daemon error SECRET", "docker info", False)):
            failure = subprocess.CompletedProcess([], 1, b"", error)
            responses = [success, failure] if missing_compose else [failure]
            with self.subTest(error=error), patch.object(CONFIG.shutil, "which", return_value="/usr/bin/docker"), patch.object(CONFIG.subprocess, "run", side_effect=responses) as run:
                with self.assertRaises(ValueError) as raised:
                    CONFIG.docker_preflight()
                self.assertIn(expected, str(raised.exception))
                self.assertNotIn("SECRET", str(raised.exception))
                self.assertEqual(len(run.call_args_list), 2 if missing_compose else 1)

    def test_preflight_checks_compose_without_requiring_local_image_or_pulling(self):
        success = subprocess.CompletedProcess([], 0, b"id", b"")
        with patch.object(CONFIG.shutil, "which", return_value="/usr/bin/docker"), patch.object(CONFIG.subprocess, "run", return_value=success) as run:
            CONFIG.docker_preflight()
        self.assertEqual([call.args[0] for call in run.call_args_list], [
            ["docker", "info", "--format", "{{.ServerVersion}}"],
            ["docker", "compose", "version", "--short"]])
        self.assertTrue(all(call.kwargs["timeout"] == 15 for call in run.call_args_list))

    def test_preflight_timeout_and_launch_errors_do_not_echo_external_text(self):
        for error, expected in ((subprocess.TimeoutExpired("SECRET", 15, stderr=b"SECRET"), "Docker не ответил"),
                                (OSError("SECRET"), "Не удалось запустить docker")):
            with self.subTest(error=type(error).__name__), patch.object(CONFIG.shutil, "which", return_value="/usr/bin/docker"), patch.object(CONFIG.subprocess, "run", side_effect=error):
                with self.assertRaises(ValueError) as raised:
                    CONFIG.docker_preflight()
                self.assertIn(expected, str(raised.exception))
                self.assertNotIn("SECRET", str(raised.exception))

    def test_preflight_failure_precedes_settings_and_password_for_both_roles(self):
        for mode in ("server", "agent"):
            with self.subTest(mode=mode), patch.object(CONFIG, "ROOT", self.root), patch.object(CONFIG, "docker_preflight", side_effect=ValueError("Docker Compose недоступен")) as preflight, patch.object(CONFIG, "settings") as settings, patch.object(CONFIG, "credentials") as credentials, contextlib.redirect_stdout(io.StringIO()) as output:
                self.assertEqual(CONFIG.main([mode]), 1)
                preflight.assert_called_once_with()
                settings.assert_not_called()
                credentials.assert_not_called()
                self.assertIn("Docker Compose недоступен", output.getvalue())
                self.assertFalse((self.root / "compose.yaml").exists())
                self.assertFalse((self.root / "certs").exists())

    def test_server_is_https_authenticated_persistent_and_shell_disabled(self):
        files = self.render()
        compose = json.loads(files["compose.yaml"])
        dozzle = compose["services"]["dozzle"]
        self.assertNotIn("ports", dozzle)
        self.assertEqual(dozzle["image"], CONFIG.IMAGE)
        self.assertEqual(dozzle["environment"]["DOZZLE_AUTH_PROVIDER"], "simple")
        self.assertEqual(dozzle["environment"]["DOZZLE_ENABLE_SHELL"], "false")
        self.assertIn("dozzle-data:/data", dozzle["volumes"])
        mounts = {v["target"]: v for v in dozzle["volumes"] if isinstance(v, dict)}
        for target in ("/data/users.yml", "/dozzle_cert.pem", "/dozzle_key.pem"):
            self.assertTrue(mounts[target]["read_only"])
            self.assertFalse(mounts[target]["bind"]["create_host_path"])
        self.assertEqual(compose["services"]["caddy"]["ports"], ["127.0.0.1:18003:443"])
        self.assertIn(b"tls internal", files["Caddyfile"])
        self.assertNotIn("DOZZLE_FILTER", dozzle["environment"])

    def test_remote_only_server_and_explicit_read_only_agent(self):
        files = self.render(local_socket=False, agents="model.lan:17007,[fd00::2]:7007", actions=False)
        dozzle = json.loads(files["compose.yaml"])["services"]["dozzle"]
        self.assertEqual(dozzle["environment"]["DOZZLE_REMOTE_AGENT"], "model.lan:17007,[fd00::2]:7007")
        self.assertFalse(any(isinstance(v, dict) and v["target"] == "/var/run/docker.sock" for v in dozzle["volumes"]))
        agent = json.loads(CONFIG.render(self.config("agent", actions=False, bind="::1"), self.root)["compose.yaml"])
        service = agent["services"]["dozzle-agent"]
        self.assertEqual(set(agent["services"]), {"dozzle-agent"})
        self.assertEqual(service["command"], ["agent"])
        self.assertEqual(service["ports"], ["[::1]:17007:7007"])
        self.assertEqual(service["environment"]["DOZZLE_ENABLE_ACTIONS"], "false")
        self.assertEqual(service["environment"]["DOZZLE_ENABLE_SHELL"], "false")

    def test_public_domain_and_ip_tls(self):
        files = self.render(tls="public", address="logs.example.com", https_port=443, bind="0.0.0.0")
        self.assertNotIn(b"tls internal", files["Caddyfile"])
        self.assertEqual(json.loads(files["compose.yaml"])["services"]["caddy"]["ports"],
                         ["0.0.0.0:443:443", "0.0.0.0:80:80"])
        for address, expected in (("192.168.1.10", "192.168.1.10"), ("fd00::1", "[fd00::1]")):
            with self.subTest(address=address):
                caddy = self.render(address=address)["Caddyfile"].decode()
                self.assertIn(f"default_sni {address}", caddy)
                self.assertIn(f"https://{expected}:443", caddy)

    def test_invalid_inputs_and_syntax_injection_rejected_before_write(self):
        for overrides in (dict(address="host\n}\nadmin off"), dict(address="a{b}"), dict(address="$ENV"),
                          dict(bind="host"), dict(bind="127.0.0.1:123"), dict(project="bad\nname"),
                          dict(https_port=0), dict(https_port="123\nports:"), dict(https_port=True),
                          dict(agents="https://host:7007"), dict(agents="host:7007|inject"),
                          dict(agents="a:65536"), dict(agents="a:7007,,b:7007"),
                          dict(local_socket=False, agents=""), dict(tls="public", address="127.0.0.1"),
                          dict(tls="public", address="localhost"), dict(tls="public", address="logs.local"),
                          dict(tls="public", address="logs.example.com", https_port=80), dict(actions="false")):
            with self.subTest(overrides=overrides), self.assertRaises(ValueError):
                self.render(**overrides)
        self.assertFalse((self.root / "compose.yaml").exists())

    def test_interactive_validation_retries_and_clear_agents(self):
        with patch("builtins.input", side_effect=["wrong", "0", "17007"]), contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(CONFIG.ask("port", 7007, CONFIG.port), 17007)
        self.assertEqual(output.getvalue().count("Ошибка"), 2)
        self.assertEqual(CONFIG.agents("-"), "")
        self.assertEqual(CONFIG.agents("h:7007,h:7007"), "h:7007")

    def test_overwrite_requires_literal_y_no_mutation_on_cancel(self):
        (self.root / "compose.yaml").write_bytes(b"old")
        for answer in ("", "yes", "n", "something"):
            with self.subTest(answer=answer), patch("builtins.input", return_value=answer), patch.object(CONFIG, "ROOT", self.root), contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(CONFIG.main(["server"]), 0)
                self.assertEqual((self.root / "compose.yaml").read_bytes(), b"old")
                self.assertFalse((self.root / "backups").exists())
        with patch("builtins.input", return_value="y"), contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(CONFIG.confirm_overwrite(self.root))

    def test_backup_contains_secrets_and_old_config_without_chmod_requirement(self):
        CONFIG.install_files(self.root, {"compose.yaml": b"old", "certs/dozzle_key.pem": b"old secret"})
        with patch.object(CONFIG.os, "chmod", side_effect=AssertionError("no chmod")):
            backup = CONFIG.install_files(self.root, {"compose.yaml": b"new", "certs/dozzle_key.pem": b"new secret"})
        self.assertEqual((backup / "compose.yaml").read_bytes(), b"old")
        self.assertEqual((backup / "certs/dozzle_key.pem").read_bytes(), b"old secret")
        self.assertEqual((self.root / "compose.yaml").read_bytes(), b"new")

    def test_umask_applied_and_restored_even_on_failure(self):
        with patch.object(CONFIG.os, "umask", side_effect=[0o022, 0o077]) as mask:
            CONFIG.install_files(self.root, {"users.yml": b"hash"})
        self.assertEqual(mask.call_args_list[0].args, (0o077,))
        self.assertEqual(mask.call_args_list[1].args, (0o022,))
        with patch.object(CONFIG.os, "umask", side_effect=[0o027, 0o077]) as mask, patch.object(CONFIG, "_install_files", side_effect=OSError("fail")), self.assertRaises(OSError):
            CONFIG.install_files(self.root, {"users.yml": b"hash"})
        self.assertEqual(mask.call_args_list[-1].args, (0o027,))

    def test_failed_partial_install_restores_old_and_removes_new_files(self):
        CONFIG.install_files(self.root, {"compose.yaml": b"old"})
        original = CONFIG.os.replace
        count = 0

        def fail_third(source, destination):
            nonlocal count
            count += 1
            if count == 3:
                raise OSError("simulated full disk")
            return original(source, destination)

        with patch.object(CONFIG.os, "replace", side_effect=fail_third), self.assertRaises(OSError):
            CONFIG.install_files(self.root, {"compose.yaml": b"new", "Caddyfile": b"new", "users.yml": b"hash"})
        self.assertEqual((self.root / "compose.yaml").read_bytes(), b"old")
        self.assertFalse((self.root / "Caddyfile").exists())
        self.assertFalse((self.root / "users.yml").exists())
        self.assertEqual(len(list((self.root / "backups").glob("*/compose.yaml"))), 1)

    def test_symlinks_are_not_overwritten(self):
        target = self.root / "target"
        target.write_bytes(b"preserve")
        (self.root / "users.yml").symlink_to(target)
        with self.assertRaises(ValueError):
            CONFIG.install_files(self.root, {"users.yml": b"new"})
        self.assertEqual(target.read_bytes(), b"preserve")

    def test_password_only_stdin_bcrypt_only_and_role_scope(self):
        password = "secret$()withquotes'123"
        generated = b"users:\n  admin:\n    password: $2a$11$" + b"a" * 53 + b"\n"
        with patch.object(CONFIG, "ROOT", self.root), patch.object(CONFIG.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, generated, b"")) as run, contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(CONFIG.generate_users("admin", password), generated)
        command = run.call_args.args[0]
        self.assertNotIn(password, str(command))
        self.assertNotIn("--password", command)
        self.assertEqual(command, ["docker", "compose", "-f", str(self.root / "compose.setup.yaml"), "-p", CONFIG.SETUP_PROJECT,
                                   "run", "--rm", "--no-deps", "-T", "--pull", "missing", CONFIG.SETUP_SERVICE,
                                   "generate", "admin", "--user-roles", "actions,download"])
        self.assertEqual(run.call_args.kwargs["input"], (password + "\n").encode())
        self.assertIn("Для создания хеша пароля", output.getvalue())
        self.assertIn("если её нет", output.getvalue())
        self.assertNotIn(password, output.getvalue())

    def test_setup_service_has_no_access_to_user_stack_or_secrets(self):
        compose = json.loads((self.root / "compose.setup.yaml").read_text())
        self.assertEqual(set(compose["services"]), {CONFIG.SETUP_SERVICE})
        service = compose["services"][CONFIG.SETUP_SERVICE]
        self.assertEqual(service["image"], CONFIG.IMAGE)
        self.assertEqual(service["network_mode"], "none")
        self.assertTrue(service["stdin_open"])
        self.assertFalse(service["tty"])
        self.assertEqual(service["environment"], {"DOZZLE_NO_ANALYTICS": "true"})
        for key in ("ports", "volumes", "secrets", "depends_on", "networks", "build", "env_file"):
            self.assertNotIn(key, service)
        for key in ("networks", "volumes", "secrets"):
            self.assertNotIn(key, compose)

    def test_external_error_never_echoes_password_and_bad_hash_rejected(self):
        secret = "secret_password_123"
        valid_hash = b"users:\n  admin:\n    password: $2a$11$" + b"a" * 53 + b"\n"
        for code, output in ((1, secret.encode()), (0, b"users:\n  admin:\n    password: plaintext"), (0, valid_hash + secret.encode())):
            with self.subTest(code=code), patch.object(CONFIG.subprocess, "run", return_value=subprocess.CompletedProcess([], code, output, secret.encode())), contextlib.redirect_stdout(io.StringIO()):
                with self.assertRaises(ValueError) as error:
                    CONFIG.generate_users("admin", secret)
                self.assertNotIn(secret, str(error.exception))
        for password in ("short", "a" * 73, "a" * 20 + "\n", "я" * 37):
            with self.subTest(length=len(password)), self.assertRaises(ValueError), patch.object(CONFIG.subprocess, "run") as run:
                CONFIG.generate_users("admin", password)
                run.assert_not_called()

    def test_compose_generator_error_classification_is_safe(self):
        for error, expected in ((b"failed to resolve reference SECRET", "Не удалось загрузить " + CONFIG.IMAGE),
                                (b"permission denied SECRET", "Генератору недоступен Docker"),
                                (b"unknown flag: SECRET", "Обновите Compose"),
                                (b"arbitrary failure SECRET", "docker compose version")):
            with self.subTest(error=error), patch.object(CONFIG.subprocess, "run", return_value=subprocess.CompletedProcess([], 1, b"", error)), contextlib.redirect_stdout(io.StringIO()) as output:
                with self.assertRaises(ValueError) as raised:
                    CONFIG.generate_users("admin", "secret_password_123")
                self.assertIn(expected, str(raised.exception))
                self.assertNotIn("SECRET", str(raised.exception))
                self.assertNotIn("SECRET", output.getvalue())
                self.assertNotIn("secret_password_123", output.getvalue())
        with patch.object(CONFIG.subprocess, "run", side_effect=OSError("SECRET")), contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaises(ValueError) as raised:
                CONFIG.generate_users("admin", "secret_password_123")
        self.assertIn("Не удалось запустить генератор", str(raised.exception))
        self.assertNotIn("SECRET", str(raised.exception))

    def test_existing_auth_preserved(self):
        (self.root / "users.yml").write_bytes(b"existing hash")
        (self.root / "configuration.json").write_text(json.dumps(self.config()))
        with patch("builtins.input", return_value="n"), patch.object(CONFIG, "generate_users") as generate:
            self.assertEqual(CONFIG.credentials(self.root, self.config()), b"existing hash")
            generate.assert_not_called()

    @unittest.skipUnless(shutil.which("openssl"), "OpenSSL not installed")
    def test_real_certificate_pair_unique_reused_imported_and_mismatch_rejected(self):
        first = CONFIG.certificate_files(self.root, "server")
        second = CONFIG.certificate_files(self.root, "server")
        self.assertNotEqual(first["certs/dozzle_key.pem"], second["certs/dozzle_key.pem"])
        CONFIG.install_files(self.root, first)
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(CONFIG.certificate_files(self.root, "server"), first)
        other = self.root / "other"
        other.mkdir()
        with patch("builtins.input", side_effect=[str(self.root / "certs/dozzle_cert.pem"), str(self.root / "certs/dozzle_key.pem")]), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(CONFIG.certificate_files(other, "agent"), first)
        (self.root / "certs/dozzle_key.pem").write_bytes(second["certs/dozzle_key.pem"])
        with self.assertRaises(ValueError):
            CONFIG.check_pair(self.root / "certs/dozzle_cert.pem", self.root / "certs/dozzle_key.pem")

    def test_incomplete_pair_is_not_silently_rotated(self):
        (self.root / "certs").mkdir()
        (self.root / "certs/dozzle_cert.pem").write_bytes(b"recover me")
        with self.assertRaises(ValueError), patch.object(CONFIG.subprocess, "run") as run:
            CONFIG.certificate_files(self.root, "server")
        run.assert_not_called()
        self.assertEqual((self.root / "certs/dozzle_cert.pem").read_bytes(), b"recover me")

    @unittest.skipUnless(shutil.which("docker"), "Docker CLI not installed")
    def test_generated_compose_config_offline_for_both_roles(self):
        probe = subprocess.run(["docker", "compose", "version"], capture_output=True)
        if probe.returncode:
            self.skipTest("Compose plugin not installed")
        for mode, overrides in (("server", {}), ("server", {"local_socket": False, "agents": "model.lan:17007"}),
                                ("server", {"tls": "public", "address": "logs.example.com", "https_port": 443}),
                                ("agent", {"actions": False, "bind": "::1"})):
            with self.subTest(mode=mode, overrides=overrides):
                files = CONFIG.render(self.config(mode, **overrides), self.root)
                CONFIG.install_files(self.root, files)
                result = subprocess.run(["docker", "compose", "-f", str(self.root / "compose.yaml"), "config", "--format", "json"],
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                parsed = json.loads(result.stdout)
                service = parsed["services"]["dozzle" if mode == "server" else "dozzle-agent"]
                self.assertEqual(service["environment"]["DOZZLE_ENABLE_SHELL"], "false")
        result = subprocess.run(["docker", "compose", "-f", str(self.root / "compose.setup.yaml"), "config", "--format", "json"],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        setup = json.loads(result.stdout)
        self.assertEqual(set(setup["services"]), {CONFIG.SETUP_SERVICE})
        self.assertEqual(setup["services"][CONFIG.SETUP_SERVICE]["network_mode"], "none")
        self.assertFalse(setup.get("networks"))


if __name__ == "__main__":
    unittest.main()
