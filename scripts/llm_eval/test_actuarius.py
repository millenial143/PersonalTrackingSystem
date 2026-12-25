import os
from pathlib import Path
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import httpx

import actuarius


class OriginalFunctionsTest(unittest.TestCase):
    def test_runs_original_functions_with_fixed_category_and_records_api_metadata(self):
        calls = []

        def invoke(messages):
            calls.append(messages)
            return {"messages": [SimpleNamespace(response_metadata={
                "eval_count": 3, "total_duration": 42, "unused": "ignored",
            })]}

        module = SimpleNamespace(agent=SimpleNamespace(invoke=invoke))

        def fix(note):
            module.agent.invoke(note)
            return "Исправленный текст."

        def themes(note, available):
            module.agent.invoke((note, available))
            return []

        def name(note):
            module.agent.invoke(note)
            return "Заголовок"

        module.fix_note, module.indentify_themes, module.generate_name = fix, themes, name
        with tempfile.TemporaryDirectory() as tmp:
            stages = []
            stage_file = Path(tmp) / "stages.json"
            result = actuarius.invoke_original(module, "Вход", "idea", ["Тема"], stages, stage_file)
            self.assertEqual(stages, actuarius.read_json(stage_file))
        self.assertEqual(calls, ["Вход", ("Исправленный текст.", ["Тема"]),
                                 "#### Type: #idea\n\nИсправленный текст."])
        self.assertEqual(result, {"text": "Исправленный текст.", "themes": [],
                                  "title": "Заголовок", "category": "idea"})
        self.assertEqual([stage["name"] for stage in stages], ["fix_note", "indentify_themes", "generate_name"])
        self.assertTrue(all(stage["eval_count"] == 3 and "unused" not in stage for stage in stages))

    def test_worker_imports_module_from_file_and_checks_hashes(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            identifier, category = next(iter(actuarius.SOURCES.items()))
            source = folder / (identifier + ".txt")
            source.write_text("test", encoding="utf-8")
            fake = folder / "agent.py"
            fake.write_text(
                "class Agent:\n"
                "    def invoke(self, value):\n"
                "        from types import SimpleNamespace\n"
                "        return {'messages': [SimpleNamespace(response_metadata={})]}\n"
                "agent = Agent()\n"
                "def fix_note(value):\n"
                "    agent.invoke(value)\n"
                "    return value.upper()\n"
                "def indentify_themes(value, known):\n"
                "    agent.invoke(value)\n"
                "    return known\n"
                "def generate_name(value):\n"
                "    agent.invoke(value)\n"
                "    return value.splitlines()[0]\n",
                encoding="utf-8",
            )
            config = {"input_id": identifier, "category": category, "source_sha256": actuarius.sha(source.read_bytes()),
                      "agent_sha256": actuarius.sha(fake.read_bytes())}
            actuarius.write_json(folder / "job.json", {"config": config})
            actuarius.write_json(folder / "launch.json", {"themes": []})
            with patch.object(actuarius, "SOURCE_DIR", folder), patch.object(actuarius, "AGENT_FILE", fake):
                actuarius.worker(folder)
                self.assertEqual(actuarius.read_json(folder / "result.json")["title"], f"#### Type: #{category}")
                source.write_text("changed", encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "source SHA-256"):
                    actuarius.worker(folder)


class GuardsTest(unittest.TestCase):
    def test_manifest_rejects_bad_category_filename_and_missing_hash(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            manifest_path = folder / "manifest.json"
            sources = [{"id": identifier, "category": category, "path": str(folder / (identifier + ".txt")),
                        "sha256": "a" * 64} for identifier, category in actuarius.SOURCES.items()]
            manifest = {"version": 1, "inputs": sources, "known_themes": []}
            with patch.object(actuarius, "SOURCE_DIR", folder):
                actuarius.write_json(manifest_path, manifest)
                self.assertEqual(actuarius.load_manifest(manifest_path), manifest)
                for key, value in (("category", "summary"), ("path", "other.txt"), ("sha256", "")):
                    with self.subTest(key=key):
                        modified = dict(manifest, inputs=[dict(sources[0], **{key: value}), *sources[1:]])
                        actuarius.write_json(manifest_path, modified)
                        with self.assertRaisesRegex(ValueError, "pinned filename, category and SHA-256"):
                            actuarius.load_manifest(manifest_path)

    def test_worker_killed_on_deadline(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            script = folder / "worker.py"
            script.write_text(
                "import os, time\n"
                "print(os.getpid(), flush=True)\n"
                "assert os.environ['OLLAMA_HOST'] == 'http://127.0.0.1:11435'\n"
                "assert os.environ['LANGSMITH_TRACING'] == 'false'\n"
                "time.sleep(60)\n",
                encoding="utf-8",
            )
            with patch.object(actuarius, "__file__", str(script)):
                with self.assertRaises(TimeoutError):
                    actuarius.run_worker(folder, "http://127.0.0.1:11435", time.monotonic() + 1)
            pid = int((folder / "trace.log").read_text(encoding="utf-8"))
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)

    def test_model_metadata_is_loopback_and_preserves_ollama_values(self):
        digest = "a" * 64
        requests = []
        client = httpx.Client

        def handle(request):
            requests.append((request.method, request.url.path))
            if request.url.path == "/api/tags":
                return httpx.Response(200, json={"models": [{"name": "phi4:latest", "digest": digest}]})
            self.assertEqual(request.content, b'{"model":"phi4"}')
            return httpx.Response(200, json={"details": {"family": "phi"}, "parameters": "as supplied"})

        def mock_client(**kwargs):
            self.assertFalse(kwargs["trust_env"])
            return client(transport=httpx.MockTransport(handle), **kwargs)

        with patch.object(actuarius.httpx, "Client", side_effect=mock_client):
            with self.assertRaisesRegex(ValueError, "local HTTP"):
                actuarius.model_metadata("http://127.0.0.1@example.org", time.monotonic() + 10)
            self.assertEqual(actuarius.model_metadata("http://127.0.0.1:11435", time.monotonic() + 10),
                             (digest, {"details": {"family": "phi"}, "parameters": "as supplied"}))
        self.assertEqual(requests, [("GET", "/api/tags"), ("POST", "/api/show")])


if __name__ == "__main__":
    unittest.main()
