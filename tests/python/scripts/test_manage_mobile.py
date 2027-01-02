#!/usr/bin/env python3
"""Targeted manual-launch safeguards; no emulator or user data required."""
import argparse
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("manage_mobile", (Path(__file__).resolve().parents[3] / "scripts").joinpath("manage_mobile.py"))
MOBILE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MOBILE
SPEC.loader.exec_module(MOBILE)


class ManualLaunchTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.sdk = self.root / "sdk"
        self.artifacts = self.root / "artifacts"
        self.artifacts.mkdir()
        for path in ["emulator/emulator", "platform-tools/adb", "cmdline-tools/19.0/bin/avdmanager", "system-images/android-36/google_apis/x86_64/system.img"]:
            target = self.sdk / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.touch()
        (self.artifacts / "PersonalTrackingSystem-debug.apk").touch()
        self.calls = []
        self.identity = b"pts_mobile_user_api36\nOK\n"
        for name, value in [("SDK", self.sdk), ("ARTIFACTS", self.artifacts), ("TOOLS", self.root / "tools")]:
            context = patch.object(MOBILE, name, value)
            context.start()
            self.addCleanup(context.stop)
        for context in [patch.dict(os.environ, {"DISPLAY": ":test"}), patch.object(MOBILE, "environment", return_value={}), patch.object(MOBILE.os, "access", return_value=True)]:
            context.start()
            self.addCleanup(context.stop)

    def command(self, args, **kwargs):
        self.calls.append([str(arg) for arg in args])
        output = b""
        if args[-1] == "devices": output = b"List of devices attached\nemulator-5592\tdevice\n"
        elif args[-3:] == ["emu", "avd", "name"]: output = self.identity
        elif args[-1] == "hostmicon": output = b"OK\n"
        elif "start" in args and ".MainActivity" in str(args[-1]): output = b"Status: ok\n"
        return subprocess.CompletedProcess(args, 0, stdout=output, stderr=b"")

    def test_missing_apk_never_starts_adb_or_build(self):
        (self.artifacts / "PersonalTrackingSystem-debug.apk").unlink()
        with patch.object(MOBILE, "run") as command:
            with self.assertRaisesRegex(RuntimeError, "scripts/mobile.sh build"):
                MOBILE.manual_emulator(argparse.Namespace(reverse_port=None))
        command.assert_not_called()

    def test_reuses_only_manual_avd_without_clearing_data(self):
        with patch.object(MOBILE, "run", side_effect=self.command), patch.object(MOBILE.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, stdout=b"1\n")), patch.object(MOBILE.subprocess, "Popen") as launch:
            MOBILE.manual_emulator(argparse.Namespace(reverse_port=18444))
        launch.assert_not_called()
        self.assertTrue(any("install" in call and "-r" in call for call in self.calls))
        self.assertTrue(any(call[-3:] == ["reverse", "tcp:18444", "tcp:18444"] for call in self.calls))
        self.assertFalse(any("clear" in call or "kill-server" in call for call in self.calls))

    def test_reuses_pre_pts_avd_and_retained_apk_without_reset(self):
        legacy = self.root / "tools/android-avd/ltt_mobile_user_api36.avd"
        legacy.mkdir(parents=True)
        self.identity = b"ltt_mobile_user_api36\nOK\n"
        (self.artifacts / "PersonalTrackingSystem-debug.apk").rename(self.artifacts / "PersonalTaskTracker-debug.apk")
        with patch.object(MOBILE, "run", side_effect=self.command), patch.object(MOBILE.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, stdout=b"1\n")), patch.object(MOBILE.subprocess, "Popen") as launch:
            MOBILE.manual_emulator(argparse.Namespace(reverse_port=None))
        launch.assert_not_called()
        self.assertTrue(any(call[-1] == "dev.ltt.mobile/.MainActivity" for call in self.calls))
        self.assertFalse(any("clear" in call for call in self.calls))

    def test_foreign_avd_is_rejected_before_install(self):
        self.identity = b"another-avd\nOK\n"
        with patch.object(MOBILE, "run", side_effect=self.command):
            with self.assertRaisesRegex(RuntimeError, "другим AVD"):
                MOBILE.manual_emulator(argparse.Namespace(reverse_port=None))
        self.assertFalse(any("install" in call for call in self.calls))


if __name__ == "__main__":
    unittest.main()
