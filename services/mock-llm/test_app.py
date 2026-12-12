import unittest
from uuid import uuid4

from fastapi.testclient import TestClient

from app import MAX_BODY_BYTES, create_app


def payload(text="synthetic sample"):
    return {"request_id": str(uuid4()), "messages": [{"role": "user", "content": text}]}


class MockTests(unittest.TestCase):
    def setUp(self):
        self.client = TestClient(create_app("test-only", content=""))
        self.client.headers["Authorization"] = "Bearer test-only"

    def tearDown(self):
        self.client.close()

    def generate(self, **kwargs):
        return self.client.post("/v1/generate", **kwargs)

    def test_generic_messages_are_deterministic_without_business_transforms(self):
        data = payload("  Synthetic   content.\n\nKeep whitespace. ")
        data["messages"].insert(0, {"role": "system", "content": "An arbitrary prompt."})
        data["messages"].append({"role": "assistant", "content": "Prior response."})
        first = self.generate(json=data)
        self.assertEqual(first.status_code, 200)
        self.assertEqual(first.json(), {"request_id": data["request_id"], "content": data["messages"][1]["content"], "model": "mock", "done_reason": "stop", "mock": True})
        self.assertEqual(first.json(), self.generate(json=data).json())
        self.assertEqual(self.client.post("/v1/process", json={"mode": "diary", "text": "sample"}).status_code, 404)

    def test_schema_and_options_are_data_and_configured_content_is_unchanged(self):
        data = payload()
        data.update(response_format={"type": "object", "properties": {"arbitrary": {"type": "string"}}}, options={"temperature": 0.0, "num_ctx": 1024, "num_predict": 50})
        with TestClient(create_app("test-only", content='{"arbitrary":"synthetic response"}')) as client:
            result = client.post("/v1/generate", json=data, headers={"Authorization": "Bearer test-only"})
        self.assertEqual(result.status_code, 200)
        self.assertEqual(result.json()["content"], '{"arbitrary":"synthetic response"}')
        self.assertTrue(result.json()["mock"])

    def test_auth_and_health(self):
        for token in ("", "Bearer wrong"):
            self.assertEqual(self.generate(json=payload(), headers={"Authorization": token}).status_code, 401)
        self.assertEqual(self.client.get("/health").json()["status"], "ok")
        with self.assertRaises(ValueError):
            create_app("")
        with self.assertRaises(ValueError):
            create_app("test-only", content="x" * (65536 + 1))

    def test_validation_does_not_echo_content(self):
        valid = payload("private-sample")
        for data in ({"mode": "diary", "text": "private-sample"},
                     {**valid, "messages": []},
                     {**valid, "request_id": "invalid"},
                     {**valid, "extra": True},
                     {**valid, "messages": [{"role": "unknown", "content": "private-sample"}]},
                     {**valid, "messages": [{"role": "user", "content": 42}]},
                     {**valid, "options": {"unknown": True}},
                     {**valid, "options": {"temperature": 3}},
                     {**valid, "options": {"num_predict": 0}}):
            with self.subTest(data=data):
                result = self.generate(json=data)
                self.assertEqual(result.status_code, 422)
                self.assertNotIn("private-sample", result.text)
        self.assertEqual(self.generate(content=b"not-json").status_code, 422)

    def test_message_limit_counts_total_utf8_bytes(self):
        self.assertEqual(self.generate(json=payload("я" * 32768)).status_code, 200)
        self.assertEqual(self.generate(json=payload("я" * 32769)).status_code, 413)
        data = payload("x" * 32769)
        data["messages"].append({"role": "system", "content": "y" * 32768})
        self.assertEqual(self.generate(json=data).status_code, 413)

    def test_request_body_limit(self):
        self.assertEqual(self.generate(content=b" " * (MAX_BODY_BYTES + 1)).status_code, 413)
        self.assertEqual(self.generate(content=iter([b" " * 262144, b" " * 262145])).status_code, 413)

    def test_failure_is_explicit_and_retry_can_succeed(self):
        data = payload()
        result = self.generate(json=data, headers={"X-Mock-Status": "503"})
        self.assertEqual(result.status_code, 503)
        self.assertEqual(result.json()["request_id"], data["request_id"])
        self.assertTrue(result.json()["error"]["retryable"])
        self.assertEqual(self.generate(json=data).status_code, 200)

    def test_controls_are_bounded(self):
        data = payload()
        for delay in ("-1", "2001", "1.5", "999999999999999999", ""):
            with self.subTest(delay=delay):
                self.assertEqual(self.generate(json=data, headers={"X-Mock-Delay-Ms": delay}).status_code, 400)
        self.assertEqual(self.generate(json=data, headers={"X-Mock-Status": "500"}).status_code, 400)
        self.assertEqual(self.generate(json=data, headers={"X-Mock-Delay-Ms": "1"}).status_code, 200)


if __name__ == "__main__":
    unittest.main()
