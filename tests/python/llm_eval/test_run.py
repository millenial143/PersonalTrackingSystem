import asyncio
from collections import Counter
import json
from pathlib import Path
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import httpx

from scripts.llm_eval import run


class ConfigTest(unittest.TestCase):
    def test_only_allowlisted_ids_categories_and_filenames(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            originals = root / "NotesBase" / "PTSDiary" / "Texts"
            originals.mkdir(parents=True)
            entries = []
            for source_id, category in run.SOURCES.items():
                filename = originals / (source_id + ".txt")
                filename.write_text(category, encoding="utf-8")
                entries.append({"id": source_id, "category": category, "path": str(filename)})
            path = root / "manifest.json"
            manifest = {"version": 1, "inputs": entries}
            run.write_json(path, manifest)
            _, sources, themes = run.load_inputs(path)
            self.assertEqual(len(sources), 4)
            self.assertEqual(sources[0]["sha256"], run.sha(entries[0]["category"].encode()))
            self.assertEqual(themes, [])
            for replacement in [
                {"id": "unknown"}, {"category": "wrong"}, {"path": "other.txt"}, {"id": entries[1]["id"]}, {"sha256": "0" * 64},
            ]:
                with self.subTest(replacement=replacement):
                    run.write_json(path, dict(manifest, inputs=[dict(entries[0], **replacement), *entries[1:]]))
                    with self.assertRaises(ValueError):
                        run.load_inputs(path)

    def test_placeholders_are_not_processed_recursively(self):
        self.assertEqual(
            run.render("{text} {themes} {category} {draft} {other}", text="{themes}",
                       themes="{draft}", category="idea", draft="{text}"),
            "{themes} {draft} idea {text} {other}",
        )
        self.assertEqual(run.catalog({"id": "current"}, ["a", "b"]), "a, /nb, /n")
        self.assertEqual(run.catalog({"id": "minimal"}, ["a", "b"]), "a\nb")

    def test_chunking_preserves_original_content_and_paragraph_boundary(self):
        text = "opening\n\nnext paragraph\n\n" + "x" * 17
        pieces = list(run.split_source(text, 13))
        self.assertEqual(pieces[0], "opening\n\n")
        self.assertEqual("".join(pieces), text)
        self.assertLessEqual(max(map(len, pieces)), 13)

    def test_round_robin_covers_every_model_and_input(self):
        sources = list(run.SOURCES)
        cases = list(run.describe_matrix(["model1", "model2"], ["current"], ["known"], sources))
        self.assertEqual([case[0] for case in cases[:2]], ["model1", "model2"])
        self.assertNotEqual(cases[0][3], cases[1][3])
        self.assertEqual({(case[0], case[3]) for case in cases},
                         {(model, source) for model in ["model1", "model2"] for source in sources})

    def test_plan_records_backend_options_only_when_requested(self):
        manifest = {"models": ["model:tag"], "deadline": "2099-01-01T00:00:00Z"}
        source = {"id": "test", "category": "diary", "sha256": "source"}
        variant = {"id": "current", "mode": "json", "combined": "J {text}"}
        options = {"num_ctx": 200, "num_predict": 20, "temperature": 0.1, "seed": 7}
        argv = ["run.py", "--manifest", "unused.json", "--plan", "--context", "200",
                "--output-tokens", "20", "--temperature", "0.1", "--seed", "7"]
        for flags, expected in (([], options), (["--use-mmap", "omit"], options),
                                (["--use-mmap", "false"], dict(options, use_mmap=False)),
                                (["--use-mmap", "true"], dict(options, use_mmap=True)),
                                (["--num-gpu-layers", "0"], dict(options, num_gpu=0)),
                                (["--num-gpu-layers", "32"], dict(options, num_gpu=32))):
            with self.subTest(flags=flags), patch("sys.argv", argv + flags), \
                    patch.object(run, "load_inputs", return_value=(manifest, [source], [])), \
                    patch.object(run, "load_variants", return_value={"current": variant}), \
                    patch("builtins.print") as output:
                self.assertEqual(run.cli(), 0)
                self.assertEqual(json.loads(output.call_args.args[0])["options"], expected)

    def test_cli_rejects_negative_gpu_layer_count(self):
        argv = ["run.py", "--manifest", "unused.json", "--num-gpu-layers", "-1"]
        with patch("sys.argv", argv), patch("sys.stderr") as stderr, self.assertRaises(SystemExit) as error:
            run.cli()
        self.assertEqual(error.exception.code, 2)
        self.assertIn("--num-gpu-layers must be nonnegative", stderr.write.call_args.args[0])

    def test_category_overrides_select_and_hash_the_effective_stage(self):
        variant = {
            "id": "current", "mode": "staged", "correct": "C {text}", "title": "H {text}", "themes": "T {text}",
            "category_overrides": {"idea": {"themes": "Idea themes {text}"}},
        }
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "prompts.json"
            run.write_json(path, {"version": 1, "variants": [variant]})
            loaded = run.load_variants(path)["current"]
            idea = run.effective_variant(loaded, "idea")
            diary = run.effective_variant(loaded, "diary")
            self.assertEqual(idea["themes"], "Idea themes {text}")
            self.assertEqual(diary["themes"], loaded["themes"])
            self.assertEqual(run.prompt_hashes(idea)["themes"], run.sha(b"Idea themes {text}"))
            self.assertEqual(run.prompt_hashes(idea)["correct"], run.prompt_hashes(diary)["correct"])
            for invalid in [[], {"other": {"themes": "T"}}, {"idea": {"combined": "T"}},
                            {"idea": ["T"]}, {"idea": {"themes": " "}}, {"idea": {"themes": 2}}]:
                with self.subTest(invalid=invalid):
                    run.write_json(path, {"version": 1, "variants": [dict(variant, category_overrides=invalid)]})
                    with self.assertRaises(ValueError):
                        run.load_variants(path)

    def test_response_format_is_optional_and_validated(self):
        combined = {"id": "json_probe", "mode": "json", "combined": "J {text}"}
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "prompts.json"
            enabled = dict(combined, response_format="json_schema")
            run.write_json(path, {"version": 1, "variants": [enabled]})
            self.assertEqual(run.load_variants(path)["json_probe"]["response_format"], "json_schema")
            for invalid in [dict(combined, response_format=True), dict(combined, response_format="json"), {
                "id": "staged_probe", "mode": "staged", "response_format": "json_schema",
                "correct": "C", "themes": "T", "title": "H",
            }]:
                with self.subTest(invalid=invalid):
                    run.write_json(path, {"version": 1, "variants": [invalid]})
                    with self.assertRaises(ValueError):
                        run.load_variants(path)

    def test_strict_json(self):
        for raw in [
            '{"title":"t","themes":["x"],"text":"a","extra":0}',
            '{"title":"t","themes":["x"],"title":"t2","text":"a"}',
            '{"title":"t/a","themes":["x"],"text":"a"}',
            '{"title":"t","themes":[0],"text":"a"}',
            '{"title":"t","themes":[],"text":"a"}',
            '```json\n{"title":"t","themes":["x"],"text":"a"}\n```',
        ]:
            with self.subTest(raw=raw), self.assertRaises(run.InvalidResult):
                run.structured(raw, include_text=True)
        self.assertEqual(run.structured('{"title":"t","themes":["x"],"text":"a"}', True)["text"], "a")


class JobTest(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        path = self.root / "source.txt"
        path.write_text("synthetic original {themes}", encoding="utf-8")
        self.source = {"category": "diary", "path": str(path), "sha256": run.sha(path.read_bytes())}
        self.config = {
            "category": "diary",
            "model": "model:tag",
            "variant": "current",
            "theme_mode": "known",
            "input_id": "input-id",
            "options": {"num_ctx": 200, "num_predict": 20, "temperature": 0, "seed": 0},
            "keep_alive": "5m",
            "think": False,
        }
        self.variant = {
            "id": "current", "mode": "staged",
            "correct": "C {text}", "themes": "T {themes} {text}", "title": "H {text}",
        }

    @staticmethod
    def response(content, reason="stop", count=5):
        return httpx.Response(200, json={
            "message": {"content": content}, "done": True, "done_reason": reason, "eval_count": count,
        })

    async def execute(self, handler, seconds=3):
        async with httpx.AsyncClient(base_url="http://127.0.0.1",
                                     transport=httpx.MockTransport(handler)) as client:
            return await run.run_job(client, self.root / "job", self.config, self.variant, self.source,
                                     "theme, /n", run.time.monotonic() + seconds,
                                     self.root / "metrics.jsonl", False)

    def attempt(self, record):
        return self.root / "job" / record["attempt_id"]

    async def test_staged_requests_persist_and_complete(self):
        answers = iter(["edited {themes}", "comment <theme>Topic</theme>", "Title"])
        requests = []

        def handler(request):
            self.assertEqual(request.url.path, "/api/chat")
            requests.append(json.loads(request.content))
            return self.response(next(answers))

        metrics = await self.execute(handler)
        self.assertEqual(metrics["status"], "passed")
        self.assertEqual(metrics["eval_count"], 15)
        self.assertEqual(metrics["theme_count"], 1)
        self.assertEqual(metrics["output"], {"chars": 15, "words": 2})
        self.assertEqual(
            [request["messages"][0]["content"] for request in requests],
            ["C synthetic original {themes}", "T theme, /n edited {themes}", "H #### Type: #diary\n\nedited {themes}"],
        )
        folder = self.attempt(metrics)
        self.assertEqual(run.read_json(folder / "correct.request.json"), requests[0])
        self.assertEqual(json.loads((folder / "correct.response.body").read_bytes())["message"]["content"], "edited {themes}")
        self.assertIn("edited {themes}", (folder / "result.md").read_text(encoding="utf-8"))
        self.assertEqual(run.read_json(self.root / "metrics.jsonl")["job_id"], "job")
        self.assertTrue(run.completed(self.root / "job", self.config))
        (folder / "title.response.body").unlink()
        self.assertFalse(run.completed(self.root / "job", self.config))

    async def test_backend_options_are_hashed_and_sent_with_json_types(self):
        job_ids = set()
        source = dict(self.source, id="input-id")
        options = self.config["options"]
        cases = (
            ("omit", None, options),
            ("false", None, dict(options, use_mmap=False)),
            ("true", None, dict(options, use_mmap=True)),
            ("omit", 0, dict(options, num_gpu=0)),
            ("omit", 32, dict(options, num_gpu=32)),
        )
        for mode, gpu_layers, expected in cases:
            with self.subTest(mode=mode, gpu_layers=gpu_layers):
                args = SimpleNamespace(context=200, output_tokens=20, temperature=0, seed=0,
                                       use_mmap=mode, num_gpu_layers=gpu_layers,
                                       keep_alive="5m", think="false", job_timeout=20)
                self.config = run.job_config("model:tag", "digest", self.variant, self.variant,
                                             "known", source, "", args)
                job_ids.add(run.sha(run.json_bytes(self.config)))
                answers = iter(["edited", "<theme>Topic</theme>", "Title"])

                def handler(request):
                    actual = json.loads(request.content)["options"]
                    self.assertEqual(actual, expected)
                    if "num_gpu" in expected:
                        self.assertIs(type(actual["num_gpu"]), int)
                    if "use_mmap" in expected:
                        self.assertIs(actual["use_mmap"], expected["use_mmap"])
                    return self.response(next(answers))

                metrics = await self.execute(handler)
                self.assertEqual(metrics["status"], "passed")
                self.assertEqual(run.read_json(self.attempt(metrics) / "correct.request.json")["options"], expected)
                saved = (self.root / "metrics.jsonl").read_text(encoding="utf-8").splitlines()[-1]
                self.assertEqual(json.loads(saved)["config"]["options"], expected)
        self.assertEqual(len(job_ids), len(cases))

    async def test_other_pipeline_modes(self):
        combined = '{"title":"T","themes":["topic"],"text":"edited"}'
        metadata = '{"title":"T","themes":["topic"]}'
        for mode, prompts, answers, calls in [
            ("json", {"combined": "J {category} {themes} {text}"}, [combined],
             ["J diary theme, /n synthetic original {themes}"]),
            ("two_stage", {"correct": "C {text}", "metadata": "M {text}"}, ["edited", metadata],
             ["C synthetic original {themes}", "M edited"]),
            ("audit", {"correct": "C {text}", "audit": "A {text} {draft}", "metadata": "M {text}"},
             ["draft {text}", "edited", metadata],
             ["C synthetic original {themes}", "A synthetic original {themes} draft {text}", "M edited"]),
            ("chunked", {"correct": "C {text}", "metadata": "M {text}", "chunk_chars": 30},
             ["edited", metadata], ["C synthetic original {themes}", "M edited"]),
        ]:
            with self.subTest(mode=mode):
                requests = []
                responses = iter(answers)
                self.variant = dict(id=mode, mode=mode, **prompts)

                def handler(request):
                    requests.append(json.loads(request.content)["messages"][0]["content"])
                    return self.response(next(responses))

                metrics = await self.execute(handler)
                self.assertEqual(metrics["status"], "passed")
                self.assertEqual(requests, calls)
                self.assertEqual(run.read_json(self.attempt(metrics) / "result.json")["text"], "edited")

    async def test_schema_is_applied_only_to_combined_or_metadata(self):
        combined = '{"title":"T","themes":["theme"],"text":"edited"}'
        metadata = '{"title":"T","themes":["theme"]}'
        schema_properties = {
            "title": {"type": "string", "minLength": 1},
            "themes": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
        }
        for mode, prompts, answers, plain_stages in [
            ("json", {"combined": "J {text}"}, [combined], 0),
            ("two_stage", {"correct": "C {text}", "metadata": "M {text}"}, ["edited", metadata], 1),
            ("audit", {"correct": "C {text}", "audit": "A {draft}", "metadata": "M {text}"},
             ["draft", "edited", metadata], 2),
        ]:
            with self.subTest(mode=mode):
                requests = []
                responses = iter(answers)
                self.variant = dict(id=mode, mode=mode, response_format="json_schema", **prompts)
                self.config["response_format"] = "json_schema"

                def handler(request):
                    requests.append(json.loads(request.content))
                    return self.response(next(responses))

                record = await self.execute(handler)
                self.assertEqual(record["status"], "passed")
                self.assertEqual(len(requests), plain_stages + 1)
                self.assertFalse(any("format" in request for request in requests[:plain_stages]))
                properties = dict(schema_properties)
                if mode == "json":
                    properties["text"] = schema_properties["title"]
                self.assertEqual(requests[-1]["format"], {
                    "type": "object", "properties": properties, "required": list(properties), "additionalProperties": False,
                })

    async def test_fenced_json_is_rejected_and_saved_as_raw_markdown(self):
        self.variant = {"id": "json", "mode": "json", "combined": "C {text}"}
        raw = '```json\n{"title":"t","themes":["x"],"text":"a"}\n```\n'
        record = await self.execute(lambda request: self.response(raw))
        folder = self.attempt(record)
        self.assertEqual(record["status"], "error")
        self.assertEqual((folder / "combined.output.md").read_text(encoding="utf-8"), raw)
        self.assertIn("[combined](combined.output.md)", (folder / "result.md").read_text(encoding="utf-8"))
        self.assertFalse((folder / "result.json").exists())

    async def test_output_cap_and_invalid_format_fail_with_raw_response(self):
        for content, reason, count, cap in [("edited", "length", 7, True), ("edited", "stop", 20, True),
                                            ("", "stop", 0, False)]:
            with self.subTest(reason=reason, count=count):
                metrics = await self.execute(lambda request: self.response(content, reason, count))
                self.assertEqual(metrics["status"], "error")
                self.assertEqual(metrics["output_cap_reached"], cap)
                self.assertEqual(len(metrics["stages"]), 1)
                folder = self.attempt(metrics)
                self.assertTrue((folder / "correct.response.body").is_file())
                self.assertEqual((folder / "correct.output.md").read_text(encoding="utf-8"), content)
                self.assertIn("[correct](correct.output.md)", (folder / "result.md").read_text(encoding="utf-8"))
                self.assertFalse(run.completed(self.root / "job", self.config))

    async def test_deadline_is_shared_by_stages(self):
        now = 100
        timeouts = []

        async def wait_for(operation, timeout):
            nonlocal now
            timeouts.append(timeout)
            if len(timeouts) == 1:
                result = await operation
                now += 6
                return result
            operation.close()
            now += timeout
            raise TimeoutError

        async_api = SimpleNamespace(wait_for=wait_for, CancelledError=asyncio.CancelledError)
        clock = SimpleNamespace(monotonic=lambda: now)
        with patch.object(run, "time", clock), patch.object(run, "asyncio", async_api):
            metrics = await self.execute(lambda request: self.response("edited"), seconds=10)
        self.assertEqual(timeouts, [10, 4])
        self.assertEqual(metrics["wall_seconds"], 10)
        self.assertEqual(metrics["status"], "error")
        self.assertEqual(metrics["error"], "deadline exceeded")
        self.assertEqual([stage["name"] for stage in metrics["stages"]], ["correct", "themes"])
        second = self.attempt(metrics) / "themes"
        self.assertTrue(second.with_suffix(".request.json").is_file())
        self.assertFalse(second.with_suffix(".response.body").exists())

    async def test_resume_skips_complete_and_never_opens_chat(self):
        answers = iter(["edited", "<theme>Topic</theme>", "Title"])
        job_dir = self.root / "job"
        await self.execute(lambda request: self.response(next(answers)))
        with patch.object(run, "run_job", side_effect=AssertionError("chat requested")) as job, \
                patch.object(run, "model_digests", return_value={"model:tag": "digest"}), \
                patch.object(run, "job_config", return_value=self.config), \
                patch.object(run, "sha", return_value=job_dir.name):
            from argparse import Namespace
            args = Namespace(base_url="http://127.0.0.1", out=self.root, limit_jobs=None)
            target = self.root / "jobs"
            target.mkdir()
            job_dir.rename(target / "job")
            with patch("builtins.print"):
                code = await run.run_matrix(args, [("model:tag", self.variant, "known", self.source)],
                                            ["model:tag"], [], time.monotonic() + 2)
        self.assertEqual(code, 0)
        job.assert_not_called()


class GpuSamplerTest(unittest.IsolatedAsyncioTestCase):
    async def test_timeout_and_command_error_do_not_stop_sampling(self):
        class Process:
            def __init__(self, returncode):
                self.exit_code = returncode
                self.returncode = None
                self.killed = False

            async def communicate(self):
                if self.exit_code is None:
                    raise AssertionError("timed-out subprocess should not deliver a response")
                self.returncode = self.exit_code
                return b"0, 9031, 12000\n", b""

            def kill(self):
                self.killed = True
                self.returncode = -9

            async def wait(self):
                return self.returncode

        timed_out = Process(None)
        processes = iter([timed_out, Process(1), Process(0)])
        samples = []
        events = Counter()
        began = 100
        now = began
        timeouts = []

        async def sample_once(*args, **kwargs):
            try:
                return next(processes)
            except StopIteration:
                raise FileNotFoundError("test sequence complete") from None

        async def wait_for(communication, timeout):
            nonlocal now
            timeouts.append(timeout)
            if len(timeouts) == 1:
                communication.close()
                now += timeout
                raise TimeoutError
            return await communication

        async def advance_clock(seconds):
            nonlocal now
            now += seconds

        async_api = SimpleNamespace(
            create_subprocess_exec=sample_once, wait_for=wait_for, sleep=advance_clock,
            subprocess=asyncio.subprocess, CancelledError=asyncio.CancelledError,
        )
        clock = SimpleNamespace(monotonic=lambda: now)
        with patch.object(run, "time", clock), patch.object(run, "asyncio", async_api):
            await run.sample_gpu(samples, events, began)
        summary = run.gpu_summary(samples, events, now - began)
        self.assertEqual(timeouts, [run.GPU_COMMAND_TIMEOUT] * 3)
        self.assertTrue(timed_out.killed)
        self.assertEqual(summary["gpu_observed_peak_used_mib"], {"0": 9031})
        stats = summary["gpu_sample_stats"]
        self.assertEqual(stats["attempts"], 4)
        self.assertEqual(stats["timeouts"], 1)
        self.assertEqual(stats["command_errors"], 1)
        self.assertEqual(stats["sample_count"], 1)
        self.assertGreaterEqual(stats["max_gap_seconds"], stats["first_sample_seconds"])


if __name__ == "__main__":
    unittest.main()
