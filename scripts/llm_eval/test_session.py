import json
from datetime import datetime, timedelta, timezone
from pathlib import Path
import signal
import tempfile
import unittest
from unittest.mock import Mock, call, patch

from scripts.llm_eval import session


class SessionTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.out = Path(temporary.name)
        self.clock = datetime(2026, 12, 25, 16, tzinfo=timezone.utc)
        self.supervisor = session.Session(
            self.out, self.clock + timedelta(minutes=10), "127.0.0.1:11435", self.out,
        )
        self.whisper, self.api = session.SERVICES
        self.containers = {
            self.whisper: {"id": "whisper-id", "running": True, "health": "healthy"},
            self.api: {"id": "api-id", "running": False, "health": None},
        }
        self.docker = self.replace("docker", side_effect=self.docker_command)
        self.replace("inspect", side_effect=self.inspect)
        self.replace("now", side_effect=lambda: self.clock)
        self.replace("socket.socket")
        self.kill = self.replace("os.killpg")
        self.process = Mock(pid=999)
        self.process.poll.return_value = None
        self.replace("subprocess.Popen", return_value=self.process)
        self.replace("time.sleep", side_effect=self.request_stop)
        self.http = Mock(side_effect=self.request)
        self.supervisor.request = self.http

    def replace(self, target, **kwargs):
        patcher = patch(f"scripts.llm_eval.session.{target}", **kwargs)
        self.addCleanup(patcher.stop)
        return patcher.start()

    def inspect(self, *names, **kwargs):
        return {name: self.containers[name].copy() for name in names}

    def docker_command(self, command, *args, **kwargs):
        state = self.read_state()
        self.assertTrue(state["original"][self.whisper]["running"])
        self.assertFalse(state["original"][self.api]["running"])
        container = next(value for value in self.containers.values() if value["id"] == args[-1])
        container["running"] = command == "start"
        container["health"] = "healthy" if container["running"] else None

    def read_state(self):
        return json.loads((self.out / "session.json").read_text())

    def request(self, route, payload=None):
        return {
            "version": {"version": "test-version"},
            "ps": {"models": [{"name": "local-model"}]},
            "generate": {},
        }[route]

    def request_stop(self, _):
        self.assertTrue(self.read_state()["ready"])
        (self.out / "STOP").touch()

    def assert_restored(self, reason):
        self.assertEqual(self.docker.call_args_list, [
            call("stop", "--time", "60", "whisper-id", timeout=75),
            call("start", "whisper-id", timeout=20),
        ])
        state = self.read_state()
        self.assertFalse(state["ready"])
        self.assertTrue(state["restored"])
        self.assertEqual(state["reason"], reason)
        self.assertEqual(state["final"], state["original"])

    def test_stop_file_unloads_and_restores_only_originally_running_container(self):
        self.assertEqual(self.supervisor.run(), 0)
        self.assert_restored("STOP")
        self.assertEqual(self.read_state()["server_pid"], 999)
        self.assertEqual(self.read_state()["version"], "test-version")
        self.assertEqual(self.http.call_args_list, [
            call("version"), call("ps"),
            call("generate", {"model": "local-model", "keep_alive": 0, "stream": False}),
        ])
        self.assertEqual(self.kill.call_args_list, [call(999, signal.SIGTERM), call(999, signal.SIGKILL)])

    def test_deadline_restores_service(self):
        session.time.sleep.side_effect = lambda _: setattr(self, "clock", self.supervisor.deadline)
        self.assertEqual(self.supervisor.run(), 0)
        self.assert_restored("deadline")

    def test_signal_restores_service(self):
        session.time.sleep.side_effect = lambda _: setattr(self.supervisor, "stop_requested", True)
        self.assertEqual(self.supervisor.run(), 0)
        self.assert_restored("signal")

    def test_serve_exit_restores_service(self):
        self.process.poll.return_value = 1
        self.assertEqual(self.supervisor.run(), 1)
        self.assert_restored("error")
        self.assertEqual(self.read_state()["errors"], ["session: ollama serve exited 1"])
        self.http.assert_not_called()

    def test_serve_start_failure_restores_service(self):
        session.subprocess.Popen.side_effect = FileNotFoundError("fake")
        self.assertEqual(self.supervisor.run(), 1)
        self.assert_restored("error")
        self.assertEqual(self.read_state()["errors"], ["session: FileNotFoundError"])
        self.kill.assert_not_called()

    def test_stop_failure_after_mutation_still_restores_service(self):
        def stop_then_fail(command, *args, **kwargs):
            self.docker_command(command, *args, **kwargs)
            if command == "stop":
                raise RuntimeError("docker stop exited 1")

        self.docker.side_effect = stop_then_fail
        self.assertEqual(self.supervisor.run(), 1)
        self.assert_restored("error")
        session.subprocess.Popen.assert_not_called()

    def test_existing_state_refuses_to_mutate_services(self):
        (self.out / "session.json").write_text("{}")
        with self.assertRaises(RuntimeError):
            self.supervisor.run()
        self.docker.assert_not_called()
        self.assertEqual(self.read_state(), {})


class InspectTest(unittest.TestCase):
    def test_reads_containers_with_and_without_healthcheck(self):
        rows = (
            'whisper-id\t/whisper\t{"Running":true,"Health":{"Status":"healthy"}}\n'
            'api-id\t/api\t{"Running":true}\n'
        )
        with patch.object(session, "docker", return_value=rows) as docker:
            self.assertEqual(session.inspect("whisper", "api"), {
                "whisper": {"id": "whisper-id", "running": True, "health": "healthy"},
                "api": {"id": "api-id", "running": True, "health": None},
            })
        docker.assert_called_once_with(
            "inspect", "--type", "container", "--format",
            "{{.Id}}\t{{.Name}}\t{{json .State}}", "whisper", "api", timeout=10,
        )
