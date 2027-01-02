import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SOURCE = Path(__file__).resolve().parents[3]
CONFIG = "docs/zensical.toml"


class DocsCommandTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory(prefix="pts-docs-command-")
        self.addCleanup(work.cleanup)
        self.work = Path(work.name)
        self.repo = self.work / "copied docs"
        self.config = self.repo / CONFIG
        self.config.parent.mkdir(parents=True)
        shutil.copy2(SOURCE / CONFIG, self.config)
        shutil.copy2(SOURCE / "docs/docs.sh", self.repo / "docs/docs.sh")
        self.executable = self.repo / ".cache/docs-venv/bin/zensical"
        self.executable.parent.mkdir(parents=True)
        self.executable.write_text(
            "#!/usr/bin/env python3\nimport json, os, sys\n"
            "print(json.dumps([os.getcwd(), sys.argv[1:]]))\n"
        )
        self.executable.chmod(0o700)
        self.sentinel = self.repo / ".cache/unrelated-cache"
        self.sentinel.write_text("unchanged")

    def call(self, *args):
        return subprocess.run([str(self.repo / "docs/docs.sh"), *args], cwd=self.work,
                              capture_output=True, text=True, timeout=5)

    def test_build_and_serve_use_only_dedicated_config_without_clean(self):
        for command, options in [
            ("build", ["--strict"]),
            ("serve", ["--dev-addr", "127.0.0.1:8765"]),
        ]:
            with self.subTest(command=command):
                result = self.call(command)
                self.assertEqual(result.returncode, 0, result.stderr)
                cwd, args = json.loads(result.stdout)
                self.assertEqual(Path(cwd), self.config.parent)
                self.assertEqual(args, [command, "--config-file", "zensical.toml", *options])
                self.assertEqual(self.sentinel.read_text(), "unchanged")

    def test_rejects_forwarded_options_and_does_not_install_missing_tool(self):
        for args in [("build", "--clean"), ("serve", "--dev-addr", "0.0.0.0:8000"), ("install",)]:
            with self.subTest(args=args):
                result = self.call(*args)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")
        self.executable.rename(self.executable.with_name("zensical.saved"))
        result = self.call("build")
        self.assertEqual(result.returncode, 1)
        self.assertIn("specs/DOCUMENTATION.md", result.stderr)
        self.assertFalse(self.executable.exists())
        self.assertEqual(self.sentinel.read_text(), "unchanged")


if __name__ == "__main__":
    unittest.main()
