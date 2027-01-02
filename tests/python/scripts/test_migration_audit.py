"""Migration audit fixtures use only a temporary directory, never user data."""
import json
from contextlib import closing
from pathlib import Path
import sqlite3
import tempfile
import unittest

import migration_audit as audit


class MigrationAuditTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir="/tmp", prefix="pts-audit-test-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.data = self.root / "data"
        self.data.mkdir()
        self.folder = self.root / "personal"
        (self.folder / ".tasks/tasks").mkdir(parents=True)
        self.project = {"schema_version": 1, "id": "p", "name": "Private fixture", "description": "",
                        "created_at": "date", "updated_at": "date", "archived_at": None, "revision": 1}
        self.task = {"schema_version": 1, "id": "t", "project_id": "p", "title": "Fixture text"}
        self.entries = [{"project_id": "p", "canonical_path": str(self.folder), "connected_at": "date",
                         "last_known_name": "Private fixture"},
                        {"project_id": "missing", "canonical_path": str(self.root / "missing"),
                         "connected_at": "date", "last_known_name": "Missing fixture"}]
        self.write(self.data / "registry.json", {"schema_version": 1, "revision": 1,
                   "personal_project_id": "p", "projects": self.entries})
        self.write(self.folder / ".tasks/project.json", self.project)
        self.write(self.folder / ".tasks/tasks/t.json", self.task)
        self.write(self.folder / ".tasks/task-order.json", {"schema_version": 1, "project_id": "p", "task_ids": ["t"]})
        self.snapshot = self.root / "snapshot.json"
        audit.before(self.data, self.snapshot)
        self.db = self.data / "tracker.sqlite3"
        with closing(sqlite3.connect(self.db)) as conn, conn:
            conn.executescript("CREATE TABLE metadata(key,value); CREATE TABLE projects(id,json,path,connected_at);"
                               "CREATE TABLE tasks(project_id,id,json); CREATE TABLE orders(project_id,ids);"
                               "CREATE TABLE pending_imports(project_id);")
            conn.executemany("INSERT INTO metadata VALUES(?,?)", [("database_id", "db"), ("personal_project_id", "p")])
            conn.execute("INSERT INTO projects VALUES(?,?,?,?)", ("p", json.dumps(self.project), "", "date"))
            missing = {**self.project, "id": "missing", "name": "Missing fixture"}
            conn.execute("INSERT INTO projects VALUES(?,?,?,?)", ("missing", json.dumps(missing), self.entries[1]["canonical_path"], "date"))
            conn.execute("INSERT INTO pending_imports VALUES('missing')")
            conn.execute("INSERT INTO tasks VALUES(?,?,?)", ("p", "t", json.dumps(audit.normalized_task(self.task))))
            conn.execute("INSERT INTO orders VALUES('p','[\"t\"]')")
        self.write(self.data / "active-database.json", {"schema_version": 1, "database_id": "db", "path": str(self.db)})

    @staticmethod
    def write(path, value):
        path.write_text(json.dumps(value))

    def test_preserves_fields_order_missing_project_and_private_snapshot(self):
        before = self.db.read_bytes()
        self.assertEqual(self.snapshot.stat().st_mode & 0o777, 0o600)
        self.assertEqual(audit.verify(self.data, self.snapshot),
                         {"projects": 2, "tasks": 1, "pending_projects": 1, "original_files": 4})
        self.assertEqual(before, self.db.read_bytes())
        self.assertFalse(Path(str(self.db) + "-journal").exists())

    def test_detects_changed_original_even_if_normalized_fields_equal(self):
        with (self.folder / ".tasks/tasks/t.json").open("a") as handle:
            handle.write("\n")
        with self.assertRaisesRegex(ValueError, "Original file changed"):
            audit.verify(self.data, self.snapshot)

    def test_detects_lost_task_and_refuses_snapshot_overwrite(self):
        with closing(sqlite3.connect(self.db)) as conn, conn:
            conn.execute("DELETE FROM tasks")
        with self.assertRaisesRegex(ValueError, "Task IDs or fields changed"):
            audit.verify(self.data, self.snapshot)
        (self.data / "active-database.json").unlink()
        with self.assertRaises(FileExistsError):
            audit.before(self.data, self.snapshot)


if __name__ == "__main__":
    unittest.main()
