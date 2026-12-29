"""Checks for the draft catalog, examples and model-facing view experiments."""
import json
from pathlib import Path
import re
import unittest

from api import catalog, lookup
from modules import Module
from fixture import log
from results import cases, render
from views import grouped, preview, tests_view

ROOT = Path(__file__).resolve().parents[1]


class CatalogTests(unittest.TestCase):
    def test_lookup(self):
        search = lookup("ReadDir.search")
        self.assertEqual(list(search["types"]), ["Hit"])
        self.assertEqual(search["methods"]["ReadDir.search"]["inputs"]["regex"]["default"], False)
        self.assertEqual(set(lookup("Project.test")["types"]), {"Tests", "Outcome", "Run", "Failure"})
        with self.assertRaises(KeyError):
            lookup("ReadDir.apply")

    def test_test_selection(self):
        tests = lookup("Project.test")
        targets = tests["methods"]["Project.test"]["inputs"]["targets"]
        self.assertEqual(targets, {"type": "string[]?", "default": None})
        self.assertIn('"skipped"', tests["types"]["Outcome"])
        self.assertIn("run: Run?", tests["types"]["Tests"])

    def test_workflows(self):
        methods, _ = catalog()
        aliases = dict(repo="ReadDir", git="Git", project="Project", writer="WriteDir",
                       code="CodeIndex", file="Document", tool="Tool")
        section = (ROOT / "workflows.md").read_text().split("## First vertical slice")[0]
        rows = [line for line in section.splitlines() if line.startswith("| ")][2:]
        self.assertEqual(len(rows), 18)
        for row in rows:
            calls = re.findall(r"(\w+)\.(\w+)", row.split("|")[-2])
            self.assertTrue(calls)
            for receiver, method in calls:
                self.assertIn(f"{aliases[receiver]}.{method}", methods)

    def test_examples(self):
        extensions = [Module.load(p) for p in (ROOT / "modules").glob("*.json")]
        methods = lookup(None, extensions)["methods"]
        language = (ROOT / "language.md").read_text()
        scripts = list((ROOT / "examples").glob("*.jlt"))
        for path in scripts + list((ROOT / "proposals").glob("*.jlt")):
            source = path.read_text()
            self.assertNotRegex(source, r"\bvar\b")
            if path.stem in ("compute", "report", "input"):
                for block in source.strip().split("\n\n"):
                    self.assertIn(block, language)
            for bindings in re.findall(r"needs (.+?) \{", source):
                for name, kind in re.findall(r"(\w+): (\w+)", bindings):
                    for op in re.findall(rf"\b{name}\.(\w+)\(", source):
                        self.assertIn(f"{kind}.{op}", methods)
        json.loads(language.split("```json\n")[1].split("```")[0])


class ViewTests(unittest.TestCase):
    def test_tables(self):
        for _, rows in cases():
            render(rows)  # checks round trips
        text = grouped([dict(row, column=1) for row in dict(cases())["escaping"]])
        self.assertIn(r"a\tb\nc\rd", text)
        self.assertIn(r"\\N", text)

    def test_group_preserves_locations(self):
        rows = dict(cases())["hits x20"]
        text = grouped(rows)
        self.assertEqual(text.count("parse(text)"), 4)
        locations = re.findall(r"(\d+):(\d+)", text)
        self.assertEqual(locations, [(str(r["line"]), str(r["column"])) for r in rows])

    def test_empty_reordered_and_nested(self):
        self.assertEqual(preview([], "ref"), "[]")
        rows = [{"a": 1, "b": 2}, {"b": 4, "a": 3}]
        self.assertEqual(preview(rows, "ref"), "a\tb\n1\t2\n3\t4")
        for values in [[{"a": 1}, {"b": 2}], [{"a": [1]}, {"a": [2]}],
                       [{"a": "escape\x1b"}, {"a": "ok"}]]:
            self.assertEqual(json.loads(preview(values, "ref")), values)

    def test_preview_budget(self):
        rows = dict(cases())["hits x100"]
        page = preview(rows, "ref", budget=300, search=True)
        header, body = page.split("\n", 1)
        meta = json.loads(header)
        self.assertLessEqual(len(page.encode()), 300)
        self.assertEqual(meta["result"], "ref")
        self.assertEqual(meta["shown"], len(re.findall(r"\d+:\d+", body)))
        self.assertEqual(meta["total"], 100)
        huge = preview([{"text": "猫" * 500}], "ref", budget=100)
        self.assertEqual(json.loads(huge)["shown"], 0)
        with self.assertRaisesRegex(ValueError, "BudgetTooSmall"):
            preview(rows, "ref", budget=2)

    def test_large_fallback(self):
        for raw in ["warning" * 10000, "FAIL " + "!" * 50000 + "\n0 passed, 1 failed",
                    "1" * 5000 + " passed, 0 failed"]:
            summary = tests_view(raw, 1, "run/1", budget=160)
            self.assertLessEqual(len(summary.encode()), 160)
            data = json.loads(summary)
            self.assertEqual(data["status"], "failed")
            self.assertEqual(data["log"], "run/1")
            self.assertTrue(data["truncated"])

    def test_summary(self):
        data = json.loads(tests_view(log, 1, "run/1"))
        self.assertEqual(data["exitCode"], 1)
        self.assertEqual(data["passed"], 200)
        self.assertIn("expected 3, got 4", data["failures"][0])
        success = "PASS file (1 ms)\n1 passed, 0 failed"
        self.assertEqual(json.loads(tests_view(success, 0, "id"))["status"], "passed")

    def test_fallback(self):
        for raw, exit_code, complete in [(log, 0, True), (log, 1, False),
                                         ("warning\n" + log, 1, True),
                                         (log.replace("200 passed", "199 passed"), 1, True),
                                         ("0 passed, 0 failed", 0, True)]:
            header, body = tests_view(raw, exit_code, "id", complete, budget=10000).split("\n", 1)
            self.assertEqual(body, raw)
            self.assertEqual(json.loads(header)["exitCode"], exit_code)
            self.assertNotEqual(json.loads(header)["status"], "passed")


if __name__ == "__main__":
    unittest.main()
