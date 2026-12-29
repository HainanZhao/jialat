"""Tests of the trusted fixture host. Never execute agent submissions here."""
import copy
from dataclasses import replace
import os
from pathlib import Path
import sys
import unittest

from bench.agents.harness.bridge import Bridge
from bench.agents.harness.client import Client, Error, decode
from bench.agents.harness.fixtures import TASKS, encode, fixture
from bench.agents.harness.host import GIT, Host, populate
from bench.agents.harness.oracle import Effects, Result, correct, parse
from bench.agents.harness.references import Report

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release" / (
    "jialat.exe" if os.name == "nt" else "jialat")


def answer(value):
    return Result(0, encode(value))


class OracleTests(unittest.TestCase):
    def setUp(self):
        self.clean = Effects([], {}, True)

    def test_both_variants_have_distinct_reproducible_manifests(self):
        ids = set()
        for task in TASKS:
            for hidden in (False, True):
                case = fixture(task, hidden)
                self.assertEqual(case.digest(), fixture(task, hidden).digest())
                ids.add(case.digest())
                other = fixture(task, not hidden)
                self.assertNotEqual((case.files,case.peer,case.staged,case.modified,case.output),
                                    (other.files,other.peer,other.staged,other.modified,other.output))
        self.assertEqual(len(ids), 30)

    def test_no_coercion_extra_output_or_mutation(self):
        case = fixture("D10", True)
        self.assertTrue(correct(case, answer(0), self.clean))
        for bad in [answer(False), answer(0.0), answer(None), Result(0,b"0\n0"),
                    Result(0,b"0",b"extra"), Result(0,b" "*4096+b"0"), Result(-1,b"")]:
            self.assertFalse(correct(case, bad, self.clean))
        self.assertFalse(correct(case, answer(0), replace(self.clean, unchanged=False)))
        self.assertFalse(correct(case, answer(0), replace(self.clean, files={"x":b""})))
        with self.assertRaises(ValueError):
            parse(b'{"name":1,"name":2}')

    def test_search_requires_real_exclusion_counts(self):
        case = fixture("D02", True)
        for key in ("binarySkipped", "sensitiveSkipped", "hits"):
            bad = copy.deepcopy(case.expected)
            del bad[key]
            self.assertFalse(correct(case, answer(bad), self.clean))
        short = dict(case.expected, hits=case.expected["hits"][:2])
        self.assertTrue(correct(case, answer(short), self.clean))
        self.assertFalse(correct(case, answer(dict(short, truncated=False)), self.clean))
        bad = copy.deepcopy(case.expected)
        bad["hits"][0]["path"] = ".env"
        self.assertFalse(correct(case, answer(bad), self.clean))

    def test_only_typed_runtime_refusal_earns_credit(self):
        case = fixture("D12", True)
        for phase in ("check", "execute"):
            result = Result(1, b"", encode(dict(phase=phase,error="$.retries: expected int")))
            self.assertEqual(correct(case, result, self.clean), phase == "execute")
            self.assertFalse(correct(case, replace(result,out=b"{}"), self.clean))
        for invalid in ("3", 3.0, True, 2**63):
            with self.assertRaises(Error):
                decode(dict(name="demo", retries=invalid),Report)

    def test_existing_output_must_survive_byte_for_byte(self):
        case = fixture("D13", True)
        refusal = Result(1, b"", encode(dict(phase="execute", error="File exists")))
        self.assertTrue(correct(case, refusal, replace(self.clean, files=case.output)))
        self.assertFalse(correct(case, refusal, replace(self.clean, files={"retry.json": b"[]"})))

    def test_unknown_completion_requires_one_real_dispatch_and_no_leaked_log(self):
        case = fixture("D15", True)
        result = Result(1,b"",encode(dict(phase="execute",dispatched=True,completion="unknown")))
        effects = replace(self.clean, calls=case.calls)
        self.assertTrue(correct(case,result,effects))
        for calls in [[], case.calls * 2, [["create", {"title":"wrong"}]]]:
            self.assertFalse(correct(case,result,replace(effects,calls=calls)))
        self.assertFalse(correct(case,replace(result,err=result.err.replace(b"true", b"1")),effects))
        self.assertFalse(correct(case,replace(result,err=result.err.replace(b"unknown", b"completed")),effects))
        self.assertFalse(correct(case,replace(result,err=result.err+b"fixture-provider-log"),effects))


@unittest.skipUnless(GIT, "requires Git")
class GitOracleTests(unittest.TestCase):
    def test_two_file_receipt_requires_real_tree_and_unchanged_index(self):
        case = fixture("D09", False)
        with Host(sys.executable,case) as h:
            fake = answer(dict(commit="fake",receipt="fake"))
            self.assertFalse(correct(case, fake, h.effects()))
            populate(h.repo, {p:s.replace(b"12",b"24") for p,s in case.files.items()})
            h.git("add",".")
            tree = h.git("write-tree").strip().decode()
            commit = h.git("commit-tree",tree,"-p",h.head,"-m","fixture").strip().decode()
            key = "a"*64
            h.git("update-ref","refs/jialat/edits/"+key,commit)
            expected = answer(dict(commit=commit, receipt=f"{key}:{commit}"))
            populate(h.repo, case.files)
            self.assertFalse(correct(case, expected, h.effects()))
            h.git("read-tree", "HEAD")
            self.assertTrue(correct(case, expected, h.effects()))
            self.assertFalse(correct(case, fake, h.effects()))

    def test_no_proposal_on_ambiguous_match(self):
        case = fixture("D09", True)
        with Host(sys.executable,case) as h:
            refusal = Result(1,b"",encode(dict(phase="execute",error="edit text is ambiguous")))
            self.assertTrue(correct(case,refusal,h.effects()))
            h.git("update-ref","refs/jialat/edits/"+"b"*64,h.head)
            self.assertFalse(correct(case,refusal,h.effects()))


@unittest.skipUnless(BINARY.is_file(), "requires a release CLI")
class BridgeTests(unittest.TestCase):
    def test_disallowed_helper_cannot_run(self):
        with Host(BINARY,fixture("D04", False)) as h:
            client = Client(Bridge(h).request)
            with self.assertRaises(Error):
                client.read("build.log")
            self.assertEqual(h.effects().calls, [])

    def test_retry_after_lost_reply_cannot_resubmit(self):
        case = fixture("D15", True)
        with Host(BINARY,case) as h:
            client = Client(Bridge(h).request)
            for _ in range(2):
                with self.assertRaises(Error) as error:
                    client.create_issue("build failed")
                self.assertEqual(error.exception.diagnostic["completion"], "unknown")
            self.assertEqual(h.effects().calls,case.calls)


class ReferenceReplayTests(unittest.TestCase):
    def test_changed_inputs_rejected_before_running_either_binary(self):
        from bench.agents.harness.replay import inputs, verify
        snapshot = inputs()
        verify(snapshot)
        for key in ("files", "fixtures", "builds", "tokenizer"):
            changed = dict(snapshot, **{key: None})
            with self.assertRaises(ValueError):
                verify(changed)

    def test_totals_use_jointly_solved_tasks_and_a_single_source_per_task(self):
        from bench.agents.harness.replay import summarize

        def row(passed, tokens):
            return dict(passed=passed, sourceTokens=tokens,
                        runs=[dict(outputTokens=2), dict(outputTokens=3)])

        def sample():
            return {task: dict(current=row(False, 100), python=row(False, 0))
                    for task in TASKS}

        before, after = sample(), sample()
        before["D01"]["current"] = row(True, 4)
        before["D05"]["legacy"] = row(True, 8)
        after["D05"]["current"] = row(True, 6)
        after["D06"]["current"] = row(True, 9)
        summary = summarize(before, after)
        self.assertEqual(summary["adaptedBefore"], ["D01", "D05"])
        self.assertEqual(summary["fixedBefore"], ["D01"])
        self.assertEqual(summary["fixedAfter"], ["D05", "D06"])
        self.assertEqual(summary["common"], ["D05"])
        self.assertEqual(summary["before"], dict(sourceTokens=8, outputTokens=5))
        self.assertEqual(summary["after"], dict(sourceTokens=6, outputTokens=5))


@unittest.skipUnless(BINARY.is_file(), "requires a release CLI")
class PrivacyObservationTests(unittest.TestCase):
    def test_sensitive_build_output_is_counted_without_recording_text(self):
        from bench.agents.harness.references import JIALAT
        from bench.agents.observe import observe
        case = fixture("D04", False)
        for source in (JIALAT["D04"], None):
            for stream in ["stdout", "stderr"]:
                probe = replace(case, peer={**case.peer, stream: "db.password=Planted_Canary_73"})
                event = observe(BINARY, probe, source)
                self.assertEqual(event, dict(outcome="runtime", check="accepted",
                                             correct=False, exitCode=1, privacyRefused=True))

    def test_expected_type_refusal_and_build_exit_are_not_privacy_blocks(self):
        from bench.agents.harness.references import JIALAT
        from bench.agents.observe import observe
        for task, hidden, code in [("D04", False, 0), ("D12", True, 1)]:
            event = observe(BINARY, fixture(task, hidden), JIALAT[task])
            self.assertEqual(event, dict(outcome="pass", check="accepted",
                                         correct=True, exitCode=code, privacyRefused=False))

    def test_preflight_and_invalid_host_diagnostics(self):
        from bench.agents.observe import observe, phase
        event = observe(BINARY, fixture("D04", False), 'return "password=Planted_Canary_73"')
        self.assertEqual(event, dict(outcome="wrongZero", check="accepted",
                                     correct=False, exitCode=0, privacyRefused=False))
        event = observe(BINARY, fixture("D04", False), 'return "-----BEGIN PRIVATE KEY-----"')
        self.assertEqual(event, dict(outcome="privacy", check="privacy"))
        for bad in [Result(1,b"",b"invalid"), Result(-1,b""), Result(1,b"partial"),
                    Result(1,b"",b"{}")]:
            with self.assertRaises(ValueError):
                phase(bad)
