import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SOURCE = Path(__file__).resolve().parents[3]


class DocsCommandTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory(prefix="pts-docs-command-")
        self.addCleanup(work.cleanup)
        self.work = Path(work.name)
        self.repo = self.work / "copied docs"
        self.site = self.repo / "site"
        docs = self.repo / "docs"
        docs.mkdir(parents=True)
        shutil.copy2(SOURCE / "docs/docs.sh", docs / "docs.sh")
        self.vite = self.site / "node_modules/.bin/vite"
        self.vite.parent.mkdir(parents=True)
        self.vite.touch()
        self.vite.chmod(0o700)
        fake_bin = self.work / "bin"
        fake_bin.mkdir()
        npm = fake_bin / "npm"
        npm.write_text(
            "#!/usr/bin/env python3\nimport json, os, sys\n"
            "print(json.dumps([os.getcwd(), sys.argv[1:]]))\n"
        )
        npm.chmod(0o700)
        self.env = {**os.environ, "PATH": f"{fake_bin}{os.pathsep}{os.environ['PATH']}"}
        self.sentinel = self.repo / "unrelated-cache"
        self.sentinel.write_text("unchanged")

    def call(self, *args):
        return subprocess.run([str(self.repo / "docs/docs.sh"), *args], cwd=self.work,
                              capture_output=True, text=True, timeout=5, env=self.env)

    def test_build_and_serve_use_site_scripts(self):
        for command, args in [
            ("build", ["run", "build"]),
            ("serve", ["run", "dev", "--", "--host", "127.0.0.1", "--port", "8765", "--strictPort"]),
        ]:
            with self.subTest(command=command):
                result = self.call(command)
                self.assertEqual(result.returncode, 0, result.stderr)
                cwd, actual_args = json.loads(result.stdout)
                self.assertEqual(Path(cwd), self.site)
                self.assertEqual(actual_args, args)
                self.assertEqual(self.sentinel.read_text(), "unchanged")

    def test_rejects_forwarded_options_and_does_not_install_missing_tool(self):
        for args in [("build", "--clean"), ("serve", "--host", "0.0.0.0"), ("install",)]:
            with self.subTest(args=args):
                result = self.call(*args)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")
        self.vite.unlink()
        result = self.call("build")
        self.assertEqual(result.returncode, 1)
        self.assertIn("specs/DOCUMENTATION.md", result.stderr)
        self.assertFalse(self.vite.exists())
        self.assertEqual(self.sentinel.read_text(), "unchanged")


if __name__ == "__main__":
    unittest.main()
