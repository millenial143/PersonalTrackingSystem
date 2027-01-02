"""Real HTTP checks using synthetic text, either isolated or against localhost."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
from uuid import uuid4


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


# These checks only target loopback; never forward a test token through proxies
# or redirects, regardless of the developer's shell/browser proxy settings.
LOCAL_HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())


def request(base, path, payload=None, headers=None):
    encoded = None if payload is None else json.dumps(payload, ensure_ascii=False).encode()
    req = urllib.request.Request(base + path, data=encoded, headers={"Content-Type": "application/json", **(headers or {})})
    try:
        response = LOCAL_HTTP.open(req, timeout=5)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        return response.status, json.load(response)


def check(base, token, *, live=False):
    headers = {"Authorization": "Bearer " + token}
    assert request(base, "/health")[1]["mock"] is True
    data = {"request_id": str(uuid4()), "messages": [{"role": "system", "content": "Synthetic prompt."}, {"role": "user", "content": "  Synthetic content.\nKeep spaces. "}], "response_format": {"type": "string"}, "options": {"temperature": 0.0}}
    status, body = request(base, "/v1/generate", data, headers)
    expected = os.environ.get("PTS_MOCK_CONTENT", "") if live else ""
    expected = expected or data["messages"][-1]["content"]
    assert status == 200 and body == {"request_id": data["request_id"], "content": expected, "model": "mock", "done_reason": "stop", "mock": True}
    assert request(base, "/v1/generate", data, headers)[1] == body
    assert request(base, "/v1/process", {"mode": "diary", "text": "sample"}, headers)[0] == 404
    assert request(base, "/v1/generate", data)[0] == 401
    status, body = request(base, "/v1/generate", data, {**headers, "X-Mock-Status": "503"})
    assert status == 503 and body["error"]["retryable"] is True
    assert request(base, "/v1/generate", data, headers)[0] == 200
    before = time.monotonic()
    assert request(base, "/v1/generate", data, {**headers, "X-Mock-Delay-Ms": "30"})[0] == 200
    assert time.monotonic() - before >= 0.025
    assert request(base, "/v1/generate", {**data, "messages": []}, headers)[0] == 422
    assert request(base, "/v1/generate", {**data, "messages": [{"role": "user", "content": "x" * (512 * 1024)}]}, headers)[0] == 413
    target = "running localhost service" if live else "isolated process"
    print(f"Mock gateway HTTP smoke: 10 checks passed ({target}, synthetic content).")


def main():
    if sys.argv[1:] == ["--live"]:
        token = os.environ.get("PTS_MOCK_TOKEN", os.environ.get("LTT_MOCK_TOKEN", "pts-local-mock"))
        check("http://127.0.0.1:18765", token, live=True)
        return
    if sys.argv[1:] != ["--self-host"]:
        raise SystemExit("Usage: python smoke.py {--self-host|--live}")
    token = "isolated-smoke-token"
    # Pass the bound socket to Uvicorn, avoiding free-port races and host ports.
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        sock.listen(128)
        base = f"http://127.0.0.1:{sock.getsockname()[1]}"
        process = subprocess.Popen(
            [sys.executable, "-m", "uvicorn", "app:app", "--fd", str(sock.fileno()), "--no-access-log", "--log-level", "warning"],
            cwd=Path(__file__).resolve().parent, pass_fds=(sock.fileno(),),
            env={**os.environ, "MOCK_LLM_TOKEN": token, "MOCK_LLM_CONTENT": ""},
        )
        try:
            deadline = time.monotonic() + 15
            while True:
                if process.poll() is not None:
                    raise RuntimeError("Mock server exited before readiness")
                try:
                    if request(base, "/health")[0] == 200:
                        break
                except (OSError, urllib.error.URLError):
                    pass
                if time.monotonic() > deadline:
                    raise RuntimeError("Mock server readiness timed out")
                time.sleep(0.05)
            check(base, token)
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)


if __name__ == "__main__":
    main()
