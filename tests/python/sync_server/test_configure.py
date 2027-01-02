"""Small deployment-generation tests; no Docker daemon or model installation."""
import argparse
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import stat
import ssl
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SOURCE_DIR = Path(__file__).resolve().parents[3] / "services/sync-server"
SPEC = importlib.util.spec_from_file_location("configure_sync", SOURCE_DIR.joinpath("configure.py"))
CONFIGURE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CONFIGURE)


class ConfigureTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="pts-sync-config-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        (self.root / "Dockerfile").touch()
        (self.root / "Cargo.toml").touch()
        self.processor_fixture()

    def args(self, **overrides):
        values = dict(output=self.root, non_interactive=True, address="192.168.1.50", bind="0.0.0.0", https_port=18000,
                      http_port=18080, project="pts-sync-test", tls="internal", asr_url="", llm_url="",
                      allow_processing_http=False, processing_ca=None, asr_ca=None, llm_ca=None)
        values.update(overrides)
        return argparse.Namespace(**values)

    def generate(self, args):
        with contextlib.redirect_stdout(io.StringIO()) as output:
            CONFIGURE.generate(args)
        return output.getvalue()

    def test_default_processor_gpu_and_timeout_settings(self):
        with patch.dict(os.environ, {"PTS_LLM_KEY": "key"}, clear=True):
            self.generate(self.args(llm_url="https://llm.example", llm_protocol="processor", gpu_mode="shared", llm_timeout_seconds=1900))
        env = (self.root / "runtime.env").read_text()
        for entry in ("PTS_GPU_MODE=shared", "PTS_LLM_TIMEOUT_SECONDS=1900"):
            self.assertIn(entry + "\n", env)

    def test_invalid_llm_settings_do_not_write_configuration(self):
        for settings in ({"llm_protocol": "auto"}, {"gpu_mode": "unknown"}, {"llm_timeout_seconds": 0}):
            with self.subTest(settings=settings), self.assertRaises(ValueError):
                self.generate(self.args(**settings))
            self.assertFalse((self.root / "runtime.env").exists())

    def test_interactive_invalid_fields_retry_locally_without_replaying_answers(self):
        ca = self.ca_file("valid.crt")
        bad_ca = self.root / "invalid.crt"
        bad_ca.write_text("not a certificate")
        answers = [
            "https://bad-address", "192.168.1.50",  # address
            "bad-ip", "0.0.0.0",                 # bind
            "not-int", "70000", "18000",        # HTTPS port
            "bad-tls", "internal",                # TLS
            "ftp://bad", "https://asr.example",   # ASR origin
            "invalid", "https://llm.example",    # LLM origin
            "bad-gpu", "shared", "NaN", "0", "1900",
            str(bad_ca), str(self.root / "missing.crt"), str(ca), # correct only invalid ASR CA
            "",                                     # LLM uses system CA
        ]
        with patch("builtins.input", side_effect=answers) as prompts, patch.object(CONFIGURE.getpass, "getpass", side_effect=["bad secret", "asr-key", "", "llm-key"]) as keys:
            output = self.generate(self.args(non_interactive=False))
        self.assertEqual(prompts.call_count, len(answers))
        self.assertEqual(keys.call_count, 4)
        self.assertNotIn("bad secret", output)
        self.assertNotIn("asr-key", output)
        self.assertIn("Некорректное значение", output)
        env = (self.root / "runtime.env").read_text()
        for entry in ("PTS_ASR_URL=https://asr.example", "PTS_GPU_MODE=shared", "PTS_LLM_TIMEOUT_SECONDS=1900"):
            self.assertIn(entry + "\n", env)
        self.assertEqual((self.root / "asr-ca.pem").read_bytes(), ca.read_bytes())

    def test_interactive_public_address_port_collision_and_optional_ca_correction(self):
        answers = ["", "", "18080", "18000", "public", "localhost", "sync.example.com", "", "https://llm.example", "", "", "missing.pem", ""]
        with patch("builtins.input", side_effect=answers), patch.object(CONFIGURE.getpass, "getpass", return_value="key"):
            self.generate(self.args(non_interactive=False))
        self.assertFalse((self.root / "llm-ca.pem").exists())
        self.assertIn("sync.example.com", (self.root / "Caddyfile").read_text())

    def test_non_interactive_invalid_input_never_prompts_or_writes(self):
        with patch("builtins.input", side_effect=AssertionError("must not prompt")), patch.object(CONFIGURE.getpass, "getpass", side_effect=AssertionError("must not prompt")):
            for values in ({"bind": "bad"}, {"https_port": 0}, {"tls": "bad"}, {"asr_url": "ftp://bad"}, {"llm_timeout_seconds": -1}):
                with self.subTest(values=values), self.assertRaises(ValueError):
                    self.generate(self.args(**values))
        self.assertFalse((self.root / "runtime.env").exists())

    def test_interactive_eof_interrupt_and_publish_failure_are_not_retried(self):
        for error in (EOFError(), KeyboardInterrupt()):
            with patch("builtins.input", side_effect=error) as prompt, self.assertRaises(type(error)):
                self.generate(self.args(non_interactive=False))
            self.assertEqual(prompt.call_count, 1)
        with patch("builtins.input", return_value="") as prompt, patch.object(CONFIGURE, "publish_configuration", side_effect=OSError("publication failed")) as publish, self.assertRaises(OSError):
            self.generate(self.args(non_interactive=False))
        self.assertEqual(prompt.call_count, 6)
        publish.assert_called_once()
        self.assertFalse((self.root / "runtime.env").exists())

    def processor_fixture(self):
        folder = self.root / "processor"
        folder.mkdir(exist_ok=True)
        (folder / "Dockerfile").touch()

    def test_processor_compose_separates_credentials_trust_and_preserves_auth(self):
        self.processor_fixture()
        ca = self.ca_file("gateway.crt")
        args = dict(llm_url="https://gateway.example:18002", llm_protocol="processor", llm_ca=ca, gpu_mode="shared")
        with patch.dict(os.environ, {"PTS_LLM_KEY": "gateway-secret"}, clear=True):
            output = self.generate(self.args(**args))
        compose = json.loads((self.root / "compose.yaml").read_text())
        sync = compose["services"]["sync"]
        processor = compose["services"]["processor"]
        runtime = dict(line.split("=", 1) for line in (self.root / "runtime.env").read_text().splitlines())
        settings = dict(line.split("=", 1) for line in (self.root / "processor.env").read_text().splitlines())
        key = runtime["PTS_PROCESSOR_KEY"]
        self.assertGreaterEqual(len(key), 32)
        self.assertEqual(settings["PTS_PROCESSOR_KEY"], key)
        self.assertEqual(runtime["PTS_PROCESSOR_URL"], "http://processor:8000")
        for old in ("PTS_LLM_URL", "PTS_LLM_KEY", "PTS_LLM_CA_FILE", "PTS_LLM_PROTOCOL"):
            self.assertNotIn(old, runtime)
        self.assertEqual(runtime["PTS_PROCESSING_ALLOW_HTTP"], "false")
        self.assertEqual(settings["PTS_LLM_GATEWAY_URL"], args["llm_url"])
        self.assertEqual(settings["PTS_LLM_GATEWAY_KEY"], "gateway-secret")
        self.assertEqual(settings["PTS_LLM_GATEWAY_CA_FILE"], "/config/llm-ca.pem")
        self.assertEqual(settings["PTS_LLM_GATEWAY_ALLOW_HTTP"], "false")
        self.assertEqual(settings["PTS_PROCESSOR_TIMEOUT_SECONDS"], "1770")
        self.assertNotIn("./llm-ca.pem:/config/llm-ca.pem:ro", sync["volumes"])
        self.assertIn("./llm-ca.pem:/config/llm-ca.pem:ro", processor["volumes"])
        self.assertIn("./processor/prompts:/app/prompts:ro", processor["volumes"])
        self.assertEqual(processor["build"]["context"], "./processor")
        self.assertNotIn("ports", processor)
        self.assertNotIn("depends_on", sync)
        self.assertNotIn("devices", processor)
        self.assertFalse(any("/data" in mount or "gpu" in mount for mount in processor["volumes"]))
        self.assertEqual(processor["stop_grace_period"], "40s")
        self.assertNotIn(key, output)
        self.assertNotIn("gateway-secret", output)
        with patch.dict(os.environ, {"PTS_LLM_KEY": "replacement-gateway-key"}, clear=True), patch("builtins.input", return_value="y"):
            self.generate(self.args(project=None, **args))
        regenerated = dict(line.split("=", 1) for line in (self.root / "runtime.env").read_text().splitlines())
        self.assertEqual(regenerated["PTS_PROCESSOR_KEY"], key)
        self.assertEqual(json.loads((self.root / "compose.yaml").read_text())["name"], "pts-sync-test")

    def test_processor_requires_source_and_explicit_remote_http(self):
        (self.root / "processor" / "Dockerfile").unlink()
        with patch.dict(os.environ, {"PTS_LLM_KEY": "key"}, clear=True), self.assertRaisesRegex(ValueError, "processor/Dockerfile"):
            self.generate(self.args(llm_protocol="processor", llm_url="https://gateway.example"))
        self.processor_fixture()
        for url in ("http://127.0.0.1:8000", "https://gateway.example/path"):
            with self.subTest(url=url), self.assertRaises(ValueError):
                self.generate(self.args(llm_protocol="processor", llm_url=url))
        self.assertFalse((self.root / "runtime.env").exists())
        with patch.dict(os.environ, {"PTS_LLM_KEY": "key"}, clear=True):
            self.generate(self.args(llm_protocol="processor", llm_url="http://gateway:8000", allow_processing_http=True))
        self.assertIn("PTS_LLM_GATEWAY_ALLOW_HTTP=true\n", (self.root / "processor.env").read_text())

    def test_processor_regeneration_failure_rolls_back_both_env_files(self):
        self.processor_fixture()
        args = self.args(llm_protocol="processor", llm_url="https://gateway.example")
        with patch.dict(os.environ, {"PTS_LLM_KEY": "key"}, clear=True):
            self.generate(args)
            before = {p.name: p.read_bytes() for p in self.root.iterdir() if p.is_file()}
            original = CONFIGURE.os.replace
            def fail_processor(source, destination):
                if Path(destination) == self.root / "processor.env" and Path(source).parent.name.startswith(".configure-"):
                    raise OSError("simulated processor publication failure")
                return original(source, destination)
            with patch("builtins.input", return_value="y"), patch.object(CONFIGURE.os, "replace", side_effect=fail_processor), self.assertRaises(OSError):
                self.generate(args)
        self.assertEqual({p.name: p.read_bytes() for p in self.root.iterdir() if p.is_file()}, before)

    def test_removed_protocols_do_not_replace_existing_configuration(self):
        with patch.dict(os.environ, {"PTS_LLM_KEY": "key"}, clear=True):
            self.generate(self.args(llm_url="https://gateway.example"))
        before = {p.name: p.read_bytes() for p in self.root.iterdir() if p.is_file()}
        for protocol in ("legacy_v1", "v2", "auto"):
            with self.assertRaisesRegex(ValueError, "удалены"):
                self.generate(self.args(llm_protocol=protocol, llm_url="https://old.example"))
        self.assertEqual({p.name: p.read_bytes() for p in self.root.iterdir() if p.is_file()}, before)

    def test_cli_defaults_to_https_port_18000(self):
        script = self.root / "configure.py"
        shutil.copyfile(SOURCE_DIR.joinpath("configure.py"), script)
        result = subprocess.run([sys.executable, str(script), "--non-interactive", "--output", str(self.root)],
                                check=True, capture_output=True, text=True)
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertEqual(compose["services"]["caddy"]["ports"], ["127.0.0.1:18000:443"])
        self.assertIn("https://localhost:18000", result.stdout)
        self.assertEqual(compose["name"], "pts-sync")
        self.assertEqual(compose["services"]["sync"]["image"], "pts-sync-server:local")
        self.assertNotIn("default_sni", (self.root / "Caddyfile").read_text())

    def test_internal_ip_selects_certificate_for_clients_without_sni(self):
        for address, site in (("127.0.0.1", "127.0.0.1:443"), ("::1", "[::1]:443")):
            with self.subTest(address=address), tempfile.TemporaryDirectory(prefix="pts-sync-ip-") as temporary:
                root = Path(temporary)
                (root / "Dockerfile").touch()
                (root / "Cargo.toml").touch()
                (root / "processor").mkdir()
                (root / "processor" / "Dockerfile").touch()
                self.generate(self.args(output=root, address=address))
                caddyfile = (root / "Caddyfile").read_text()
                self.assertIn(f"    default_sni {address}\n", caddyfile)
                self.assertIn(site + " {", caddyfile)
                self.assertIn("tls internal", caddyfile)

    def test_sync_only_is_standalone_and_uses_normal_file_permissions(self):
        ordinary = self.root / "ordinary.txt"
        ordinary.write_bytes(b"ordinary")
        self.generate(self.args())
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertEqual(set(compose["services"]), {"sync", "caddy"})
        self.assertEqual(compose["services"]["sync"]["build"]["context"], ".")
        self.assertNotIn("ports", compose["services"]["sync"])
        self.assertNotIn("whisper", (self.root / "compose.yaml").read_text())
        self.assertIn("PTS_ASR_URL=\n", (self.root / "runtime.env").read_text())
        self.assertEqual(stat.S_IMODE((self.root / "runtime.env").stat().st_mode), stat.S_IMODE(ordinary.stat().st_mode))
        self.assertIn("tls internal", (self.root / "Caddyfile").read_text())
        self.assertEqual((self.root / ".env").read_text(), "COMPOSE_PROJECT_NAME=pts-sync-test\n")
        original = (self.root / "runtime.env").read_bytes()
        with patch("builtins.input", return_value="n"):
            self.generate(self.args())
        self.assertEqual((self.root / "runtime.env").read_bytes(), original)

    def test_generation_does_not_require_chmod(self):
        with patch.object(CONFIGURE.os, "fchmod", side_effect=AssertionError("fchmod must not be used")):
            self.generate(self.args())
        self.assertEqual((self.root / "runtime.env").read_text().splitlines()[0], "PTS_ASR_URL=")

    def test_overwrite_requires_explicit_y_even_with_non_interactive(self):
        self.generate(self.args())
        original = {path.name: path.read_bytes() for path in self.root.iterdir() if path.is_file()}
        for answer in ("", "n", "yes", EOFError()):
            with self.subTest(answer=answer):
                kwargs = {"side_effect": answer} if isinstance(answer, Exception) else {"return_value": answer}
                with patch("builtins.input", **kwargs) as prompt:
                    output = self.generate(self.args(https_port=18001))
                prompt.assert_called_once()
                self.assertIn("Настройка отменена", output)
                self.assertEqual({path.name: path.read_bytes() for path in self.root.iterdir() if path.is_file()}, original)

    def test_confirmed_overwrite_replaces_configuration(self):
        self.generate(self.args())
        with patch("builtins.input", return_value=" y ") as prompt:
            output = self.generate(self.args(https_port=18001))
        prompt.assert_called_once()
        self.assertIn("будут перезаписаны", output)
        for name in ("compose.yaml", ".env", "runtime.env", "Caddyfile"):
            self.assertIn(name, output)
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertEqual(compose["services"]["caddy"]["ports"], ["0.0.0.0:18001:443"])
        self.assertFalse(any(path.name.startswith(".configure-") for path in self.root.iterdir()))

    def test_replacement_failure_restores_all_original_files(self):
        self.generate(self.args())
        original = {path.name: path.read_bytes() for path in self.root.iterdir() if path.is_file()}
        replace = CONFIGURE.os.replace

        def fail_caddy(source, destination):
            if Path(destination) == self.root / "Caddyfile" and Path(source).parent.name.startswith(".configure-"):
                raise OSError("simulated replacement failure")
            return replace(source, destination)

        with patch("builtins.input", return_value="y"), patch.object(CONFIGURE.os, "replace", side_effect=fail_caddy):
            with self.assertRaisesRegex(OSError, "simulated replacement failure"):
                self.generate(self.args(https_port=18001))
        self.assertEqual({path.name: path.read_bytes() for path in self.root.iterdir() if path.is_file()}, original)

    def test_staging_failure_leaves_original_configuration_untouched(self):
        self.generate(self.args())
        original = {path.name: path.read_bytes() for path in self.root.iterdir() if path.is_file()}
        write_new = CONFIGURE.write_new

        def fail_compose(path, data):
            if path.name == "compose.yaml":
                raise OSError("simulated write failure")
            return write_new(path, data)

        with patch("builtins.input", return_value="y"), patch.object(CONFIGURE, "write_new", side_effect=fail_compose):
            with self.assertRaisesRegex(OSError, "simulated write failure"):
                self.generate(self.args(https_port=18001))
        self.assertEqual({path.name: path.read_bytes() for path in self.root.iterdir() if path.is_file()}, original)

    def test_existing_symlink_is_rejected_without_writing(self):
        other = self.root / "foreign.txt"
        other.write_text("unchanged")
        (self.root / "compose.yaml").symlink_to(other)
        with patch("builtins.input") as prompt:
            with self.assertRaisesRegex(ValueError, "обычным файлом"):
                self.generate(self.args())
        prompt.assert_not_called()
        self.assertEqual(other.read_text(), "unchanged")
        self.assertFalse((self.root / "runtime.env").exists())

    def test_remote_keys_remain_literal_and_are_not_printed(self):
        key = "a$variable#quote'\"\\literal"
        with patch.dict(os.environ, {"PTS_ASR_KEY": key, "PTS_LLM_KEY": "second-token"}):
            output = self.generate(self.args(asr_url="https://asr.example.com/prefix", llm_url="https://llm.example.com"))
        self.assertNotIn(key, output)
        self.assertNotIn("second-token", output)
        self.assertIn("PTS_ASR_KEY=" + key + "\n", (self.root / "runtime.env").read_text())
        self.assertIn("PTS_LLM_GATEWAY_KEY=second-token\n", (self.root / "processor.env").read_text())
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertEqual(compose["services"]["sync"]["env_file"], [{"path": "runtime.env", "format": "raw"}])
        self.assertNotIn(key, (self.root / ".env").read_text())

    def test_existing_legacy_project_keeps_its_volume_namespace(self):
        self.generate(self.args(project="ltt-sync"))
        with patch("builtins.input", return_value="y"):
            output = self.generate(self.args(project=None))
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertEqual(compose["name"], "ltt-sync")
        self.assertIn("ltt-sync", output)
        self.assertEqual((self.root / ".env").read_text(), "COMPOSE_PROJECT_NAME=ltt-sync\n")

    def test_unidentified_existing_project_is_not_replaced_by_a_new_namespace(self):
        (self.root / "compose.yaml").write_text("services: {}\n")
        with self.assertRaisesRegex(ValueError, "имя существующего"):
            self.generate(self.args(project=None))
        self.assertEqual((self.root / "compose.yaml").read_text(), "services: {}\n")

    def test_legacy_processing_environment_and_primary_priority(self):
        with patch.dict(os.environ, {"LTT_ASR_KEY": "old-asr", "LTT_LLM_KEY": "old-llm"}, clear=True):
            self.generate(self.args(asr_url="https://asr.example.com", llm_url="https://llm.example.com"))
        self.assertIn("PTS_ASR_KEY=old-asr\n", (self.root / "runtime.env").read_text())
        with patch.dict(os.environ, {"LTT_ASR_KEY": "old", "PTS_ASR_KEY": "new"}, clear=True):
            self.assertEqual(CONFIGURE.processing_key("PTS_ASR_KEY"), "new")
        with patch.dict(os.environ, {"LTT_ASR_KEY": "old", "PTS_ASR_KEY": ""}, clear=True):
            self.assertEqual(CONFIGURE.processing_key("PTS_ASR_KEY"), "")

    def test_untrusted_processing_config_is_rejected(self):
        with self.assertRaises(ValueError):
            self.generate(self.args(asr_url="http://asr.example.com", llm_url="https://llm.example.com"))
        self.assertFalse((self.root / "runtime.env").exists())
        with self.assertRaises(ValueError):
            CONFIGURE.origin("https://user:password@asr.example.com", False)
        with self.assertRaises(ValueError):
            CONFIGURE.server_address("example.com\nadmin off")

    def test_whisper_only_requires_only_its_key_and_warns_about_waiting_llm(self):
        with patch.dict(os.environ, {"PTS_ASR_KEY": "asr-token", "PTS_LLM_KEY": "invalid unused key"}, clear=True):
            output = self.generate(self.args(asr_url="https://asr.example.com"))
        env = (self.root / "runtime.env").read_text()
        self.assertIn("PTS_ASR_URL=https://asr.example.com\n", env)
        self.assertIn("PTS_ASR_KEY=asr-token\n", env)
        self.assertIn("PTS_PROCESSOR_URL=\nPTS_PROCESSOR_KEY=\n", env)
        self.assertIn("Предупреждение: LLM не подключена", output)
        self.assertIn("расшифровки", output)
        self.assertNotIn("asr-token", output)

    def test_llm_only_requires_only_its_key_and_warns_about_waiting_asr(self):
        with patch.dict(os.environ, {"PTS_LLM_KEY": "llm-token", "PTS_ASR_KEY": "invalid unused key"}, clear=True):
            output = self.generate(self.args(llm_url="https://llm.example.com"))
        env = (self.root / "runtime.env").read_text()
        self.assertIn("PTS_ASR_URL=\nPTS_ASR_KEY=\n", env)
        self.assertIn("PTS_LLM_GATEWAY_URL=https://llm.example.com\nPTS_LLM_GATEWAY_KEY=llm-token\n", (self.root / "processor.env").read_text())
        self.assertIn("Предупреждение: Whisper не подключён", output)
        self.assertIn("ранее сохранённые расшифровки", output)
        self.assertNotIn("llm-token", output)

    def test_no_endpoints_ignore_unused_keys_and_warn_without_writing_them(self):
        with patch.dict(os.environ, {"PTS_ASR_KEY": "invalid unused key", "PTS_LLM_KEY": "another invalid key"}, clear=True):
            output = self.generate(self.args(asr_url="  ", llm_url="\t"))
        self.assertIn("Предупреждение: обработка выключена", output)
        env = (self.root / "runtime.env").read_text()
        self.assertIn("PTS_ASR_URL=\nPTS_ASR_KEY=\nPTS_PROCESSOR_URL=\nPTS_PROCESSOR_KEY=\n", env)
        self.assertNotIn("unused", env + output)

    def test_partial_endpoint_still_requires_valid_key_before_writing(self):
        for endpoint in (dict(asr_url="https://asr.example.com"), dict(llm_url="https://llm.example.com")):
            with self.subTest(endpoint=endpoint), patch.dict(os.environ, {}, clear=True), self.assertRaises(ValueError):
                self.generate(self.args(**endpoint))
            self.assertFalse((self.root / "runtime.env").exists())

    def test_interactive_llm_only_asks_both_urls_and_only_llm_key(self):
        answers = ["", "", "", "", "", "https://llm.example.com", "shared", "1800", ""]
        with patch("builtins.input", side_effect=answers) as prompt, patch.object(CONFIGURE.getpass, "getpass", return_value="llm-token") as key_prompt:
            output = self.generate(self.args(non_interactive=False))
        self.assertEqual(prompt.call_count, 9)
        self.assertIn("Whisper URL", prompt.call_args_list[4].args[0])
        self.assertIn("LLM gateway URL", prompt.call_args_list[5].args[0])
        key_prompt.assert_called_once_with("Ключ LLM (ввод скрыт): ")
        self.assertIn("PTS_LLM_GATEWAY_URL=https://llm.example.com\n", (self.root / "processor.env").read_text())
        self.assertIn("Whisper не подключён", output)

    def test_custom_ca_is_available_with_either_endpoint_but_not_without_one(self):
        ca = self.root / "public.crt"
        ca.write_text(ssl.DER_cert_to_PEM_cert(ssl.create_default_context().get_ca_certs(binary_form=True)[0]))
        for endpoint in (dict(asr_url="https://asr.example.com"), dict(llm_url="https://llm.example.com")):
            with self.subTest(endpoint=endpoint), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                (root / "Dockerfile").touch()
                (root / "Cargo.toml").touch()
                (root / "processor").mkdir()
                (root / "processor" / "Dockerfile").touch()
                with patch.dict(os.environ, {"PTS_ASR_KEY": "asr-token", "PTS_LLM_KEY": "llm-token"}, clear=True):
                    self.generate(self.args(output=root, processing_ca=ca, **endpoint))
                stage = "asr" if "asr_url" in endpoint else "llm"
                self.assertEqual((root / f"{stage}-ca.pem").read_bytes(), ca.read_bytes())
                compose = json.loads((root / "compose.yaml").read_text())
                self.assertIn(f"./{stage}-ca.pem:/config/{stage}-ca.pem:ro", compose["services"]["sync" if stage == "asr" else "processor"]["volumes"])
        with self.assertRaisesRegex(ValueError, "только при подключённой обработке"):
            self.generate(self.args(processing_ca=ca))
        self.assertFalse((self.root / "runtime.env").exists())

    def test_public_tls_and_custom_ca(self):
        ca = self.root / "public.crt"
        ca.write_text(ssl.DER_cert_to_PEM_cert(ssl.create_default_context().get_ca_certs(binary_form=True)[0]))
        with patch.dict(os.environ, {"PTS_ASR_KEY": "asr-token", "PTS_LLM_KEY": "llm-token"}):
            self.generate(self.args(address="sync.example.com", tls="public", https_port=443, http_port=80,
                                   asr_url="https://asr.example.com", llm_url="https://llm.example.com", processing_ca=ca))
        compose = json.loads((self.root / "compose.yaml").read_text())
        self.assertEqual(compose["services"]["caddy"]["ports"], ["0.0.0.0:443:443", "0.0.0.0:80:80"])
        self.assertIn("./asr-ca.pem:/config/asr-ca.pem:ro", compose["services"]["sync"]["volumes"])
        self.assertNotIn("tls internal", (self.root / "Caddyfile").read_text())
        self.assertNotIn("default_sni", (self.root / "Caddyfile").read_text())
        self.assertEqual((self.root / "asr-ca.pem").read_bytes(), ca.read_bytes())
        self.assertEqual((self.root / "llm-ca.pem").read_bytes(), ca.read_bytes())

    def ca_file(self, name, index=0):
        path = self.root / name
        cert = ssl.create_default_context().get_ca_certs(binary_form=True)[index]
        path.write_text(ssl.DER_cert_to_PEM_cert(cert))
        return path

    def test_separate_certificates_are_imported_and_mounted_independently(self):
        asr = self.ca_file("whisper.crt")
        llm = self.ca_file("llm.crt", 1)
        with patch.dict(os.environ, {"PTS_ASR_KEY": "asr", "PTS_LLM_KEY": "llm"}, clear=True):
            self.generate(self.args(asr_url="https://asr.example", llm_url="https://llm.example", asr_ca=asr, llm_ca=llm))
        for stage, source in (("asr", asr), ("llm", llm)):
            self.assertEqual((self.root / f"{stage}-ca.pem").read_bytes(), source.read_bytes())
        env = (self.root / "runtime.env").read_text()
        self.assertIn("PTS_ASR_CA_FILE=/config/asr-ca.pem\n", env)
        self.assertIn("PTS_LLM_GATEWAY_CA_FILE=/config/llm-ca.pem\n", (self.root / "processor.env").read_text())
        self.assertNotIn("PTS_PROCESSING_CA_FILE", env)
        volumes = json.loads((self.root / "compose.yaml").read_text())["services"]["sync"]["volumes"]
        self.assertEqual(volumes, ["sync-data:/data", "./asr-ca.pem:/config/asr-ca.pem:ro"])
        self.assertIn("./llm-ca.pem:/config/llm-ca.pem:ro", json.loads((self.root / "compose.yaml").read_text())["services"]["processor"]["volumes"])
        self.assertFalse((self.root / "processing-ca.pem").exists())

    def test_only_one_service_ca_does_not_change_other_service_trust(self):
        asr = self.ca_file("whisper.crt")
        with patch.dict(os.environ, {"PTS_ASR_KEY": "asr", "PTS_LLM_KEY": "llm"}, clear=True):
            self.generate(self.args(asr_url="https://asr.example", llm_url="https://llm.example", asr_ca=asr))
        self.assertIn("PTS_LLM_GATEWAY_CA_FILE=\n", (self.root / "processor.env").read_text())
        self.assertFalse((self.root / "llm-ca.pem").exists())

    def test_invalid_second_ca_leaves_existing_configuration_unchanged(self):
        self.generate(self.args())
        good = self.ca_file("good.crt")
        bad = self.root / "bad.crt"
        bad.write_text("invalid")
        original = {p.name: p.read_bytes() for p in self.root.iterdir() if p.is_file()}
        with patch.dict(os.environ, {"PTS_ASR_KEY": "asr", "PTS_LLM_KEY": "llm"}, clear=True), patch("builtins.input", return_value="y"):
            with self.assertRaisesRegex(ValueError, "CA LLM"):
                self.generate(self.args(asr_url="https://asr.example", llm_url="https://llm.example", asr_ca=good, llm_ca=bad))
        self.assertEqual({p.name: p.read_bytes() for p in self.root.iterdir() if p.is_file()}, original)

    def test_explicit_ca_and_empty_override_legacy_fallback(self):
        shared = self.ca_file("shared.crt")
        chosen = self.ca_file("chosen.crt", 1)
        with patch.dict(os.environ, {"PTS_ASR_KEY": "asr", "PTS_LLM_KEY": "llm"}, clear=True):
            self.generate(self.args(asr_url="https://asr.example", llm_url="https://llm.example", processing_ca=shared, asr_ca=chosen, llm_ca=""))
        self.assertEqual((self.root / "asr-ca.pem").read_bytes(), chosen.read_bytes())
        self.assertFalse((self.root / "llm-ca.pem").exists())
        self.assertIn("PTS_LLM_GATEWAY_CA_FILE=\n", (self.root / "processor.env").read_text())

    def test_ca_replacement_failure_rolls_back_configuration_and_both_cas(self):
        first = self.ca_file("first.crt")
        second = self.ca_file("second.crt", 1)
        endpoint = dict(asr_url="https://asr.example", llm_url="https://llm.example")
        with patch.dict(os.environ, {"PTS_ASR_KEY": "asr", "PTS_LLM_KEY": "llm"}, clear=True):
            self.generate(self.args(**endpoint, asr_ca=first, llm_ca=first))
            original = {p.name: p.read_bytes() for p in self.root.iterdir() if p.is_file()}
            replace = CONFIGURE.os.replace

            def fail_second_ca(source, destination):
                if Path(destination) == self.root / "llm-ca.pem" and Path(source).parent.name.startswith(".configure-"):
                    raise OSError("simulated CA replacement failure")
                return replace(source, destination)

            with patch("builtins.input", return_value="y"), patch.object(CONFIGURE.os, "replace", side_effect=fail_second_ca):
                with self.assertRaisesRegex(OSError, "simulated CA replacement failure"):
                    self.generate(self.args(**endpoint, asr_ca=second, llm_ca=second))
        self.assertEqual({p.name: p.read_bytes() for p in self.root.iterdir() if p.is_file()}, original)

    def test_interactive_generation_preserves_explicit_ca_and_empty_override(self):
        chosen = self.ca_file("chosen.crt")
        shared = self.ca_file("shared.crt", 1)
        # Nine answers configure the server, endpoint URLs and LLM adapter; explicit CA flags
        # must not trigger extra prompts or be replaced by an empty answer.
        answers = ["", "", "", "", "https://asr.example", "https://llm.example", "", ""]
        with patch("builtins.input", side_effect=answers) as prompt, patch.object(CONFIGURE.getpass, "getpass", return_value="token"):
            self.generate(self.args(non_interactive=False, asr_ca=chosen, llm_ca="", processing_ca=shared))
        self.assertEqual(prompt.call_count, 8)
        self.assertEqual((self.root / "asr-ca.pem").read_bytes(), chosen.read_bytes())
        self.assertFalse((self.root / "llm-ca.pem").exists())
        self.assertIn("PTS_LLM_GATEWAY_CA_FILE=\n", (self.root / "processor.env").read_text())

    def test_interactive_generation_preserves_legacy_cli_ca_fallback(self):
        shared = self.ca_file("shared.crt")
        answers = ["", "", "", "", "https://asr.example", "https://llm.example", "", ""]
        with patch("builtins.input", side_effect=answers) as prompt, patch.object(CONFIGURE.getpass, "getpass", return_value="token"):
            self.generate(self.args(non_interactive=False, processing_ca=shared))
        self.assertEqual(prompt.call_count, 8)
        self.assertEqual((self.root / "asr-ca.pem").read_bytes(), shared.read_bytes())
        self.assertEqual((self.root / "llm-ca.pem").read_bytes(), shared.read_bytes())

    def test_interactive_paths_are_imported_without_manual_container_copy(self):
        asr = self.ca_file("whisper.crt")
        answers = ["", "", "", "", "https://asr.example", "https://llm.example", "", "", str(asr), ""]
        with patch("builtins.input", side_effect=answers), patch.object(CONFIGURE.getpass, "getpass", return_value="token"):
            self.generate(self.args(non_interactive=False))
        self.assertEqual((self.root / "asr-ca.pem").read_bytes(), asr.read_bytes())
        self.assertFalse((self.root / "llm-ca.pem").exists())


if __name__ == "__main__":
    unittest.main()
