import csv
import json
from pathlib import Path
import tempfile
import unittest

from scripts.llm_eval import summarize


class CatalogueTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.model = "phi4"
        self.model_tags = summarize.selected_models(["phi4", "phi4:latest"])
        self.source = "test-diary"
        self.variant = {"id": "current", "correct": "fixture"}
        self.prompts = {"version": 1, "variants": [self.variant]}
        self.manifest = {
            "version": 1, "inputs": [{"id": self.source, "category": "diary", "sha256": "source"}],
            "known_themes": ["Дневник", "Python"],
        }
        self.count = 0

    def append(self, *, status="passed", mode="known", series="main", output=4096, failed_write=False,
               version="runner1", digest="a" * 64, model=None):
        self.count += 1
        attempt_id = f"{self.count:032x}"
        directory = self.root / "legacy" if series == "legacy" else self.root
        job_id = f"{self.count:064x}"
        theme_hash = summarize.digest("Дневник, /nPython, /n" if mode == "known" else "")
        row = {
            "config": {
                "category": "diary", "digest": digest, "input_id": self.source, "model": model or self.model,
                "variant": "current", "theme_mode": mode, "source_sha256": "source",
                "theme_sha256": theme_hash, "variant_sha256": summarize.digest(summarize.json_key(self.variant)),
                "options": {"num_ctx": 16384, "num_predict": output, "temperature": 0}, "runner_sha256": version,
            },
            "job_id": job_id, "attempt_id": attempt_id, "status": status, "wall_seconds": 9,
            "stages": [{"load_duration_seconds": 3, "eval_duration_seconds": 5, "eval_count": 60}],
            "gpu_observed_peak_used_mib": {"0": 9000},
            "gpu_sample_stats": {"sample_count": 2, "first_sample_seconds": 0.1, "last_sample_seconds": 6,
                                 "max_gap_seconds": 5.9, "timeouts": 1},
        }
        if failed_write is False:
            folder = directory / "jobs" / job_id / attempt_id
            folder.mkdir(parents=True)
            (folder / "result.md").write_text("# Test", encoding="utf-8")
            (folder / "result.json").write_text(json.dumps({
                "title": "Test", "text": "Result", "themes": ["Python", "ДНЕВНИК", "Python", "unmatched"],
            }), encoding="utf-8")
        with (directory / "metrics.jsonl").open("a", encoding="utf-8") as file:
            file.write(json.dumps(row) + "\n")
        return attempt_id

    def analyse(self):
        return summarize.catalogue(self.root, self.manifest, self.prompts, self.model_tags)

    def test_missing_and_partial_lines(self):
        rows, coverage = self.analyse()
        self.assertEqual(rows, [])
        self.assertEqual(coverage["expected_jobs"], 2)
        self.assertEqual(coverage["pending_jobs"], 2)
        self.append()
        with (self.root / "metrics.jsonl").open("ab") as file:
            file.write(b'{"config":')
        rows, coverage = self.analyse()
        self.assertEqual(len(rows), 1)
        self.assertEqual(coverage["diagnostics"]["malformed_metric_lines"], 1)
        self.assertEqual(coverage["covered_jobs"], 1)

    def test_distinct_config_probes_failures_and_attempt_links(self):
        original = self.append()
        latest = self.append()
        distinct_runner = self.append(version="runner2")
        distinct_digest = self.append(digest="b" * 64, model="phi4:latest")
        probe = self.append(output=1024)
        legacy = self.append(mode="none", series="legacy")
        missing = self.append(mode="none", failed_write=True)
        failure = self.append(mode="none", status="error")
        rows, coverage = self.analyse()
        by_attempt = {row["attempt_id"]: row for row in rows}
        self.assertNotIn(original, by_attempt)
        self.assertEqual(set(by_attempt), {latest, distinct_runner, distinct_digest, probe, legacy, failure, missing})
        self.assertEqual(coverage["covered_jobs"], 1)
        self.assertEqual(coverage["successful_digest_cases"], 2)
        self.assertEqual(coverage["primary_uncovered_cases_with_failure"], 1)
        self.assertEqual(coverage["primary_attempts_not_passed"], 2)
        self.assertEqual(coverage["pending"][0]["theme_mode"], "none")
        self.assertEqual(coverage["diagnostics"]["superseded_successes"], 1)
        self.assertEqual(by_attempt[legacy]["matrix_scope"], "legacy")
        self.assertEqual(by_attempt[probe]["matrix_scope"], "probe")
        self.assertEqual(by_attempt[missing]["status"], "incomplete")
        self.assertEqual(by_attempt[latest]["catalog_theme_hits"], 2)
        self.assertEqual(by_attempt[latest]["tokens_per_second"], 12)
        self.assertEqual(by_attempt[latest]["gpu_max_gap_seconds"], 5.9)
        self.assertEqual(by_attempt[latest]["gpu_observed_peak_mib"], {"0": 9000})
        summarize.write_outputs(self.root, rows, coverage)
        index = (self.root / "INDEX.md").read_text(encoding="utf-8")
        self.assertIn("### phi4:latest", index)
        for row in rows:
            if row["result"]:
                self.assertIn(f"]({row['result']})", index)
                self.assertTrue((self.root / row["result"]).is_file())
        with (self.root / "metrics.tsv").open(encoding="utf-8", newline="") as file:
            self.assertEqual(len(list(csv.DictReader(file, delimiter="\t"))), 7)
        self.assertEqual(summarize.read_json(self.root / "coverage.json"), coverage)

    def test_symlink_result_is_not_indexed(self):
        attempt = self.append()
        path = self.root / "jobs" / f"{1:064x}" / attempt / "result.json"
        path.unlink()
        unrelated = self.root / "not-a-result.json"
        unrelated.write_text('{"themes":["Python"]}', encoding="utf-8")
        path.symlink_to(unrelated)
        rows, coverage = self.analyse()
        self.assertEqual(rows[0]["status"], "incomplete")
        self.assertEqual(coverage["covered_jobs"], 0)

    def test_legacy_gpu_values_are_marked_incomplete(self):
        stats = summarize.gpu_measurements({"gpu_peak_used_mib": {"0": 1727}, "gpu_samples": [{}]})
        self.assertEqual(stats["gpu_observed_peak_mib"], {"0": 1727})
        self.assertEqual(stats["gpu_sampling"], "legacy_incomplete")


if __name__ == "__main__":
    unittest.main()
