from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from bench.competition import run


class ComparisonTest(unittest.TestCase):
    def test_one_answer_only_with_optional_line_ending(self):
        with patch.object(run, "tokens", side_effect=len), patch.object(run.subprocess, "run") as call:
            for out, code, ok in [(b"42", 0, True), (b"42\n", 0, True), (b"42\r\n", 0, True),
                                  (b"42", 1, False), (b" 42", 0, False),
                                  (b"42\n\n", 0, False), (b"42  ", 0, False)]:
                call.return_value = SimpleNamespace(stdout=out, stderr=b"banner", returncode=code)
                result = run.measure(["test"], Path.cwd(), 42)
                self.assertEqual(result["correct"], ok, (out, code))
                self.assertEqual(result["stderr"], 6)

    def test_measurement_inputs_are_path_independent_and_detect_drift(self):
        with TemporaryDirectory() as folder:
            base = Path(folder)
            left, right = base / "left", base / "right"
            left.mkdir()
            right.mkdir()
            run.fixture(left, 2048)
            run.fixture(right, 2048)
            initial = run.fixture_digest(left)
            self.assertEqual(run.fixture_digest(right), initial)
            (right / "report-0.txt").write_bytes(b"changed")
            self.assertNotEqual(run.fixture_digest(right), initial)
            (left / "extra").touch()
            self.assertNotEqual(run.fixture_digest(left), initial)
            (left / "dir").mkdir()
            with self.assertRaises(ValueError):
                run.fixture_digest(left)

    def test_changed_program_or_runtime_invalidates_comparison(self):
        with TemporaryDirectory() as folder:
            base = Path(folder)
            binary = base / "runner"
            binary.write_bytes(b"first")
            engines = {"husk": str(binary), "monty": None}
            initial = run.inputs(engines, base)
            binary.write_bytes(b"second")
            changed = run.inputs(engines, base)
            self.assertNotEqual(initial, changed)
            (base / "errors.husk").write_bytes(b"test")
            self.assertNotEqual(changed, run.inputs(engines, base))
            self.assertNotIn(str(base), str(initial))
