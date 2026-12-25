from importlib.util import find_spec
import json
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
            return {"messages": [SimpleNamespace(content="Сырой ответ", response_metadata={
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
                "        return {'messages': [SimpleNamespace(content=value, response_metadata={})]}\n"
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
                with patch.object(actuarius, "override_backend_options") as override:
                    actuarius.worker(folder)
                    override.assert_not_called()
                    runtime_options = {"use_mmap": False, "num_gpu": 32, "num_ctx": 4096}
                    actuarius.write_json(folder / "launch.json", {"themes": [], "runtime_options": runtime_options})
                    actuarius.worker(folder)
                    self.assertEqual(override.call_args.args[1], runtime_options)
                self.assertEqual(actuarius.read_json(folder / "result.json")["title"], f"#### Type: #{category}")
                source.write_text("changed", encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "source SHA-256"):
                    actuarius.worker(folder)

    def test_job_status_preserves_original_results_and_raw_stage_responses(self):
        config = {"input_id": "test", "category": "idea", "model": "phi4",
                  "variant": "actuarius-original", "theme_mode": "known"}
        stopped = {"done": True, "done_reason": "stop"}
        cases = (
            (stopped, ["Тема"], 3, "passed"),
            ({"done": True, "done_reason": "length"}, ["Тема"], 3, "error"),
            ({"done": False, "done_reason": "stop"}, ["Тема"], 3, "error"),
            ({"done": True}, ["Тема"], 3, "error"),
            (stopped, [], 3, "error"),
            (stopped, ["Тема"], 0, "error"),
            (stopped, ["Тема"], 2, "error"),
        )
        for metadata, themes, stage_count, expected_status in cases:
            with self.subTest(metadata=metadata, themes=themes, stage_count=stage_count), tempfile.TemporaryDirectory() as tmp:
                out = Path(tmp)
                module = SimpleNamespace()
                replies = iter([
                    ("Исправленный текст.", {"done": True, "done_reason": "stop"}),
                    ("<theme>Тема</theme>" if themes else "", {"done": True, "done_reason": "stop"}),
                    ("Заголовок", metadata),
                ])

                def invoke(_value):
                    content, response_metadata = next(replies)
                    return {"messages": [SimpleNamespace(content=content, response_metadata=response_metadata)]}

                def invoke_content(value):
                    return module.agent.invoke(value)["messages"][-1].content

                def identify_themes(note, _known):
                    content = invoke_content(note)
                    return [content.removeprefix("<theme>").removesuffix("</theme>")] if content else []

                def run_worker(folder, _base_url, _deadline):
                    stages = []
                    stage_path = folder / "stages.json"
                    result = actuarius.invoke_original(module, "Вход", "idea", [], stages, stage_path)
                    actuarius.write_json(folder / "result.json", result)
                    if stage_count == 0:
                        stage_path.unlink()
                    elif stage_count < len(stages):
                        actuarius.write_json(stage_path, stages[:stage_count])
                    return 0

                module.agent = SimpleNamespace(invoke=invoke)
                module.fix_note, module.indentify_themes, module.generate_name = (
                    invoke_content, identify_themes, invoke_content,
                )
                with patch.object(actuarius, "source_text", return_value="Вход"), \
                        patch.object(actuarius, "run_worker", side_effect=run_worker):
                    record = actuarius.run_job(out, config, [], "http://127.0.0.1:11435", time.monotonic() + 10)

                folder = out / "jobs" / record["job_id"] / record["attempt_id"]
                self.assertEqual(record["status"], expected_status)
                self.assertEqual(len(record["stages"]), stage_count)
                if stage_count < len(actuarius.FUNCTIONS):
                    self.assertIn("stage records are missing", record["error"])
                self.assertEqual(record["output_cap_reached"], metadata.get("done_reason") == "length")
                self.assertEqual(record["legacy_empty_themes"], not themes)
                self.assertEqual(actuarius.read_json(folder / "job.json"), record)
                self.assertEqual(actuarius.read_json(folder / "result.json")["themes"], themes)
                report = (folder / "result.md").read_text(encoding="utf-8")
                self.assertIn(f"Статус — {expected_status}", report)
                self.assertIn("Исправленный текст.", report)
                for stage in record["stages"]:
                    self.assertIn(stage["output_markdown"], report)
                self.assertEqual((folder / "generate_name.output.md").read_text(encoding="utf-8"), "Заголовок")


class GuardsTest(unittest.TestCase):
    def test_backend_overrides_reject_invalid_values(self):
        for options in ({"num_gpu": -1}, {"num_gpu": True}, {"num_gpu": "32"}, {"use_mmap": 0}, {"model": "other"}):
            with self.subTest(options=options), self.assertRaisesRegex(ValueError, "invalid Actuarius backend"):
                actuarius.override_backend_options(SimpleNamespace(), options)
        for context in (0, -1, True, "4096"):
            with self.subTest(context=context), self.assertRaisesRegex(ValueError, "num_ctx must be a positive integer"):
                actuarius.override_backend_options(SimpleNamespace(), {"num_ctx": context})

    def test_cli_rejects_nonpositive_context(self):
        argv = ["actuarius.py", "--manifest", "unused.json", "--deadline", "2099-01-01T00:00:00Z", "--context"]
        for context in ("0", "-1"):
            with self.subTest(context=context), patch("sys.argv", argv + [context]), \
                    patch("sys.stderr") as stderr, self.assertRaises(SystemExit) as error:
                actuarius.cli()
            self.assertEqual(error.exception.code, 2)
            self.assertIn("--context must be positive", stderr.write.call_args.args[0])

    @unittest.skipUnless(find_spec("ollama"), "requires the legacy Ollama client")
    def test_backend_overrides_preserve_phi4_and_serialize_merged_options(self):
        from ollama import Client, Options

        payloads = []

        def handle(request):
            self.assertEqual(request.url.path, "/api/chat")
            payloads.append(json.loads(request.content))
            return httpx.Response(200, json={
                "model": "phi4", "message": {"role": "assistant", "content": "synthetic"},
                "done": True, "done_reason": "stop",
            })

        values = {"num_ctx": 200, "temperature": 0.3, "use_mmap": True, "num_gpu": 10}
        messages = [{"role": "user", "content": "synthetic"}]
        for override in ({"num_gpu": 32, "use_mmap": False, "num_ctx": 4096}, {"num_gpu": 0}):
            with self.subTest(override=override):
                client = Client(host="http://127.0.0.1:11435", transport=httpx.MockTransport(handle), trust_env=False)
                module = SimpleNamespace(model=SimpleNamespace(_client=client))
                actuarius.override_backend_options(module, override)
                for options in (dict(values), Options(**values)):
                    client.chat(model="phi4", messages=messages, options=options, keep_alive="5m")
                    saved_options = options if isinstance(options, dict) else options.model_dump(exclude_none=True)
                    self.assertEqual(saved_options, values)
                    request = payloads[-1]
                    self.assertEqual(request["model"], "phi4")
                    self.assertEqual(request["messages"], messages)
                    self.assertEqual(request["keep_alive"], "5m")
                    self.assertEqual(request["options"], {**values, **override})
                    self.assertIs(type(request["options"]["num_gpu"]), int)
                    self.assertIs(type(request["options"]["num_ctx"]), int)
                    self.assertIs(request["options"]["use_mmap"], override.get("use_mmap", True))
        with self.assertRaisesRegex(ValueError, "incompatible Ollama chat options"):
            client.chat(model="phi4", messages=messages, options=[])
        with self.assertRaisesRegex(ValueError, "incompatible Actuarius model client"):
            actuarius.override_backend_options(SimpleNamespace(), {"use_mmap": False})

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
