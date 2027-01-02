import json
from pathlib import Path
import shutil
import subprocess
import sys
ROOT = Path(__file__).resolve().parents[3] / "services/llm-server"
sys.path.insert(0, str(ROOT))


def test_standalone_configuration_and_overwrite(tmp_path):
    folder = tmp_path / "llm"
    folder.mkdir()
    for path in ROOT.glob("*.py"):
        shutil.copy(path, folder)
    for name in ("Dockerfile", "Dockerfile.ollama", "requirements.lock"):
        (folder/name).write_text("test")
    args = [sys.executable, str(folder/"configure.py"), "--non-interactive", "--output", str(folder),
            "--gpu-directory", str(tmp_path/"gpu"), "--address", "192.168.0.47", "--init-gpu-state"]
    result = subprocess.run(args, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    compose = json.loads((folder/"compose.yaml").read_text())
    assert set(compose["services"]) == {"api", "ollama", "caddy"}
    assert "ports" not in compose["services"]["ollama"]
    assert "ports" not in compose["services"]["api"]
    ollama = compose["services"]["ollama"]
    assert ollama["build"] == {"context": ".", "dockerfile": "Dockerfile.ollama"}
    assert "image" not in ollama and "env_file" not in ollama
    runtime = dict(line.split("=", 1) for line in (folder/"runtime.env").read_text().splitlines())
    assert runtime["PTS_LLM_MODEL"] == "phi4"
    assert runtime["PTS_LLM_CONTEXT"] == "16384"
    assert runtime["PTS_LLM_OUTPUT_TOKENS"] == "4096"
    assert runtime["PTS_OLLAMA_CONTROL_URL"] == "http://ollama:11435"
    assert runtime["PTS_OLLAMA_CONTROL_KEY"] != runtime["PTS_LLM_KEY"]
    assert ollama["environment"]["PTS_OLLAMA_CONTROL_KEY"] == runtime["PTS_OLLAMA_CONTROL_KEY"]
    assert "default_sni 192.168.0.47" in (folder/"Caddyfile").read_text()
    original = (folder/"runtime.env").read_bytes()
    assert "PTS_LLM_KEY=" not in result.stdout
    subprocess.run(args+["--model", "other"], input="n\n", text=True, capture_output=True, check=True)
    assert (folder/"runtime.env").read_bytes() == original
    subprocess.run(args, input="y\n", text=True, capture_output=True, check=True)
    assert (folder/"runtime.env").read_bytes() == original
    subprocess.run(args + ["--model", "custom", "--context", "8192", "--output-tokens", "2048"],
                   input="y\n", text=True, capture_output=True, check=True)
    customized = (folder/"runtime.env").read_bytes()
    assert b"PTS_LLM_MODEL=custom\n" in customized
    assert b"PTS_LLM_CONTEXT=8192\n" in customized
    assert b"PTS_LLM_OUTPUT_TOKENS=2048\n" in customized
    subprocess.run(args, input="y\n", text=True, capture_output=True, check=True)
    assert (folder/"runtime.env").read_bytes() == customized
    if shutil.which("docker"):
        subprocess.run(["docker", "compose", "-f", str(folder/"compose.yaml"), "config", "--quiet"], capture_output=True, text=True, check=True)


def test_interactive_explicit_initialization_and_saved_models_default(tmp_path, monkeypatch):
    import configure
    folder = tmp_path/"llm"
    folder.mkdir()
    for name in ("Dockerfile", "Dockerfile.ollama", "ollama_supervisor.py", "app.py", "requirements.lock"):
        (folder/name).write_text("test")
    store = tmp_path/"models"
    for sub in ("blobs", "manifests"):
        (store/sub).mkdir(parents=True)
        (store/sub/"original").write_text("preserved")
    answers = []
    invalid = {"Домен/IP": "999.999.999.999", "IP входящего": "oops", "HTTPS порт": "abc",
               "HTTP порт": "18002", "TLS": "wrong", "Имя Compose": "UPPER!",
               "Модель Ollama": "bad model", "GPU shared": "wrong", "GPU device": "invalid!",
               "Общий абсолютный": "relative", "Контекст": "1", "Резерв ответа": "99999",
               "Deadline": "0", "Папка уже": str(tmp_path/"missing")}
    def answer(prompt):
        answers.append(prompt)
        for prefix, value in list(invalid.items()):
            if prompt.startswith(prefix):
                del invalid[prefix]
                return value
        return "y" if "Введите y" in prompt or "введите y" in prompt else ""
    monkeypatch.setattr("builtins.input", answer)
    keys = iter(["bad key", "valid-key", ""])
    monkeypatch.setattr(configure.getpass, "getpass", lambda prompt: next(keys))
    monkeypatch.setattr(sys, "argv", ["configure.py", "--output", str(folder), "--gpu-directory", str(tmp_path/"gpu"), "--models-directory", str(store)])
    assert configure.main() == 0
    assert not invalid
    assert sum(p.startswith("Домен/IP") for p in answers) == 2
    assert any("Создать состояние" in p for p in answers)
    assert (tmp_path/"gpu/state.json").exists()
    monkeypatch.setattr(sys, "argv", ["configure.py", "--output", str(folder), "--gpu-directory", str(tmp_path/"gpu")])
    assert configure.main() == 0
    compose = json.loads((folder/"compose.yaml").read_text())
    assert compose["services"]["ollama"]["volumes"][1]["source"] == str(store)


def test_gpu_decline_and_bad_existing_state_retry_without_reset(tmp_path, monkeypatch, capsys):
    from argparse import Namespace
    import configure
    from gpu_state import initialize
    empty, partial, corrupt, good = (tmp_path/name for name in ("empty", "partial", "corrupt", "good"))
    partial.mkdir()
    (partial/"transition.lock").write_text("preserve")
    initialize(corrupt)
    (corrupt/"state.json").write_text("broken-json")
    linked, unrelated = tmp_path/"linked", tmp_path/"unrelated"
    initialize(linked)
    (linked/"llm.instance.lock").unlink()
    (linked/"llm.instance.lock").symlink_to(partial/"transition.lock")
    unrelated.mkdir()
    (unrelated/"keep.txt").write_text("preserved")
    initialize(good)
    responses = iter(["n", str(partial), str(corrupt), str(linked), str(unrelated), str(good)])
    monkeypatch.setattr("builtins.input", lambda prompt: next(responses))
    args = Namespace(gpu_directory=str(empty), gpu_device="0", init_gpu_state=False, non_interactive=False)
    assert configure.shared_gpu_directory(args) == good
    assert not empty.exists()
    assert (partial/"transition.lock").read_text() == "preserve"
    assert not (partial/"state.json").exists()
    assert (corrupt/"state.json").read_text() == "broken-json"
    assert (linked/"llm.instance.lock").is_symlink()
    assert not (unrelated/"state.json").exists()
    output = capsys.readouterr().out
    assert "инициализация отменена" in output and "неполное" in output and "повреждён" in output


def test_gpu_permissions_retry_and_clean_cancel(tmp_path, monkeypatch, capsys):
    from argparse import Namespace
    import configure
    from gpu_state import initialize
    denied, good = tmp_path/"denied", tmp_path/"good"
    initialize(denied)
    initialize(good)
    original = configure.os.access
    monkeypatch.setattr(configure.os, "access", lambda path, mode: False if Path(path) == denied else original(path, mode))
    monkeypatch.setattr("builtins.input", lambda prompt: str(good))
    args = Namespace(gpu_directory=str(denied), gpu_device="0", init_gpu_state=False, non_interactive=False)
    assert configure.shared_gpu_directory(args) == good
    assert "нет доступа" in capsys.readouterr().out
    for interruption in (EOFError, KeyboardInterrupt):
        monkeypatch.setattr(configure, "generate", lambda args, exc=interruption: (_ for _ in ()).throw(exc()))
        monkeypatch.setattr(sys, "argv", ["configure.py"])
        assert configure.main() == 130


def test_existing_store_is_bound_without_mutation_and_no_implicit_gpu_init(tmp_path):
    folder = tmp_path / "llm"
    folder.mkdir()
    for path in ROOT.glob("*.py"):
        shutil.copy(path, folder)
    for name in ("Dockerfile", "Dockerfile.ollama", "requirements.lock"):
        (folder/name).write_text("test")
    args = [sys.executable, str(folder/"configure.py"), "--non-interactive", "--output", str(folder),
            "--gpu-directory", str(tmp_path/"gpu")]
    result = subprocess.run(args, capture_output=True, text=True)
    assert result.returncode == 2
    assert not (tmp_path/"gpu").exists()
    store = tmp_path/"models"
    for sub in ("blobs", "manifests"):
        (store/sub).mkdir(parents=True)
        (store/sub/"original").write_text("preserved")
    args += ["--gpu-mode", "dedicated", "--models-directory", str(store)]
    result = subprocess.run(args, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    compose = json.loads((folder/"compose.yaml").read_text())
    mount = compose["services"]["ollama"]["volumes"][1]
    assert mount["source"] == str(store)
    assert mount["target"] == "/root/.ollama/models" and mount["read_only"] is True
    assert mount["bind"]["create_host_path"] is False
    for sub in ("blobs", "manifests"):
        assert (store/sub/"original").read_text() == "preserved"
    assert "ollama pull" not in result.stdout
    original = (folder/"runtime.env").read_bytes()
    subprocess.run(args, input="y\n", text=True, capture_output=True, check=True)
    assert (folder/"runtime.env").read_bytes() == original
    if shutil.which("docker"):
        subprocess.run(["docker", "compose", "-f", str(folder/"compose.yaml"), "config", "--quiet"], capture_output=True, text=True, check=True)


def legacy_deployment(tmp_path):
    import configure
    folder = tmp_path / "deployment"
    folder.mkdir()
    for name in ("Dockerfile.ollama", "ollama_supervisor.py"):
        (folder/name).write_text("synthetic source")
    compose = {
        "name": "existing-llm",
        "services": {
            "api": {"build": ".", "user": "1000:1000", "env_file": [{"path": "runtime.env", "format": "raw"}],
                    "volumes": [{"type": "bind", "source": "/existing/gpu", "target": "/gpu-state"}], "read_only": True},
            "ollama": {"image": "ollama/ollama:0.13.5", "volumes": ["old-models:/root/.ollama", {"type": "bind", "source": "/existing/models", "target": "/root/.ollama/models", "read_only": True}],
                       "environment": {"OLLAMA_HOST": "0.0.0.0:11434", "OLLAMA_NUM_PARALLEL": "1"},
                       "deploy": {"resources": {"reservations": {"devices": [{"driver": "nvidia", "device_ids": ["GPU-original"], "capabilities": ["gpu"]}]}}}},
            "caddy": {"ports": ["100.1.2.3:18002:443"], "volumes": ["old-caddy:/data"]},
        }, "volumes": {"old-models": {"external": True}, "old-caddy": {}},
    }
    (folder/"compose.yaml").write_text(json.dumps(compose))
    (folder/".env").write_bytes(b"COMPOSE_PROJECT_NAME=existing-llm\n")
    (folder/"Caddyfile").write_bytes(b"unchanged certificate configuration\n")
    runtime = "# do not change custom settings\nPTS_LLM_KEY=synthetic-secret-api\nOLLAMA_HOST=http://ollama:11434\nPTS_LLM_CONTEXT=16384\nPTS_LLM_OUTPUT_TOKENS=8192\nPTS_LLM_MODEL=custom-model\nCUSTOM_RAW=literal$#value"
    (folder/"runtime.env").write_text(runtime)
    from argparse import Namespace
    return configure, Namespace(output=folder, upgrade_recovery=True), compose, runtime


def test_upgrade_only_changes_launcher_and_recovery_settings_and_preserves_receipts(tmp_path, monkeypatch, capsys):
    configure, args, original_compose, original_runtime = legacy_deployment(tmp_path)
    monkeypatch.setattr("builtins.input", lambda prompt: "y")
    configure.generate(args)
    folder = args.output
    changed = json.loads((folder/"compose.yaml").read_text())
    assert changed["name"] == original_compose["name"] and changed["volumes"] == original_compose["volumes"]
    assert changed["services"]["api"] == original_compose["services"]["api"]
    assert changed["services"]["caddy"] == original_compose["services"]["caddy"]
    assert (folder/"Caddyfile").read_bytes() == b"unchanged certificate configuration\n"
    assert (folder/".env").read_bytes() == b"COMPOSE_PROJECT_NAME=existing-llm\n"
    ollama = changed["services"]["ollama"]
    for name in ("volumes", "deploy"):
        assert ollama[name] == original_compose["services"]["ollama"][name]
    assert "ports" not in ollama and "env_file" not in ollama and "image" not in ollama
    assert ollama["build"] == {"context": ".", "dockerfile": "Dockerfile.ollama"}
    upgraded = (folder/"runtime.env").read_text()
    assert upgraded.startswith(original_runtime + "\n")
    values = dict(line.split("=", 1) for line in upgraded.splitlines() if "=" in line)
    assert values["PTS_OLLAMA_CONTROL_KEY"] != values["PTS_LLM_KEY"]
    assert values["PTS_OLLAMA_CONTROL_URL"] == "http://ollama:11435"
    assert values["PTS_LLM_RECOVERY_SECONDS"] == "75"
    assert ollama["environment"]["PTS_OLLAMA_CONTROL_KEY"] == values["PTS_OLLAMA_CONTROL_KEY"]
    before = {name: (folder/name).read_bytes() for name in ("compose.yaml", "runtime.env", ".env", "Caddyfile")}
    configure.generate(args)
    assert all((folder/name).read_bytes() == content for name, content in before.items())
    output = capsys.readouterr().out
    assert values["PTS_OLLAMA_CONTROL_KEY"] not in output and values["PTS_LLM_KEY"] not in output


def test_upgrade_decline_and_unsupported_composes_are_unchanged(tmp_path, monkeypatch):
    configure, args, compose, _ = legacy_deployment(tmp_path)
    original = {name: (args.output/name).read_bytes() for name in ("compose.yaml", "runtime.env")}
    monkeypatch.setattr("builtins.input", lambda prompt: "n")
    configure.generate(args)
    assert all((args.output/name).read_bytes() == content for name, content in original.items())
    import pytest
    monkeypatch.setattr("builtins.input", lambda prompt: pytest.fail("must reject before confirmation"))
    for field, value in (("ports", ["11435:11435"]), ("command", ["custom"]), ("image", "unrelated/image:latest"), ("network_mode", "host")):
        invalid = json.loads(json.dumps(compose))
        invalid["services"]["ollama"][field] = value
        encoded = json.dumps(invalid).encode()
        (args.output/"compose.yaml").write_bytes(encoded)
        with pytest.raises(ValueError):
            configure.generate(args)
        assert (args.output/"compose.yaml").read_bytes() == encoded
        assert (args.output/"runtime.env").read_bytes() == original["runtime.env"]
    invalid = json.loads(json.dumps(compose))
    invalid["services"]["api"]["environment"] = {"PTS_OLLAMA_CONTROL_KEY": "unexpected-override"}
    (args.output/"compose.yaml").write_text(json.dumps(invalid))
    with pytest.raises(ValueError):
        configure.generate(args)
    assert (args.output/"runtime.env").read_bytes() == original["runtime.env"]


def test_upgrade_preserves_separate_control_key_and_raw_env_escaping(tmp_path, monkeypatch):
    configure, args, _, original_runtime = legacy_deployment(tmp_path)
    (args.output/"runtime.env").write_text(original_runtime + "\nPTS_OLLAMA_CONTROL_KEY=control$#literal\nPTS_OLLAMA_CONTROL_URL=http://ollama:11435\nPTS_LLM_RECOVERY_SECONDS=90\n")
    monkeypatch.setattr("builtins.input", lambda prompt: "y")
    configure.generate(args)
    compose = json.loads((args.output/"compose.yaml").read_text())
    assert compose["services"]["ollama"]["environment"]["PTS_OLLAMA_CONTROL_KEY"] == "control$$#literal"
    runtime = (args.output/"runtime.env").read_text()
    assert "PTS_OLLAMA_CONTROL_KEY=control$#literal\n" in runtime
    assert "PTS_LLM_RECOVERY_SECONDS=90\n" in runtime
    assert runtime.count("PTS_OLLAMA_CONTROL_KEY=") == 1


def test_supervised_dockerfile_is_in_standalone_build_context():
    patterns = (ROOT/".dockerignore").read_text().splitlines()
    assert "!Dockerfile.ollama" in patterns and "!*.py" in patterns
