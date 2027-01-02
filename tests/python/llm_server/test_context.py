import hashlib
import sys
from pathlib import Path
from uuid import uuid4
import pytest
sys.path.insert(0, str((Path(__file__).resolve().parents[3] / "services/llm-server")))
import context_guard as guard
from contracts import GenerateInput, ServiceError


def payload(text="Не удалять 12 файлов.🙂", schema=None):
    return GenerateInput(request_id=str(uuid4()), messages=[{"role":"system","content":"Preserve meaning."},
                         {"role":"user","content":text}], response_format=schema)


def metadata():
    fixtures = Path(__file__).parent / "fixtures"
    manifest = (fixtures / "phi4-manifest.json").read_bytes()
    template = (fixtures / "phi4-template.gotmpl").read_text()
    assert hashlib.sha256(manifest).hexdigest() == guard.PHI4_MANIFEST
    assert hashlib.sha256(template.encode()).hexdigest() == guard.PHI4_TEMPLATE_SHA256
    return {"digest":guard.PHI4_MANIFEST}, {"template":template, "model_info":{
        "tokenizer.ggml.model":"gpt2", "tokenizer.ggml.pre":"dbrx", "phi3.context_length":16384}}


def test_context_boundary_multibyte_and_schema():
    tag, shown = metadata()
    request = payload(schema={"type":"object","properties":{"arbitrary":{"type":"string"}}})
    upper = guard.check_context(request, {"num_ctx":16384,"num_predict":1024}, tag, shown)
    exact = {"num_ctx":upper+1024,"num_predict":1024}
    assert guard.check_context(request, exact, tag, shown) == upper
    assert guard.check_context(payload(), {"num_ctx":16384,"num_predict":1024}, tag, shown) < upper
    with pytest.raises(ServiceError) as error:
        guard.check_context(payload("Не удалять 12 файлов.🙂я", request.response_format), exact, tag, shown)
    assert error.value.code == "CONTEXT_LIMIT"


def test_compatible_phi4_accepts_new_digest():
    tag, shown = metadata()
    tag["digest"] = "4f318879726c87788b543b28c365727692f82eb7f2bce5044b53b0c8c501ca8a"
    assert guard.check_context(payload(), {"num_ctx":4096,"num_predict":1024}, tag, shown) > 0


@pytest.mark.parametrize("field,value,reason", [
    ("template", "private template", "unsupported_template"),
    ("template", None, "invalid_template"),
    ("template", "\ud800", "unsupported_template"),
    ("system", "private system prompt", "unsupported_system_prompt"),
    ("system", None, "unsupported_system_prompt"),
    ("model_info", None, "invalid_model_info"),
    ("model_info", [], "invalid_model_info"),
])
def test_invalid_metadata_reports_safe_reason(field, value, reason, capsys):
    import json
    tag, shown = metadata()
    shown[field] = value
    with pytest.raises(ServiceError) as error:
        guard.check_context(payload(), {"num_ctx":4096,"num_predict":1024}, tag, shown)
    assert error.value.code == "CONTEXT_CHECK_UNAVAILABLE"
    logged = capsys.readouterr().err
    assert reason in json.loads(logged)["reasons"]
    assert "private" not in logged


@pytest.mark.parametrize("field,value,reason", [
    ("tokenizer.ggml.model", "llama", "unsupported_tokenizer_model"),
    ("tokenizer.ggml.pre", "other", "unsupported_tokenizer_pre"),
    ("phi3.context_length", 8192, "unsupported_model_context"),
    ("phi3.context_length", "16384", "unsupported_model_context"),
])
def test_incompatible_tokenizer_context_rejected(field, value, reason, capsys):
    import json
    tag, shown = metadata()
    shown["model_info"][field] = value
    with pytest.raises(ServiceError) as error:
        guard.check_context(payload(), {"num_ctx":4096,"num_predict":1024}, tag, shown)
    assert error.value.code == "CONTEXT_CHECK_UNAVAILABLE"
    assert reason in json.loads(capsys.readouterr().err)["reasons"]


def test_malformed_show_and_oversized_context_fail_closed(capsys):
    import json
    tag, shown = metadata()
    for value, options, reason in ((None, {"num_ctx":4096,"num_predict":1024}, "invalid_model_metadata"),
                                  (shown, {"num_ctx":32768,"num_predict":1024}, "requested_context_exceeds_model")):
        with pytest.raises(ServiceError) as error:
            guard.check_context(payload(), options, tag, value)
        assert error.value.code == "CONTEXT_CHECK_UNAVAILABLE"
        assert reason in json.loads(capsys.readouterr().err)["reasons"]


def test_context_counts_all_roles_and_rejects_long_history():
    tag, shown = metadata()
    request = GenerateInput(request_id=str(uuid4()), messages=[{"role":"system","content":"s"},
        {"role":"user","content":"first"},{"role":"assistant","content":"prior reply"},{"role":"user","content":"я"*3000}])
    with pytest.raises(ServiceError) as error:
        guard.check_context(request, {"num_ctx":4096,"num_predict":1024}, tag, shown)
    assert error.value.code == "CONTEXT_LIMIT"
