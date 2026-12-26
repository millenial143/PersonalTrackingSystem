from dataclasses import dataclass
import ipaddress
import math
import os
from urllib.parse import urlsplit


@dataclass(frozen=True)
class Settings:
    key: str
    model: str = "phi4"
    ollama_url: str = "http://ollama:11434"
    gpu_mode: str = "shared"
    gpu_directory: str = "/gpu-state"
    gpu_id: str = "0"
    context: int = 16384
    output_tokens: int = 4096
    deadline: float = 1740
    cleanup_timeout: float = 30
    gpu_wait: float = 30
    idle: float = 10
    watchdog: float = 60
    control_url: str = ""
    control_key: str = ""
    recovery_timeout: float = 75

    def __post_init__(self):
        if not self.key or any(c.isspace() for c in self.key):
            raise ValueError("Set a nonempty bearer key without whitespace")
        if self.gpu_mode not in ("shared", "dedicated"):
            raise ValueError("Invalid GPU mode")
        if not 128 <= self.context <= 16384 or not 1 <= self.output_tokens < self.context:
            raise ValueError("Invalid context/output budget")
        if min(self.deadline, self.cleanup_timeout, self.gpu_wait, self.idle, self.watchdog) <= 0:
            raise ValueError("Timeouts must be positive")
        if not math.isfinite(self.recovery_timeout) or self.recovery_timeout <= 0:
            raise ValueError("Recovery timeout must be positive and finite")
        if bool(self.control_url) != bool(self.control_key):
            raise ValueError("Set both Ollama control URL and key")
        if self.control_key:
            if len(self.control_key.encode()) > 4096 or any(c.isspace() or ord(c) < 32 or ord(c) == 127 for c in self.control_key):
                raise ValueError("Invalid Ollama control key")
            try:
                url = urlsplit(self.control_url)
                port = url.port
            except ValueError:
                raise ValueError("Invalid Ollama control URL") from None
            try:
                loopback = ipaddress.ip_address(url.hostname or "").is_loopback
            except ValueError:
                loopback = url.hostname == "localhost"
            if (url.scheme not in ("http", "https") or not url.hostname or url.username is not None
                    or url.password is not None or url.path not in ("", "/") or url.query or url.fragment
                    or (url.scheme == "http" and not (loopback or (url.hostname == "ollama" and port == 11435)))):
                raise ValueError("Control endpoint must use HTTPS or the internal Ollama supervisor")

    @classmethod
    def from_env(cls):
        mapping = {
            "key": ("PTS_LLM_KEY", str), "model": ("PTS_LLM_MODEL", str),
            "ollama_url": ("OLLAMA_HOST", str), "gpu_mode": ("PTS_GPU_MODE", str),
            "gpu_directory": ("PTS_GPU_STATE_DIR", str), "gpu_id": ("PTS_GPU_ID", str),
            "context": ("PTS_LLM_CONTEXT", int), "output_tokens": ("PTS_LLM_OUTPUT_TOKENS", int),
            "deadline": ("PTS_LLM_TIMEOUT_SECONDS", float),
            "cleanup_timeout": ("PTS_LLM_CLEANUP_SECONDS", float),
            "gpu_wait": ("PTS_GPU_WAIT_SECONDS", float), "idle": ("PTS_LLM_IDLE_SECONDS", float),
            "watchdog": ("PTS_LLM_WATCHDOG_SECONDS", float),
            "control_url": ("PTS_OLLAMA_CONTROL_URL", str),
            "control_key": ("PTS_OLLAMA_CONTROL_KEY", str),
            "recovery_timeout": ("PTS_LLM_RECOVERY_SECONDS", float),
        }
        values = {field: convert(os.environ[name]) for field, (name, convert) in mapping.items() if name in os.environ}
        values.setdefault("key", "")
        if "context" in values and "output_tokens" not in values:
            values["output_tokens"] = 1024 if values["context"] < 16384 else cls.output_tokens
        return cls(**values)
