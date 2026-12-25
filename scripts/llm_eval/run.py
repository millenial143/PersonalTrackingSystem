#!/usr/bin/env python3
"""Run diary prompt evaluations against a local Ollama instance."""

import argparse
from collections import Counter
from contextlib import suppress
import asyncio
from datetime import datetime, timezone
import fcntl
import hashlib
import itertools
import json
import os
from pathlib import Path
import re
import sys
import time
from urllib.parse import urlsplit
from uuid import uuid4

import httpx


REPO = Path(__file__).resolve().parents[2]
PRIVATE_ROOT = REPO / "artifacts/llm-eval/2026-12-25"
SOURCES = {
    "0e6cca1a-5ec2-4b88-80c7-dcab471f1eb6": "thought",
    "4f43a003-50a3-4316-ba36-c75e7fd5c7ba": "idea",
    "efb43cd8-5bbc-460a-be37-f8222e9d64fb": "summary",
    "b0bbe5bf-4f6b-4743-9307-f4e0e27fe690": "diary",
}
CATEGORIES = frozenset(SOURCES.values())
STAGES = {
    "staged": ("correct", "themes", "title"),
    "json": ("combined",),
    "two_stage": ("correct", "metadata"),
    "chunked": ("correct", "metadata"),
    "audit": ("correct", "audit", "metadata"),
}
PLACEHOLDER = re.compile(r"\{(text|themes|category|draft)\}")
NANOSECONDS = 1_000_000_000
GPU_COMMAND_TIMEOUT = 5
GPU_SAMPLE_INTERVAL = 2


class InvalidResult(ValueError):
    pass


def json_bytes(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, allow_nan=False).encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


RUNNER_SHA256 = sha(Path(__file__).read_bytes())


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def write_json(path, value):
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_bytes(json_bytes(value) + b"\n")
    tmp.replace(path)


def source_data(source):
    return Path(source["path"]).read_bytes()


def load_inputs(manifest_path):
    manifest = read_json(manifest_path)
    if manifest.get("version") != 1:
        raise ValueError("unsupported manifest version")
    inputs = manifest["inputs"]
    if len(inputs) != len(SOURCES) or {item["id"] for item in inputs} != SOURCES.keys():
        raise ValueError("manifest must identify exactly the four authorized inputs")
    sources = []
    for item in inputs:
        source_id = item["id"]
        path = (manifest_path.parent / item["path"]).resolve()
        name = source_id + ".txt"
        if item["category"] != SOURCES[source_id] or path.name != name:
            raise ValueError("manifest source category or filename does not match the allowlist")
        if path.parent.parts[-3:] != ("NotesBase", "PTSDiary", "Texts") and not path.is_relative_to(PRIVATE_ROOT):
            raise ValueError("manifest source must be in NotesBase/PTSDiary/Texts or the private artifact tree")
        source = {"id": source_id, "category": item["category"], "path": str(path)}
        data = source_data(source)
        if not data.decode("utf-8").strip():
            raise ValueError("empty source")
        source["sha256"] = sha(data)
        if "sha256" in item and item["sha256"] != source["sha256"]:
            raise ValueError(f"source hash differs from manifest for {source_id}")
        sources.append(source)
    themes = manifest.get("known_themes", [])
    if not isinstance(themes, list) or not all(isinstance(item, str) and item.strip() for item in themes):
        raise ValueError("known_themes must be a list of nonempty strings")
    return manifest, sources, themes


def load_variants(path):
    config = read_json(path)
    if config.get("version") != 1:
        raise ValueError("unsupported prompts version")
    variants = {}
    for variant in config["variants"]:
        name = variant["id"]
        mode = variant["mode"]
        if not re.fullmatch(r"[a-z0-9_-]+", name) or name in variants or mode not in STAGES:
            raise ValueError("invalid or duplicate prompt variant")
        if not all(isinstance(variant.get(stage), str) and variant[stage].strip() for stage in STAGES[mode]):
            raise ValueError(f"{name} has a missing or empty prompt")
        if mode == "chunked" and (type(variant.get("chunk_chars")) is not int or variant["chunk_chars"] < 1):
            raise ValueError("chunked variant requires a positive chunk_chars")
        if "response_format" in variant and (
            variant["response_format"] != "json_schema" or mode == "staged"
        ):
            raise ValueError(f"{name} has an unsupported response format")
        overrides = variant.get("category_overrides", {})
        if not isinstance(overrides, dict) or not overrides.keys() <= CATEGORIES:
            raise ValueError(f"{name} has invalid category overrides")
        for stage_prompts in overrides.values():
            if not isinstance(stage_prompts, dict) or not stage_prompts.keys() <= set(STAGES[mode]):
                raise ValueError(f"{name} has unknown override stages")
            if not all(isinstance(prompt, str) and prompt.strip() for prompt in stage_prompts.values()):
                raise ValueError(f"{name} has a missing or empty override prompt")
        variants[name] = variant
    return variants


def effective_variant(variant, category):
    overrides = variant.get("category_overrides", {}).get(category, {})
    return {**variant, **overrides}


def prompt_hashes(variant):
    return {stage: sha(variant[stage].encode()) for stage in STAGES[variant["mode"]]}


def render(template, *, text, themes="", category="", draft=""):
    values = {"text": text, "themes": themes, "category": category, "draft": draft}
    return PLACEHOLDER.sub(lambda match: values[match.group(1)], template)


def catalog(variant, themes):
    if variant["id"] == "current":
        return "".join(theme + ", /n" for theme in themes)
    return "\n".join(themes)


def split_source(text, limit):
    """Split at paragraph boundaries, then line/word boundaries for long paragraphs."""
    while len(text) > limit:
        cut = limit
        for separator in ("\n\n", "\n", " "):
            index = text.rfind(separator, 0, limit)
            if index >= 0:
                cut = index + len(separator)
                break
        yield text[:cut]
        text = text[cut:]
    if text:
        yield text


def result_text(raw):
    if not isinstance(raw, str) or not raw.strip():
        raise InvalidResult("empty or non-string text")
    return raw.strip()


def result_title(raw):
    title = result_text(raw)
    if len(title.splitlines()) != 1 or "/" in title or "\\" in title:
        raise InvalidResult("title is multiline or contains a slash")
    return title


def result_themes(raw):
    if not isinstance(raw, list) or not raw:
        raise InvalidResult("themes must be a nonempty array")
    themes = [result_text(theme) for theme in raw]
    if any("<" in theme or ">" in theme or len(theme.splitlines()) != 1 for theme in themes):
        raise InvalidResult("theme contains tags or multiple lines")
    return themes


def reject_duplicate_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InvalidResult("JSON output contains duplicate keys")
        result[key] = value
    return result


def structured(raw, include_text):
    try:
        payload = json.loads(raw, object_pairs_hook=reject_duplicate_keys)
    except json.JSONDecodeError as error:
        raise InvalidResult("output is not a JSON object") from error
    keys = {"title", "themes", "text"} if include_text else {"title", "themes"}
    if not isinstance(payload, dict) or payload.keys() != keys:
        raise InvalidResult("JSON output has unexpected or missing fields")
    result = {"title": result_title(payload["title"]), "themes": result_themes(payload["themes"])}
    if include_text:
        result["text"] = result_text(payload["text"])
    return result


def response_schema(stage_name):
    text = {"type": "string", "minLength": 1}
    properties = {
        "title": text,
        "themes": {"type": "array", "minItems": 1, "items": text},
    }
    if stage_name == "combined":
        properties["text"] = text
    return {
        "type": "object",
        "properties": properties,
        "required": list(properties),
        "additionalProperties": False,
    }


def describe_matrix(models, variants, theme_modes, sources):
    for variant, theme_mode in itertools.product(variants, theme_modes):
        for turn, index in itertools.product(range(len(sources)), range(len(models))):
            yield models[index], variant, theme_mode, sources[(turn + index) % len(sources)]


def generation_options(args):
    options = {
        "num_ctx": args.context,
        "num_predict": args.output_tokens,
        "temperature": args.temperature,
        "seed": args.seed,
    }
    if args.use_mmap != "omit":
        options["use_mmap"] = args.use_mmap == "true"
    if args.num_gpu_layers is not None:
        options["num_gpu"] = args.num_gpu_layers
    return options


def job_config(tag, digest, variant, active_variant, theme_mode, source, theme_text, args):
    return {
        "runner_sha256": RUNNER_SHA256,
        "model": tag,
        "digest": digest,
        "variant": variant["id"],
        "variant_sha256": sha(json_bytes(variant)),
        "prompt_sha256": prompt_hashes(active_variant),
        "response_format": variant.get("response_format"),
        "input_id": source["id"],
        "category": source["category"],
        "source_sha256": source["sha256"],
        "theme_mode": theme_mode,
        "theme_sha256": sha(theme_text.encode()),
        "options": generation_options(args),
        "keep_alive": args.keep_alive,
        "think": None if args.think == "omit" else args.think == "true",
        "job_timeout_seconds": args.job_timeout,
    }


def utc_time():
    return datetime.now(timezone.utc).isoformat()


def remaining(deadline):
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise TimeoutError("deadline reached")
    return seconds


class Job:
    def __init__(self, path, config, deadline, client):
        self.path = path
        self.config = config
        self.deadline = deadline
        self.client = client
        self.stages = []

    async def stage(self, stage_name, prompt):
        request = {
            "model": self.config["model"],
            "messages": [{"role": "user", "content": prompt}],
            "stream": False,
            "truncate": False,
            "shift": False,
            "options": self.config["options"],
            "keep_alive": self.config["keep_alive"],
        }
        if self.config["think"] is not None:
            request["think"] = self.config["think"]
        if self.config.get("response_format") == "json_schema" and stage_name in ("combined", "metadata"):
            request["format"] = response_schema(stage_name)
        stem = self.path / stage_name
        write_json(stem.with_suffix(".request.json"), request)
        stage = {"name": stage_name, "prompt_sha256": sha(prompt.encode())}
        self.stages.append(stage)
        began = time.monotonic()
        try:
            timeout = remaining(self.deadline)
            response = await asyncio.wait_for(self.client.post("/api/chat", json=request), timeout)
            stem.with_suffix(".response.body").write_bytes(response.content)
            stage["http_status"] = response.status_code
            try:
                payload = response.json()
            except ValueError as error:
                if response.status_code != 200:
                    raise InvalidResult(f"Ollama returned HTTP {response.status_code}") from error
                raise InvalidResult("Ollama response is not JSON") from error
            message = payload.get("message") if isinstance(payload, dict) else None
            content = message.get("content") if isinstance(message, dict) else None
            if isinstance(content, str):
                output = stem.with_suffix(".output.md")
                output.write_text(content, encoding="utf-8")
                stage["output_markdown"] = output.name
            if response.status_code != 200:
                raise InvalidResult(f"Ollama returned HTTP {response.status_code}")
            if not isinstance(payload, dict):
                raise InvalidResult("Ollama response is not a JSON object")
            if payload.get("error"):
                raise InvalidResult("Ollama returned a model error")
            for key in ("done", "done_reason", "model", "prompt_eval_count", "eval_count"):
                stage[key] = payload.get(key)
            for key in ("total_duration", "load_duration", "prompt_eval_duration", "eval_duration"):
                value = payload.get(key)
                stage[key + "_seconds"] = value / NANOSECONDS if isinstance(value, (int, float)) else None
            count = stage["eval_count"]
            stage["output_cap_reached"] = stage["done_reason"] == "length" or (
                type(count) is int and count >= request["options"]["num_predict"]
            )
            if payload.get("done") is not True or stage["done_reason"] != "stop" or stage["output_cap_reached"]:
                raise InvalidResult("Ollama response did not stop naturally within the output cap")
            if not isinstance(message, dict):
                raise InvalidResult("Ollama response has no message")
            return result_text(content)
        finally:
            stage["wall_seconds"] = time.monotonic() - began
            write_json(stem.with_suffix(".metrics.json"), stage)

    async def pipeline(self, variant, source, theme_text, category):
        async def call(prompt_stage, text, *, stage_name=None, draft="", themes=theme_text):
            prompt = render(variant[prompt_stage], text=text, themes=themes, category=category, draft=draft)
            return await self.stage(stage_name or prompt_stage, prompt)

        mode = variant["mode"]
        if mode == "json":
            return structured(await call("combined", source), include_text=True)
        if mode == "chunked":
            chunks = split_source(source, variant["chunk_chars"])
            corrected = "\n\n".join([
                await call("correct", chunk, stage_name=f"correct-{index:03d}")
                for index, chunk in enumerate(chunks, 1)
            ])
        else:
            corrected = await call("correct", source, themes="" if mode == "staged" else theme_text)
        if mode == "audit":
            corrected = await call("audit", source, draft=corrected)
        if mode == "staged":
            themes = re.findall(r"<theme>(.*?)</theme>", await call("themes", corrected), re.DOTALL)
            metadata = {
                "themes": result_themes(themes),
                "title": result_title(await call("title", f"#### Type: #{category}\n\n{corrected}", themes="")),
            }
        else:
            metadata = structured(await call("metadata", corrected), include_text=False)
        return dict(metadata, text=corrected)


async def sample_gpu(samples, events, began):
    while True:
        events["attempts"] += 1
        try:
            process = await asyncio.create_subprocess_exec(
                "nvidia-smi", "--query-gpu=index,memory.used,memory.total",
                "--format=csv,noheader,nounits",
                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL,
            )
        except OSError:
            events["launch_errors"] += 1
            return
        try:
            output, _ = await asyncio.wait_for(process.communicate(), GPU_COMMAND_TIMEOUT)
            if process.returncode != 0:
                events["command_errors"] += 1
            else:
                devices = [tuple(int(value) for value in line.split(",")) for line in output.decode().splitlines()]
                if not devices or any(len(device) != 3 for device in devices):
                    raise ValueError("invalid GPU sample")
                elapsed = time.monotonic() - began
                at = utc_time()
                for index, used, total in devices:
                    samples.append({
                        "at": at, "elapsed_seconds": elapsed, "gpu": index,
                        "used_mib": used, "total_mib": total,
                    })
                events["sample_count"] += 1
        except TimeoutError:
            events["timeouts"] += 1
        except (UnicodeError, ValueError):
            events["parse_errors"] += 1
        except asyncio.CancelledError:
            events["cancelled_attempts"] += 1
            raise
        finally:
            if process.returncode is None:
                with suppress(ProcessLookupError):
                    process.kill()
                await process.wait()
        await asyncio.sleep(GPU_SAMPLE_INTERVAL)


def gpu_summary(samples, events, wall_seconds):
    times = sorted({sample["elapsed_seconds"] for sample in samples})
    boundaries = [0, *times, wall_seconds]
    return {
        "gpu_samples": samples,
        "gpu_sample_stats": {
            **events,
            "first_sample_seconds": times[0] if times else None,
            "last_sample_seconds": times[-1] if times else None,
            "max_gap_seconds": max(end - start for start, end in zip(boundaries, boundaries[1:])),
        },
        "gpu_observed_peak_used_mib": {
            str(index): max(sample["used_mib"] for sample in samples if sample["gpu"] == index)
            for index in {sample["gpu"] for sample in samples}
        },
    }


def text_metrics(value):
    return {"chars": len(value), "words": len(value.split())}


def write_report(folder, record, result):
    config = record["config"]
    lines = [
        f"# {config['category']} · {config['model']} · {config['variant']} · {config['theme_mode']}",
        "",
        f"Вход — `{config['input_id']}`",
        f"Статус — {record['status']}",
        f"Время пайплайна — {record['wall_seconds']:.2f} с",
        "",
    ]
    if result is None:
        lines.extend([f"Ошибка — {record['error']}", ""])
    else:
        lines.extend([f"## {result['title']}", "", *[f"- {theme}" for theme in result["themes"]], "", result["text"], ""])
    outputs = [stage for stage in record["stages"] if "output_markdown" in stage]
    if outputs:
        lines.extend(["## Ответы этапов", ""])
        lines.extend(f"- [{stage['name']}]({stage['output_markdown']})" for stage in outputs)
        lines.append("")
    (folder / "result.md").write_text("\n".join(lines), encoding="utf-8")


async def run_job(client, job_dir, config, variant, source, theme_text, deadline, metrics_path, gpu):
    attempt_id = uuid4().hex
    folder = job_dir / attempt_id
    folder.mkdir(parents=True)
    job = Job(folder, config, deadline, client)
    record = {
        "job_id": job_dir.name,
        "attempt_id": attempt_id,
        "config": config,
        "started_at": utc_time(),
        "status": "running",
        "stages": job.stages,
    }
    write_json(folder / "job.json", record)
    began = time.monotonic()
    samples = []
    gpu_events = Counter(dict.fromkeys(
        ("attempts", "sample_count", "launch_errors", "command_errors", "timeouts", "parse_errors", "cancelled_attempts"), 0,
    ))
    sampler = asyncio.create_task(sample_gpu(samples, gpu_events, began)) if gpu else None
    result = None
    try:
        data = source_data(source)
        if sha(data) != source["sha256"]:
            raise InvalidResult("source changed after planning")
        text = data.decode("utf-8")
        record["source"] = text_metrics(text)
        result = await job.pipeline(variant, text, theme_text, source["category"])
        remaining(deadline)
        record["output"] = text_metrics(result["text"])
        record["char_retention"] = len(result["text"]) / len(text)
        record["theme_count"] = len(result["themes"])
        record["status"] = "passed"
    except (TimeoutError, httpx.TimeoutException):
        record.update(status="error", error="deadline exceeded")
        result = None
    except (InvalidResult, httpx.HTTPError, OSError, UnicodeError) as error:
        record.update(status="error", error=str(error) if isinstance(error, InvalidResult) else type(error).__name__)
        result = None
    except asyncio.CancelledError:
        record.update(status="error", error="cancelled")
        raise
    finally:
        record["wall_seconds"] = time.monotonic() - began
        record["finished_at"] = utc_time()
        record["output_cap_reached"] = any(stage.get("output_cap_reached", False) for stage in job.stages)
        for key in ("eval_count", "prompt_eval_count"):
            counts = [stage[key] for stage in job.stages if type(stage.get(key)) is int]
            record[key] = sum(counts) if counts else None
        if sampler is not None:
            sampler.cancel()
            try:
                await sampler
            except asyncio.CancelledError:
                pass
            except Exception:
                gpu_events["unexpected_errors"] += 1
            record.update(gpu_summary(samples, gpu_events, record["wall_seconds"]))
        if record["status"] != "running":
            if result is not None:
                write_json(folder / "result.json", result)
            write_report(folder, record, result)
            write_json(folder / "job.json", record)
            with metrics_path.open("ab") as metrics:
                metrics.write(json_bytes(record) + b"\n")
            if record["status"] == "passed":
                write_json(job_dir / "completed.json", {"attempt_id": attempt_id})
    return record


def completed(job_dir, config):
    try:
        attempt_id = read_json(job_dir / "completed.json")["attempt_id"]
        if not re.fullmatch(r"[a-f0-9]{32}", attempt_id):
            return False
        path = job_dir / attempt_id
        saved = read_json(path / "job.json")
        if saved["status"] != "passed" or saved["config"] != config:
            return False
        structured((path / "result.json").read_text(encoding="utf-8"), include_text=True)
        return (path / "result.md").is_file() and all(
            (path / (stage["name"] + ".request.json")).is_file()
            and (path / (stage["name"] + ".response.body")).is_file()
            for stage in saved["stages"]
        )
    except (OSError, KeyError, TypeError, ValueError):
        return False


async def model_digests(client, models, deadline):
    timeout = min(10, remaining(deadline))
    response = await asyncio.wait_for(client.get("/api/tags"), timeout)
    response.raise_for_status()
    tags = response.json()["models"]
    digests = {item["name"]: item.get("digest") for item in tags}
    selected = {}
    for model in models:
        canonical = model if ":" in model.rsplit("/", 1)[-1] else model + ":latest"
        digest = digests.get(canonical)
        if not isinstance(digest, str) or not re.fullmatch(r"(sha256:)?[0-9a-f]{64}", digest):
            raise ValueError(f"Ollama has no digest for installed model {model}")
        selected[model] = digest
    return selected


async def run_matrix(args, matrix, models, themes, deadline):
    processed = 0
    reused = 0
    failures = 0
    transport = httpx.AsyncHTTPTransport(retries=0)
    async with httpx.AsyncClient(
        base_url=args.base_url, transport=transport, timeout=None, trust_env=False,
    ) as client:
        digests = await model_digests(client, models, deadline)
        for model, variant, theme_mode, source in matrix:
            if time.monotonic() >= deadline or (args.limit_jobs is not None and processed >= args.limit_jobs):
                break
            theme_text = catalog(variant, themes if theme_mode == "known" else [])
            active_variant = effective_variant(variant, source["category"])
            config = job_config(model, digests[model], variant, active_variant, theme_mode, source, theme_text, args)
            job_id = sha(json_bytes(config))
            job_dir = args.out / "jobs" / job_id
            if completed(job_dir, config):
                reused += 1
                continue
            job_deadline = min(deadline, time.monotonic() + args.job_timeout)
            record = await run_job(
                client, job_dir, config, active_variant, source, theme_text, job_deadline, args.out / "metrics.jsonl",
                args.gpu_sample,
            )
            processed += 1
            if record["status"] != "passed":
                failures += 1
            print(f"{record['status']} {model} {variant['id']} {theme_mode} {source['category']} "
                  f"{record['wall_seconds']:.2f}s {job_id}", flush=True)
            if record.get("error") == "deadline exceeded":
                # Ollama may still be unwinding a disconnected request.
                break
    print(json.dumps({"attempted": processed, "failed": failures, "reused": reused, "matrix": len(matrix)}))
    return int(failures > 0)


def selections(args_value, defaults):
    if args_value is None:
        return list(dict.fromkeys(defaults))
    return list(dict.fromkeys(part for value in args_value for part in value.split(",") if part))


def cli():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--prompts", type=Path, default=Path(__file__).with_name("prompts.json"))
    parser.add_argument("--out", type=Path, default=PRIVATE_ROOT)
    parser.add_argument("--base-url", default="http://127.0.0.1:11435")
    parser.add_argument("--models", nargs="+")
    parser.add_argument("--variants", nargs="+")
    parser.add_argument("--theme-modes", nargs="+", default=["known", "none"])
    parser.add_argument("--deadline", help="absolute UTC timestamp, default is manifest deadline")
    parser.add_argument("--job-timeout", type=float, default=1200)
    parser.add_argument("--context", type=int, default=16384)
    parser.add_argument("--output-tokens", type=int, default=8192)
    parser.add_argument("--temperature", type=float, default=0)
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--keep-alive", default="5m")
    parser.add_argument("--think", choices=["false", "true", "omit"], default="false")
    parser.add_argument("--use-mmap", choices=["true", "false", "omit"], default="omit",
                        help="Ollama use_mmap option (default: omit)")
    parser.add_argument("--num-gpu-layers", type=int,
                        help="Ollama num_gpu option, a nonnegative layer count (default: omit)")
    parser.add_argument("--gpu-sample", action="store_true")
    parser.add_argument("--plan", action="store_true")
    parser.add_argument("--limit-jobs", type=int)
    args = parser.parse_args()
    if args.num_gpu_layers is not None and args.num_gpu_layers < 0:
        parser.error("--num-gpu-layers must be nonnegative")
    args.out = args.out.resolve()
    try:
        manifest, sources, themes = load_inputs(args.manifest.resolve())
        variants = load_variants(args.prompts)
        models = selections(args.models, manifest.get("models", []))
        variant_names = selections(args.variants, variants)
        theme_modes = selections(args.theme_modes, [])
        if not models or any(not isinstance(model, str) or not re.fullmatch(r"[A-Za-z0-9_.:/-]+", model)
                             for model in models):
            raise ValueError("specify Ollama model tags with --models")
        if not variant_names or not set(variant_names) <= variants.keys():
            raise ValueError("unknown or empty variant selection")
        if not theme_modes or not set(theme_modes) <= {"known", "none"}:
            raise ValueError("theme modes must be known or none")
        if not args.out.is_relative_to(PRIVATE_ROOT):
            raise ValueError("output must be inside the private artifact tree")
        endpoint = urlsplit(args.base_url)
        if (endpoint.scheme != "http" or endpoint.hostname not in {"127.0.0.1", "::1", "localhost"}
                or endpoint.username or endpoint.password or endpoint.path not in ("", "/")
                or endpoint.query or endpoint.fragment):
            raise ValueError("Ollama URL must be a local HTTP origin")
        if not 0 < args.job_timeout <= 1200 or not 1 <= args.output_tokens <= args.context or not (
            0 <= args.temperature < float("inf")
        ) or (args.limit_jobs is not None and args.limit_jobs < 1):
            raise ValueError("invalid generation or batch limits")
        end = datetime.fromisoformat((args.deadline or manifest["deadline"]).replace("Z", "+00:00"))
        if end.utcoffset() != timezone.utc.utcoffset(None):
            raise ValueError("deadline must be in UTC")
        deadline = time.monotonic() + (end - datetime.now(timezone.utc)).total_seconds()
        matrix = list(describe_matrix(models, [variants[name] for name in variant_names], theme_modes, sources))
        if args.plan:
            print(json.dumps({
                "jobs": len(matrix),
                "deadline": end.isoformat(),
                "options": generation_options(args),
                "schedule": [{
                    "model": model, "variant": variant["id"], "variant_sha256": sha(json_bytes(variant)),
                    "prompt_sha256": prompt_hashes(effective_variant(variant, source["category"])),
                    "response_format": variant.get("response_format"),
                    "theme_mode": mode, "theme_sha256": sha(catalog(variant, themes if mode == "known" else []).encode()),
                    "input_id": source["id"], "source_sha256": source["sha256"],
                } for model, variant, mode, source in matrix],
            }, indent=2))
            return 0
        remaining(deadline)
        os.umask(0o077)
        args.out.mkdir(parents=True, exist_ok=True)
        with (PRIVATE_ROOT / ".runner.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return asyncio.run(run_matrix(args, matrix, models, themes, deadline))
    except BlockingIOError:
        print("another benchmark runner holds the private artifact lock", file=sys.stderr)
    except TimeoutError:
        print("deadline reached before the schedule could run", file=sys.stderr)
    except (ValueError, KeyError, TypeError, OSError, httpx.HTTPError) as error:
        print(f"benchmark setup failed ({type(error).__name__}): {error}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(cli())
