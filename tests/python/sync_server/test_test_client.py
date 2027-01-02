"""Client wire/safety regressions without network, GPU, operator keys or audio."""
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import ssl
import tempfile
import unittest
from unittest.mock import Mock, patch
import urllib.error
import urllib.request
import uuid

SPEC = importlib.util.spec_from_file_location("mp3_client", (Path(__file__).resolve().parents[3] / "services/sync-server").joinpath("test_client.py"))
CLIENT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CLIENT)


class ClientTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.audio = self.root / "one.mp3"
        self.audio.write_bytes(b"synthetic mp3 fixture")
        self.state = self.root / "operation.json"
        self.key = self.root / "mobile-key.json"
        self.key.write_text(json.dumps({"device_id": str(uuid.uuid4()), "key": "fixture-secret"}))
        self.url = "https://sync.example"

    def args(self, command, *args):
        return ["--server", self.url, "--key-file", str(self.key), command, *map(str, args)]

    def run_main(self, args):
        output, error = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(error):
            result = CLIENT.main(args)
        return result, output.getvalue(), error.getvalue()

    def row(self, state="accepted"):
        return {"recording": {"id": json.loads(self.state.read_text())["id"], "state": state}}

    def test_receipt_is_durable_before_network_and_lost_response_reuses_identity(self):
        requests = []
        def request(method, path, audio=None, headers=None, **_):
            state = json.loads(self.state.read_text())
            self.assertEqual(headers["X-Audio-SHA256"], hashlib.sha256(audio).hexdigest())
            self.assertEqual(headers["X-Created-At"], state["created_at"])
            self.assertEqual(path, f"/v1/recordings/{state['id']}?kind=diary")
            requests.append((method, path, audio, headers))
            if len(requests) == 1:
                raise CLIENT.ClientError("Lost response")
            return self.row()
        fake = Mock(request=request)
        with patch.object(CLIENT, "Client", return_value=fake):
            args = self.args("upload", self.audio, "--kind", "diary", "--state", self.state)
            self.assertEqual(self.run_main(args)[0], 1)
            self.assertEqual(self.run_main(args)[0], 0)
        self.assertEqual(requests[0], requests[1])
        state = self.state.read_text()
        self.assertNotIn("fixture-secret", state)
        self.assertNotIn("synthetic mp3", state)
        self.assertEqual(json.loads(state)["audio_bytes"], self.audio.stat().st_size)

    def test_task_uses_project_id_and_correct_wire_headers(self):
        project = str(uuid.uuid4())
        def response(method, path, audio, headers):
            self.assertEqual(method, "PUT")
            self.assertEqual(path, f"/v1/recordings/{json.loads(self.state.read_text())['id']}?kind=task&project_id={project}")
            self.assertEqual(audio, self.audio.read_bytes())
            self.assertEqual(headers["X-Audio-SHA256"], hashlib.sha256(audio).hexdigest())
            return self.row()
        with patch.object(CLIENT, "Client", return_value=Mock(request=response)):
            result, output, error = self.run_main(self.args("upload", self.audio, "--project", project, "--state", self.state))
        self.assertEqual(result, 0)
        self.assertNotIn("fixture-secret", output + error)
        state = json.loads(self.state.read_text())
        self.assertEqual(state["kind"], "task")
        self.assertEqual(state["project_id"], project)

    def test_category_is_durable_and_immutable_with_old_receipt_default(self):
        project = str(uuid.uuid4())
        state, _ = CLIENT.prepare_upload(self.audio, self.state, self.url, "task", project, "inactive")
        self.assertEqual(state["category"], "inactive")
        with self.assertRaises(CLIENT.ClientError):
            CLIENT.prepare_upload(self.audio, self.state, self.url, "task", project, "idea")
        self.assertEqual(json.loads(self.state.read_text()), state)
        state.pop("category")
        self.state.write_text(json.dumps(state))
        self.assertEqual(CLIENT.read_state(self.state, self.url)["category"], "active")
        self.assertEqual(CLIENT.prepare_upload(self.audio, self.state, self.url, "task", project)[0]["id"], state["id"])
        with self.assertRaises(CLIENT.ClientError):
            CLIENT.prepare_upload(self.audio, self.state, self.url, "task", project, "inactive")

    def test_nonactive_preflight_rejects_old_server_and_refreshes_before_retry(self):
        project = str(uuid.uuid4())
        calls = []
        supported = False
        def request(method, path, audio=None, headers=None):
            calls.append((method, path))
            if path == "/v1/info":
                return {"capabilities": {"recording_task_categories": ["active", "inactive", "idea"]}} if supported else {}
            self.assertIn("category=idea", path)
            return self.row()
        fake = Mock(request=request)
        args = self.args("upload", self.audio, "--project", project, "--category", "idea", "--state", self.state)
        with patch.object(CLIENT, "Client", return_value=fake):
            self.assertEqual(self.run_main(args)[0], 1)
            self.assertEqual(calls, [("GET", "/v1/info")])
            identity = self.state.read_text()
            supported = True
            self.assertEqual(self.run_main(args)[0], 0)
        self.assertEqual(calls[1][1], "/v1/info")
        self.assertEqual(calls[2][0], "PUT")
        self.assertEqual(self.state.read_text(), identity)

    def test_changed_audio_metadata_or_server_cannot_silently_create_another_job(self):
        state, _ = CLIENT.prepare_upload(self.audio, self.state, self.url, "diary", None)
        self.audio.write_bytes(b"changed")
        with self.assertRaises(CLIENT.ClientError):
            CLIENT.prepare_upload(self.audio, self.state, self.url, "diary", None)
        self.audio.write_bytes(b"synthetic mp3 fixture")
        for server, kind, project in [("https://other.example", "diary", None), (self.url, "task", str(uuid.uuid4()))]:
            with self.assertRaises(CLIENT.ClientError):
                CLIENT.prepare_upload(self.audio, self.state, server, kind, project)
        self.assertEqual(json.loads(self.state.read_text()), state)

    def test_upload_limits_and_state_write_failure_precede_network(self):
        self.audio.write_bytes(b"")
        with self.assertRaises(CLIENT.ClientError):
            CLIENT.prepare_upload(self.audio, self.state, self.url, "diary", None)
        self.audio.write_bytes(b"12345")
        with patch.object(CLIENT, "MAX_AUDIO", 4), self.assertRaises(CLIENT.ClientError):
            CLIENT.prepare_upload(self.audio, self.state, self.url, "diary", None)
        with patch.object(CLIENT.os, "link", side_effect=FileExistsError()), self.assertRaises(CLIENT.ClientError):
            CLIENT.prepare_upload(self.audio, self.state, self.url, "diary", None)
        self.assertFalse(self.state.exists())
        self.assertEqual(list(self.root.glob(".pts-upload-*")), [])

    def test_status_uses_only_receipt_even_after_mp3_is_removed(self):
        state, _ = CLIENT.prepare_upload(self.audio, self.state, self.url, "diary", None)
        self.audio.unlink()
        fake = Mock()
        fake.request.return_value = {"recording": {"id": state["id"], "state": "transcribed", "transcript": "private transcript"}}
        with patch.object(CLIENT, "Client", return_value=fake):
            code, output, _ = self.run_main(self.args("status", "--state", self.state))
            _, visible, _ = self.run_main(self.args("status", "--state", self.state, "--show-text"))
        self.assertEqual(code, 0)
        self.assertNotIn("private transcript", output)
        self.assertIn("private transcript", visible)
        self.assertTrue(all(call.args[0] == "GET" for call in fake.request.call_args_list))

    def test_retry_wire_wait_and_identity_without_audio_or_state_mutation(self):
        state, _ = CLIENT.prepare_upload(self.audio, self.state, self.url, "diary", None)
        before = self.state.read_bytes()
        self.audio.unlink()
        client = CLIENT.Client(self.url, "fixture-secret")
        requests = []
        def opened(request, **_):
            requests.append(request)
            if request.method == "POST":
                self.assertIn("request_id", output.getvalue())
                row = {"id": state["id"], "state": "transcribed"}
            else:
                row = {"id": state["id"], "state": "ready", "result_text": "processed fixture"}
            return io.BytesIO(json.dumps({"recording": row}).encode())
        client.opener = Mock(open=opened)
        output = io.StringIO()
        with patch.object(CLIENT, "Client", return_value=client), contextlib.redirect_stdout(output):
            code = CLIENT.main(self.args("retry", "--state", self.state, "--wait", 5, "--interval", .001, "--show-text"))
        self.assertEqual(code, 0)
        self.assertEqual([r.method for r in requests], ["POST", "GET"])
        self.assertEqual(requests[0].full_url, self.url + f"/v1/recordings/{state['id']}/retry")
        self.assertEqual(requests[0].get_header("Content-type"), "application/json")
        request_id = json.loads(output.getvalue().splitlines()[0])["request_id"]
        uuid.UUID(request_id)
        self.assertEqual(json.loads(requests[0].data), {"request_id": request_id})
        self.assertIn("processed fixture", output.getvalue())
        self.assertNotIn("fixture-secret", output.getvalue())
        self.assertEqual(self.state.read_bytes(), before)

    def test_retry_lost_response_reuses_explicit_request_id(self):
        CLIENT.prepare_upload(self.audio, self.state, self.url, "diary", None)
        fake = Mock()
        fake.request.side_effect = [CLIENT.ClientError("Lost response"), self.row("transcribed")]
        with patch.object(CLIENT, "Client", return_value=fake):
            code, output, _ = self.run_main(self.args("retry", "--state", self.state))
            self.assertEqual(code, 1)
            request_id = json.loads(output)["request_id"]
            self.assertEqual(self.run_main(self.args("retry", "--state", self.state, "--request-id", request_id))[0], 0)
        self.assertEqual(fake.request.call_args_list[0], fake.request.call_args_list[1])

    def test_retry_invalid_state_uuid_and_wait_precede_network(self):
        CLIENT.prepare_upload(self.audio, self.state, self.url, "diary", None)
        with patch.object(CLIENT, "Client") as client:
            for extra in [("--request-id", "invalid"), ("--wait", "nan"), ("--interval", "0")]:
                with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                    CLIENT.main(self.args("retry", "--state", self.state, *extra))
            self.url = "https://other.example"
            self.assertEqual(self.run_main(self.args("retry", "--state", self.state))[0], 1)
            self.state.write_text("invalid json")
            self.assertEqual(self.run_main(self.args("retry", "--state", self.state))[0], 1)
        client.assert_not_called()

    def test_polling_is_get_only_and_respects_remaining_budget(self):
        row = {"id": str(uuid.uuid4()), "state": "transcribed"}
        fake = Mock()
        fake.request.return_value = {"recording": {**row, "state": "ready"}}
        with patch.object(CLIENT.time, "monotonic", side_effect=[10, 10, 10.1]), patch.object(CLIENT.time, "sleep") as sleep, contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(CLIENT.finish(fake, row, 1, .1, False), 0)
        sleep.assert_called_once_with(.1)
        self.assertEqual(fake.request.call_args.args[0], "GET")
        self.assertLessEqual(fake.request.call_args.kwargs["timeout"], .9 + .00001)

    def test_wait_expiry_is_pending_not_failed_and_never_resends_audio(self):
        row = {"id": str(uuid.uuid4()), "state": "transcribed"}
        fake = Mock()
        with patch.object(CLIENT.time, "monotonic", side_effect=[0, 0, 1, 1]), patch.object(CLIENT.time, "sleep"), contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(CLIENT.finish(fake, row, 1, 2, False), 3)
        fake.request.assert_not_called()
        self.assertEqual(row["state"], "transcribed")

    def test_failed_recording_has_failure_exit_and_terminal_state_does_not_poll(self):
        fake = Mock()
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(CLIENT.finish(fake, {"id": "test", "state": "failed"}, 100, 1, False), 1)
        fake.request.assert_not_called()

    def test_url_policy_rejects_credentials_redirectable_protocols_and_remote_http(self):
        for url in ["https://secret:token@host", "https://host?key=secret", "https://host#fragment", "http://remote.example", "file:///tmp/test", "https://[bad", "https://host/ bad"]:
            with self.subTest(url=url), self.assertRaises(CLIENT.ClientError):
                CLIENT.server_url(url, True)
        for host in ["127.0.0.1", "localhost", "[::1]"]:
            with self.assertRaises(CLIENT.ClientError):
                CLIENT.server_url(f"http://{host}")
            self.assertEqual(CLIENT.server_url(f"http://{host}/", True), f"http://{host}")

    def test_transport_has_verified_tls_additional_ca_no_proxy_and_no_redirects(self):
        context = Mock()
        with patch.object(CLIENT.ssl, "create_default_context", return_value=context), patch.object(CLIENT.urllib.request, "build_opener") as build:
            CLIENT.Client(self.url, "fixture-secret", Path("public-ca.pem"))
        context.load_verify_locations.assert_called_once_with(cafile="public-ca.pem")
        proxy, redirect, https = build.call_args.args
        self.assertEqual(proxy.proxies, {})
        self.assertIsInstance(redirect, CLIENT.NoRedirect)
        self.assertIs(https._context, context)
        with self.assertRaises(urllib.error.HTTPError) as refused:
            redirect.redirect_request(urllib.request.Request("https://sync.example"), None, 307, "redirect", {}, "https://evil.example")
        refused.exception.close()

    def test_wire_request_and_errors_do_not_expose_secret_or_raw_response(self):
        client = CLIENT.Client(self.url, "fixture-secret")
        response = io.BytesIO(b'{"recording":{"state":"accepted"}}')
        client.opener = Mock()
        client.opener.open.return_value = response
        audio = b"fixture"
        self.assertIn("recording", client.request("PUT", "/v1/recordings/id?kind=diary", audio, {"X-Audio-SHA256": "hash", "X-Created-At": "date"}))
        request = client.opener.open.call_args.args[0]
        self.assertEqual(request.method, "PUT")
        self.assertEqual(request.data, audio)
        self.assertEqual(request.get_header("Content-type"), "audio/mpeg")
        self.assertEqual(request.get_header("Content-length"), str(len(audio)))
        self.assertEqual(request.get_header("Authorization"), "Bearer fixture-secret")
        for payload in [b'{"error":{"code":"UNAUTHORIZED","message":"fixture-secret private audio"}}', b"fixture-secret not json"]:
            client.opener.open.side_effect = urllib.error.HTTPError(self.url, 401, "fixture-secret", {}, io.BytesIO(payload))
            with self.assertRaises(CLIENT.ClientError) as error:
                client.request("GET", "/v1/projects")
            self.assertNotIn("fixture-secret", str(error.exception))
            self.assertNotIn("private audio", str(error.exception))

    def test_oversized_or_invalid_responses_are_rejected(self):
        client = CLIENT.Client(self.url, "fixture-secret")
        client.opener = Mock()
        for body in [b"12345", b"[]", b"invalid"]:
            client.opener.open.return_value = io.BytesIO(body)
            with patch.object(CLIENT, "MAX_RESPONSE", 4), self.assertRaises(CLIENT.ClientError):
                client.request("GET", "/v1/projects")
        with self.assertRaises(CLIENT.ClientError):
            CLIENT.recording({"recording": {"id": "other", "state": "ready"}}, "expected")

    def test_key_sources_and_noninteractive_missing_key(self):
        self.assertEqual(CLIENT.device_key(self.key), "fixture-secret")
        self.key.write_text("plain-secret\n")
        self.assertEqual(CLIENT.device_key(self.key), "plain-secret")
        with patch.dict(os.environ, {"PTS_MOBILE_KEY": "environment-secret"}, clear=True):
            self.assertEqual(CLIENT.device_key(None), "environment-secret")
        with patch.dict(os.environ, {}, clear=True), patch.object(CLIENT.sys.stdin, "isatty", return_value=False), patch.object(CLIENT.getpass, "getpass") as prompt, self.assertRaises(CLIENT.ClientError):
            CLIENT.device_key(None)
        prompt.assert_not_called()

    def test_project_list_retains_flat_android_contract(self):
        fake = Mock()
        fake.request.return_value = {"projects": [{"id": "uuid", "name": "Project", "description": "private description"}]}
        with patch.object(CLIENT, "Client", return_value=fake):
            code, output, _ = self.run_main(self.args("projects"))
        self.assertEqual(code, 0)
        self.assertEqual(json.loads(output), {"projects": [{"id": "uuid", "name": "Project"}]})


if __name__ == "__main__":
    unittest.main()
