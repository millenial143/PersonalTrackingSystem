"""Standalone deployment tests; no Docker daemon, GPU or model download."""
import argparse
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SOURCE_DIR = Path(__file__).resolve().parents[3] / "services/whisper"
SPEC = importlib.util.spec_from_file_location("configure_whisper", SOURCE_DIR.joinpath("configure.py"))
CONFIGURE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CONFIGURE)


class ConfigureTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="pts-whisper-config-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        for name in ("Dockerfile", "app.py", "requirements.txt"):
            (self.root / name).touch()
        environment = patch.dict(os.environ, {}, clear=True)
        environment.start()
        self.addCleanup(environment.stop)

    def args(self, **overrides):
        values = dict(output=self.root, non_interactive=True, address="192.168.1.50", bind="0.0.0.0",
                      https_port=18001, http_port=18081, project="pts-whisper-test", tls="internal", gpu_device="",
                      engine=None, model=None)
        values.update(overrides)
        return argparse.Namespace(**values)

    def generate(self, args):
        with contextlib.redirect_stdout(io.StringIO()) as output:
            CONFIGURE.generate(args)
        return output.getvalue()

    def files(self):
        return {p.name: p.read_bytes() for p in self.root.iterdir()}

    def test_copied_script_generates_defaults_without_repo(self):
        script = self.root / "configure.py"
        shutil.copyfile(SOURCE_DIR.joinpath("configure.py"), script)
        result = subprocess.run([sys.executable, str(script), "--non-interactive"], check=True,
                                capture_output=True, text=True)
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertEqual(compose["name"], "pts-whisper")
        self.assertEqual(compose["services"]["caddy"]["ports"], ["127.0.0.1:18001:443"])
        self.assertIn("https://localhost:18001", result.stdout)
        self.assertIn("PTS_ASR_ENGINE=openai\nPTS_ASR_MODEL=medium\n", (self.root / "runtime.env").read_text())

    def test_gpu_and_storage_are_isolated_to_whisper_and_context_is_local(self):
        self.generate(self.args())
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertEqual(set(compose["services"]), {"whisper", "caddy"})
        whisper, caddy = compose["services"]["whisper"], compose["services"]["caddy"]
        self.assertEqual(whisper["build"], {"context": ".", "dockerfile": "Dockerfile", "target": "runtime"})
        self.assertEqual(whisper["deploy"]["resources"]["reservations"]["devices"],
                         [{"driver": "nvidia", "capabilities": ["gpu"], "count": 1}])
        self.assertNotIn("ports", whisper)
        self.assertNotIn("deploy", caddy)
        self.assertEqual(whisper["volumes"], ["model-cache:/models"])
        self.assertIn("/tmp:size=768m,mode=1777", whisper["tmpfs"])
        self.assertTrue(whisper["read_only"])
        self.assertEqual(whisper["env_file"], [{"path": "runtime.env", "format": "raw"}])
        self.assertEqual(set(compose["volumes"]), {"model-cache", "caddy-data", "caddy-config"})

    def test_internal_ipv4_ipv6_and_localhost_tls(self):
        for address, site in (("127.0.0.1", "127.0.0.1:443"), ("::1", "[::1]:443"), ("localhost", "localhost:443")):
            with self.subTest(address=address), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                for name in ("Dockerfile", "app.py", "requirements.txt"):
                    (root / name).touch()
                self.generate(self.args(output=root, address=address, bind="::1"))
                caddy = (root / "Caddyfile").read_text()
                self.assertIn(site + " {", caddy)
                self.assertIn("tls internal", caddy)
                if address == "localhost":
                    self.assertNotIn("default_sni", caddy)
                else:
                    self.assertIn(f"default_sni {address}\n", caddy)
                compose = json.loads((root / "compose.yaml").read_text())
                self.assertEqual(compose["services"]["caddy"]["ports"], ["[::1]:18001:443"])

    def test_public_domain_and_selected_gpu(self):
        self.generate(self.args(address="asr.example.com", tls="public", https_port=443, http_port=80, gpu_device="1"))
        compose = json.loads((self.root / "compose.yaml").read_text())
        reservation = compose["services"]["whisper"]["deploy"]["resources"]["reservations"]["devices"][0]
        self.assertEqual(reservation["device_ids"], ["1"])
        self.assertNotIn("count", reservation)
        self.assertEqual(compose["services"]["caddy"]["ports"], ["0.0.0.0:443:443", "0.0.0.0:80:80"])
        caddy = (self.root / "Caddyfile").read_text()
        self.assertNotIn("tls internal", caddy)
        self.assertNotIn("default_sni", caddy)

    def test_invalid_inputs_do_not_write_configuration(self):
        for values in (dict(address="127.0.0.1", tls="public"), dict(address="localhost", tls="public"),
                       dict(address="host\nadmin off"), dict(bind="host"), dict(https_port=0),
                       dict(https_port=18081), dict(project="bad name"), dict(gpu_device="0,1"),
                       dict(engine="unknown"), dict(model="turbo")):
            with self.subTest(values=values), self.assertRaises(ValueError):
                self.generate(self.args(**values))
            self.assertFalse((self.root / "compose.yaml").exists())

    def test_key_is_literal_not_printed_and_normal_permissions(self):
        ordinary = self.root / "ordinary.txt"
        ordinary.write_text("test")
        key = "a$variable#quote'\"\\literal"
        with patch.dict(os.environ, {"PTS_ASR_KEY": key}), patch.object(CONFIGURE.os, "fchmod", side_effect=AssertionError("no chmod")):
            output = self.generate(self.args())
        self.assertNotIn(key, output)
        self.assertEqual((self.root / "runtime.env").read_text(), f"PTS_ASR_KEY={key}\nPTS_MODEL_DIR=/models\nPTS_ASR_ENGINE=openai\nPTS_ASR_MODEL=medium\nPTS_GPU_MODE=dedicated\nPTS_GPU_IDLE_SECONDS=10\nPTS_GPU_WAIT_SECONDS=30\nPTS_GPU_STOP_SECONDS=30\n")
        self.assertEqual(stat.S_IMODE((self.root / "runtime.env").stat().st_mode), stat.S_IMODE(ordinary.stat().st_mode))

    def test_generated_key_and_project_survive_regeneration(self):
        self.generate(self.args(project="my-whisper"))
        old_key = CONFIGURE.configured_key(self.root)
        self.assertGreaterEqual(len(old_key), 32)
        with patch("builtins.input", return_value="y"):
            output = self.generate(self.args(project=None, https_port=18002))
        self.assertEqual(CONFIGURE.configured_key(self.root), old_key)
        self.assertNotIn(old_key, output)
        self.assertEqual(json.loads((self.root / "compose.yaml").read_text())["name"], "my-whisper")

    def test_explicit_key_rotation_and_empty_value_rejected(self):
        self.generate(self.args())
        with patch("builtins.input", return_value="y"), patch.dict(os.environ, {"PTS_ASR_KEY": "rotated-key"}):
            self.generate(self.args())
        self.assertEqual(CONFIGURE.configured_key(self.root), "rotated-key")
        before = self.files()
        with patch("builtins.input", return_value="y"), patch.dict(os.environ, {"PTS_ASR_KEY": ""}), self.assertRaises(ValueError):
            self.generate(self.args())
        self.assertEqual(self.files(), before)

    def test_engine_and_model_can_change_without_losing_key_or_old_choices(self):
        self.generate(self.args(engine="faster", model="small"))
        original_key = CONFIGURE.configured_key(self.root)
        with patch("builtins.input", return_value="y"):
            self.generate(self.args())
        runtime = (self.root / "runtime.env").read_text()
        self.assertIn("PTS_ASR_ENGINE=faster\nPTS_ASR_MODEL=small\n", runtime)
        self.assertEqual(CONFIGURE.configured_key(self.root), original_key)
        with patch("builtins.input", return_value="y"):
            output = self.generate(self.args(engine="openai", model="large-v3"))
        self.assertIn("PTS_ASR_ENGINE=openai\nPTS_ASR_MODEL=large-v3\n", (self.root / "runtime.env").read_text())
        self.assertEqual(CONFIGURE.configured_key(self.root), original_key)
        self.assertIn("docker compose up -d --force-recreate", output)

    def test_legacy_config_without_engine_and_model_uses_new_defaults(self):
        self.generate(self.args())
        (self.root / "runtime.env").write_text("PTS_ASR_KEY=preserved\nPTS_MODEL_DIR=/models\n")
        with patch("builtins.input", return_value="y"):
            self.generate(self.args())
        self.assertEqual(CONFIGURE.configured_key(self.root), "preserved")
        self.assertIn("PTS_ASR_ENGINE=openai\nPTS_ASR_MODEL=medium\n", (self.root / "runtime.env").read_text())

    def test_cli_selects_faster_tiny_in_copied_folder(self):
        script = self.root / "configure.py"
        shutil.copyfile(SOURCE_DIR.joinpath("configure.py"), script)
        subprocess.run([sys.executable, str(script), "--non-interactive", "--engine", "faster", "--model", "tiny"],
                       check=True, capture_output=True, text=True)
        self.assertIn("PTS_ASR_ENGINE=faster\nPTS_ASR_MODEL=tiny\n", (self.root / "runtime.env").read_text())

    def test_interactive_engine_model_choices_and_blank_keep_defaults(self):
        with patch("builtins.input", side_effect=["", "", "", "", "faster", "base", "", ""]), patch.object(CONFIGURE.getpass, "getpass", return_value=""):
            self.generate(self.args(non_interactive=False))
        self.assertIn("PTS_ASR_ENGINE=faster\nPTS_ASR_MODEL=base\n", (self.root / "runtime.env").read_text())
        with patch("builtins.input", side_effect=["y", "", "", "", "", "", "", "", ""]), patch.object(CONFIGURE.getpass, "getpass", return_value=""):
            self.generate(self.args(non_interactive=False))
        self.assertIn("PTS_ASR_ENGINE=faster\nPTS_ASR_MODEL=base\n", (self.root / "runtime.env").read_text())

    def test_shared_gpu_explicit_init_and_stable_existing_state(self):
        from gpu_state import GpuState
        state = self.root / "gpu"
        args = self.args(gpu_mode="shared", gpu_state_dir=str(state), init_gpu_state=True)
        self.generate(args)
        compose = json.loads((self.root / "compose.yaml").read_text())
        service = compose["services"]["whisper"]
        self.assertTrue(service["init"])
        self.assertEqual(service["user"], f"{os.getuid()}:{os.getgid()}")
        self.assertEqual(service["volumes"][1]["source"], str(state))
        self.assertFalse(service["volumes"][1]["bind"]["create_host_path"])
        owner = GpuState(state, "llm").open()
        lease = owner.try_acquire()
        owner.close()
        with patch("builtins.input", return_value="y"):
            self.generate(self.args(gpu_mode=None))
        self.assertEqual(GpuState(state, "whisper").snapshot()["generation"], lease["generation"])
        self.assertEqual(GpuState(state, "whisper").snapshot()["owner"], "llm")
        self.assertIn("PTS_GPU_MODE=shared", (self.root / "runtime.env").read_text())

    def test_shared_state_needs_explicit_initialization(self):
        with self.assertRaisesRegex(ValueError, "ещё не инициализирован"):
            self.generate(self.args(gpu_mode="shared", gpu_state_dir=str(self.root / "missing")))
        self.assertFalse((self.root / "compose.yaml").exists())
        with self.assertRaises(ValueError):
            self.generate(self.args(gpu_mode="shared", gpu_state_dir="relative", init_gpu_state=True))

    def test_interactive_retries_only_invalid_fields_and_hidden_key(self):
        answers = ["https://bad", "192.168.1.55", "bad-ip", "0.0.0.0", "NaN", "70000", "18002",
                   "bad-tls", "internal", "bad-engine", "faster", "bad-model", "small", "0,1", "0", "bad-mode", "dedicated"]
        with patch("builtins.input", side_effect=answers) as prompts, patch.object(CONFIGURE.getpass, "getpass", side_effect=["bad secret", "valid-secret"]):
            output = self.generate(self.args(non_interactive=False))
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertEqual(compose["services"]["caddy"]["ports"], ["0.0.0.0:18002:443"])
        self.assertIn("192.168.1.55:443", (self.root / "Caddyfile").read_text())
        self.assertIn("PTS_ASR_ENGINE=faster\nPTS_ASR_MODEL=small", (self.root / "runtime.env").read_text())
        self.assertEqual(CONFIGURE.configured_key(self.root), "valid-secret")
        self.assertEqual(len(prompts.call_args_list), len(answers))
        self.assertNotIn("bad secret", output)
        self.assertNotIn("valid-secret", output)

    def test_interactive_public_domain_and_http_port_retry(self):
        answers = ["", "", "", "public", "localhost", "asr.example.com", "18001", "not-port", "80", "", "", "", ""]
        with patch("builtins.input", side_effect=answers), patch.object(CONFIGURE.getpass, "getpass", return_value=""):
            self.generate(self.args(non_interactive=False))
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertIn("0.0.0.0:80:80", compose["services"]["caddy"]["ports"])
        self.assertIn("asr.example.com", (self.root / "Caddyfile").read_text())

    def test_interactive_new_gpu_directory_offers_explicit_initialization(self):
        state = self.root / "gpu"
        answers = ["", "", "", "", "", "", "", "shared", "relative", str(state), "y"]
        with patch("builtins.input", side_effect=answers), patch.object(CONFIGURE.getpass, "getpass", return_value=""):
            output = self.generate(self.args(non_interactive=False))
        self.assertIn("Это новый каталог GPU", output)
        self.assertEqual(json.loads((state / "state.json").read_text())["owner"], "free")
        self.assertIn("PTS_GPU_MODE=shared", (self.root / "runtime.env").read_text())

    def test_declined_init_then_valid_existing_path_keeps_answers(self):
        from gpu_state import initialize
        valid = self.root / "valid"; initialize(valid)
        fresh = self.root / "fresh"
        answers = ["", "", "", "", "", "", "", "shared", str(fresh), "n", str(valid)]
        with patch("builtins.input", side_effect=answers), patch.object(CONFIGURE.getpass, "getpass", return_value=""):
            self.generate(self.args(non_interactive=False))
        self.assertFalse(fresh.exists())
        self.assertIn(str(valid), (self.root / "runtime.env").read_text())

    def test_missing_corrupt_or_unwritable_existing_state_never_reset(self):
        from gpu_state import initialize
        state = self.root / "gpu"; initialize(state)
        original = (state / "state.json").read_bytes()
        (state / "whisper.instance.lock").unlink()
        with self.assertRaisesRegex(ValueError, "отсутствуют файлы"):
            CONFIGURE.shared_directory(str(state), "0", initialize_allowed=True)
        self.assertEqual((state / "state.json").read_bytes(), original)
        self.assertFalse((state / "whisper.instance.lock").exists())
        (state / "whisper.instance.lock").touch()
        (state / "state.json").write_text("corrupt")
        with self.assertRaisesRegex(ValueError, "повреждено"):
            CONFIGURE.shared_directory(str(state), "0", initialize_allowed=True)
        self.assertEqual((state / "state.json").read_text(), "corrupt")
        (state / "state.json").write_bytes(original)
        with patch.object(CONFIGURE.os, "access", return_value=False), self.assertRaisesRegex(ValueError, "UID:GID"):
            CONFIGURE.shared_directory(str(state), "0")
        self.assertEqual((state / "state.json").read_bytes(), original)

    def test_interactive_bad_state_retries_path_without_reset(self):
        from gpu_state import initialize
        bad = self.root / "bad"; initialize(bad)
        good = self.root / "good"; initialize(good)
        (bad / "state.json").write_text("corrupt")
        answers = ["", "", "", "", "", "", "", "shared", str(bad), str(good)]
        with patch("builtins.input", side_effect=answers), patch.object(CONFIGURE.getpass, "getpass", return_value=""):
            output = self.generate(self.args(non_interactive=False))
        self.assertIn("повреждено", output)
        self.assertEqual((bad / "state.json").read_text(), "corrupt")
        self.assertIn(str(good), (self.root / "runtime.env").read_text())

    def test_eof_and_interrupt_escape_prompt_without_configuration_changes(self):
        for exception in (EOFError, KeyboardInterrupt):
            with patch("builtins.input", side_effect=["bad-address/", exception]), self.assertRaises(exception):
                self.generate(self.args(non_interactive=False))
            self.assertFalse((self.root / "compose.yaml").exists())

    def test_invalid_saved_selection_can_be_corrected_interactively(self):
        (self.root / "runtime.env").write_text("PTS_ASR_ENGINE=bad\nPTS_ASR_MODEL=bad\nPTS_GPU_MODE=bad\n")
        answers = ["y", "", "", "", "", "openai", "medium", "", "dedicated"]
        with patch("builtins.input", side_effect=answers), patch.object(CONFIGURE.getpass, "getpass", return_value=""):
            self.generate(self.args(non_interactive=False))
        self.assertIn("PTS_ASR_ENGINE=openai", (self.root / "runtime.env").read_text())

    def test_invalid_numeric_ip_and_noninteractive_missing_state_are_explained(self):
        with self.assertRaisesRegex(ValueError, "IPv4"):
            CONFIGURE.server_address("999.999.999.999")
        script = self.root / "configure.py"
        shutil.copyfile(SOURCE_DIR.joinpath("configure.py"), script)
        shutil.copyfile(SOURCE_DIR.joinpath("gpu_state.py"), self.root / "gpu_state.py")
        result = subprocess.run([sys.executable, str(script), "--non-interactive", "--gpu-mode", "shared",
                                 "--gpu-state-dir", str(self.root / "fresh")], capture_output=True, text=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn("--init-gpu-state", result.stderr)
        self.assertNotIn("Traceback", result.stderr)
        self.assertFalse((self.root / "fresh").exists())
        self.assertFalse((self.root / "compose.yaml").exists())

    def test_partial_failed_initialization_is_retained_and_never_retried_as_new(self):
        import gpu_state
        state = self.root / "partial"
        def fail(directory, _gpu_id):
            directory.mkdir()
            (directory / "transition.lock").touch()
            raise PermissionError("synthetic failure")
        with patch.object(gpu_state, "initialize", side_effect=fail), self.assertRaisesRegex(ValueError, "прав"):
            CONFIGURE.shared_directory(str(state), "0", initialize_allowed=True)
        self.assertTrue((state / "transition.lock").exists())
        with patch.object(gpu_state, "initialize") as initializer, self.assertRaisesRegex(ValueError, "отсутствуют файлы"):
            CONFIGURE.shared_directory(str(state), "0", initialize_allowed=True)
        initializer.assert_not_called()

    def test_overwrite_requires_exact_y_even_non_interactive(self):
        self.generate(self.args())
        before = self.files()
        for answer in ("", "n", "yes", EOFError()):
            kwargs = {"side_effect": answer} if isinstance(answer, Exception) else {"return_value": answer}
            with patch("builtins.input", **kwargs) as prompt:
                output = self.generate(self.args(https_port=18002))
            prompt.assert_called_once()
            self.assertIn("Настройка отменена", output)
            self.assertEqual(self.files(), before)

    def test_confirmed_overwrite_replaces_files(self):
        self.generate(self.args())
        with patch("builtins.input", return_value=" y "):
            output = self.generate(self.args(https_port=18002))
        self.assertIn("будут перезаписаны", output)
        self.assertEqual(json.loads((self.root / "compose.yaml").read_text())["services"]["caddy"]["ports"], ["0.0.0.0:18002:443"])
        self.assertFalse(any(p.name.startswith(".configure-") for p in self.root.iterdir()))

    def test_replacement_failure_rolls_back_original_files(self):
        self.generate(self.args())
        before = self.files()
        replace = CONFIGURE.os.replace

        def fail_caddy(source, destination):
            if Path(destination) == self.root / "Caddyfile" and Path(source).parent.name.startswith(".configure-"):
                raise OSError("replacement failure")
            return replace(source, destination)

        with patch("builtins.input", return_value="y"), patch.object(CONFIGURE.os, "replace", side_effect=fail_caddy):
            with self.assertRaisesRegex(OSError, "replacement failure"):
                self.generate(self.args())
        self.assertEqual(self.files(), before)

    def test_staging_failure_leaves_original_files(self):
        self.generate(self.args())
        before = self.files()
        write_new = CONFIGURE.write_new

        def fail_compose(path, data):
            if path.name == "compose.yaml":
                raise OSError("write failure")
            return write_new(path, data)

        with patch("builtins.input", return_value="y"), patch.object(CONFIGURE, "write_new", side_effect=fail_compose):
            with self.assertRaisesRegex(OSError, "write failure"):
                self.generate(self.args())
        self.assertEqual(self.files(), before)

    def test_symlink_and_ambiguous_project_are_rejected(self):
        target = self.root / "other.txt"
        target.write_text("unchanged")
        (self.root / "compose.yaml").symlink_to(target)
        with self.assertRaisesRegex(ValueError, "обычным файлом"):
            self.generate(self.args())
        self.assertEqual(target.read_text(), "unchanged")
        (self.root / "compose.yaml").unlink()
        (self.root / "compose.yaml").write_text("services: {}\n")
        with self.assertRaisesRegex(ValueError, "имя существующего"):
            self.generate(self.args(project=None))


if __name__ == "__main__":
    unittest.main()
