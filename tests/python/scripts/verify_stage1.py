#!/usr/bin/env python3
"""Real Tauri/AT-SPI stage-1 smoke test. Requires a Linux graphical session.

No direct probe writes or product test hooks are used. A fresh private data
directory isolates the run, and cleanup targets only processes owned by it.
"""

from __future__ import annotations

import argparse
from collections import deque
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import signal
import stat
import subprocess
import sys
import time
import uuid


TITLE = "Personal Tracking System — техническая основа"
SAVE_NAME = "Сохранить на устройстве"
READ_NAMES = ("Прочитать сохранённое", "Отменить изменения и прочитать")
TEXT_NAME = "Текст для сохранения"
WAIT_SECONDS = 20
EVENT_PUMP = lambda: None


class VerificationError(RuntimeError):
    pass


def process_table() -> dict[int, tuple[int, str]]:
    """Only process IDs, parent IDs and start ticks; never collect process text."""
    result = {}
    for path in Path("/proc").iterdir():
        if not path.name.isdecimal():
            continue
        try:
            raw = (path / "stat").read_text()
            fields = raw[raw.rfind(")") + 2 :].split()
            if fields[0] != "Z":
                result[int(path.name)] = (int(fields[1]), fields[19])
        except (OSError, ValueError, IndexError):
            continue
    return result


def wait_for(description, operation, timeout=WAIT_SECONDS):
    deadline = time.monotonic() + timeout
    last_error = None
    while time.monotonic() < deadline:
        try:
            EVENT_PUMP()
            value = operation()
            if value:
                return value
        except Exception as error:
            last_error = str(error)
        time.sleep(0.15)
    suffix = f": {last_error}" if last_error else ""
    raise VerificationError(f"Timeout ({timeout}s): {description}{suffix}")


class Harness:
    def __init__(self, app: Path, data: Path, report: Path, inspect: bool, backend: str, screenshot: Path | None, ascii_input: bool, input_mode: str):
        self.app = app
        self.data = data
        self.report_path = report
        self.inspect_only = inspect
        self.screenshot = screenshot
        self.ascii_input = ascii_input
        self.input_mode = input_mode
        self.owned: dict[int, str] = {}
        self.roots: list[subprocess.Popen] = []
        self.logs = []
        self.current_gui_pid = None
        self.target_window = None
        self.last_status = None
        self.data_ready = False
        self.Atspi = None
        self.result = {
            "mode": "inspect" if inspect else "gui-smoke",
            "started_at": datetime.now(timezone.utc).isoformat(),
            "app": str(app),
            "data_dir": str(data),
            "report_path": str(report),
            "passed": False,
            "checks": [],
            "backend_requested": backend,
            "session_type": os.environ.get("XDG_SESSION_TYPE", "unknown"),
            "input_kind": "ascii" if ascii_input else "unicode",
            "input_mode": input_mode,
        }
        self.env = os.environ.copy()
        self.env["PTS_DATA_DIR"] = str(data)
        if backend != "auto":
            self.env["GDK_BACKEND"] = backend
        # Enable the platform's ordinary accessibility bridge, not a product hook.
        self.env["GTK_MODULES"] = ":".join(
            filter(None, [self.env.get("GTK_MODULES", ""), "atk-bridge"])
        )
        self.env.pop("NO_AT_BRIDGE", None)

    def mark(self, name, **details):
        self.result["checks"].append({"name": name, "passed": True, **details})
        print(f"PASS {name}", flush=True)

    def track_children(self):
        table = process_table()
        current = {
            pid
            for pid, start in self.owned.items()
            if pid in table and table[pid][1] == start
        }
        while True:
            found = {
                pid
                for pid, (parent, _) in table.items()
                if parent in current and pid not in current
            }
            if not found:
                break
            current.update(found)
        for pid in current:
            self.owned[pid] = table[pid][1]
        return current

    def remember(self, pid):
        row = process_table().get(pid)
        if row is None:
            raise VerificationError(f"Owned process {pid} exited unexpectedly")
        self.owned[pid] = row[1]

    def signal_owned(self, pid, signum):
        table = process_table()
        if pid in self.owned and table.get(pid, (None, None))[1] == self.owned[pid]:
            try:
                os.kill(pid, signum)
            except ProcessLookupError:
                pass

    def alive(self, pid):
        return pid in self.owned and process_table().get(pid, (None, None))[1] == self.owned[pid]

    def setup(self):
        if not self.app.is_file() or not os.access(self.app, os.X_OK):
            raise VerificationError("--app must be an executable binary or AppImage")
        if self.data.is_symlink():
            raise VerificationError("--data-dir must not be a symlink")
        if self.data.exists():
            info = self.data.stat()
            if not self.data.is_dir() or info.st_uid != os.getuid():
                raise VerificationError("--data-dir must be an owned directory")
            if stat.S_IMODE(info.st_mode) != 0o700 or any(self.data.iterdir()):
                raise VerificationError("Existing --data-dir must be empty and have mode 0700")
        else:
            self.data.mkdir(parents=True, mode=0o700)
        # Resolve only after the explicit final-component symlink check.
        self.data = self.data.resolve()
        self.data_ready = True
        self.env["PTS_DATA_DIR"] = str(self.data)
        self.result["data_dir"] = str(self.data)
        try:
            import gi

            gi.require_version("Atspi", "2.0")
            from gi.repository import Atspi, GLib

            self.Atspi = Atspi
            Atspi.set_timeout(2000, 2000)
            if Atspi.init() != 0:
                raise VerificationError("AT-SPI initialization failed")
            context = GLib.MainContext.default()

            def pump_events():
                deadline = time.monotonic() + 0.02
                while context.pending() and time.monotonic() < deadline:
                    context.iteration(False)

            global EVENT_PUMP
            EVENT_PUMP = pump_events
        except (ImportError, ValueError) as error:
            raise VerificationError(f"AT-SPI is unavailable: {error}") from error
        self.mark("isolated_data_directory")

    def start_gui(self):
        self.target_window = None
        log_path = self.data / f"gui-{len(self.roots) + 1}.log"
        log = log_path.open("xb")
        self.logs.append(log)
        process = subprocess.Popen(
            [str(self.app)], env=self.env, stdin=subprocess.DEVNULL,
            stdout=log, stderr=subprocess.STDOUT, start_new_session=True,
        )
        self.roots.append(process)
        self.remember(process.pid)
        self.target_window = wait_for("owned diagnostic AT-SPI window", self.find_window)
        self.mark("diagnostic_window_opened", pid=self.current_gui_pid, log=str(log_path))

    def walk(self, root, timeout=4, limit=500):
        deadline = time.monotonic() + timeout
        queue = deque([root])
        visited = 0
        while queue and visited < limit and time.monotonic() < deadline:
            node = queue.popleft()
            if node is None:
                continue
            visited += 1
            yield node
            try:
                for index in range(min(node.get_child_count(), 100)):
                    queue.append(node.get_child_at_index(index))
            except Exception:
                continue

    def find_window(self):
        owned = self.track_children()
        desktop = self.Atspi.get_desktop(0)
        if desktop is None:
            raise VerificationError("AT-SPI desktop is unavailable")
        for index in range(desktop.get_child_count()):
            application = desktop.get_child_at_index(index)
            # Do not read any names/text from unrelated applications.
            if application is None or application.get_process_id() not in owned:
                continue
            for node in self.walk(application):
                try:
                    if node.get_name() == TITLE:
                        pid = application.get_process_id()
                        if pid not in owned:
                            continue
                        self.current_gui_pid = pid
                        return node
                except Exception:
                    continue
        return None

    def named(self, names):
        if isinstance(names, str):
            names = (names,)
        for node in self.walk(self.target_window):
            try:
                if node.get_name() in names:
                    return node
            except Exception:
                continue
        return None

    def editable(self):
        # Require an actual editable entry. Some WebKit versions expose Text and
        # EDITABLE state without exposing the optional EditableText interface.
        for node in self.walk(self.target_window):
            try:
                if node.get_name() != TEXT_NAME:
                    continue
                node.clear_cache()
                states = node.get_state_set()
                diagnostics = {
                    "role": node.get_role_name(),
                    "name": node.get_name(),
                    "interfaces": list(node.get_interfaces()),
                    "states": [str(state.value_nick) for state in states.get_states()],
                }
                self.result["editor_diagnostics"] = diagnostics
                editable = node.get_editable_text_iface()
                diagnostics["editable_interface"] = editable is not None
                if (node.get_text_iface() is not None
                        and states.contains(self.Atspi.StateType.ENABLED)
                        and states.contains(self.Atspi.StateType.EDITABLE)):
                    return node
            except Exception as error:
                self.result["editor_diagnostics"] = {
                    "error": f"{type(error).__name__}: {error}"
                }
                raise VerificationError(f"AT-SPI editor inspection failed: {error}") from error
        return None

    def edit_text(self, text):
        node = wait_for("enabled diagnostic text editor", self.editable)
        editable = node.get_editable_text_iface()
        if editable is not None:
            if not self.Atspi.EditableText.set_text_contents(editable, text):
                raise VerificationError("AT-SPI EditableText rejected the text change")
            self.result["input_method"] = "AT-SPI EditableText"
        else:
            self.focus_owned_entry()
            self.result["input_method"] = "AT-SPI focused keyboard"
            # LOCKMODIFIERS takes a modifier mask; SYM takes a keysym. PRESS
            # would take a hardware keycode, not a keysym. Always unlock finally.
            synth = self.Atspi.KeySynthType
            control = 1 << int(self.Atspi.ModifierType.CONTROL)
            try:
                self.assert_owned_focus()
                if not self.Atspi.generate_keyboard_event(control, None, synth.LOCKMODIFIERS):
                    raise VerificationError("AT-SPI keyboard synthesis is unavailable for this backend")
                if not self.Atspi.generate_keyboard_event(0x0061, None, synth.SYM):
                    raise VerificationError("AT-SPI Ctrl+A failed")
            finally:
                self.Atspi.generate_keyboard_event(control, None, synth.UNLOCKMODIFIERS)
            self.assert_owned_focus()
            if not self.Atspi.generate_keyboard_event(0, text, synth.STRING):
                raise VerificationError("AT-SPI text synthesis failed; try --backend x11 or --ascii-input")
        wait_for("editor reflects entered text", lambda: self.editor_text() == text)

    def assert_owned_focus(self):
        if self.current_gui_pid is None or not self.alive(self.current_gui_pid):
            raise VerificationError("The owned GUI process is no longer alive")
        self.target_window.clear_cache()
        if not self.target_window.get_state_set().contains(self.Atspi.StateType.ACTIVE):
            raise VerificationError("Owned top-level window is not ACTIVE; refusing global keyboard/screenshot action")
        node = self.editable()
        if node is None or not node.get_state_set().contains(self.Atspi.StateType.FOCUSED):
            raise VerificationError("Owned editor is not FOCUSED; refusing global keyboard/screenshot action")
        return node

    def focus_owned_entry(self):
        node = wait_for("editable entry before focus", self.editable)
        component = node.get_component_iface()
        if component is None or not self.Atspi.Component.grab_focus(component):
            raise VerificationError("AT-SPI could not focus the owned editor")
        wait_for("owned ACTIVE frame and FOCUSED editor", self.assert_owned_focus, timeout=5)

    def capture_screenshot(self):
        if self.screenshot is None:
            return
        self.focus_owned_entry()
        self.assert_owned_focus()
        self.screenshot.parent.mkdir(parents=True, exist_ok=True)
        capture = subprocess.run(
            ["spectacle", "--background", "--nonotify", "--activewindow", "--output", str(self.screenshot)],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=10,
        )
        if capture.returncode != 0 or not self.screenshot.is_file() or self.screenshot.stat().st_size == 0:
            raise VerificationError(f"Screenshot capture failed: {capture.stderr.strip()[:500]}")
        self.result["screenshot"] = {"path": str(self.screenshot), "visual_review": "pending"}
        self.mark("owned_window_screenshot_captured", path=str(self.screenshot))

    def editor_text(self):
        node = self.editable()
        if node is None:
            return None
        return self.Atspi.Text.get_text(node.get_text_iface(), 0, -1)

    def ui_contains_text(self, expected):
        for node in self.walk(self.target_window):
            try:
                text = node.get_text_iface()
                if text is not None and expected in self.Atspi.Text.get_text(text, 0, -1):
                    return True
            except Exception:
                continue
        return False

    def click(self, names):
        def activate():
            node = self.named(names)
            if node is None:
                return False
            node.clear_cache()
            states = node.get_state_set()
            if not states.contains(self.Atspi.StateType.ENABLED):
                return False
            actions = node.get_action_iface()
            if actions is None or self.Atspi.Action.get_n_actions(actions) < 1:
                return False
            for index in range(self.Atspi.Action.get_n_actions(actions)):
                if self.Atspi.Action.get_action_name(actions, index).lower() in ("click", "press", "activate"):
                    return self.Atspi.Action.do_action(actions, index)
            if self.Atspi.Action.get_n_actions(actions) == 1:
                return self.Atspi.Action.do_action(actions, 0)
            return False

        wait_for(f"accessible button action: {names}", activate)

    def cli(self, command, timeout=8):
        result = subprocess.run(
            [str(self.app), "--pts-cli", command, "--data-dir", str(self.data)],
            env=self.env, stdin=subprocess.DEVNULL, capture_output=True,
            text=True, timeout=timeout,
        )
        if result.returncode != 0:
            raise VerificationError(f"Owned app CLI {command} failed: {result.stderr.strip()[:500]}")
        return json.loads(result.stdout) if command == "status" else None

    def status(self):
        status = self.cli("status")
        if status.get("data_dir") != str(self.data) or status.get("api_version") != 1:
            raise VerificationError("Service status does not match this test directory/API")
        pid = status.get("service_pid")
        if not isinstance(pid, int) or pid <= 1:
            raise VerificationError("Invalid service PID")
        # Only accept service processes descended from our app. A matching path
        # alone is insufficient authority to terminate an unrelated process.
        owned = self.track_children()
        if pid not in owned and not self.alive(pid):
            raise VerificationError("Service PID does not belong to this harness")
        self.last_status = status
        return status

    def probe(self):
        path = self.data / "probe.json"
        if not path.exists():
            return None
        if path.is_symlink() or path.stat().st_size > 1024 * 1024:
            raise VerificationError("Unexpected diagnostic file")
        return json.loads(path.read_text())

    def close_gui(self):
        if self.current_gui_pid is None:
            return
        self.track_children()
        pid = self.current_gui_pid
        self.signal_owned(pid, signal.SIGTERM)
        wait_for("owned GUI process exits", lambda: not self.alive(pid), timeout=8)
        self.current_gui_pid = None
        self.target_window = None

    def inspect_tree(self):
        if self.target_window is None:
            return []
        result = []
        for node in self.walk(self.target_window, limit=80):
            try:
                node.clear_cache()
                result.append({
                    "role": node.get_role_name(), "name": node.get_name()[:200],
                    "interfaces": list(node.get_interfaces()),
                    "states": [str(state.value_nick) for state in node.get_state_set().get_states()],
                })
            except Exception as error:
                result.append({"inspection_error": f"{type(error).__name__}: {error}"})
        return result

    def run(self):
        self.setup()
        self.start_gui()
        if self.inspect_only:
            wait_for("loaded diagnostic editor", self.editable)
            self.result["target_accessible_tree"] = self.inspect_tree()
            self.capture_screenshot()
            self.result["inspection_complete"] = True
            return
        first = wait_for("authenticated local service readiness", self.status)
        self.mark("service_ready", service_pid=first["service_pid"], api_version=first["api_version"])
        if first.get("probe") is not None:
            raise VerificationError("Fresh test directory unexpectedly has a saved probe")
        if self.input_mode == "existing-text":
            text = wait_for("initial diagnostic editor text", self.editor_text)
            self.result["input_method"] = "existing UI text; no typing"
            self.result["limitations"] = [
                "Keyboard/text-entry automation was not tested in this selected mode.",
                "Unsaved-draft preservation was not tested in this selected mode.",
            ]
        else:
            text = (f"GUI service persistence {uuid.uuid4()}\nSaved through the real window."
                    if self.ascii_input else f"Проверка окна и локальной службы — {uuid.uuid4()}\nСохранение через интерфейс ✓")
            self.edit_text(text)
        self.click(SAVE_NAME)

        def saved():
            probe = self.probe()
            return probe if probe and probe.get("text") == text and probe.get("revision") == 1 else None

        record = wait_for("GUI save reaches actual probe.json", saved)
        self.mark("gui_saved_probe_to_disk", revision=record["revision"], file=str(self.data / "probe.json"))
        if self.input_mode == "existing-text":
            self.click(SAVE_NAME)

            def second_saved():
                current = self.probe()
                return current if current and current.get("text") == text and current.get("revision") == 2 else None

            record = wait_for("second GUI save increments persisted revision", second_saved)
            wait_for("GUI confirms second save", lambda: self.ui_contains_text("Запись 2 сохранена"))
            self.mark("second_gui_save_increments_revision", revision=record["revision"])
            reconnected = first
        else:
            draft = ("Unsaved draft must survive reconnection" if self.ascii_input
                     else "Несохранённый черновик — должен пережить переподключение")
            self.edit_text(draft)
            old_pid = first["service_pid"]
            self.cli("stop")
            wait_for("service stopped before GUI reconnect", lambda: not self.alive(old_pid), timeout=8)
            self.click("Переподключить")
            reconnected = wait_for("service ready after GUI reconnect", self.status)
            wait_for("GUI reconnect preserves unsaved draft", lambda: self.editor_text() == draft)
            if self.probe() != record:
                raise VerificationError("Reconnect unexpectedly changed the saved record")
            self.mark("gui_reconnect_preserves_unsaved_draft", service_pid=reconnected["service_pid"])
        self.click(READ_NAMES)
        wait_for("GUI read restores saved text", lambda: self.editor_text() == text)
        wait_for("GUI confirms explicit read", lambda: self.ui_contains_text("Прочитана сохранённая версия."))
        self.mark("gui_reload_restored_saved_text")
        self.capture_screenshot()
        service_pid = reconnected["service_pid"]
        self.close_gui()
        headless = self.status()
        if headless["service_pid"] != service_pid or headless.get("probe") != record:
            raise VerificationError("Service or persisted record changed unexpectedly after GUI exit")
        self.mark("service_survives_gui_exit", service_pid=service_pid)
        self.cli("stop")
        wait_for("owned service stops", lambda: not self.alive(service_pid), timeout=8)
        self.mark("service_stopped_explicitly")
        self.start_gui()
        restarted = wait_for("service ready after full restart", self.status)
        wait_for("reopened GUI shows persisted text", lambda: self.editor_text() == text)
        wait_for("GUI confirms reading on startup", lambda: self.ui_contains_text("Сохранённый текст прочитан из локального файла."))
        displayed_time = datetime.fromisoformat(record["saved_at"].replace("Z", "+00:00")).astimezone()
        wait_for("GUI shows persisted timestamp", lambda: self.ui_contains_text(displayed_time.strftime("%H:%M:%S")))
        if restarted.get("probe") != record:
            raise VerificationError("Persisted record changed after full restart")
        self.mark("gui_and_service_restart_preserve_probe", service_pid=restarted["service_pid"])
        self.result["passed"] = True

    def cleanup(self):
        errors = []
        try:
            self.track_children()
            if self.current_gui_pid is not None:
                self.close_gui()
        except Exception as error:
            errors.append(f"GUI close: {error}")
        try:
            # status validates both the private data root and owned PID identity.
            if self.roots:
                status = self.status()
                self.cli("stop")
                wait_for("cleanup service stop", lambda: not self.alive(status["service_pid"]), timeout=5)
        except Exception:
            # No service is a normal state after startup failure or an explicit stop.
            pass
        self.track_children()
        for pid in list(self.owned):
            self.signal_owned(pid, signal.SIGTERM)
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            if not any(self.alive(pid) for pid in self.owned):
                break
            time.sleep(0.1)
        for pid in list(self.owned):
            self.signal_owned(pid, signal.SIGKILL)
        for process in self.roots:
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                errors.append(f"Owned app process {process.pid} did not exit")
        for log in self.logs:
            log.close()
        if errors:
            self.result["cleanup_errors"] = errors
            self.result["passed"] = False

    def save_report(self):
        self.result["finished_at"] = datetime.now(timezone.utc).isoformat()
        if not self.data_ready and self.report_path.is_relative_to(self.data):
            # A refused/nonempty data directory is never modified to report that
            # refusal. An explicit report path outside it may still be used.
            print("Report not written inside an unvalidated data directory", file=sys.stderr)
            return
        self.report_path.parent.mkdir(parents=True, exist_ok=True)
        self.report_path.write_text(json.dumps(self.result, ensure_ascii=False, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path)
    parser.add_argument("--data-dir", required=True, type=Path)
    parser.add_argument("--report", type=Path)
    parser.add_argument("--inspect", action="store_true", help="Only inspect this run's AT-SPI window; does not claim a smoke-test pass")
    parser.add_argument("--backend", choices=("auto", "wayland", "x11"), default="auto", help="Explicit GTK backend; recorded in report")
    parser.add_argument("--ascii-input", action="store_true", help="Use ASCII test text when platform keyboard synthesis cannot enter Unicode")
    parser.add_argument("--input-mode", choices=("auto", "existing-text"), default="auto", help="existing-text verifies real GUI Save/Read without claiming text-input or draft automation")
    parser.add_argument("--screenshot", type=Path, help="Optional active owned-window screenshot through installed Spectacle")
    args = parser.parse_args()
    if not args.app.is_absolute() or not args.data_dir.is_absolute():
        parser.error("--app and --data-dir must be absolute")
    report = args.report.absolute() if args.report else args.data_dir / "verification-report.json"
    if report.is_relative_to(args.data_dir) and report != args.data_dir / "verification-report.json":
        parser.error("A report inside --data-dir must be named verification-report.json")
    screenshot = args.screenshot.absolute() if args.screenshot else None
    harness = Harness(args.app.resolve(), args.data_dir, report, args.inspect, args.backend, screenshot, args.ascii_input, args.input_mode)
    try:
        harness.run()
    except Exception as error:
        harness.result["error"] = f"{type(error).__name__}: {error}"
        harness.result["target_accessible_tree"] = harness.inspect_tree()
        if harness.target_window is not None:
            try:
                harness.result["editor_observed_text"] = harness.editor_text()
            except Exception as inspection_error:
                harness.result["editor_text_error"] = str(inspection_error)
        print(f"FAIL {error}", file=sys.stderr, flush=True)
    finally:
        harness.cleanup()
        harness.save_report()
    print(f"Report: {report}", flush=True)
    if args.inspect:
        return 0 if harness.result.get("inspection_complete") and not harness.result.get("error") else 1
    return 0 if harness.result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
