#!/usr/bin/env python3
"""Build a local catalogue of Ollama benchmark attempts without opening source notes."""

import argparse
from collections import Counter, defaultdict
import csv
from datetime import datetime
import hashlib
import itertools
import json
import math
from pathlib import Path
import re
import sys
import tempfile


SCRIPT_DIR = Path(__file__).resolve().parent
PRIVATE_ROOT = SCRIPT_DIR.parents[1] / "artifacts/llm-eval/2026-12-25"
DEFAULT_MODELS = ("qwen3.5:9b", "phi4", "gemma4:e4b", "qwen3:8b", "gemma3:12b")
THEME_MODES = ("known", "none")
COLUMNS = (
    "series", "matrix_scope", "category", "input_id", "model", "digest_short",
    "variant", "theme_mode", "status", "wall_seconds", "load_seconds", "generation_seconds",
    "eval_tokens", "tokens_per_second", "output_cap_reached", "char_retention",
    "catalog_theme_hits", "themes", "gpu_observed_peak_mib", "gpu_sample_count",
    "gpu_first_sample_seconds", "gpu_last_sample_seconds", "gpu_max_gap_seconds",
    "gpu_timeout_count", "gpu_sampling", "context", "output_tokens", "temperature",
    "runner_sha256", "config_sha256", "attempt_id", "result", "diagnostic",
)
HEX_ID = re.compile(r"[a-f0-9]{64}")
ATTEMPT_ID = re.compile(r"[a-f0-9]{32}")


def json_key(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, allow_nan=False)


def digest(value):
    return hashlib.sha256(value.encode()).hexdigest()


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def within(root, path):
    path = path.resolve()
    if not path.is_relative_to(root):
        raise ValueError(f"path outside allowed tree: {path.name}")
    return path


def normal_model(tag):
    return tag if ":" in tag.rsplit("/", 1)[-1] else tag + ":latest"


def selected_models(values):
    tags = {}
    for value in values:
        for tag in value.split(","):
            if tag:
                tags.setdefault(normal_model(tag), tag)
    if not tags:
        raise ValueError("specify at least one model")
    return tags


def expected_matrix(manifest, prompts, model_tags):
    sources = {item["id"]: item for item in manifest["inputs"]}
    variants = {entry["id"]: digest(json_key(entry)) for entry in prompts["variants"]}
    known = manifest.get("known_themes", [])
    theme_hashes = {}
    for variant, mode in itertools.product(variants, THEME_MODES):
        theme_text = ""
        if mode == "known":
            theme_text = "".join(theme + ", /n" for theme in known) if variant == "current" else "\n".join(known)
        theme_hashes[variant, mode] = digest(theme_text)
    expected = set(itertools.product(model_tags, variants, THEME_MODES, sources))
    return sources, variants, theme_hashes, expected


def iter_metrics(directory, diagnostics):
    path = within(directory, directory / "metrics.jsonl")
    if not path.exists():
        return
    with path.open("rb") as stream:
        for line_num, line in enumerate(stream, 1):
            if not line.strip():
                continue
            try:
                raw = json.loads(line)
                config = raw["config"]
                if not HEX_ID.fullmatch(raw["job_id"]) or not ATTEMPT_ID.fullmatch(raw["attempt_id"]):
                    raise ValueError("invalid attempt path")
                for key in ("model", "digest", "input_id", "category", "variant", "theme_mode"):
                    if not isinstance(config[key], str) or not config[key]:
                        raise ValueError("invalid configuration metadata")
                if not isinstance(config["options"], dict):
                    raise ValueError("missing generation options")
                json_key(config)
            except (ValueError, KeyError, TypeError):
                diagnostics["malformed_metric_lines"] += 1
                continue
            yield line_num, raw


def measurement(value):
    if type(value) in (float, int) and math.isfinite(value) and value >= 0:
        return value
    return None


def stage_measurements(stages):
    stages = stages if isinstance(stages, list) else []
    stages = [stage for stage in stages if isinstance(stage, dict)]
    totals = {}
    for key in ("load_duration_seconds", "eval_duration_seconds", "eval_count"):
        values = [measurement(stage.get(key)) for stage in stages]
        totals[key] = sum(values) if values and all(value is not None for value in values) else None
    load, generation, tokens = (totals[key] for key in ("load_duration_seconds", "eval_duration_seconds", "eval_count"))
    rate = tokens / generation if tokens is not None and generation else None
    return load, generation, tokens, rate


def result_metadata(root, directory, raw):
    path = directory / "jobs" / raw["job_id"] / raw["attempt_id"]
    link = ""
    try:
        folder = within(directory, path)
        if folder != path:
            raise ValueError("unexpected attempt path")
        report = within(folder, folder / "result.md")
        if report != folder / "result.md":
            raise ValueError("unexpected report path")
        link = report.relative_to(root).as_posix() if report.is_file() else ""
        if raw.get("status") != "passed":
            return link, None, raw.get("error", "")
        result_path = within(folder, folder / "result.json")
        if result_path != folder / "result.json":
            raise ValueError("unexpected result path")
        data = read_json(result_path)
        themes = data["themes"]
        if not link or not isinstance(themes, list) or not themes or not all(isinstance(theme, str) and theme.strip() for theme in themes):
            raise ValueError("missing result or themes")
        return link, themes, ""
    except (ValueError, KeyError, TypeError, OSError):
        return link, None, "missing or invalid attempt result"


def gpu_measurements(raw):
    stats = raw.get("gpu_sample_stats")
    if isinstance(stats, dict):
        return {
            "gpu_observed_peak_mib": raw.get("gpu_observed_peak_used_mib", {}),
            "gpu_sample_count": stats.get("sample_count"),
            "gpu_first_sample_seconds": stats.get("first_sample_seconds"),
            "gpu_last_sample_seconds": stats.get("last_sample_seconds"),
            "gpu_max_gap_seconds": stats.get("max_gap_seconds"),
            "gpu_timeout_count": stats.get("timeouts"),
            "gpu_sampling": "sampled" if stats.get("sample_count") else "no_samples",
        }
    if "gpu_samples" in raw or "gpu_peak_used_mib" in raw:
        return {
            "gpu_observed_peak_mib": raw.get("gpu_peak_used_mib", {}),
            "gpu_sampling": "legacy_incomplete",
        }
    return {"gpu_sampling": "disabled"}


def attempt_timestamp(raw):
    try:
        return datetime.fromisoformat(raw.get("finished_at", "").replace("Z", "+00:00")).timestamp()
    except (AttributeError, OSError, OverflowError, ValueError):
        return float("-inf")


def catalogue(root, manifest, prompts, models):
    sources, variants, theme_hashes, expected = expected_matrix(manifest, prompts, models)
    known = {value.strip().casefold() for value in manifest.get("known_themes", [])}
    diagnostics = Counter({"malformed_metric_lines": 0, "superseded_successes": 0})
    rows = []
    latest = {}
    for series in ("main", "legacy"):
        directory = within(root, root / "legacy") if series == "legacy" else root
        for line, raw in iter_metrics(directory, diagnostics):
            cfg = raw["config"]
            cfg_hash = digest(json_key(cfg))
            key = (normal_model(cfg["model"]), cfg["variant"], cfg["theme_mode"], cfg["input_id"])
            source = sources.get(cfg["input_id"], {})
            options = cfg["options"]
            primary_parameters = (
                options.get("num_ctx"), options.get("num_predict"), options.get("temperature")
            ) == (16384, 4096, 0)
            matches_matrix = (
                key in expected and cfg["category"] == source.get("category")
                and (not source.get("sha256") or cfg.get("source_sha256") == source["sha256"])
                and cfg.get("variant_sha256") == variants.get(cfg["variant"])
                and cfg.get("theme_sha256") == theme_hashes.get((cfg["variant"], cfg["theme_mode"]))
            )
            scope = "legacy" if series == "legacy" else "probe"
            if series == "main" and primary_parameters:
                scope = "primary" if matches_matrix else "outside_matrix"
            link, themes, issue = result_metadata(root, directory, raw)
            status = raw.get("status", "incomplete")
            if status == "passed" and raw.get("output_cap_reached") is True:
                status, issue = "error", "output cap reached"
            if status == "passed" and themes is None:
                status = "incomplete"
            if status not in ("passed", "error", "incomplete"):
                status = "incomplete"
            load, generation, tokens, rate = stage_measurements(raw.get("stages"))
            matched_themes = {theme.strip().casefold() for theme in themes or []} & known
            row = {
                "series": series, "matrix_scope": scope, "category": cfg["category"],
                "input_id": cfg["input_id"], "model": cfg["model"], "digest_short": cfg["digest"].removeprefix("sha256:")[:12],
                "variant": cfg["variant"], "theme_mode": cfg["theme_mode"], "status": status,
                "wall_seconds": measurement(raw.get("wall_seconds")), "load_seconds": load,
                "generation_seconds": generation, "eval_tokens": tokens, "tokens_per_second": rate,
                "output_cap_reached": raw.get("output_cap_reached"), "char_retention": measurement(raw.get("char_retention")),
                "catalog_theme_hits": len(matched_themes) if themes is not None else None, "themes": themes,
                "context": options.get("num_ctx"), "output_tokens": options.get("num_predict"),
                "temperature": options.get("temperature"), "runner_sha256": cfg.get("runner_sha256"),
                "config_sha256": cfg_hash, "attempt_id": raw["attempt_id"], "result": link, "diagnostic": issue,
                "_key": key, "_digest": cfg["digest"].removeprefix("sha256:"),
                **gpu_measurements(raw),
            }
            if status == "passed":
                identity = (series, cfg_hash)
                order = (attempt_timestamp(raw), line)
                previous = latest.get(identity)
                if previous is not None:
                    diagnostics["superseded_successes"] += 1
                if previous is None or order >= previous[0]:
                    latest[identity] = (order, row)
            else:
                rows.append(row)
    rows.extend(row for _, row in latest.values())
    rows.sort(key=lambda row: (
        row["category"], normal_model(row["model"]), row["variant"], row["theme_mode"],
        row["matrix_scope"], row["config_sha256"], row["attempt_id"],
    ))
    successful = [row for row in rows if row["matrix_scope"] == "primary" and row["status"] == "passed"]
    covered = {row["_key"] for row in successful}
    failures = [row for row in rows if row["matrix_scope"] == "primary" and row["status"] != "passed"]
    pending = [{
        "model": models[model], "variant": variant, "theme_mode": mode, "input_id": source,
        "category": sources[source]["category"],
    } for model, variant, mode, source in sorted(expected - covered)]
    coverage = {
        "expected_jobs": len(expected), "covered_jobs": len(covered), "pending_jobs": len(pending),
        "successful_digest_cases": len({(row["_digest"], *row["_key"]) for row in successful}),
        "primary_attempts_not_passed": len(failures),
        "primary_uncovered_cases_with_failure": len({row["_key"] for row in failures} - covered),
        "counts_by_scope": dict(Counter(row["matrix_scope"] for row in rows)),
        "counts_by_status": dict(Counter(row["status"] for row in rows)),
        "primary_parameters": {"num_ctx": 16384, "num_predict": 4096, "temperature": 0},
        "diagnostics": dict(diagnostics), "pending": pending,
    }
    return rows, coverage


def display(value, precision=2):
    if value is None:
        return "—"
    if isinstance(value, float):
        return f"{value:.{precision}f}"
    return str(value)


def md(value):
    return str(value).replace("\n", " ").replace("\r", " ").replace("|", r"\|").replace("<", "&lt;").replace(">", "&gt;")


def index_text(rows, coverage):
    lines = [
        "# Результаты замера Ollama", "",
        f"Основная матрица — {coverage['covered_jobs']} из {coverage['expected_jobs']}. "
        f"Ожидают успешного прогона — {coverage['pending_jobs']}.",
        "",
        "[Все метрики (TSV)](metrics.tsv) · [Покрытие и ожидаемые комбинации](coverage.json)",
        "",
        "Успешная попытка прошла проверку формата. Доля символов и совпадения с каталогом относятся к метрикам вывода.",
        "VRAM показывает наибольший наблюдавшийся срез по каждой карте. У старых замеров покрытие неполное.",
        "",
    ]
    groups = defaultdict(list)
    for row in rows:
        groups[row["category"], normal_model(row["model"])].append(row)
    category = None
    for (group_category, model), group_rows in groups.items():
        if group_category != category:
            category = group_category
            lines.extend([f"## {md(category)}", ""])
        lines.extend([
            f"### {md(model)}", "",
            "| Вариант | Каталог | Серия | Digest | Контекст / лимит | Статус | Секунды | Результат |",
            "| --- | --- | --- | --- | --- | --- | ---: | --- |",
        ])
        for row in group_rows:
            link = f"[Открыть]({row['result']})" if row["result"] else "—"
            cells = [
                md(row["variant"]), md(row["theme_mode"]), md(row["matrix_scope"]), md(row["digest_short"]),
                f"{display(row['context'])} / {display(row['output_tokens'])}", md(row["status"]),
                display(row["wall_seconds"]), link,
            ]
            lines.append("| " + " | ".join(cells) + " |")
        lines.append("")
    return "\n".join(lines)


def write_artifact(root, name, writer):
    path = root / name
    # Replace atomically to keep the last complete report while a snapshot is built.
    with tempfile.NamedTemporaryFile(mode="w", dir=root, encoding="utf-8", newline="", delete=False) as handle:
        temp = Path(handle.name)
        try:
            writer(handle)
            handle.close()
            temp.replace(path)
        finally:
            temp.unlink(missing_ok=True)


def write_outputs(root, rows, coverage):
    def write_tsv(handle):
        writer = csv.DictWriter(handle, COLUMNS, delimiter="\t")
        writer.writeheader()
        for row in rows:
            writer.writerow({
                key: json_key(row[key]) if isinstance(row.get(key), (dict, list, bool)) else row.get(key)
                for key in COLUMNS
            })

    write_artifact(root, "INDEX.md", lambda handle: handle.write(index_text(rows, coverage)))
    write_artifact(root, "metrics.tsv", write_tsv)
    write_artifact(root, "coverage.json", lambda handle: handle.write(
        json.dumps(coverage, ensure_ascii=False, indent=2) + "\n",
    ))


def cli():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=PRIVATE_ROOT)
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--prompts", type=Path, default=SCRIPT_DIR / "prompts.json")
    parser.add_argument("--models", nargs="+")
    args = parser.parse_args()
    try:
        root = within(PRIVATE_ROOT, args.out)
        manifest = read_json(within(root, args.manifest or root / "manifest.json"))
        prompts_path = args.prompts.resolve()
        if not prompts_path.is_relative_to(SCRIPT_DIR):
            prompts_path = within(root, prompts_path)
        prompts = read_json(prompts_path)
        if manifest.get("version") != 1 or prompts.get("version") != 1:
            raise ValueError("expected version 1 manifest and prompts")
        models = selected_models(args.models or manifest.get("models") or DEFAULT_MODELS)
        rows, coverage = catalogue(root, manifest, prompts, models)
        write_outputs(root, rows, coverage)
        print(f"{coverage['covered_jobs']}/{coverage['expected_jobs']} primary cases · {len(rows)} indexed attempts")
        return 0
    except (AttributeError, OSError, TypeError, ValueError, KeyError) as error:
        print(f"catalogue failed ({type(error).__name__}): {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(cli())
