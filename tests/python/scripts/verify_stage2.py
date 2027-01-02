#!/usr/bin/env python3
"""Real P02 GUI check: XTest typing, project connect, create, complete, restart.

Requires an interactive Linux session, AT-SPI, Python-Xlib and XTEST. Run on a
fresh absolute --run-dir. Only this run's processes and files are touched.
Native picker open/cancel and selection are optional and reported independently.
The default connects through the ordinary explicit-path field, without test hooks.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import stat
import sys
import time
import uuid

import verify_stage1 as base

base.TITLE = "Personal Tracking System"


class Harness(base.Harness):
    def __init__(self, app, root, report, screenshot, picker, picker_select=False, input_mode="xtest", inspect=False, backend="x11", disable_dmabuf=False):
        super().__init__(app, root / "data", report, inspect, backend, screenshot, True, input_mode)
        self.root = root
        self.project = root / "project with spaces"
        self.entry_name = "Название задачи"
        self.xdisplay = None
        self.root_ready = False
        self.picker = picker
        self.picker_select = picker_select
        self.reactivation_remaining = 2
        self.qt_app = None
        self.clipboard_snapshot = None
        self.expected_text = None
        self.native_entry = None
        self.result.update(mode="stage2-real-gui", run_dir=str(root), input_method="XTest real keyboard events")
        self.result["coverage"] = {"native_picker_selection": False, "explicit_path_connection": False}
        self.result["disable_dmabuf_requested"] = disable_dmabuf
        if disable_dmabuf:
            self.env["WEBKIT_DISABLE_DMABUF_RENDERER"] = "1"
        self.result["dmabuf_environment"] = self.env.get("WEBKIT_DISABLE_DMABUF_RENDERER")
        if inspect:
            self.result.update(mode="stage2-visual-inspection", input_method="none; visual inspection only")

    def setup(self):
        if self.root.is_symlink():
            raise base.VerificationError("--run-dir cannot be a symlink")
        if self.root.exists():
            info = self.root.stat()
            if not self.root.is_dir() or info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o700 or any(self.root.iterdir()):
                raise base.VerificationError("Existing --run-dir must be empty, owned and mode 0700")
        else:
            self.root.mkdir(mode=0o700)
        self.root = self.root.resolve()
        self.root_ready = True
        self.data = self.root / "data"
        self.project = self.root / "project with spaces"
        super().setup()
        self.project.mkdir(mode=0o700)
        (self.project / "README.txt").write_text("Unrelated project file: must remain unchanged.\n")
        if self.inspect_only:
            return
        from Xlib import display, X, XK
        from Xlib.ext import xtest
        self.X, self.XK, self.xtest = X, XK, xtest
        self.xdisplay = display.Display()
        if not self.xdisplay.has_extension("XTEST"):
            raise base.VerificationError("X server has no XTEST extension")
        if self.input_mode == "clipboard":
            # A headless Wayland Qt client has no input serial to own the
            # clipboard. Use the same X11 selection as the tested GTK window.
            os.environ["QT_QPA_PLATFORM"] = "xcb"
            from PySide6.QtGui import QGuiApplication
            from PySide6.QtCore import QMimeData, QByteArray
            self.QMimeData, self.QByteArray = QMimeData, QByteArray
            self.qt_app = QGuiApplication.instance() or QGuiApplication(["pts-gui-verifier"])
            self.qt_app.setQuitOnLastWindowClosed(False)
            glib_pump = base.EVENT_PUMP
            def pump_both():
                glib_pump()
                self.qt_app.processEvents()
            base.EVENT_PUMP = pump_both
            self.result["input_method"] = "Real Ctrl+V keyboard paste with clipboard restoration"
        self.mark("xtest_available")

    def editable(self):
        if self.native_entry is not None:
            try:
                self.native_entry.clear_cache()
                states = self.native_entry.get_state_set()
                if all(states.contains(value) for value in (self.Atspi.StateType.ENABLED, self.Atspi.StateType.EDITABLE, self.Atspi.StateType.SHOWING)):
                    return self.native_entry
            except Exception:
                pass
            return None
        for node in self.walk(self.target_window):
            try:
                if self.entry_name is not None and node.get_name() != self.entry_name:
                    continue
                node.clear_cache()
                states = node.get_state_set()
                if self.entry_name is None and not states.contains(self.Atspi.StateType.FOCUSED):
                    continue
                if node.get_text_iface() is not None and states.contains(self.Atspi.StateType.ENABLED) and states.contains(self.Atspi.StateType.EDITABLE):
                    return node
            except Exception:
                continue
        return None

    def activate_owned_window(self):
        """Ask the WM to activate our exact window, never an arbitrary active one."""
        from Xlib.protocol import event
        root = self.xdisplay.screen().root
        clients = root.get_full_property(self.xdisplay.intern_atom("_NET_CLIENT_LIST"), self.X.AnyPropertyType)
        if clients is None:
            raise base.VerificationError("Window manager does not expose an X client list")
        pid_atom = self.xdisplay.intern_atom("_NET_WM_PID")
        name_atom = self.xdisplay.intern_atom("_NET_WM_NAME")
        wanted = self.target_window.get_name()
        candidates = []
        for xid in clients.value:
            window = self.xdisplay.create_resource_object("window", int(xid))
            try:
                pid = window.get_full_property(pid_atom, self.X.AnyPropertyType)
                if pid is None or not len(pid.value) or not self.alive(int(pid.value[0])):
                    continue
                # Read titles only after process ownership has been established.
                prop = window.get_full_property(name_atom, self.X.AnyPropertyType)
                name = bytes(prop.value).decode("utf-8", errors="replace") if prop is not None else window.get_wm_name()
                if name == wanted and window.get_attributes().map_state == self.X.IsViewable:
                    candidates.append(window)
            except Exception:
                continue
        if len(candidates) != 1:
            raise base.VerificationError(f"Expected one owned X window titled {wanted!r}, found {len(candidates)}")
        window = candidates[0]
        atom = self.xdisplay.intern_atom("_NET_ACTIVE_WINDOW")
        root.send_event(event.ClientMessage(window=window.id, client_type=atom,
                        data=(32, [2, self.X.CurrentTime, 0, 0, 0])),
                        event_mask=self.X.SubstructureRedirectMask | self.X.SubstructureNotifyMask)
        self.xdisplay.flush()

        def activated():
            prop = root.get_full_property(atom, self.X.AnyPropertyType)
            return prop is not None and len(prop.value) and int(prop.value[0]) == window.id

        base.wait_for("WM activated the exact owned window", activated, timeout=5)

    def focus_owned_entry(self):
        if self.xdisplay is None:
            # Native Wayland has no XID. Use the application's accessibility
            # focus request, then retain the same owned PID + ACTIVE guard.
            component = self.target_window.get_component_iface()
            if component is not None:
                self.Atspi.Component.grab_focus(component)
            super().focus_owned_entry()
            return
        self.activate_owned_window()
        super().focus_owned_entry()

    def assert_x_focus(self, window_only=False):
        if window_only:
            if self.current_gui_pid is None or not self.alive(self.current_gui_pid):
                raise base.VerificationError("Owned GUI process exited")
            self.target_window.clear_cache()
            if not self.target_window.get_state_set().contains(self.Atspi.StateType.ACTIVE):
                raise base.VerificationError("Owned native window is not ACTIVE")
        else:
            self.assert_owned_focus()
        focused = self.xdisplay.get_input_focus().focus
        atom = self.xdisplay.intern_atom("_NET_WM_PID", only_if_exists=True)
        seen = set()
        while hasattr(focused, "id") and focused.id not in seen:
            seen.add(focused.id)
            prop = focused.get_full_property(atom, self.X.AnyPropertyType) if atom else None
            if prop is not None and len(prop.value):
                pid = int(prop.value[0])
                if self.alive(pid):
                    return True
                raise base.VerificationError("X input focus belongs to an unrelated process")
            focused = focused.query_tree().parent
        raise base.VerificationError("Cannot establish ownership of the X input focus")

    def focus_diagnostics(self):
        result = {}
        try:
            self.target_window.clear_cache()
            result["atspi_window_active"] = self.target_window.get_state_set().contains(self.Atspi.StateType.ACTIVE)
            node = self.editable()
            result["atspi_entry_found"] = node is not None
            result["atspi_entry_focused"] = node is not None and node.get_state_set().contains(self.Atspi.StateType.FOCUSED)
            if self.xdisplay is None:
                return result
            root = self.xdisplay.screen().root
            prop = root.get_full_property(self.xdisplay.intern_atom("_NET_ACTIVE_WINDOW"), self.X.AnyPropertyType)
            if prop is not None and len(prop.value) and prop.value[0]:
                window = self.xdisplay.create_resource_object("window", int(prop.value[0]))
                pid = window.get_full_property(self.xdisplay.intern_atom("_NET_WM_PID"), self.X.AnyPropertyType)
                result["x_active_window_owned"] = pid is not None and len(pid.value) > 0 and self.alive(int(pid.value[0]))
        except Exception as error:
            result["inspection_error"] = str(error)
        return result

    def guard_input(self, window_only=False):
        try:
            return self.assert_x_focus(window_only=window_only)
        except base.VerificationError:
            snapshot = self.focus_diagnostics()
            snapshot["progress"] = dict(self.result.get("input_progress", {}))
            self.result.setdefault("focus_interruptions", []).append(snapshot)
            if self.reactivation_remaining <= 0:
                raise
            self.reactivation_remaining -= 1
            self.activate_owned_window()
            if not window_only:
                node = self.editable()
                component = node.get_component_iface() if node is not None else None
                if component is None or not self.Atspi.Component.grab_focus(component):
                    raise base.VerificationError("Cannot restore focus to the owned input")
            return base.wait_for("owned focus restored before keyboard injection", lambda: self.assert_x_focus(window_only=window_only), timeout=5)

    def keycode(self, symbol):
        code = self.xdisplay.keysym_to_keycode(symbol)
        if not code:
            raise base.VerificationError(f"No keyboard keycode for keysym {symbol}")
        return code

    def send_key(self, symbol, modifiers=(), window_only=False):
        self.guard_input(window_only=window_only)
        if window_only:
            mask = self.xdisplay.screen().root.query_pointer().mask
            if mask & (self.X.ShiftMask | self.X.LockMask | self.X.ControlMask | self.X.Mod1Mask | self.X.Mod4Mask | self.X.Mod5Mask):
                raise base.VerificationError("A user modifier is active; refusing native shortcut injection")
        codes = [self.keycode(self.XK.string_to_keysym(name)) for name in modifiers]
        code = self.keycode(symbol)
        pressed = []
        try:
            for modifier in codes:
                self.xtest.fake_input(self.xdisplay, self.X.KeyPress, modifier)
                pressed.append(modifier)
            self.xtest.fake_input(self.xdisplay, self.X.KeyPress, code)
            pressed.append(code)
        finally:
            for key in reversed(pressed):
                self.xtest.fake_input(self.xdisplay, self.X.KeyRelease, key)
            self.xdisplay.sync()

    def restore_clipboard(self):
        if self.clipboard_snapshot is None:
            return
        restored = self.QMimeData()
        for mime, value in self.clipboard_snapshot:
            restored.setData(mime, self.QByteArray(value))
        self.qt_app.clipboard().setMimeData(restored)
        # Serve the restored MIME bytes to the desktop clipboard manager while
        # retaining the original snapshot until restoration is verified.
        deadline = time.monotonic() + 0.3
        while time.monotonic() < deadline:
            base.EVENT_PUMP()
            time.sleep(0.01)
        current = self.qt_app.clipboard().mimeData()
        if current is None or sorted(current.formats()) != sorted(mime for mime, _ in self.clipboard_snapshot):
            raise base.VerificationError("Clipboard MIME formats were not restored")
        for mime, value in self.clipboard_snapshot:
            if bytes(current.data(mime)) != value:
                raise base.VerificationError("Clipboard MIME bytes were not restored")
        self.clipboard_snapshot = None

    def paste_text(self, text):
        clipboard = self.qt_app.clipboard()
        mime = clipboard.mimeData()
        # Copy every advertised format before taking ownership. Never print or
        # serialize this data, including in error reports or screenshots.
        self.clipboard_snapshot = [(fmt, bytes(mime.data(fmt))) for fmt in mime.formats()] if mime is not None else []
        try:
            clipboard.setText(text)
            base.EVENT_PUMP()
            if clipboard.text() != text:
                raise base.VerificationError("Clipboard did not accept the test text; paste was not attempted")
            self.result["input_progress"]["stage"] = "paste"
            self.send_key(ord("v"), ("Control_L",))
            base.wait_for("real pasted text readback", lambda: self.editor_text() == text)
        finally:
            self.restore_clipboard()
        self.mark("clipboard_formats_and_bytes_restored")

    def edit_named(self, name, text, native=False):
        if self.input_mode == "xtest" and (not text.isascii() or any(ord(c) < 32 or ord(c) > 126 for c in text)):
            raise base.VerificationError("Harness XTest input intentionally accepts printable ASCII only")
        self.entry_name = name
        self.expected_text = text
        self.reactivation_remaining = 2
        self.result["input_progress"] = {"field": name, "stage": "focus", "characters_sent": 0}
        self.focus_owned_entry()
        self.guard_input()
        native_editable = self.editable().get_editable_text_iface() if native else None
        if native_editable is not None:
            self.result["input_progress"]["stage"] = "native_editable_text"
            if not self.Atspi.EditableText.set_text_contents(native_editable, text):
                raise base.VerificationError("Native location entry rejected accessibility input")
            base.wait_for("native location readback", lambda: self.editor_text() == text)
            self.mark("native_location_entered_through_accessibility", length=len(text))
            return
        # Never release modifiers pressed by the user or alter the keyboard map.
        state = self.xdisplay.screen().root.query_pointer().mask
        if state & (self.X.ShiftMask | self.X.LockMask | self.X.ControlMask | self.X.Mod1Mask | self.X.Mod4Mask | self.X.Mod5Mask):
            raise base.VerificationError("A user keyboard modifier is active; refusing text injection")
        self.result["input_progress"]["stage"] = "select_all"
        self.send_key(ord("a"), ("Control_L",))
        if self.input_mode == "clipboard":
            self.paste_text(text)
            self.result["input_progress"].update(stage="complete", characters_sent=len(text))
            self.mark("real_keyboard_text_entered", field=name, length=len(text), method="Ctrl+V")
            return
        for index, char in enumerate(text):
            self.result["input_progress"].update(stage="typing", characters_sent=index)
            symbol = ord(char)
            code = self.keycode(symbol)
            mapping = self.xdisplay.get_keyboard_mapping(code, 1)[0]
            if mapping[0] == symbol:
                modifiers = ()
            elif len(mapping) > 1 and mapping[1] == symbol:
                modifiers = ("Shift_L",)
            else:
                raise base.VerificationError(f"Character {char!r} requires an unsupported keyboard group")
            self.send_key(symbol, modifiers)
        self.result["input_progress"].update(stage="readback", characters_sent=len(text))
        base.wait_for(f"real typed text readback: {name}", lambda: self.editor_text() == text)
        self.result["input_progress"]["stage"] = "complete"
        self.mark("real_keyboard_text_entered", field=name, length=len(text))

    def inspect_tree(self):
        if self.target_window is None:
            return []
        result = []
        for node in self.walk(self.target_window, timeout=6, limit=500):
            try:
                node.clear_cache()
                actions = node.get_action_iface()
                result.append({"role": node.get_role_name(), "name": node.get_name()[:200],
                               "interfaces": list(node.get_interfaces()),
                               "states": [str(state.value_nick) for state in node.get_state_set().get_states()],
                               "actions": [self.Atspi.Action.get_action_name(actions, i) for i in range(min(self.Atspi.Action.get_n_actions(actions), 20))] if actions else []})
            except Exception as error:
                result.append({"inspection_error": str(error)})
        return result

    def native_action(self, node, name):
        node.clear_cache()
        if not node.get_state_set().contains(self.Atspi.StateType.ENABLED):
            raise base.VerificationError(f"Native widget is disabled for action {name}")
        actions = node.get_action_iface()
        if actions is not None:
            for index in range(self.Atspi.Action.get_n_actions(actions)):
                if self.Atspi.Action.get_action_name(actions, index) == name:
                    if self.Atspi.Action.do_action(actions, index):
                        return
        raise base.VerificationError(f"Native widget did not perform action {name}")

    def picker_dialog(self, select=False):
        main = self.target_window
        self.click("Выбрать папку…")

        def find_dialog():
            desktop = self.Atspi.get_desktop(0)
            owned = self.track_children()
            for index in range(desktop.get_child_count()):
                app = desktop.get_child_at_index(index)
                if app is None or app.get_process_id() not in owned:
                    continue
                for node in self.walk(app):
                    if node.get_role_name() in ("file chooser", "dialog") and node != main:
                        # A Radix dialog lives in a Web document; the native
                        # chooser itself has a Cancel button and file controls.
                        children = list(self.walk(node))
                        if any(child.get_role_name() in ("file chooser", "table", "tree table") for child in children):
                            return node
            return None

        try:
            dialog = base.wait_for("owned native directory chooser", find_dialog, timeout=10)
        except base.VerificationError:
            # Native dialogs can be separate top-level accessibility nodes.
            # Include only our process trees to diagnose backend differences.
            desktop = self.Atspi.get_desktop(0)
            owned = self.track_children()
            trees = []
            for index in range(desktop.get_child_count()):
                app = desktop.get_child_at_index(index)
                if app is not None and app.get_process_id() in owned:
                    self.target_window = app
                    trees.append({"pid": app.get_process_id(), "tree": self.inspect_tree()})
            self.target_window = main
            self.result["picker_owned_application_trees"] = trees
            raise
        self.target_window = dialog
        self.result["picker_initial_tree"] = self.inspect_tree()
        if select:
            self.reactivation_remaining = 2
            self.result["input_progress"] = {"field": "native chooser", "stage": "show_location_action", "characters_sent": 0}
            self.activate_owned_window()
            widget = base.wait_for("owned native File Chooser Widget", lambda: self.named("File Chooser Widget"))
            self.native_action(widget, "show_location")
            self.entry_name = None
            def location_entry():
                entries = []
                for node in self.walk(dialog):
                    node.clear_cache()
                    states = node.get_state_set()
                    if node.get_text_iface() is not None and all(states.contains(value) for value in (self.Atspi.StateType.ENABLED, self.Atspi.StateType.EDITABLE, self.Atspi.StateType.SHOWING)):
                        entries.append(node)
                return entries[0] if len(entries) == 1 else None
            self.native_entry = base.wait_for("unique visible native location entry", location_entry, timeout=5)
            self.edit_named(None, str(self.project), native=True)

            def chooser_outcome():
                self.target_window = main
                self.entry_name = "Папка проекта"
                entry = self.native_entry
                self.native_entry = None
                ready = self.editable()
                self.target_window = dialog
                self.entry_name = None
                self.native_entry = entry
                if ready is not None:
                    return "returned"
                button = self.named(("Выбрать", "Выбрать папку", "Открыть", "Select", "Select Folder", "Open"))
                if button is not None:
                    button.clear_cache()
                    if button.get_state_set().contains(self.Atspi.StateType.ENABLED):
                        return "open"
                return None

            outcome = None
            for attempt in range(2):
                self.native_action(self.native_entry, "activate")
                try:
                    outcome = base.wait_for("native location accepted or Open enabled", chooser_outcome, timeout=5)
                    break
                except base.VerificationError:
                    if attempt == 1:
                        raise
                    self.native_entry = base.wait_for("native location entry before second activation", location_entry, timeout=3)
                    if self.editor_text() != str(self.project):
                        raise base.VerificationError("Native location changed unexpectedly before second activation")
            if outcome == "open":
                self.click(("Выбрать", "Выбрать папку", "Открыть", "Select", "Select Folder", "Open"))
        else:
            self.click(("Отмена", "Cancel", "_Cancel"))
        self.native_entry = None
        self.target_window = main
        self.entry_name = "Папка проекта"
        # The form stays mounted underneath the native chooser. Merely finding
        # its label would not prove that the picker returned to the application.
        base.wait_for("project form enabled after native chooser returns", self.editable)
        if select:
            base.wait_for("native chooser returns the exact project path", lambda: self.editor_text() == str(self.project))
            self.result["coverage"]["native_picker_selection"] = True
            self.mark("native_picker_selected_project_directory")
        else:
            self.result["coverage"]["native_picker_open_cancel"] = True
            self.mark("native_picker_opened_and_canceled")

    def read_json(self, path):
        if not path.exists():
            return None
        if path.is_symlink() or not path.is_file() or path.stat().st_size > 1024 * 1024:
            raise base.VerificationError(f"Unexpected test file {path}")
        return json.loads(path.read_text())

    def task_for_title(self, title):
        folder = self.project / ".tasks" / "tasks"
        if not folder.exists():
            return None
        matching = [record for path in folder.glob("*.json") if (record := self.read_json(path)) and record.get("title") == title]
        if len(matching) > 1:
            raise base.VerificationError("GUI created duplicate tasks")
        return matching[0] if matching else None

    def run(self):
        self.setup()
        self.start_gui()
        first = base.wait_for("authenticated service readiness", self.status)
        self.mark("service_ready", service_pid=first["service_pid"])
        if self.inspect_only:
            base.wait_for("project loaded and task entry available", self.editable)
            self.result["target_accessible_tree"] = self.inspect_tree()
            self.capture_screenshot()
            self.result["inspection_complete"] = True
            return
        self.click("Подключить проект")
        if self.picker:
            self.picker_dialog()
        else:
            self.result["coverage"]["native_picker_open_cancel"] = False
        if self.picker_select:
            self.picker_dialog(select=True)
        else:
            self.edit_named("Папка проекта", str(self.project))
        self.click("Подключить")
        project = base.wait_for("project created by GUI", lambda: self.read_json(self.project / ".tasks" / "project.json"))
        self.result["coverage"]["explicit_path_connection"] = not self.picker_select
        self.mark("gui_connected_project", project_id=project["id"])
        title = f"GUI task {uuid.uuid4()}"
        self.edit_named("Название задачи", title)
        self.click("Добавить задачу")
        task = base.wait_for("GUI task creation on disk", lambda: self.task_for_title(title))
        if task.get("status") != "todo" or task.get("revision") != 1:
            raise base.VerificationError("New task has an unexpected initial status/revision")
        self.mark("gui_created_task", task_id=task["id"], revision=1)
        self.click(f"Завершить: {title}")

        def completed():
            current = self.task_for_title(title)
            return current if current and current.get("status") == "done" and current.get("completed_at") and current.get("revision") == 2 else None

        record = base.wait_for("GUI task completion on disk", completed)
        self.click("Завершённые (1)")
        base.wait_for("completed task visible", lambda: self.named(f"Вернуть в работу: {title}"))
        self.mark("gui_completed_task", revision=record["revision"])
        self.capture_screenshot()
        old_pid = first["service_pid"]
        self.close_gui()
        if self.status()["service_pid"] != old_pid:
            raise base.VerificationError("Service changed on GUI close")
        self.mark("service_survives_gui_exit")
        self.cli("stop")
        base.wait_for("service stopped", lambda: not self.alive(old_pid), timeout=8)
        self.start_gui()
        restarted = base.wait_for("service restarted", self.status)
        self.click(self.project.name)
        self.click("Завершённые (1)")
        base.wait_for("completed task visible after restart", lambda: self.named(f"Вернуть в работу: {title}"))
        if self.task_for_title(title) != record:
            raise base.VerificationError("Task data changed on restart")
        registry = self.read_json(self.data / "registry.json")
        if not registry or sum(p["project_id"] == project["id"] for p in registry["projects"]) != 1:
            raise base.VerificationError("Project missing or duplicated in registry")
        if (self.project / "README.txt").read_text() != "Unrelated project file: must remain unchanged.\n":
            raise base.VerificationError("Unrelated project file was modified")
        self.mark("gui_and_service_restart_preserve_completed_task", service_pid=restarted["service_pid"])
        self.result["passed"] = True

    def cleanup(self):
        if self.clipboard_snapshot is not None:
            try:
                self.restore_clipboard()
            except Exception as error:
                self.result["clipboard_restoration_error"] = str(error)
                self.result["passed"] = False
        super().cleanup()
        if self.xdisplay is not None:
            self.xdisplay.close()

    def save_report(self):
        if not self.root_ready and self.report_path.is_relative_to(self.root):
            print("Refused run directory was not modified to write a report", file=sys.stderr)
            return
        super().save_report()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path)
    parser.add_argument("--run-dir", required=True, type=Path)
    parser.add_argument("--report", type=Path)
    parser.add_argument("--screenshot", type=Path)
    parser.add_argument("--picker-open-cancel", action="store_true")
    parser.add_argument("--picker-select", action="store_true", help="Select the project using the native chooser's ordinary accessibility actions")
    parser.add_argument("--input-mode", choices=("xtest", "clipboard"), default="xtest", help="clipboard uses real Ctrl+V and restores all previous MIME bytes in memory")
    parser.add_argument("--disable-dmabuf", action="store_true", help="Set WEBKIT_DISABLE_DMABUF_RENDERER=1 only for this run's child processes")
    parser.add_argument("--inspect", action="store_true", help="Visual inspection only; no task scenario or XTest requirement")
    parser.add_argument("--backend", choices=("auto", "wayland", "x11"), default="x11")
    args = parser.parse_args()
    if not args.app.is_absolute() or not args.run_dir.is_absolute():
        parser.error("--app and --run-dir must be absolute")
    if not str(args.run_dir).isascii():
        parser.error("--run-dir must be ASCII for this XTest harness")
    if not args.inspect and args.backend != "x11":
        parser.error("The keyboard scenario requires --backend x11; other backends support --inspect")
    report = args.report.absolute() if args.report else args.run_dir / "verification-report.json"
    harness = Harness(args.app.resolve(), args.run_dir, report, args.screenshot.absolute() if args.screenshot else None, args.picker_open_cancel, args.picker_select, args.input_mode, args.inspect, args.backend, args.disable_dmabuf)
    try:
        harness.run()
    except Exception as error:
        harness.result["error"] = f"{type(error).__name__}: {error}"
        harness.result["target_accessible_tree"] = harness.inspect_tree()
        if harness.target_window is not None:
            try:
                observed = harness.editor_text()
                if observed is not None:
                    harness.result["input_observation"] = {
                        "length": len(observed),
                        "matches_expected": observed == harness.expected_text,
                        "sha256": hashlib.sha256(observed.encode("utf-8")).hexdigest(),
                        "ascii_characters": sum(ord(char) < 128 for char in observed),
                        "non_ascii_characters": sum(ord(char) >= 128 for char in observed),
                    }
                harness.result["focus_at_failure"] = harness.focus_diagnostics()
            except Exception as inspection_error:
                harness.result["input_inspection_error"] = str(inspection_error)
            if harness.screenshot is not None:
                try:
                    harness.capture_screenshot()
                    harness.result["screenshot"]["state"] = "failure-state"
                except Exception as capture_error:
                    harness.result["failure_screenshot_error"] = str(capture_error)
        print(f"FAIL {error}", file=sys.stderr, flush=True)
    finally:
        harness.cleanup()
        harness.save_report()
    print(f"Report: {report}", flush=True)
    if args.inspect:
        return 0 if harness.result.get("inspection_complete") and not harness.result.get("error") and not harness.result.get("cleanup_errors") else 1
    return 0 if harness.result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
