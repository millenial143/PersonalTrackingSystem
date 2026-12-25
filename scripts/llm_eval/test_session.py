import json
from datetime import datetime, timedelta, timezone
from io import StringIO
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
        with patch.dict(session.os.environ, {}, clear=True):
            self.assertEqual(self.supervisor.run(), 0)
        self.assert_restored("STOP")
        self.assertNotIn("LLAMA_ARG_CACHE_RAM", session.subprocess.Popen.call_args.kwargs["env"])
        self.assertNotIn("LLAMA_ARG_FIT_TARGET", session.subprocess.Popen.call_args.kwargs["env"])
        self.assertNotIn("prompt_cache_mib", self.read_state())
        self.assertNotIn("backend_fit_target_mib", self.read_state())
        self.assertNotIn("pressure_source", self.read_state())
        self.assertNotIn("resource_sample", self.read_state())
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
        self.process.returncode = 1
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

    def browser_mode(self):
        self.supervisor = session.Session(
            self.out, self.clock + timedelta(minutes=10), "127.0.0.1:11435",
            self.out, browser_friendly=True,
        )
        self.supervisor.request = self.http
        self.replace("shutil.which", return_value="/usr/bin/ollama")
        self.watch = Mock(membership="/firefox.service")
        self.supervisor.browser_watch = self.watch
        self.discover = self.replace("FirefoxWatch.discover", return_value=self.watch)
        self.resources = self.replace("resource_sample", return_value={
            "mem_available_kib": 4 * 1024**2, "gpu_free_mib": 4096,
            "global_memory_full_avg10": 0.1, "browser_memory_full_avg10": 0.1,
        })
        return self.supervisor.unit

    def cli_args(self, *args):
        return ["session.py", "--out", str(self.out / "cli"), "--models-dir", str(self.out),
                "--deadline", self.supervisor.deadline.isoformat(), *args]

    def test_browser_mode_checks_limits_before_docker_and_stops_own_unit(self):
        unit = self.browser_mode()
        def commands(*args, **kwargs):
            if "--wait" in args:
                self.docker.assert_not_called()
                self.assertIn(f"--unit={unit.removesuffix('.service')}-probe.service", args)
                self.assertIn(session.CGROUP_PROBE, args)
            if "--property=MainPID" in args:
                return Mock(returncode=0, stdout="1234\n")
            return Mock(returncode=0)

        service = self.replace("systemd", side_effect=commands)
        self.assertEqual(self.supervisor.run(), 0)
        self.assert_restored("STOP")
        self.assertEqual(self.read_state()["server_pid"], 1234)
        self.assertEqual(self.read_state()["unit"], unit)
        self.assertEqual(self.read_state()["prompt_cache_mib"], 0)
        self.assertEqual(self.read_state()["backend_fit_target_mib"], 3072)
        self.assertEqual(self.read_state()["browser_cgroup"], self.watch.membership)
        self.assertEqual(self.read_state()["pressure_source"], "browser_memory_full_avg10")
        self.resources.assert_called_with(self.watch)
        launch = service.call_args_list[1].args
        self.assertIn(f"--unit={unit}", launch)
        self.assertIn("--property=RuntimeMaxSec=600s", launch)
        self.assertEqual(launch[-3:], ("--", "/usr/bin/ollama", "serve"))
        self.assertIn("--setenv=OLLAMA_GPU_OVERHEAD=3221225472", launch)
        self.assertIn("--setenv=LLAMA_ARG_CACHE_RAM=0", launch)
        self.assertIn("--setenv=LLAMA_ARG_FIT_TARGET=3072", launch)
        self.assertIn("--setenv=OLLAMA_NOPRUNE=1", launch)
        for limit in ("CPUQuota=200%", "Nice=10", "IOSchedulingClass=idle", "MemoryHigh=7G",
                      "MemoryMax=9G", "MemorySwapMax=512M", "OOMPolicy=kill"):
            self.assertIn(f"--property={limit}", launch)
        self.assertEqual(service.call_args.args[-2:], ("stop", unit))
        session.subprocess.Popen.assert_not_called()
        self.kill.assert_not_called()
        self.assertEqual(self.read_state()["resource_sampled_at"], self.clock.isoformat())

    def test_browser_fit_target_cli_sets_requested_margin_and_keeps_gpu_floor(self):
        self.browser_mode()
        self.replace("sys.argv", new=self.cli_args("--browser-friendly", "--backend-fit-target-mib", "2176"))
        self.out /= "cli"
        self.replace("signal.signal")
        self.replace("Session.request", new=self.http)
        self.resources.return_value["gpu_free_mib"] = 2048
        service = self.replace("systemd", return_value=Mock(returncode=0, stdout="1234"))

        self.assertEqual(session.main(), 0)
        self.assert_restored("STOP")
        self.assertIn("--setenv=LLAMA_ARG_FIT_TARGET=2176", service.call_args_list[1].args)
        self.assertEqual(self.read_state()["backend_fit_target_mib"], 2176)

    def test_invalid_cli_fit_target_is_rejected_before_launch(self):
        for args, error in (
            (("--browser-friendly", "--backend-fit-target-mib", "2047"), "must be an integer of at least 2048"),
            (("--backend-fit-target-mib", "3072"), "requires --browser-friendly"),
        ):
            with self.subTest(args=args):
                with patch.object(session.sys, "argv", self.cli_args(*args)), patch.object(
                    session.sys, "stderr", new_callable=StringIO,
                ) as stderr:
                    with self.assertRaises(SystemExit) as stopped:
                        session.main()
                self.assertEqual(stopped.exception.code, 2)
                self.assertIn(error, stderr.getvalue())
        self.assertFalse((self.out / "cli").exists())
        session.inspect.assert_not_called()
        self.docker.assert_not_called()

    def test_browser_mode_fails_closed_before_docker_if_limits_unavailable(self):
        self.browser_mode()
        self.replace("systemd", return_value=Mock(returncode=1))
        with self.assertRaisesRegex(RuntimeError, "resource limits"):
            self.supervisor.run()
        self.docker.assert_not_called()
        session.inspect.assert_not_called()
        self.assertFalse((self.out / "session.json").exists())

    def test_browser_mode_requires_ollama_before_touching_services(self):
        self.browser_mode()
        session.shutil.which.return_value = None
        service = self.replace("systemd")
        with self.assertRaisesRegex(RuntimeError, "executable is unavailable"):
            self.supervisor.run()
        service.assert_not_called()
        self.docker.assert_not_called()

    def test_browser_mode_refuses_unavailable_watch_before_docker(self):
        self.browser_mode()
        self.replace("systemd", return_value=Mock(returncode=0))
        self.discover.side_effect = FileNotFoundError()
        with self.assertRaisesRegex(RuntimeError, "Firefox cgroup telemetry is unavailable"):
            self.supervisor.run()
        self.docker.assert_not_called()
        session.inspect.assert_not_called()
        self.resources.assert_not_called()
        self.assertFalse((self.out / "session.json").exists())

    def test_browser_loss_during_docker_stop_restores_without_serving(self):
        self.browser_mode()
        service = self.replace("systemd", return_value=Mock(returncode=0))

        def stop_then_lose_browser(command, *args, **kwargs):
            self.docker_command(command, *args, **kwargs)
            if command == "stop":
                self.resources.side_effect = RuntimeError("watched Firefox process was replaced")

        self.docker.side_effect = stop_then_lose_browser
        self.assertEqual(self.supervisor.run(), 1)
        self.assert_restored("resource_monitor_error")
        service.assert_called_once()
        self.assertIn("--wait", service.call_args.args)
        self.http.assert_not_called()

    def test_browser_loss_during_monitoring_stops_own_unit_and_restores(self):
        unit = self.browser_mode()
        self.resources.side_effect = [self.resources.return_value, FileNotFoundError()]
        ticks = self.replace("time.monotonic", return_value=0)
        session.time.sleep.side_effect = lambda _: setattr(ticks, "return_value", 5)
        service = self.replace("systemd", return_value=Mock(returncode=0, stdout="1234"))

        self.assertEqual(self.supervisor.run(), 1)
        self.assert_restored("resource_monitor_error")
        self.assertEqual(service.call_args.args[-2:], ("stop", unit))

    def test_browser_mode_restores_even_if_unit_leader_died(self):
        unit = self.browser_mode()
        service = self.replace("systemd", return_value=Mock(returncode=0, stdout="0"))
        self.assertEqual(self.supervisor.run(), 1)
        self.assert_restored("error")
        self.assertEqual(service.call_args.args[-2:], ("stop", unit))
        self.kill.assert_not_called()

    def test_browser_mode_restores_at_resource_threshold(self):
        for metric, value in (("mem_available_kib", 3 * 1024**2 - 1),
                              ("gpu_free_mib", 2047)):
            with self.subTest(metric=metric):
                unit = self.browser_mode()
                self.resources.side_effect = [self.resources.return_value,
                                              self.resources.return_value | {metric: value}]
                ticks = self.replace("time.monotonic", return_value=0)
                session.time.sleep.side_effect = lambda _: setattr(ticks, "return_value", 5)
                service = self.replace("systemd", return_value=Mock(returncode=0, stdout="1234"))
                self.assertEqual(self.supervisor.run(), 0)
                self.assert_restored("resource_pressure")
                self.assertEqual(self.read_state()["resource_sample"][metric], value)
                self.assertEqual(service.call_args.args[-2:], ("stop", unit))
                self.kill.assert_not_called()
                self.docker.reset_mock()
                (self.out / "session.json").unlink()

    def test_browser_mode_resets_pressure_timer_after_transient_spike(self):
        self.browser_mode()
        ticks = self.replace("time.monotonic", return_value=0)
        for seconds, level in ((0, 1.47), (5, 1), (10, 1.47), (15, 0.9), (40, 0.5)):
            ticks.return_value = seconds
            self.resources.return_value["browser_memory_full_avg10"] = level
            self.assertIsNone(self.supervisor.stop_reason(monitor=True))
            state = self.read_state()
            self.assertEqual(state["pressure_seconds"], 0)
            self.assertEqual(state["pressure_since"], self.clock.isoformat() if level > 1 else None)

    def test_global_psi_alone_does_not_start_browser_timer(self):
        self.browser_mode()
        levels = {"global_memory_full_avg10": 7.17, "browser_memory_full_avg10": 0.29}
        self.resources.return_value.update(levels)
        ticks = self.replace("time.monotonic", return_value=0)

        for seconds in range(0, 40, 5):
            ticks.return_value = seconds
            self.assertIsNone(self.supervisor.stop_reason(monitor=True))
        state = self.read_state()
        self.assertEqual(state["pressure_seconds"], 0)
        self.assertIsNone(state["pressure_since"])
        for field, value in levels.items():
            self.assertEqual(state["resource_sample"][field], value)

    def test_browser_mode_restores_after_thirty_seconds_of_sustained_pressure(self):
        unit = self.browser_mode()
        self.resources.return_value.update(global_memory_full_avg10=0.29, browser_memory_full_avg10=7.17)
        ticks = self.replace("time.monotonic", return_value=0)

        def commands(*args, **kwargs):
            return Mock(returncode=0, stdout="1234" if "--property=MainPID" in args else "")

        service = self.replace("systemd", side_effect=commands)
        def next_sample(_):
            self.assertLess(self.read_state()["pressure_seconds"], 30)
            ticks.return_value += 5

        session.time.sleep.side_effect = next_sample
        self.assertEqual(self.supervisor.run(), 0)
        self.assert_restored("resource_pressure")
        self.assertEqual(self.read_state()["pressure_seconds"], 30)
        self.assertEqual(self.read_state()["pressure_since"], self.clock.isoformat())
        self.assertEqual(service.call_args.args[-2:], ("stop", unit))


class FirefoxWatchTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        self.proc = root / "proc"
        self.cgroup = root / "cgroup"
        self.uid = session.os.getuid()
        self.unit = "app-firefox@instance.service"
        self.pid = 123
        self.process = self.proc / str(self.pid)
        self.process.mkdir(parents=True)
        (self.process / "comm").write_text("firefox\n")
        self.write_stat()
        self.listing = f"{self.unit} loaded active running Firefox\n"
        self.use_cgroup(self.uid)
        for target, value in (("PROC_ROOT", self.proc), ("CGROUP_ROOT", self.cgroup)):
            patcher = patch.object(session, target, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        patcher = patch.object(session, "systemd", side_effect=self.systemd)
        self.systemctl = patcher.start()
        self.addCleanup(patcher.stop)

    def write_stat(self, state="S", start_ticks=123456):
        fields = " ".join([state, *(["0"] * 18), str(start_ticks), "0"])
        (self.process / "stat").write_text(f"{self.pid} (firefox test)) {fields}\n")

    def use_cgroup(self, uid):
        self.membership = f"/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/{self.unit}"
        self.directory = self.cgroup / self.membership.lstrip("/")
        self.directory.mkdir(parents=True)
        self.pressure = self.directory / "memory.pressure"
        self.pressure.write_text("some avg10=6.01 avg60=2.00 total=88\nfull avg10=0.29 avg60=0.16 total=32\n")
        (self.process / "cgroup").write_text(f"0::{self.membership}\n")

    def systemd(self, *args, **kwargs):
        if "list-units" in args:
            return Mock(returncode=0, stdout=self.listing)
        return Mock(returncode=0, stdout=f"ControlGroup={self.membership}\nMainPID={self.pid}\n")

    def test_discovers_once_and_samples_host_and_browser_independently(self):
        watch = session.FirefoxWatch.discover()
        self.assertEqual(watch.membership, self.membership)
        (self.proc / "meminfo").write_text("MemAvailable: 4012345 kB\n")
        (self.proc / "pressure").mkdir()
        (self.proc / "pressure" / "memory").write_text("full avg60=0.16 avg10=7.17 total=42\n")
        with patch.object(session.subprocess, "run", return_value=Mock(stdout="4096\n3072\n")):
            self.assertEqual(session.resource_sample(watch), {
                "mem_available_kib": 4012345, "gpu_free_mib": 3072,
                "global_memory_full_avg10": 7.17, "browser_memory_full_avg10": 0.29,
            })
        self.assertEqual(self.systemctl.call_count, 2)

    def test_rejects_missing_or_ambiguous_units(self):
        valid_listing = self.listing
        for listing in ("", valid_listing + "app-firefox@other.service loaded active running Extra\n"):
            with self.subTest(listing=listing):
                self.listing = listing
                with self.assertRaisesRegex(RuntimeError, "requires one running Firefox"):
                    session.FirefoxWatch.discover()

    def test_rejects_broad_or_unsupported_cgroup(self):
        for membership in (f"/user.slice/user-{self.uid}.slice/user@{self.uid}.service",
                           f"/system.slice/{self.unit}", f"/user.slice/../{self.unit}"):
            with self.subTest(membership=membership):
                self.membership = membership
                with self.assertRaisesRegex(RuntimeError, "no valid MainPID or dedicated user cgroup"):
                    session.FirefoxWatch.discover()

    def test_rejects_main_pid_of_other_user(self):
        other_uid = self.uid + 1
        self.use_cgroup(other_uid)
        with patch.object(session.os, "getuid", return_value=other_uid):
            with self.assertRaisesRegex(RuntimeError, "does not belong"):
                session.FirefoxWatch.discover()

    def test_rejects_main_pid_with_wrong_command(self):
        (self.process / "comm").write_text("other\n")
        with self.assertRaisesRegex(RuntimeError, "does not belong"):
            session.FirefoxWatch.discover()

    def test_rejects_missing_or_malformed_psi(self):
        for reading in ("", "some avg10=1\n", "full avg60=1\n", "full avg10\n", "full avg10=abc\n",
                        "full avg10=nan\n", "full avg10=inf\n", "full avg10=-1\n", "full avg10=101\n",
                        "full avg10=1 avg10=2\n", "full avg10=1\nfull avg10=2\n"):
            with self.subTest(reading=reading):
                self.pressure.write_text(reading)
                with self.assertRaisesRegex(RuntimeError, "telemetry is unavailable or invalid"):
                    session.FirefoxWatch.discover()
        self.pressure.unlink()
        with self.assertRaisesRegex(RuntimeError, "telemetry is unavailable or invalid"):
            session.FirefoxWatch.discover()

    def test_rejects_process_restart_in_persistent_cgroup_during_read(self):
        watch = session.FirefoxWatch.discover()

        def restart_while_reading(_):
            self.write_stat(start_ticks=654321)
            return 0.0

        with patch.object(session, "read_full_avg10", side_effect=restart_while_reading):
            with self.assertRaisesRegex(RuntimeError, "process or cgroup was replaced"):
                watch.full_avg10()
        self.assertEqual(self.systemctl.call_count, 2)

    def test_rejects_zombie_and_exited_process(self):
        watch = session.FirefoxWatch.discover()
        self.write_stat(state="Z")
        with self.assertRaisesRegex(RuntimeError, "is not live"):
            watch.full_avg10()
        self.process.rename(self.proc / "exited")
        with self.assertRaisesRegex(RuntimeError, "telemetry is unavailable or invalid"):
            watch.full_avg10()

    def test_rejects_moved_process(self):
        watch = session.FirefoxWatch.discover()
        (self.process / "cgroup").write_text("0::/different.service\n")
        with self.assertRaisesRegex(RuntimeError, "does not belong"):
            watch.full_avg10()

    def test_rejects_replaced_cgroup_directory(self):
        watch = session.FirefoxWatch.discover()
        self.directory.rename(self.directory.with_name("old.service"))
        self.use_cgroup(self.uid)
        with self.assertRaisesRegex(RuntimeError, "process or cgroup was replaced"):
            watch.full_avg10()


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

    def test_browser_probe_checks_idle_class_without_io_controller(self):
        files = {
            "/proc/self/cgroup": "0::/eval.service\n",
            "cpu.max": "200000 100000",
            "memory.high": str(7 * 1024**3),
            "memory.max": str(9 * 1024**3),
            "memory.swap.max": str(512 * 1024**2),
        }

        def fake_path(name):
            path = Mock()
            path.read_text.side_effect = lambda: files[name]
            path.__truediv__ = lambda _, part: fake_path(part)
            return path

        with patch("pathlib.Path", side_effect=fake_path), patch.object(
            session.os, "getpriority", return_value=10,
        ), patch.object(session.subprocess, "check_output", return_value="idle\n") as ionice:
            exec(session.CGROUP_PROBE, {})
            ionice.assert_called_once_with(
                ("ionice", "-p", str(session.os.getpid())), text=True, timeout=2,
            )
            ionice.return_value = "best-effort: prio 4\n"
            with self.assertRaises(SystemExit):
                exec(session.CGROUP_PROBE, {})
