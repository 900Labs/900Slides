import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("check-pr-privacy.py")


class PrivacyTests(unittest.TestCase):
    def run_check(self, *contents):
        with tempfile.TemporaryDirectory() as directory:
            paths = []
            for index, content in enumerate(contents):
                path = Path(directory) / str(index)
                path.write_bytes(content if isinstance(content, bytes) else content.encode())
                paths.append(str(path))
            return subprocess.run([sys.executable, str(SCRIPT), *paths], capture_output=True, text=True)

    def test_safe_text(self):
        result = self.run_check("Fix 23 tests\nSee https://github.com/org/repo\nEdit crates/core/src/lib.rs")
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")

    def test_suspicious_values_do_not_echo(self):
        cases = {
            "email": "person" + "@" + "example.com",
            "local path": "/" + "Users" + "/someone/project",
            "local address": "192" + ".168.1.2",
            "local host": "service" + ".internal",
            "secret": "ghp_" + "a" * 30,
        }
        for category, value in cases.items():
            with self.subTest(category=category):
                result = self.run_check("safe\n" + value)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stderr, f"input 1, line 2: {category}\n")
                self.assertNotIn(value, result.stderr)

    def test_path_variants(self):
        values = ["~" + "/work", "/" + "home/user/work", "C:" + "\\Users\\user", "file:" + "///tmp/a"]
        for value in values:
            with self.subTest():
                self.assertIn("local path", self.run_check(value).stderr)

    def test_empty_invalid_and_missing(self):
        result = self.run_check(" ", b"\xff")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stderr, "input 1: empty\ninput 2: unreadable\n")
        result = subprocess.run([sys.executable, str(SCRIPT), "missing-file"], capture_output=True, text=True)
        self.assertEqual(result.stderr, "input 1: unreadable\n")
        self.assertEqual(subprocess.run([sys.executable, str(SCRIPT)], capture_output=True).returncode, 2)

    def test_encoded_or_embedded_private_text(self):
        for value in [
            "[link](mailto:example" + "%40example.org)",
            "<!-- example" + "&#64;example.org -->",
            "C:" + "/reports/local",
            "/" + "tmp/example",
            "$" + "HOME/report",
            "%2F" + "Users%2Fexample",
            "http://[" + "::1]:4000",
            "127" + ".0.0.1.",
            "Authorization: Bearer " + "a" * 24,
            '{"password": "' + "test" + '"}',
            "ASIA" + "B" * 16,
        ]:
            with self.subTest():
                result = self.run_check(value)
                self.assertEqual(result.returncode, 1)
                self.assertNotIn(value, result.stderr)
                self.assertEqual(result.stdout, "")

    def test_multiple_inputs(self):
        result = self.run_check("safe", "x\n" + "127" + ".0.0.1")
        self.assertEqual(result.stderr, "input 2, line 2: local address\n")


if __name__ == "__main__":
    unittest.main()
