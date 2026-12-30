"""Independent checks for the workflow judge. Run in the benchmark environment."""
import json
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import workflows


class WorkflowJudgeTests(unittest.TestCase):
    def test_refusal_keeps_diagnostics_and_does_not_hide_remaining_work(self):
        diagnostic = b'{"phase":"execute","error":"incomplete search (redactions=2)"}'
        launches = []

        def invoke(command, **kwargs):
            launches.append(command[0])
            if command == ["audit"]:
                return subprocess.CompletedProcess(command, 1, b"", diagnostic)
            return subprocess.CompletedProcess(command, 0, b'{"hits":42}', b"")

        def fixture(work, case, root, audit_scope):
            (work / "out").mkdir()
            return {"hits": 42}, None, {}

        def programs(work, case, args, write):
            row = {"source": {"o200k_base": 4}, "invocation": {"o200k_base": 5}, "ms": []}
            return {"JIALAT": ([case], row)}

        with tempfile.TemporaryDirectory() as folder:
            args = SimpleNamespace(output=Path(folder) / "results.json", rounds=2,
                                   binary="runner", python="py", node="node", root=folder,
                                   audit_scope="checkout")
            with patch.object(workflows, "fixture", fixture), patch.object(workflows, "programs", programs), \
                    patch.object(workflows, "tokens", lambda s: {"o200k_base": len(s)}), \
                    patch.object(workflows, "LANGS", ()), patch.object(subprocess, "run", invoke), \
                    patch("builtins.print"), self.assertRaises(SystemExit) as stopped:
                workflows.run(args)
            self.assertIn("Incomplete comparison", str(stopped.exception))
            report = json.loads(args.output.read_text())
            self.assertFalse(report["complete"])
            self.assertEqual(report["totals"]["JIALAT"], dict(
                solved=4, source=16, calls=25 + 4 * len(b'{"hits":42}') + len(diagnostic),
                total=41 + 4 * len(b'{"hits":42}') + len(diagnostic)))
            refused = report["results"]["audit"]["runs"]["JIALAT"]
            self.assertEqual(launches.count("audit"), 1)
            self.assertEqual(refused["exit"], 1)
            self.assertIsNone(refused["median_ms"])
            self.assertEqual(refused["exchange"]["o200k_base"], 9 + len(diagnostic))
            for case in workflows.CASES[1:]:
                self.assertEqual(len(report["results"][case]["runs"]["JIALAT"]["ms"]), 2)

    def test_only_an_explicit_incomplete_audit_is_a_measured_refusal(self):
        diagnostic = json.dumps({"phase": "execute", "error":
                                 "line 3: incomplete search (sensitiveSkipped=1, redactions=0)"}).encode()
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            (work / "out").mkdir()

            def check(code=1, stdout=b"", stderr=diagnostic, key=("audit", "JIALAT")):
                result = subprocess.CompletedProcess(["runner"], code, stdout, stderr)
                return workflows.check(work, {"hits": 42}, None, result, key)

            self.assertEqual(check(), "refused")
            self.assertEqual(check(0, b'{"hits":42}', b""), "ok")
            for changes in [dict(code=2), dict(stdout=b"partial"), dict(stderr=b"unknown"),
                            dict(key=("audit", "Python")), dict(key=("assets", "JIALAT")),
                            dict(stderr=b'{"phase":"execute","error":"unexpected"}')]:
                with self.assertRaises(ValueError):
                    check(**changes)
            (work / "out" / "partial").touch()
            with self.assertRaises(ValueError):
                check()

    def test_audit_scopes_have_separate_oracles(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder) / "checkout"
            (root / "src").mkdir(parents=True)
            (root / "src" / "check.rs").write_bytes(b"// FIXME\n")
            (root / "src" / "secret.rs").write_bytes(b"// FIXME FIXME\n")
            for scope, hits, over, files in [("checkout", 3, 1, 2), ("fixture", 36, 4, 24)]:
                work = Path(folder) / f"work-{scope}"
                work.mkdir()
                expected, report, inputs = workflows.fixture(work, "audit", root, scope)
                self.assertEqual(expected, {"rules": 8, "hits": hits, "over": over})
                self.assertIsNone(report)
                self.assertEqual(inputs["scope"], scope)
                self.assertEqual(inputs["files"], files)


if __name__ == "__main__":
    unittest.main()
