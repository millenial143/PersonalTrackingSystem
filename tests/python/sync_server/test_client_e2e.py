"""One MP3 through the real mobile upload API; isolated storage, no ASR or user data.

Uses an already built sync-server. Override PTS_TEST_SERVER_BINARY to select it.
This verifies upload/idempotency/status, not speech recognition or HTTPS.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request


ROOT = Path(__file__).resolve().parents[3] / "services/sync-server"
DEFAULT_SERVER = ROOT / "target/debug/pts-sync-server"


class MobileClientEndToEndTests(unittest.TestCase):
    def test_mobile_mp3_upload_repeat_and_status_use_one_persisted_recording(self):
        binary = Path(os.environ.get("PTS_TEST_SERVER_BINARY", str(DEFAULT_SERVER))).resolve()
        if not binary.is_file() or not os.access(binary, os.X_OK):
            self.skipTest("Build sync-server first or set PTS_TEST_SERVER_BINARY; no build is run by this test")
        client = ROOT / "test_client.py"
        if not client.is_file():
            self.skipTest("test_client.py is not present")
        ffmpeg = shutil.which("ffmpeg")
        if not ffmpeg:
            self.skipTest("FFmpeg is required to generate a synthetic MP3; no audio is downloaded")

        with tempfile.TemporaryDirectory(prefix="pts-mobile-client-e2e-") as temporary:
            directory = Path(temporary)
            data = directory / "server-data"
            # Never inherit real operator endpoints, keys, proxy settings or data paths.
            environment = {"PTS_SERVER_DATA": str(data), "PYTHONDONTWRITEBYTECODE": "1"}
            for arguments in (["init"], ["key", "mobile", "isolated-mp3-client"]):
                result = subprocess.run([str(binary), *arguments], env=environment,
                                        cwd=directory, capture_output=True, timeout=10)
                self.assertEqual(result.returncode, 0, "Isolated server initialization failed")
            key = json.loads(result.stdout)
            key_file = directory / "mobile-key.json"
            key_file.write_text(json.dumps(key))
            with sqlite3.connect(data / "sync.sqlite3") as connection:
                self.assertEqual(connection.execute("SELECT role FROM devices WHERE id=?",
                                                    [key["device_id"]]).fetchone()[0], "mobile")

            # Closing the reservation lets the child bind the selected loopback port.
            with socket.socket() as reservation:
                reservation.bind(("127.0.0.1", 0))
                address = f"127.0.0.1:{reservation.getsockname()[1]}"
            endpoint = f"http://{address}"
            environment["PTS_SERVER_BIND"] = address
            audio = directory / "synthetic.mp3"
            subprocess.run([ffmpeg, "-nostdin", "-hide_banner", "-loglevel", "error",
                            "-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-t", "0.2",
                            "-c:a", "libmp3lame", str(audio)], capture_output=True,
                           check=True, timeout=15)
            payload = audio.read_bytes()
            state = directory / "recording.json"
            logs = directory / "server-stderr.log"
            with logs.open("wb") as stderr:
                process = subprocess.Popen([str(binary), "serve"], env=environment,
                                           cwd=directory, stdin=subprocess.DEVNULL,
                                           stdout=subprocess.DEVNULL, stderr=stderr)
                try:
                    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
                    deadline = time.monotonic() + 10
                    while True:
                        self.assertIsNone(process.poll(), "Isolated sync-server exited during startup")
                        try:
                            with opener.open(endpoint + "/health", timeout=0.25) as response:
                                self.assertEqual(response.status, 200)
                            break
                        except (urllib.error.URLError, TimeoutError):
                            self.assertLess(time.monotonic(), deadline, "Isolated server startup timed out")
                            time.sleep(0.025)

                    common = [sys.executable, str(client), "--server", endpoint,
                              "--key-file", str(key_file), "--allow-http"]

                    def run_client(arguments, expected=0):
                        response = subprocess.run([*common, *arguments], env={"PYTHONDONTWRITEBYTECODE": "1"},
                                                  cwd=directory, capture_output=True, text=True, timeout=10)
                        # Do not expose the generated device key even on assertion failure.
                        self.assertFalse(key["key"] in response.stdout + response.stderr,
                                         "Client output disclosed the generated device key")
                        self.assertEqual(response.returncode, expected,
                                         f"Client {arguments[0]} returned unexpected exit code")
                        return response

                    run_client(["projects"])
                    arguments = ["upload", str(audio), "--kind", "diary", "--state", str(state)]
                    run_client(arguments)
                    receipt = json.loads(state.read_text())
                    recording_id = receipt["id"]
                    self.assertEqual(receipt["audio_sha256"], hashlib.sha256(payload).hexdigest())
                    self.assertEqual(receipt["audio_bytes"], len(payload))
                    self.assertFalse(key["key"] in state.read_text(), "Receipt disclosed the device key")
                    run_client(arguments)
                    self.assertEqual(json.loads(state.read_text())["id"], recording_id)

                    # A status/poll command must work without the source MP3 and
                    # must not create another upload when no processing is configured.
                    audio.unlink()
                    status = run_client(["status", "--state", str(state)])
                    self.assertIn('"accepted"', status.stdout)
                    started = time.monotonic()
                    run_client(["status", "--state", str(state), "--wait", "1"], expected=3)
                    self.assertLess(time.monotonic() - started, 5)
                    with sqlite3.connect(data / "sync.sqlite3") as connection:
                        rows = connection.execute("SELECT id,kind,project_id,created_at,audio_sha256,audio_bytes,state FROM recordings").fetchall()
                    self.assertEqual(rows, [(recording_id, "diary", None, receipt["created_at"],
                                             hashlib.sha256(payload).hexdigest(), len(payload), "accepted")])
                    files = list((data / "audio").glob("*.mp3"))
                    self.assertEqual(len(files), 1)
                    self.assertEqual(files[0].read_bytes(), payload)
                finally:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait(timeout=5)


if __name__ == "__main__":
    unittest.main()
