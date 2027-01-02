#!/usr/bin/env python3
"""Launcher regression tests; never open a GUI or use real tracker data."""
import json
import io
from contextlib import redirect_stdout
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import manage


class ManagerTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="pts commands ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.manager = manage.Manager(self.root, {"HOME": str(self.root / "home")})
        self.manager.desktop.mkdir(parents=True)
        (self.manager.desktop / "package.json").write_text(json.dumps({"version": "0.4.1"}))
        self.manager.bundle.mkdir(parents=True)

    def test_rebrand_data_and_binary_compatibility(self):
        base = self.root / "home/.local/share"
        self.assertEqual(self.manager.data_dir(), base / "pts-stage2")
        for dev, name in [(False, "stage2"), (True, "dev")]:
            legacy = base / f"ltt-{name}"
            legacy.mkdir(parents=True)
            self.assertEqual(self.manager.data_dir(dev), legacy)
            primary = base / f"pts-{name}"
            primary.mkdir()
            self.assertEqual(self.manager.data_dir(dev), primary)
        self.assertEqual(self.manager.data_dir(environ={"LTT_DATA_DIR": "/legacy"}), Path("/legacy"))
        self.assertEqual(self.manager.data_dir(environ={"LTT_DATA_DIR": "/legacy", "PTS_DATA_DIR": "/primary"}), Path("/primary"))
        self.assertEqual(self.manager.cli_marker("/tmp/Local Task Tracker_0.7.0_amd64.AppImage"), "--ltt-cli")
        self.assertEqual(self.manager.cli_marker("/tmp/Personal Tracking System_0.8.0_amd64.AppImage"), "--pts-cli")

    def test_explicit_data_dir_overrides_environment_before_actions(self):
        self.manager.env["PTS_DATA_DIR"] = "/unused/environment"
        target = self.root / "isolated data"
        for action in ("run", "restart", "stop", "status"):
            with self.subTest(action=action), patch.object(manage, "Manager", return_value=self.manager), patch.object(self.manager, "run") as run, patch.object(self.manager, "stop") as stop, patch.object(self.manager, "status") as status, patch.object(self.manager, "runtime_lock"):
                self.assertEqual(manage.main([action, "--data-dir", str(target)]), 0)
                self.assertEqual(self.manager.data_dir(), target)
                if action in ("run", "restart"):
                    run.assert_called_once_with(target)
                if action in ("stop", "restart"):
                    stop.assert_called_once_with(target)
                if action == "status":
                    status.assert_called_once_with(target, mcp=False)

    def test_explicit_data_dir_rejects_relative_or_empty_before_actions(self):
        for value in ("", "relative"):
            with self.subTest(value=value), patch.object(manage, "Manager", return_value=self.manager), patch.object(self.manager, "run") as run, patch.object(self.manager, "runtime_lock") as lock:
                self.assertEqual(manage.main(["run", "--data-dir", value]), 1)
                run.assert_not_called()
                lock.assert_not_called()

    def test_terminal_preserves_cwd_and_passes_through_headless_flags(self):
        image = self.image()
        cwd = self.root / "folder with spaces"
        with (
            patch.object(manage, "Manager", return_value=self.manager),
            patch.object(Path, "cwd", return_value=cwd),
            patch.object(self.manager, "open_from_terminal") as open_project,
            patch.object(manage.os, "execve") as execute,
        ):
            self.assertEqual(manage.main(["terminal"]), 0)
            self.assertEqual(manage.main(["terminal", "--init"]), 0)
            self.assertEqual(open_project.call_args_list, [unittest.mock.call(cwd, False), unittest.mock.call(cwd, True)])
            manage.main(["terminal", "mcp", "--profile", "sample"])
            execute.assert_called_once_with(image, [str(image), "--pts-cli", "mcp", "--profile", "sample"], self.manager.env)

    def test_terminal_releases_lifecycle_lock_before_waiting_for_navigation(self):
        self.image()
        active = []
        from contextlib import contextmanager

        @contextmanager
        def lock(_data):
            active.append(True)
            try:
                yield
            finally:
                active.pop()

        cwd = self.root / "folder with spaces"
        calls = []

        def request(argv, **kwargs):
            action = argv[2]
            calls.append(action)
            self.assertEqual(bool(active), action == "desktop-open")
            if action == "desktop-open":
                self.assertEqual(argv[-3:], ["--cwd", str(cwd), "--init"])
            return subprocess.CompletedProcess(argv, 0, stdout='{"connected": true}', stderr="")

        with patch.object(self.manager, "runtime_lock", lock), \
             patch.object(self.manager, "run", side_effect=lambda _data: self.assertTrue(active)) as run, \
             patch.object(manage.subprocess, "run", side_effect=request), redirect_stdout(io.StringIO()):
            self.manager.open_from_terminal(cwd, True)
        run.assert_called_once_with(self.manager.data_dir())
        self.assertEqual(calls, ["desktop-open", "desktop-open-wait"])

    def test_terminal_reports_registration_if_gui_fails_after_init(self):
        self.image()
        queued = subprocess.CompletedProcess([], 0, stdout='{"connected": true}', stderr="")
        with (
            patch.object(self.manager, "runtime_lock"),
            patch.object(self.manager, "run", side_effect=manage.CommandError("Окно не запустилось")),
            patch.object(manage.subprocess, "run", return_value=queued) as request,
            self.assertRaisesRegex(manage.CommandError, "Для открытия повторите pts"),
        ):
            self.manager.open_from_terminal(self.root, True)
        self.assertEqual(request.call_args.args[0][2], "desktop-open-cancel")

    def image(self, version="0.4.1", data=b"old image"):
        path = self.manager.bundle / f"Personal Tracking System_{version}_amd64.AppImage"
        path.write_bytes(data)
        path.chmod(0o755)
        return path

    def fake_build(self, content=b"new image", failure=False, verbose=False):
        def execute(command, *, cwd, env=None):
            self.assertEqual(cwd, self.manager.desktop)
            expected = ["npm", "run", "tauri:build", "--"]
            if verbose:
                expected.append("--verbose")
            self.assertEqual(command, [*expected, "--", "--locked"])
            for path in self.manager.bundle.glob(manage.IMAGE_GLOB):
                self.assertTrue(path.is_symlink(), "Mounted backing files must be archived before builder cleanup")
                path.unlink()
            self.image(data=content)
            if failure:
                raise subprocess.CalledProcessError(17, command)
        return execute

    def type2_image(self):
        runtime = bytearray(256)
        runtime[:6] = b"\x7fELF\x02\x01"
        runtime[8:11] = b"AI\x02"
        runtime[18:20] = b"\x3e\x00"
        return self.image(data=bytes(runtime) + b"hsqs" + b"filesystem"), bytes(runtime)

    def test_build_reuses_valid_runtime_without_mutating_previous_image(self):
        old, runtime = self.type2_image()
        original = old.read_bytes()
        inode = old.stat().st_ino
        def build(command, *, cwd, env=None):
            self.assertIsNotNone(env)
            cached = Path(env["LDAI_RUNTIME_FILE"])
            self.assertTrue(cached.is_relative_to(self.manager.artifacts))
            self.assertEqual(cached.read_bytes(), runtime)
            self.assertNotIn("LDAI_RUNTIME_FILE", self.manager.env)
            self.fake_build()(command, cwd=cwd)
        offset = subprocess.CompletedProcess([], 0, str(len(runtime)) + "\n", "")
        with patch.object(subprocess, "run", return_value=offset) as run, patch.object(self.manager, "command", side_effect=build):
            self.manager.build()
            run.assert_called_once()
            self.assertEqual(run.call_args.args[0][1:], ["--appimage-offset"])
            self.assertEqual(run.call_args.kwargs["timeout"], 10)
        previous = self.manager.previous.resolve()
        self.assertEqual(previous.stat().st_ino, inode)
        self.assertEqual(previous.read_bytes(), original)
        with patch.object(subprocess, "run", return_value=offset):
            cached = self.manager.appimage_runtime(previous)
            self.assertIsNotNone(cached)
            cache_inode = cached.stat().st_ino
            self.assertEqual(self.manager.appimage_runtime(previous).stat().st_ino, cache_inode)

    def test_runtime_reuse_rejects_bad_offsets_signatures_and_external_source(self):
        image, runtime = self.type2_image()
        original = image.read_bytes()
        for value in ("not a number", "-1", "12", str(manage.MAX_APPIMAGE_RUNTIME + 1), str(len(original)), "9" * 100):
            with self.subTest(value=value), patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, value, "")):
                self.assertIsNone(self.manager.appimage_runtime(image))
        image.write_bytes(runtime + b"bad!" + b"filesystem")
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, str(len(runtime)), "")):
            self.assertIsNone(self.manager.appimage_runtime(image))
        image.write_bytes(b"not an ELF executable")
        with patch.object(subprocess, "run") as run:
            self.assertIsNone(self.manager.appimage_runtime(image))
            self.assertIsNone(self.manager.appimage_runtime(Path("/usr/bin/true")))
            run.assert_not_called()
        self.assertFalse(any(self.manager.artifacts.glob("appimage-runtime-*.bin")))

    def test_runtime_cache_rejects_symlink_and_respects_explicit_configuration(self):
        image, runtime = self.type2_image()
        self.manager.artifacts.mkdir()
        offset = subprocess.CompletedProcess([], 0, str(len(runtime)), "")
        with patch.object(subprocess, "run", return_value=offset):
            cached = self.manager.appimage_runtime(image)
            self.assertIsNotNone(cached)
            foreign = self.root / "foreign-runtime"
            foreign.write_bytes(b"keep")
            cached.unlink()
            cached.symlink_to(foreign)
            self.assertIsNone(self.manager.appimage_runtime(image))
            self.assertEqual(foreign.read_bytes(), b"keep")
        self.manager.env["LDAI_RUNTIME_FILE"] = "/explicit/runtime"
        with patch.object(self.manager, "appimage_runtime") as reuse, patch.object(self.manager, "command", side_effect=self.fake_build()):
            self.manager.build()
            reuse.assert_not_called()
            self.assertEqual(self.manager.env["LDAI_RUNTIME_FILE"], "/explicit/runtime")

    def test_build_preserves_backing_inode_publishes_and_keeps_compatibility(self):
        old = self.image()
        inode = old.stat().st_ino
        alias = old.with_name("Personal Tracking System_0.3.0_amd64.AppImage")
        alias.symlink_to(old.name)
        with patch.object(manage, "Manager", return_value=self.manager), patch.object(self.manager, "command", side_effect=self.fake_build()):
            self.assertEqual(manage.main(["build"]), 0)
        self.assertEqual(self.manager.previous.stat().st_ino, inode)
        self.assertEqual(self.manager.previous.read_bytes(), b"old image")
        self.assertEqual(self.manager.current.read_bytes(), b"new image")
        self.assertEqual(alias.resolve(), self.manager.current.resolve())
        self.assertEqual(old.resolve(), self.manager.current.resolve())
        self.assertTrue(self.manager.current.with_suffix(".AppImage.sha256").exists())
        self.assertEqual(self.manager.image(), self.manager.current.resolve())
        with patch.object(manage, "Manager", return_value=self.manager), patch.object(self.manager, "command", side_effect=self.fake_build(verbose=True)):
            self.assertEqual(manage.main(["build", "--verbose"]), 0)

    def test_failed_build_restores_old_aliases_and_quarantines_partial_output(self):
        old = self.image()
        inode = old.stat().st_ino
        alias = old.with_name("Personal Tracking System_0.3.0_amd64.AppImage")
        alias.symlink_to(old.name)
        with patch.object(self.manager, "command", side_effect=self.fake_build(b"incomplete", True)):
            with self.assertRaises(subprocess.CalledProcessError):
                self.manager.build()
        self.assertEqual(self.manager.current.stat().st_ino, inode)
        self.assertEqual(alias.stat().st_ino, inode)
        self.assertEqual(old.stat().st_ino, inode)
        self.assertEqual(self.manager.image().read_bytes(), b"old image")
        self.assertEqual(len(list((self.manager.artifacts / "failed").glob("*.AppImage"))), 1)

    def test_packager_cannot_write_through_old_output_symlink(self):
        old = self.image()
        inode = old.stat().st_ino
        def direct_write(command, *, cwd):
            self.assertEqual(cwd, self.manager.desktop)
            self.assertFalse(old.exists())
            self.assertFalse(old.is_symlink())
            old.write_bytes(b"new image")
            old.chmod(0o755)
        with patch.object(self.manager, "command", side_effect=direct_write):
            self.manager.build()
        self.assertEqual(self.manager.previous.stat().st_ino, inode)
        self.assertEqual(self.manager.previous.read_bytes(), b"old image")

    def test_failed_first_build_has_no_runnable_fallback(self):
        with patch.object(self.manager, "command", side_effect=self.fake_build(b"partial", True)):
            with self.assertRaises(subprocess.CalledProcessError):
                self.manager.build()
        with self.assertRaises(manage.CommandError):
            self.manager.image()

    def test_failure_after_current_switch_rolls_back(self):
        old = self.image()
        inode = old.stat().st_ino
        original_link = self.manager.link
        failed_once = False
        def fail_compat(path, target):
            nonlocal failed_once
            if path.parent == self.manager.bundle and self.manager.current.exists() and self.manager.current.read_bytes() == b"new image" and not failed_once:
                failed_once = True
                raise OSError("simulated publication failure")
            original_link(path, target)
        with patch.object(self.manager, "command", side_effect=self.fake_build()), patch.object(self.manager, "link", side_effect=fail_compat):
            with self.assertRaises(OSError):
                self.manager.build()
        self.assertEqual(self.manager.current.stat().st_ino, inode)
        self.assertEqual(old.stat().st_ino, inode)
        self.assertFalse(self.manager.previous.exists())

    def test_checksum_failure_during_preservation_does_not_break_existing_path(self):
        old = self.image()
        alias = old.with_name("Personal Tracking System_0.3.0_amd64.AppImage")
        alias.symlink_to(old.name)
        inode = old.stat().st_ino
        with patch.object(self.manager, "write_text", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.manager.build()
        self.assertEqual(old.stat().st_ino, inode)
        self.assertEqual(alias.stat().st_ino, inode)

    def test_current_checksum_failure_still_restores_aliases(self):
        old = self.image()
        inode = old.stat().st_ino
        original_write = self.manager.write_text
        def fail_current(path, text):
            if path == self.manager.current.with_suffix(".AppImage.sha256"):
                raise OSError("metadata disk full")
            original_write(path, text)
        with patch.object(self.manager, "command", side_effect=self.fake_build()), patch.object(self.manager, "write_text", side_effect=fail_current):
            with self.assertRaises(OSError):
                self.manager.build()
        self.assertEqual(self.manager.current.stat().st_ino, inode)
        self.assertEqual(old.stat().st_ino, inode)
        self.assertFalse(self.manager.current.with_suffix(".AppImage.sha256").exists())

    def test_preparation_alias_failure_restores_old_launch_paths(self):
        old = self.image()
        inode = old.stat().st_ino
        alias = old.with_name("Personal Tracking System_0.3.0_amd64.AppImage")
        alias.symlink_to(old.name)
        original_link = self.manager.link
        failed_once = False
        def fail_first(path, target):
            nonlocal failed_once
            if not failed_once:
                failed_once = True
                raise OSError("temporary alias failure")
            original_link(path, target)
        with patch.object(self.manager, "link", side_effect=fail_first), patch.object(self.manager, "command") as builder:
            with self.assertRaises(OSError):
                self.manager.build()
            builder.assert_not_called()
        self.assertEqual(self.manager.current.stat().st_ino, inode)
        self.assertEqual(old.stat().st_ino, inode)
        self.assertEqual(alias.stat().st_ino, inode)

    def test_same_bytes_build_never_overwrites_retained_inode(self):
        self.image()
        with patch.object(self.manager, "command", side_effect=self.fake_build(b"old image")):
            self.manager.build()
            previous = self.manager.previous.resolve()
            inode = previous.stat().st_ino
            self.manager.build()
        self.assertEqual(previous.stat().st_ino, inode)
        self.assertEqual(previous.read_bytes(), b"old image")
        self.assertNotEqual(self.manager.current.resolve(), self.manager.previous.resolve())

    def test_concurrent_build_fails_without_executing_builder(self):
        with self.manager.build_lock(), patch.object(self.manager, "command") as command:
            with self.assertRaisesRegex(manage.CommandError, "уже выполняется"):
                self.manager.build()
            command.assert_not_called()

    def test_data_defaults_dev_isolation_and_invalid_overrides(self):
        self.assertEqual(self.manager.data_dir(), self.root / "home/.local/share/pts-stage2")
        self.assertEqual(self.manager.data_dir(dev=True), self.root / "home/.local/share/pts-dev")
        explicit = str(self.root / "Данные с пробелами")
        self.assertEqual(self.manager.data_dir(environ={"PTS_DATA_DIR": explicit}), Path(explicit))
        for value in ["", "relative"]:
            with self.assertRaises(manage.CommandError):
                self.manager.data_dir(environ={"PTS_DATA_DIR": value})

    def test_private_runtime_files_reject_fifo_without_blocking(self):
        data = self.root / "private-data"
        data.mkdir(mode=0o700)
        os.mkfifo(data / ".launcher.lock", mode=0o600)
        with self.assertRaises(OSError):
            with self.manager.runtime_lock(data):
                self.fail("FIFO must not be used as a lock")
        (data / ".launcher.lock").unlink()
        os.mkfifo(data / "gui.log", mode=0o600)
        self.image()
        with patch.object(self.manager, "processes", return_value=[]), patch.object(self.manager, "service", return_value=(None, "not running")), patch.object(subprocess, "Popen") as launch:
            with self.assertRaises(OSError):
                self.manager.run(data)
            launch.assert_not_called()

    def test_dev_and_check_commands_are_fixed_and_preserve_environment(self):
        self.manager.env["CARGO_BUILD_JOBS"] = "4"
        with patch.object(self.manager, "command") as command:
            self.manager.dev()
            call = command.call_args
            self.assertEqual(call.args[0], ["npm", "run", "tauri:dev"])
            self.assertEqual(call.kwargs["cwd"], self.manager.desktop)
            self.assertEqual(call.kwargs["env"]["CARGO_BUILD_JOBS"], "4")
            self.assertEqual(call.kwargs["env"]["PTS_DATA_DIR"], str(self.manager.data_dir(dev=True)))
            command.reset_mock()
            self.manager.check(quick=True)
            self.assertEqual(
                [call.kwargs["cwd"] for call in command.call_args_list],
                [self.root, self.manager.desktop, self.manager.desktop, self.root],
            )
            self.assertFalse(any("test:ui" in call.args[0] for call in command.call_args_list))

    def fake_proc(self, *, args=None, environment=None, executable=None, started="123"):
        proc = self.root / "proc"
        process = proc / "42"
        process.mkdir(parents=True, exist_ok=True)
        executable = executable or str(self.root / "target/debug/pts-desktop")
        (process / "exe").symlink_to(executable)
        args = args or [executable]
        environment = environment or {"HOME": str(self.root / "home")}
        (process / "cmdline").write_bytes(b"\0".join(os.fsencode(value) for value in args) + b"\0")
        (process / "environ").write_bytes(b"\0".join(os.fsencode(k + "=" + v) for k, v in environment.items()))
        (process / "stat").write_text("42 (pts-desktop) S " + "0 " * 18 + started + " 0\n")
        return proc, process

    def test_process_scoping_excludes_mcp_other_executables_and_tracks_starttime(self):
        proc, path = self.fake_proc()
        first = self.manager.process(42, proc)
        self.assertEqual(first.kind, "gui")
        self.assertEqual(first.started, "123")
        (path / "stat").write_text("42 (pts-desktop) S " + "0 " * 18 + "999 0\n")
        self.assertNotEqual(self.manager.process(42, proc), first)
        (path / "cmdline").write_bytes(b"pts-desktop\0--pts-cli\0mcp\0--profile\0id\0")
        self.assertIsNone(self.manager.process(42, proc))
        (path / "cmdline").write_bytes(b"pts-desktop\0")
        (path / "exe").unlink()
        (path / "exe").symlink_to("/unrelated/pts-desktop")
        self.assertIsNone(self.manager.process(42, proc))

    def test_deleted_development_binary_is_still_scoped(self):
        executable = str(self.root / "target/debug/pts-desktop")
        proc, _ = self.fake_proc(executable=executable + " (deleted)", args=[executable, "--pts-cli", "service", "--data-dir", str(self.manager.data_dir(dev=True))])
        process = self.manager.process(42, proc)
        self.assertEqual(process.kind, "service")
        self.assertEqual(process.executable, executable)

    def test_mcp_inventory_reports_loaded_version_without_credentials(self):
        executable = self.root / "target/debug/pts"
        executable.parent.mkdir(parents=True)
        executable.write_bytes(b"mock executable")
        data = str(self.root / "selected data")
        proc, path = self.fake_proc(executable=str(executable), args=[str(executable), "--pts-cli", "mcp", "--profile", "private-profile", "--data-dir", data], environment={"APPIMAGE": str(self.image()), "SECRET_TOKEN": "private-secret"})
        response = subprocess.CompletedProcess([], 0, "pts 0.5.0\n", "")
        with patch.object(subprocess, "run", return_value=response) as run:
            report = self.manager.mcp_processes(proc)
        self.assertEqual(report, [{"pid": 42, "executable": str(executable), "appimage": str(self.image()), "data_dir": data, "version": "0.5.0"}])
        self.assertNotIn("private", json.dumps(report))
        command = run.call_args.args[0]
        self.assertTrue(command[0].startswith("/proc/self/fd/"))
        self.assertEqual(command[1:], ["--pts-cli", "--version"])
        self.assertEqual(run.call_args.kwargs["timeout"], 3)
        self.assertEqual(run.call_args.kwargs["pass_fds"], (int(command[0].split("/")[-1]),))
        with patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired(command, 3)):
            self.assertIsNone(self.manager.mcp_processes(proc)[0]["version"])
        with patch.object(os, "open", side_effect=PermissionError), patch.object(subprocess, "run") as run:
            self.assertIsNone(self.manager.mcp_processes(proc)[0]["version"])
            run.assert_not_called()
        (path / "cmdline").write_bytes(os.fsencode(str(executable)) + b"\0--pts-cli\0service\0--data-dir\0" + os.fsencode(data))
        with patch.object(subprocess, "run") as run:
            self.assertEqual(self.manager.mcp_processes(proc), [])
            run.assert_not_called()

    def test_mcp_inventory_scopes_appimage_and_handles_process_replacement(self):
        # A mounted binary normally lives outside this repository.
        with tempfile.TemporaryDirectory(prefix=".mount_pts") as mount:
            mounted = Path(mount) / "pts-desktop"
            mounted.write_bytes(b"mock executable")
            proc, path = self.fake_proc(executable=str(mounted), args=[str(mounted), "--pts-cli", "mcp", "--profile", "id"], environment={"APPIMAGE": str(self.image())})
            with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, "pts 0.4.0\n", "")):
                self.assertEqual(self.manager.mcp_processes(proc)[0]["version"], "0.4.0")
            (path / "environ").write_bytes(b"APPIMAGE=/other/project.AppImage")
            with patch.object(subprocess, "run") as run:
                self.assertEqual(self.manager.mcp_processes(proc), [])
                run.assert_not_called()
            (path / "environ").write_bytes(b"APPIMAGE=" + os.fsencode(self.image()))
            def replaced(*args, **kwargs):
                (path / "stat").write_text("42 (pts-desktop) S " + "0 " * 18 + "999 0\n")
                return subprocess.CompletedProcess([], 0, "pts 0.4.0\n", "")
            with patch.object(subprocess, "run", side_effect=replaced):
                self.assertEqual(self.manager.mcp_processes(proc), [])

    def test_status_mcp_can_diagnose_even_without_service(self):
        output = io.StringIO()
        with patch.object(self.manager, "service", return_value=(None, "not running")), patch.object(self.manager, "mcp_processes", return_value=[{"pid": 42}]), redirect_stdout(output):
            self.manager.status(self.manager.data_dir(), mcp=True)
        self.assertEqual(json.loads(output.getvalue()), {"available_appimage": None, "service_error": "not running", "mcp_processes": [{"pid": 42}]})

    def test_newer_dev_service_can_use_debug_cli(self):
        self.image()
        debug = self.root / "target/debug/pts"
        debug.parent.mkdir(parents=True)
        debug.write_bytes(b"debug")
        debug.chmod(0o755)
        data = self.manager.data_dir(dev=True)
        process = manage.Process(42, "123", "service", data, str(debug))
        def cli(image, selected_data, command):
            if image == debug:
                return subprocess.CompletedProcess([], 0, json.dumps({"data_dir": str(data), "service_pid":42}), "")
            return subprocess.CompletedProcess([], 1, "", "Version mismatch")
        with patch.object(self.manager, "processes", return_value=[process]), patch.object(self.manager, "cli", side_effect=cli):
            self.assertEqual(self.manager.service(data)[0], debug)

    def test_status_works_for_dev_service_without_packaged_image(self):
        debug = self.root / "target/debug/pts"
        debug.parent.mkdir(parents=True)
        debug.write_bytes(b"debug")
        debug.chmod(0o755)
        data = self.manager.data_dir(dev=True)
        info = {"data_dir": str(data), "service_pid": 42}
        output = io.StringIO()
        response = subprocess.CompletedProcess([], 0, json.dumps(info), "")
        with patch.object(self.manager, "cli", return_value=response) as cli, redirect_stdout(output):
            self.manager.status(data)
        cli.assert_called_once_with(debug, data, "status")
        self.assertEqual(json.loads(output.getvalue()), {"available_appimage": None, **info})

    def test_termination_rechecks_identity_before_pidfd_signal(self):
        process = manage.Process(42, "123", "gui", self.manager.data_dir(), "binary")
        with patch.object(os, "pidfd_open", return_value=7), patch.object(os, "close"), patch.object(manage.signal, "pidfd_send_signal") as send, patch.object(self.manager, "process", return_value=None):
            with self.assertRaises(manage.CommandError):
                self.manager.terminate_gui(process)
            send.assert_not_called()

    def test_stop_does_not_touch_unconfirmed_service(self):
        data = self.manager.data_dir()
        with patch.object(self.manager, "processes", return_value=[]), patch.object(self.manager, "service", return_value=(Path("image"), {"service_pid": 42})), patch.object(self.manager, "cli") as cli:
            with self.assertRaises(manage.CommandError):
                self.manager.stop(data)
            cli.assert_not_called()

    def test_run_does_not_open_duplicate_window(self):
        image = self.image()
        data = self.manager.data_dir()
        process = manage.Process(42, "123", "gui", data, "binary")
        with patch.object(self.manager, "processes", return_value=[process]), patch.object(self.manager, "service", return_value=(image, {})), patch.object(subprocess, "Popen") as launch:
            self.manager.run(data)
            launch.assert_not_called()

    def test_wrappers_run_from_other_cwd_and_reject_unknown_arguments(self):
        for name in ["run", "restart", "stop", "status", "build", "check", "dev"]:
            result = subprocess.run(["bash", str(manage.ROOT / f"{name}.sh"), "--help"], cwd=self.root, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("usage:", result.stdout)
            self.assertEqual("--verbose" in result.stdout, name == "build")
        result = subprocess.run(["bash", str(manage.ROOT / "run.sh"), "--arbitrary", "$(false)"], cwd=self.root, capture_output=True)
        self.assertEqual(result.returncode, 2)


if __name__ == "__main__":
    unittest.main()
