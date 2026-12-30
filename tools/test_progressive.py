"""Controlled help and scoring probes. No model sessions."""
import copy
import os
from pathlib import Path
import sys
import unittest

from bench.agents.harness.fixtures import TASKS, fixture
from bench.agents.harness.references import JIALAT
from bench.agents.trials import catalog, runner
from first_attempts import summarize

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release" / (
    "jialat.exe" if os.name == "nt" else "jialat")


@unittest.skipUnless(BINARY.is_file(), "requires built CLI")
class DiscoveryTests(unittest.TestCase):
    def test_only_public_grants_can_be_expanded(self):
        with self.assertRaises(ValueError):
            catalog.progressive(BINARY, fixture("D01", True), "jialat")
        for task in TASKS:
            case = fixture(task, False)
            for lang in ("jialat", "python"):
                initial, pages = catalog.progressive(BINARY, case, lang)
                eager = catalog.prompt(BINARY, case, lang)
                self.assertIn(catalog.contract(case), initial)
                self.assertIn(pages["?guide"], eager)
                self.assertIn(pages["?tools"], eager)
                self.assertNotIn(pages["?guide"], initial)
                self.assertNotIn(pages["?tools"], initial)
                self.assertNotIn("private-fixture", initial)
                for query in set(pages) - {"?guide", "?tools"}:
                    self.assertIn(query[1:], initial)
                    self.assertIn(query[1:] + ("<" if query == "?repo.json" else "("), pages[query])
                    self.assertNotIn("private-fixture", pages[query])
                self.assertNotIn("?out.create", pages)
        initial, pages = catalog.progressive(BINARY, fixture("D13", False), "jialat")
        self.assertNotIn("out.writeJson", pages["?repo.read"])
        self.assertIn("Document =", pages["?repo.read"])
        self.assertIn("repo.json", initial)
        _, pages = catalog.progressive(BINARY, fixture("D01", False), "python")
        self.assertNotIn("client.matches", pages["?client.count"])
        self.assertIn("Hit =", pages["?client.matches"])

    def test_prompt_scenarios_charge_each_message(self):
        from bench.agents.trials.measure import measure
        report = measure(BINARY, lambda _: 1)
        for totals in report["results"].values():
            self.assertEqual(totals, dict(eager=15, initial=15, withTools=45, withBoth=75))

    @unittest.skipUnless(sys.platform == "darwin", "paired trials require macOS isolation")
    def test_help_costs_tokens_preserves_attempts_and_cannot_be_deleted(self):
        pair = []
        for lang, key, source in [
            ("jialat","?repo.search",JIALAT["D01"]),
            ("python","?client.count",'def solve(client,inputs): return client.count("TODO","src/**/*.ts")'),
        ]:
            answers = iter([key, key, "bad source", "?guide", "?tools", source])
            row = runner.trial(BINARY,"D01",lang,1,lambda _: next(answers),
                               settings=dict(model="probe",sampling={}),progressive=True)
            self.assertEqual(len(row["retries"]),1)
            self.assertTrue(all(run["correct"] for run in row["retries"][0]["runs"]))
            self.assertEqual(len(row["messages"]),12)
            self.assertEqual(row["messages"][1:4:2],[key,key])
            self.assertEqual(row["messages"][2],row["messages"][4])
            pair.append(row)
        report = summarize(pair,token_count=len)["development"]
        for row in pair:
            self.assertEqual(report[row["language"]]["tokens"],sum(map(len,row["messages"])))
        changed = copy.deepcopy(pair)
        changed[0]["messages"][2] = "shorter"
        with self.assertRaises(ValueError):
            summarize(changed,token_count=len)
        changed = copy.deepcopy(pair)
        del changed[0]["messages"][1:3]
        with self.assertRaises(ValueError):
            summarize(changed,token_count=len)
        changed = copy.deepcopy(pair)
        del changed[0]["discovery"]
        with self.assertRaises(ValueError):
            summarize(changed,token_count=len)
