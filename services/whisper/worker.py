"""CUDA child process: no model allocation in the HTTP parent."""
import argparse
import ctypes
from contextlib import redirect_stdout
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import traceback

MAX_SECONDS = 7200
MODEL = None
ENGINE = "openai"
MODEL_NAME = "medium"


def diagnostic_text(value, limit=2048):
    """Bound operational errors; never emit credentials from common download failures."""
    text = str(value)
    for name, secret in os.environ.items():
        if secret and any(word in name.upper() for word in ("KEY", "TOKEN", "PASSWORD", "SECRET")):
            text = text.replace(secret, "[redacted]")
    text = re.sub(r"https?://[^\s<>\"']+", lambda match: re.sub(
        r"//[^/@]+@", "//[redacted]@", match.group().split("?", 1)[0].split("#", 1)[0]), text)
    text = re.sub(r"(?i)\bBearer\s+\S+|\bpts_[a-zA-Z0-9]+", "[redacted]", text)
    return text[:limit]


def load_failure_diagnostic(error):
    # No traceback source lines/locals: they can contain credentials or user data.
    return {
        "exception_type": type(error).__name__,
        "exception_message": diagnostic_text(error),
        "traceback": [{"file": diagnostic_text(frame.filename, 256),
                       "line": frame.lineno, "function": diagnostic_text(frame.name, 128)}
                      for frame in traceback.extract_tb(error.__traceback__)[-12:]],
        "engine": diagnostic_text(setting("PTS_ASR_ENGINE", "openai"), 32),
        "model": diagnostic_text(setting("PTS_ASR_MODEL", "medium"), 64),
    }


def setting(name, default=""):
    return os.environ.get(name, os.environ.get(name.replace("PTS_", "LTT_", 1), default))


class CudaUnavailable(RuntimeError):
    pass


def load_model():
    global MODEL, ENGINE, MODEL_NAME, np
    import numpy as np
    engine = setting("PTS_ASR_ENGINE", "openai")
    model_name = setting("PTS_ASR_MODEL", "medium")
    import torch
    if not torch.cuda.is_available():
        raise CudaUnavailable("CUDA GPU is required; check NVIDIA driver and Container Toolkit")
    cache = str(Path(setting("PTS_MODEL_DIR", "/models")) / engine)
    if engine == "openai":
        import whisper
        # Official loader validates the checkpoint checksum before loading it.
        MODEL = whisper.load_model(model_name, device="cuda", download_root=cache)
    else:
        import ctranslate2
        from faster_whisper import WhisperModel
        if ctranslate2.get_cuda_device_count() < 1 or "float16" not in ctranslate2.get_supported_compute_types("cuda"):
            raise CudaUnavailable("CTranslate2 CUDA float16 support is required; CPU fallback is disabled")
        MODEL = WhisperModel(model_name, device="cuda", compute_type="float16", download_root=cache)
    ENGINE, MODEL_NAME = engine, model_name


def decode_and_transcribe(source, output):
    # Decode with a time cap before allocating NumPy/model input. No shell.
    result = subprocess.run([
        "ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-threads", "2",
        "-i", str(source), "-t", str(MAX_SECONDS + 1), "-ar", "16000", "-ac", "1",
        "-f", "f32le", str(output),
    ], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=300)
    if result.returncode or not output.exists():
        raise ValueError("Invalid audio")
    size = output.stat().st_size
    if not size or size > MAX_SECONDS * 16000 * 4 or size % 4:
        raise ValueError("Audio is empty or longer than two hours")
    audio = np.fromfile(output, dtype=np.float32)
    if not np.isfinite(audio).all():
        raise ValueError("Invalid samples")
    if ENGINE == "openai":
        result = MODEL.transcribe(audio, language="ru", task="transcribe", beam_size=3,
                                  temperature=0.0, condition_on_previous_text=False,
                                  fp16=True, verbose=None)
        text = result["text"].strip()
    else:
        segments, _info = MODEL.transcribe(audio, language="ru", task="transcribe", beam_size=3,
                                           temperature=0.0, condition_on_previous_text=False)
        parts, size = [], 0
        # Faster Whisper starts inference lazily while consuming its segments.
        for segment in segments:
            part = segment.text.strip()
            size += len(part.encode("utf-8")) + (1 if parts else 0)
            if size > 3 * 1024 * 1024:
                raise ValueError("Transcript too large")
            parts.append(part)
        text = " ".join(parts).strip()
    if len(text.encode("utf-8")) > 3 * 1024 * 1024:
        raise ValueError("Transcript too large")
    return {"text": text, "language": "ru", "model": MODEL_NAME, "duration_seconds": len(audio) / 16000}



def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--guard-fd", type=int, required=True)
    parser.add_argument("--parent-pid", type=int, required=True)
    args = parser.parse_args()
    # Install before any CUDA import. Check parent identity after prctl to
    # close the race where the parent exits before the signal is installed.
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(1, signal.SIGKILL, 0, 0, 0) != 0:
        raise OSError(ctypes.get_errno(), "PR_SET_PDEATHSIG failed")
    if os.getppid() != args.parent_pid:
        return
    os.set_inheritable(args.guard_fd, False)
    protocol = sys.stdout
    def reply(value):
        protocol.write(json.dumps(value, ensure_ascii=False) + "\n")
        protocol.flush()
    with open(os.devnull, "w") as silent, redirect_stdout(silent):
        try:
            load_model()
        except CudaUnavailable as error:
            reply({"error": "CUDA_UNAVAILABLE", "diagnostic": load_failure_diagnostic(error)})
            return
        except Exception as error:
            reply({"error": "MODEL_LOAD_FAILED", "diagnostic": load_failure_diagnostic(error)})
            return
        reply({"ready": True})
        for line in sys.stdin:
            try:
                request = json.loads(line)
                result = decode_and_transcribe(Path(request["source"]), Path(request["output"]))
                reply({"result": result})
            except (ValueError, subprocess.TimeoutExpired):
                reply({"error": "INVALID_AUDIO"})
            except Exception:
                reply({"error": "ASR_UNAVAILABLE"})
                return  # Do not reuse a model after a CUDA/runtime failure.


if __name__ == "__main__":
    main()
