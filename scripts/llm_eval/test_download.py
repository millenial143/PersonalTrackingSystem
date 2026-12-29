from datetime import datetime, timedelta, timezone
from io import BytesIO, StringIO
import json
from pathlib import Path
import signal
import tempfile
import unittest
from unittest.mock import Mock, call, patch

from scripts.llm_eval import download


class DownloadsTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.out = Path(temporary.name)
        self.job = download.Downloads(
            self.out, datetime.now(timezone.utc) + timedelta(minutes=10), download.MODELS, self.out,
        )
        self.digest = "sha256:" + "a" * 64

    @staticmethod
    def stream(*events):
        return BytesIO(b"".join(json.dumps(event).encode() + b"\n" for event in events))

    def test_allowed_models_only(self):
        with patch("sys.argv", ["download.py", "--models", "other:1b"]), patch("sys.stderr", new=StringIO()):
            with self.assertRaises(SystemExit) as failure:
                download.main()
        self.assertEqual(failure.exception.code, 2)

    def test_environment_removes_proxy_and_preserves_no_proxy_and_unrelated_settings(self):
        with patch.dict(download.os.environ, {
            "HTTP_PROXY": "x", "https_proxy": "x", "ALL_PROXY": "x",
            "NO_PROXY": "localhost", "TEST_DOWNLOAD_SETTING": "retained",
        }, clear=True):
            env = download.server_env(self.out)
        self.assertEqual(env, {
            "NO_PROXY": "localhost", "TEST_DOWNLOAD_SETTING": "retained",
            "OLLAMA_HOST": download.HOST, "OLLAMA_MODELS": str(self.out),
            "CUDA_VISIBLE_DEVICES": "-1", "OLLAMA_NO_CLOUD": "1", "OLLAMA_NOPRUNE": "1",
        })

    def test_progress_samples_unique_digest_and_observed_transfer_rate(self):
        self.job.open = Mock(return_value=self.stream(
            {"status": "pulling", "digest": self.digest, "total": 100, "completed": 15},
            {"status": "pulling", "digest": self.digest, "total": 100, "completed": 75},
            {"status": "pulling", "digest": self.digest, "total": 100, "completed": 100},
            {"status": "success"},
        ))
        item = {}
        with patch.object(download.time, "monotonic", side_effect=[100, 100, 112, 115]):
            self.job.pull(download.MODELS[0], item)
        self.job.open.assert_called_once_with(
            "pull", {"model": download.MODELS[0], "stream": True}, timeout=None,
        )
        self.assertEqual(item, {
            "status": "complete", "digest": self.digest, "total": 100,
            "completed": 100, "bytes_per_second": 5,
        })
        self.assertEqual(self.job.state["declared_bytes"], 100)

    def test_declared_size_limit_stops_stream(self):
        self.job.open = Mock(return_value=self.stream(
            {"status": "pulling", "digest": self.digest, "total": download.LIMIT + 1},
        ))
        with self.assertRaisesRegex(RuntimeError, "exceed 30 GiB"):
            self.job.pull(download.MODELS[0], {})

    def test_expired_deadline_avoids_server_start(self):
        self.job.deadline = datetime.now(timezone.utc) - timedelta(seconds=1)
        with patch.object(download.subprocess, "Popen") as start:
            self.assertEqual(self.job.run(), 1)
        start.assert_not_called()
        self.assertEqual(self.job.state["reason"], "deadline")

    def test_existing_model_is_skipped_and_server_is_cleaned_up(self):
        installed, missing = download.MODELS
        process = Mock(pid=999, stdout=StringIO(""))
        self.job.open = Mock(side_effect=[
            self.stream({"version": "test-version"}),
            self.stream({"models": [{"name": installed}]}),
            self.stream({"status": "success"}),
        ])
        with patch.object(download.socket, "socket"), patch.object(download.subprocess, "Popen", return_value=process), patch.object(download.os, "killpg") as kill, patch.object(download.signal, "setitimer"):
            process.poll.return_value = None
            self.assertEqual(self.job.run(), 0)
        self.assertEqual(self.job.open.call_args_list, [
            call("version", timeout=1), call("tags"),
            call("pull", {"model": missing, "stream": True}, timeout=None),
        ])
        self.assertEqual(self.job.state["models"], {
            installed: {"status": "already_present"}, missing: {"status": "complete"},
        })
        self.assertEqual(kill.call_args_list, [call(999, signal.SIGTERM), call(999, signal.SIGKILL)])

    def test_deadline_interrupts_stream_and_cleans_up(self):
        response = self.stream()
        response.readline = Mock(side_effect=lambda _: self.job.stop(signal.SIGALRM, None))

        def interrupt(route, *_args, **_kwargs):
            if route == "version":
                return self.stream({"version": "test-version"})
            if route == "tags":
                return self.stream({"models": []})
            return response

        self.job.open = Mock(side_effect=interrupt)
        process = Mock(pid=999, stdout=StringIO(""))
        process.poll.return_value = None
        with patch.object(download.socket, "socket"), patch.object(download.subprocess, "Popen", return_value=process), patch.object(download.os, "killpg") as kill, patch.object(download.signal, "setitimer"):
            self.assertEqual(self.job.run(), 1)
        self.assertEqual(self.job.state["reason"], "deadline")
        response.readline.assert_called_once()
        self.assertEqual(kill.call_args_list, [call(999, signal.SIGTERM), call(999, signal.SIGKILL)])

    def test_log_hides_urls(self):
        log = self.out / "download-server.log"
        download.copy_log(StringIO('failed GET "https://example.test/a?token=secret"\n'), log)
        self.assertEqual(log.read_text(), 'failed GET "[url]"\n')
