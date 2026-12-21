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
    print(json.dumps({"timestamp": datetime.now(timezone.utc).isoformat(), "event": event,
                      "service": "processor", **context.get(), **fields}), file=sys.stderr, flush=True)
