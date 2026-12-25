from contextvars import ContextVar
from datetime import datetime, timezone
import json
import sys

context = ContextVar("processor_request", default={})
MODEL_OUTPUT_LOG_LIMIT = 65536


def model_output_fields(output):
    """Only call for rejected model output, never for input or HTTP bodies."""
    if output is None:
        return {"model_output": None, "model_output_bytes": None,
                "model_output_truncated": False, "output_available": False}
    # Replace malformed Unicode before logging so even a rejected surrogate
    # cannot break stderr serialization. Clip at a UTF-8 character boundary.
    encoded = output.encode("utf-8", errors="replace")
    return {"model_output": encoded[:MODEL_OUTPUT_LOG_LIMIT].decode("utf-8", errors="ignore"),
            "model_output_bytes": len(encoded),
            "model_output_truncated": len(encoded) > MODEL_OUTPUT_LOG_LIMIT,
            "output_available": True}


def log(event, **fields):
    fields = {**context.get(), **fields}
    for key in ("timestamp", "service", "event", "message", "request_id", "client_request_id",
                "gateway_request_id", "recovery_request_id"):
        fields.pop(key, None)
    status, outcome = fields.get("status"), fields.get("outcome")
    level = fields.pop("level", None)
    if level is None:
        if outcome == "cancelled" or status == 499 or event.endswith(("_request_cancelled", "_recovery_cancelled", "_required")):
            level = "warning"
        elif outcome == "error" or (status is not None and status >= 400) or fields.get("error_code") or event.endswith(("_failed", "_error")):
            level = "error"
        else:
            level = "info"
    timestamp = datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")
    message = event.replace("_", " ").replace("http ", "HTTP ").replace("gpu ", "GPU ")
    print(json.dumps({"timestamp": timestamp, "level": level, "service": "processor",
                      "event": event, "message": message, **fields},
                     ensure_ascii=False, separators=(",", ":")), file=sys.stderr, flush=True)
