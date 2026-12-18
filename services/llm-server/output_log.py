"""Bounded diagnostics for explicitly rejected model output only."""
from lifecycle import log

OUTPUT_LOG_LIMIT = 65536


def rejected_output(output, reason, *, output_kind="model_text", **fields):
    # Model replies may contain malformed Unicode. Keep the log itself valid
    # UTF-8/JSON and mark that representation change rather than failing cleanup.
    replaced = False
    if isinstance(output, bytes):
        raw = output
        text = raw[:OUTPUT_LOG_LIMIT].decode("utf-8", errors="replace")
        # A partial multibyte character at the boundary is omitted below.
        try:
            raw.decode("utf-8")
        except UnicodeError:
            replaced = True
        if not replaced:
            text = raw[:OUTPUT_LOG_LIMIT].decode("utf-8", errors="ignore")
    elif isinstance(output, str):
        try:
            raw = output.encode("utf-8")
        except UnicodeError:
            raw = output.encode("utf-8", errors="replace")
            replaced = True
        text = raw[:OUTPUT_LOG_LIMIT].decode("utf-8", errors="ignore")
    else:
        raw = text = None
    # Replacement characters can take more bytes than malformed wire input.
    rendered_truncated = text is not None and len(text.encode("utf-8")) > OUTPUT_LOG_LIMIT
    if text is not None:
        text = text.encode("utf-8")[:OUTPUT_LOG_LIMIT].decode("utf-8", errors="ignore")
    log("model_output_rejected", error_code="INVALID_MODEL_OUTPUT", reason=reason,
        model_output=text, model_output_bytes=len(raw) if raw is not None else None,
        model_output_truncated=raw is not None and (len(raw) > OUTPUT_LOG_LIMIT or rendered_truncated),
        model_output_encoding_replaced=replaced, output_available=raw is not None,
        output_kind=output_kind, **fields)
