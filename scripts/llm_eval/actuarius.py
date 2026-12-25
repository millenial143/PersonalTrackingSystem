#!/usr/bin/env python3
"""Evaluate the original Actuarius note functions with fixed input categories."""

import argparse
import ast
from collections.abc import Mapping
from datetime import datetime, timezone
import fcntl
import importlib.metadata
import importlib.util
import itertools
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
from types import SimpleNamespace
from urllib.parse import urlsplit
from uuid import uuid4

import httpx

from run import (
    PRIVATE_ROOT, SOURCES, InvalidResult, json_bytes, read_json, remaining, result_text,
    result_title, sha, text_metrics, utc_time, write_json, write_report,
)

SOURCE_DIR = Path.home() / "ImportantSyncFolder/NotesBase/PTSDiary/Texts"
AGENT_FILE = Path.home() / "HDD/Files/projects/personal/agents/Actuarius/src/modules/agent.py"
PACKAGES = ("langchain", "langchain-core", "langchain-ollama", "langgraph", "langsmith", "ollama")
COUNTS = ("prompt_eval_count", "eval_count")
FUNCTIONS = ("fix_note", "indentify_themes", "generate_name")
TELEMETRY = COUNTS + ("done", "done_reason", "model", "total_duration", "load_duration",
                      "prompt_eval_duration", "eval_duration")
DIGEST = re.compile(r"[0-9a-f]{64}")


def load_manifest(path):
    manifest = read_json(path)
    sources = manifest["inputs"]
    if manifest["version"] != 1 or len(sources) != len(SOURCES) or {s["id"] for s in sources} != SOURCES.keys():
        raise ValueError("manifest must identify exactly the four authorized inputs")
    for source in sources:
        identifier = source["id"]
        expected_path = SOURCE_DIR / (identifier + ".txt")
        source_path = path.parent / source["path"]
        if (source["category"] != SOURCES[identifier] or source_path.name != expected_path.name
                or source_path.resolve() != expected_path.resolve() or expected_path.is_symlink()
                or not DIGEST.fullmatch(source.get("sha256", ""))):
            raise ValueError("manifest source must match the pinned filename, category and SHA-256")
    themes = manifest["known_themes"]
    if not isinstance(themes, list) or not all(isinstance(theme, str) and theme.strip() for theme in themes):
        raise ValueError("known_themes must be a list of nonempty strings")
    return manifest


def source_text(config):
    identifier = config["input_id"]
    path = SOURCE_DIR / (identifier + ".txt")
    if SOURCES.get(identifier) != config["category"] or identifier not in SOURCES or path.is_symlink():
        raise ValueError("source is outside the allowlist")
    data = path.read_bytes()
    if sha(data) != config["source_sha256"]:
        raise ValueError("source SHA-256 differs from the manifest")
    text = data.decode("utf-8")
    if not text.strip():
        raise ValueError("source is empty")
    return text


def check_endpoint(base_url):
    endpoint = urlsplit(base_url)
    if (endpoint.scheme != "http" or endpoint.hostname not in {"127.0.0.1", "::1", "localhost"}
            or endpoint.username is not None or endpoint.path not in ("", "/")
            or endpoint.query or endpoint.fragment):
        raise ValueError("Ollama URL must be a local HTTP origin")


def model_metadata(base_url, deadline):
    check_endpoint(base_url)
    with httpx.Client(base_url=base_url, trust_env=False) as client:
        response = client.get("/api/tags", timeout=min(10, remaining(deadline)))
        response.raise_for_status()
        installed = next((item for item in response.json()["models"] if item.get("name") == "phi4:latest"), {})
        digest = installed.get("digest", "")
        if not DIGEST.fullmatch(digest.removeprefix("sha256:")):
            raise ValueError("Ollama has no digest for installed model phi4:latest")
        response = client.post("/api/show", json={"model": "phi4"}, timeout=min(10, remaining(deadline)))
        response.raise_for_status()
        show = response.json()
    return digest, {key: show[key] for key in ("details", "capabilities", "model_info", "parameters") if key in show}


def agent_metadata():
    data = AGENT_FILE.read_bytes()
    source = data.decode("utf-8")
    functions = {
        node.name: sha(ast.get_source_segment(source, node).encode())
        for node in ast.parse(source).body
        if isinstance(node, ast.FunctionDef) and node.name in FUNCTIONS
    }
    if functions.keys() != set(FUNCTIONS):
        raise ValueError("Actuarius module does not define the expected functions")
    return {"agent_sha256": sha(data), "function_sha256": functions}


def invoke_original(module, text, category, known_themes, stages, stage_path):
    original_invoke = module.agent.invoke

    def observe(*args, **kwargs):
        started = time.monotonic()
        result = original_invoke(*args, **kwargs)
        message = result["messages"][-1]
        metadata = message.response_metadata
        stage = {"name": FUNCTIONS[len(stages)],
                 "wall_seconds": time.monotonic() - started}
        stage.update({key: metadata[key] for key in TELEMETRY if key in metadata})
        if isinstance(message.content, str):
            output = stage_path.with_name(f"{stage['name']}.output.md")
            output.write_text(message.content, encoding="utf-8")
            stage["output_markdown"] = output.name
        stages.append(stage)
        write_json(stage_path, stages)
        return result

    # LangGraph exposes invoke as a method. Wrap only its reference in this private worker.
    module.agent = SimpleNamespace(invoke=observe)
    corrected = module.fix_note(text)
    result_text(corrected)
    themes = module.indentify_themes(corrected, known_themes)
    title = module.generate_name(f"#### Type: #{category}\n\n{corrected}")
    if not isinstance(themes, list) or not all(isinstance(theme, str) for theme in themes):
        raise InvalidResult("legacy themes are not a list of strings")
    return {"text": corrected, "themes": themes, "title": result_title(title), "category": category}


def override_backend_options(module, runtime_options):
    if not isinstance(runtime_options, dict) or not runtime_options or runtime_options.keys() - {
        "use_mmap", "num_gpu", "num_ctx",
    }:
        raise ValueError("invalid Actuarius backend overrides")
    num_gpu = runtime_options.get("num_gpu", 0)
    if type(runtime_options.get("use_mmap", False)) is not bool or type(num_gpu) is not int or num_gpu < 0:
        raise ValueError("invalid Actuarius backend override values")
    num_ctx = runtime_options.get("num_ctx", 1)
    if type(num_ctx) is not int or num_ctx < 1:
        raise ValueError("Actuarius backend num_ctx must be a positive integer")

    from ollama import Options

    client = getattr(getattr(module, "model", None), "_client", None)
    original_chat = getattr(client, "chat", None)
    if not callable(original_chat):
        raise ValueError("incompatible Actuarius model client for backend overrides")

    def chat(*args, options=None, **kwargs):
        if isinstance(options, Options):
            options = options.model_dump(exclude_none=True)
        if options is not None and not isinstance(options, Mapping):
            raise ValueError("incompatible Ollama chat options for backend overrides")
        return original_chat(*args, options={**(options or {}), **runtime_options}, **kwargs)

    try:
        client.chat = chat
    except (AttributeError, TypeError) as error:
        raise ValueError("incompatible Actuarius model client for backend overrides") from error


def worker(folder):
    config = read_json(folder / "job.json")["config"]
    launch = read_json(folder / "launch.json")
    text = source_text(config)
    if sha(AGENT_FILE.read_bytes()) != config["agent_sha256"]:
        raise ValueError("Actuarius module changed after planning")
    spec = importlib.util.spec_from_file_location("actuarius_original_agent", AGENT_FILE)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    if "runtime_options" in launch:
        override_backend_options(module, launch["runtime_options"])
    result = invoke_original(module, text, config["category"], launch["themes"], [], folder / "stages.json")
    write_json(folder / "result.json", result)


def run_worker(folder, base_url, deadline):
    env = {key: value for key, value in os.environ.items() if not key.lower().endswith("_proxy")}
    env.update(OLLAMA_HOST=base_url, LANGSMITH_TRACING="false", LANGCHAIN_TRACING="false",
               LANGCHAIN_TRACING_V2="false", PYTHONDONTWRITEBYTECODE="1")
    with (folder / "trace.log").open("wb") as trace:
        with subprocess.Popen([sys.executable, "-B", "-u", __file__, "--worker", str(folder)],
                              stdout=trace, stderr=subprocess.STDOUT, env=env, start_new_session=True) as process:
            try:
                status = process.wait(timeout=remaining(deadline))
                remaining(deadline)
                return status
            except subprocess.TimeoutExpired as error:
                raise TimeoutError("deadline exceeded") from error
            finally:
                if process.poll() is None:
                    try:
                        os.killpg(process.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    process.wait()


def run_job(out, config, themes, base_url, deadline):
    job_id = sha(json_bytes(config))
    attempt = uuid4().hex
    folder = out / "jobs" / job_id / attempt
    folder.mkdir(parents=True)
    record = {"job_id": job_id, "attempt_id": attempt, "config": config,
              "started_at": utc_time(), "status": "running"}
    write_json(folder / "job.json", record)
    launch = {"themes": themes}
    if "runtime_options" in config:
        launch["runtime_options"] = config["runtime_options"]
    write_json(folder / "launch.json", launch)
    started = time.monotonic()
    result = None
    try:
        record["source"] = text_metrics(source_text(config))
        status = run_worker(folder, base_url, min(deadline, started + 1200))
        if status:
            raise ValueError(f"legacy worker exited with code {status}; see trace.log")
        result = read_json(folder / "result.json")
        record.update(output=text_metrics(result["text"]), theme_count=len(result["themes"]),
                      char_retention=len(result["text"]) / record["source"]["chars"],
                      legacy_empty_themes=not result["themes"])
    except TimeoutError:
        record.update(status="error", error="deadline exceeded")
    except KeyboardInterrupt:
        record.update(status="error", error="cancelled")
        raise
    except (ValueError, OSError) as error:
        record.update(status="error", error=str(error))
    finally:
        record.update(wall_seconds=time.monotonic() - started, finished_at=utc_time())
        stage_path = folder / "stages.json"
        record["stages"] = read_json(stage_path) if stage_path.exists() else []
        for key in COUNTS:
            values = [stage[key] for stage in record["stages"] if type(stage.get(key)) is int]
            record[key] = sum(values) if values else None
        record["output_cap_reached"] = any(stage.get("done_reason") == "length" for stage in record["stages"])
        if record["status"] == "running":
            stage_names = tuple(stage.get("name") for stage in record["stages"])
            unfinished = [
                stage.get("name") for stage in record["stages"]
                if stage.get("done_reason") != "stop" or stage.get("done") is False
            ]
            if stage_names != FUNCTIONS:
                record.update(status="error", error="legacy stage records are missing or out of order")
            elif unfinished:
                record.update(status="error", error=f"legacy stages did not stop naturally: {', '.join(unfinished)}")
            elif not any(theme.strip() for theme in result["themes"]):
                record.update(status="error", error="legacy result has no nonempty themes")
            else:
                record["status"] = "passed"
        write_report(folder, record, result)
        write_json(folder / "job.json", record)
        with (out / "metrics.jsonl").open("ab") as metrics:
            metrics.write(json_bytes(record) + b"\n")
    return record


def parse_utc(value):
    deadline = datetime.fromisoformat(value.replace("Z", "+00:00"))
    if deadline.utcoffset() != timezone.utc.utcoffset(None):
        raise ValueError("deadline must be in UTC")
    return deadline


def signal_stop(_signum, _frame):
    raise KeyboardInterrupt


def cli():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--out", type=Path, default=PRIVATE_ROOT / "legacy")
    parser.add_argument("--base-url", default="http://127.0.0.1:11435")
    parser.add_argument("--deadline", required=True, help="absolute UTC deadline")
    parser.add_argument("--theme-modes", nargs="+", choices=("known", "none"), default=["known", "none"])
    parser.add_argument("--use-mmap", choices=("true", "false", "omit"), default="omit",
                        help="Ollama backend mmap override for original functions (default: omit)")
    parser.add_argument("--num-gpu-layers", type=int,
                        help="Ollama num_gpu override for original functions (default: omit)")
    parser.add_argument("--context", type=int,
                        help="Ollama num_ctx override for original functions (default: omit)")
    parser.add_argument("--limit-jobs", type=int)
    args = parser.parse_args()
    if args.num_gpu_layers is not None and args.num_gpu_layers < 0:
        parser.error("--num-gpu-layers must be nonnegative")
    if args.context is not None and args.context < 1:
        parser.error("--context must be positive")
    runtime_options = {}
    if args.use_mmap != "omit":
        runtime_options["use_mmap"] = args.use_mmap == "true"
    if args.num_gpu_layers is not None:
        runtime_options["num_gpu"] = args.num_gpu_layers
    if args.context is not None:
        runtime_options["num_ctx"] = args.context
    try:
        out = args.out.resolve()
        if not out.is_relative_to(PRIVATE_ROOT) or out == PRIVATE_ROOT:
            raise ValueError("output must be in a subdirectory of the private artifact tree")
        if args.limit_jobs is not None and args.limit_jobs < 1:
            raise ValueError("job limit must be positive")
        manifest = load_manifest(args.manifest.resolve())
        end = min(parse_utc(args.deadline), parse_utc(manifest["deadline"]))
        deadline = time.monotonic() + (end - datetime.now(timezone.utc)).total_seconds()
        remaining(deadline)
        os.umask(0o077)
        with (PRIVATE_ROOT / ".runner.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            out.mkdir(parents=True, exist_ok=True)
            digest, show = model_metadata(args.base_url, deadline)
            common = {
                "model": "phi4", "model_digest": digest, "variant": "actuarius-original",
                "api_show": show, "packages": {package: importlib.metadata.version(package) for package in PACKAGES},
                **agent_metadata(), "generation_options": "Actuarius ChatOllama defaults",
                "skipped_steps": ["classification", "date", "original filesystem and database operations"],
            }
            if runtime_options:
                common.update(variant="actuarius-original-backend-override", runtime_options=runtime_options,
                              generation_options="Actuarius original functions with backend overrides")
            jobs = itertools.product(dict.fromkeys(args.theme_modes), manifest["inputs"])
            failures = 0
            for mode, source in itertools.islice(jobs, args.limit_jobs):
                remaining(deadline)
                themes = manifest["known_themes"] if mode == "known" else []
                config = dict(common, theme_mode=mode, theme_sha256=sha(json_bytes(themes)),
                              input_id=source["id"], category=source["category"], source_sha256=source["sha256"])
                record = run_job(out, config, themes, args.base_url, deadline)
                print(f"{record['status']} phi4 {config['variant']} {mode} {source['category']} "
                      f"{record['wall_seconds']:.2f}s {record['job_id']}", flush=True)
                failures += record["status"] != "passed"
                if record.get("error") == "deadline exceeded":
                    return 2
            return int(bool(failures))
    except BlockingIOError:
        print("another benchmark runner holds the private artifact lock", file=sys.stderr)
    except KeyboardInterrupt:
        print("legacy benchmark interrupted", file=sys.stderr)
    except (ValueError, KeyError, TypeError, OSError, httpx.HTTPError, importlib.metadata.PackageNotFoundError) as error:
        print(f"legacy benchmark failed ({type(error).__name__}): {error}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--worker":
        folder = Path(sys.argv[2]).resolve()
        if not folder.is_relative_to(PRIVATE_ROOT):
            raise SystemExit("legacy worker requires a private artifact directory")
        check_endpoint(os.environ["OLLAMA_HOST"])
        worker(folder)
    else:
        signal.signal(signal.SIGTERM, signal_stop)
        raise SystemExit(cli())
