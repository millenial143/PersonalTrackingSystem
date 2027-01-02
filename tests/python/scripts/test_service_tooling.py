"""Local-tooling regressions; no network, Docker, model or GPU required."""
import importlib.util
from contextlib import redirect_stdout
import io
import json
import os
import sys
import urllib.request
from pathlib import Path
from types import SimpleNamespace
import tempfile
import unittest
from unittest.mock import patch


def load(name):
    spec = importlib.util.spec_from_file_location(name, (Path(__file__).resolve().parents[3] / "tests/tooling").joinpath(name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


setup = load("setup_services")
server = load("manage_server")


class ServiceToolingTests(unittest.TestCase):
    def test_old_model_source_is_rejected_before_installation(self):
        with patch.object(setup, "run") as run, patch.object(setup, "CACHE") as cache:
            with self.assertRaisesRegex(RuntimeError, "services/whisper/README.md"):
                setup.install(Path("/old/ctranslate/model"))
            run.assert_not_called()
            cache.mkdir.assert_not_called()

    def test_asr_check_requires_explicit_existing_standalone_configuration(self):
        with patch.object(server, "run") as run:
            with self.assertRaisesRegex(RuntimeError, "absolute"):
                server.asr_check(Path("relative"))
            with tempfile.TemporaryDirectory() as directory:
                with self.assertRaisesRegex(RuntimeError, "Configure the standalone"):
                    server.asr_check(Path(directory))
            run.assert_not_called()

    def test_asr_check_uses_whisper_compose_not_sync_project(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            whisper = root / "whisper"
            whisper.mkdir()
            (whisper / "compose.yaml").write_text("{}")
            local = root / "local"
            (local / "fixtures").mkdir(parents=True)
            (local / "fixtures/speech.mp3").write_bytes(b"synthetic")
            with patch.object(server, "LOCAL", local), patch.object(server, "run", return_value=SimpleNamespace(stdout=b'{"model":"medium","text":"fixture"}')) as run:
                server.asr_check(whisper)
            args = run.call_args.args[0]
            self.assertEqual(args[:7], ["docker", "compose", "--project-directory", whisper, "--file", whisper / "compose.yaml", "exec"])
            self.assertEqual(args[7:11], ["-T", "whisper", "python", "-c"])
            self.assertEqual(run.call_args.kwargs["input_data"], b"synthetic")
            self.assertTrue((local / "fixtures/asr-result.json").exists())

    def test_asr_check_validates_configured_model_and_nonempty_text(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            whisper = root / "whisper"
            whisper.mkdir()
            (whisper / "compose.yaml").write_text("{}")
            local = root / "local"
            (local / "fixtures").mkdir(parents=True)
            (local / "fixtures/speech.mp3").write_bytes(b"synthetic")
            cases = [
                (None, "medium", "fixture", True),
                ("small", "small", "fixture", True),
                ("large-v3", "large-v3", "fixture", True),
                ("small", "medium", "fixture", False),
                ("small", "small", "   ", False),
            ]
            for selected, reported, text, valid in cases:
                def execute(command, **kwargs):
                    output = io.StringIO()
                    env = {} if selected is None else {"PTS_ASR_MODEL": selected}
                    response = io.BytesIO(json.dumps({"model": reported, "text": text}).encode())
                    with patch.dict(os.environ, {"PTS_ASR_KEY": "test-key", **env}, clear=True), patch.object(sys, "stdin", SimpleNamespace(buffer=io.BytesIO(kwargs["input_data"]))), patch.object(urllib.request, "urlopen", return_value=response), redirect_stdout(output):
                        exec(command[-1], {})
                    return SimpleNamespace(stdout=output.getvalue().encode())

                with self.subTest(selected=selected, reported=reported, text=text), patch.object(server, "LOCAL", local), patch.object(server, "run", side_effect=execute):
                    if valid:
                        server.asr_check(whisper)
                    else:
                        with self.assertRaises(AssertionError):
                            server.asr_check(whisper)

    def test_fixture_build_uses_self_contained_whisper_context(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(server, "LOCAL", Path(directory)), patch.object(server, "run", return_value=SimpleNamespace(stdout=b"synthetic wav")) as run:
            server.fixture()
            build = run.call_args_list[0].args[0]
            self.assertEqual(build[-1], server.ROOT / "services/whisper")
            self.assertEqual(build[-2], server.ROOT / "services/whisper/Dockerfile")
            self.assertEqual(build[build.index("--target") + 1], "fixture")


if __name__ == "__main__":
    unittest.main()
