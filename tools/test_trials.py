"""Controlled probes only. No model sessions or submitted files."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

from bench.agents.harness.fixtures import fixture
from bench.agents.harness.host import Host
from bench.agents.harness.oracle import correct
from bench.agents.trials import sandbox

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release" / "jialat"
LOCAL = sys.platform == "darwin" and BINARY.is_file()


class PlatformTests(unittest.TestCase):
    def test_paired_guides_are_equal_and_within_protocol_limit(self):
        guides = ROOT / "bench" / "agents" / "trials" / "guides"
        sizes = [len((guides / f"{name}.md").read_text(encoding="utf8").split())
                 for name in ("jialat", "python")]
        self.assertEqual(*sizes)
        self.assertTrue(0 < sizes[0] <= 500)

    def test_reject_invalid_guides_before_requesting_a_submission(self):
        from bench.agents.trials import catalog
        with tempfile.TemporaryDirectory() as folder:
            for left, right in [(0, 0), (498, 499), (501, 501)]:
                with self.subTest(left=left, right=right):
                    for language, size in (("jialat", left), ("python", right)):
                        Path(folder, language + ".md").write_text("word " * size, encoding="utf8")
                    with patch.object(catalog, "GUIDES", Path(folder)), self.assertRaisesRegex(
                            ValueError, "guides"):
                        catalog.prompt(None, fixture("D01", False), "python")

    def test_malformed_schema_frames_fail_as_protocol_errors(self):
        from bench.agents.trials.helpers import check_json
        for spec in [["enum", 1], ["row", {}, None], ["row", {}, [[]]]]:
            with self.subTest(spec=spec), self.assertRaises(ValueError):
                check_json({}, spec)

    def test_trial_call_budget_matches_cli_and_preserves_one_shot_tasks(self):
        import inspect
        from bench.agents.trials.runner import TimedHost
        self.assertEqual(inspect.signature(sandbox.execute).parameters["limit"].default, 10_000)
        for task, maximum in [("D01", 10_000), ("D04", 1), ("D14", 1), ("D15", 1)]:
            host = TimedHost.__new__(TimedHost)
            host.case = fixture(task, False)
            host.start()
            self.assertEqual(host.limit, maximum)

    def test_no_unisolated_fallback(self):
        with patch.object(sys, "platform", "unsupported"):
            with self.assertRaises(sandbox.Unavailable):
                sandbox.execute(None, "raise AssertionError")


@unittest.skipUnless(LOCAL, "requires local macOS sandbox and built JIALAT")
class WorkerTests(unittest.TestCase):
    def run_code(self, body, **kwargs):
        with Host(BINARY, fixture("D01", False)) as host:
            return sandbox.execute(host, "def solve(client, args):\n    " +
                                   body.replace("\n", "\n    "), **kwargs)

    def test_helper_access_and_environment(self):
        with patch.dict(os.environ, {"TRIAL_SENTINEL": "must stay outside"}):
            result = self.run_code('import os\nreturn [client.count("TODO","src/**/*.ts"),'
                                   'os.getenv("TRIAL_SENTINEL")]')
        self.assertEqual(json.loads(result.out), [22, None])
        self.assertEqual(json.loads(self.run_code('return client.read("a")').err)["phase"],
                         "authorize")

    def test_operating_system_denies_access(self):
        with tempfile.TemporaryDirectory() as td:
            marker = Path(td) / "outside"
            marker.write_text("private")
            for body in [
                f"return open({str(marker)!r}).read()",
                f"return open({str(marker)!r},'w').write('modified')",
                "import socket\nsocket.socket().bind(('127.0.0.1', 0))",
                "import subprocess\nreturn subprocess.call(['/usr/bin/true'])",
                "import os\nreturn os.listdir('/')",
            ]:
                with self.subTest(body=body):
                    result = self.run_code(body)
                    self.assertEqual(result.code, 1)
                    self.assertIn(b"PermissionError", result.err)
                    self.assertEqual(result.out, b"")
            self.assertEqual(marker.read_text(), "private")

    def test_protocol_output_and_call_limits(self):
        for body, options in [
            ('import os\nos.write(3,b"unframed output\\n")\nreturn 2', {}),
            ('return "a"*5000', {}),
            ('return "a"*50000', {}),
            ('client.count("a")\nreturn client.count("b")', {"limit": 1}),
            ('raise ValueError("sensitive sample")', {}),
        ]:
            with self.subTest(body=body):
                result = self.run_code(body, **options)
                self.assertNotEqual(result.code, 0)
                self.assertFalse(result.out)
                self.assertNotIn(b"sensitive sample", result.err)

    def test_deadline_and_sampled_memory(self):
        result = self.run_code("while True: pass", seconds=1)
        self.assertEqual(result.code, -1)
        self.assertIn(b"deadline", result.err)
        result = self.run_code('x = bytearray(64*1024*1024)\nwhile True: pass',
                               memory_mib=48, seconds=8)
        self.assertEqual(result.code, -1)
        self.assertIn(b"memory limit", result.err)

    def test_live_worker_without_observations_is_unavailable(self):
        with patch.object(sandbox.ctypes, "CDLL") as lib:
            lib.return_value.proc_pidinfo.return_value = 0
            with self.assertRaisesRegex(sandbox.Unavailable, "memory observation failed"):
                self.run_code("while True: pass", seconds=8)

    def test_observation_failure_before_ready_preserves_the_monitor_reason(self):
        def stop_worker(proc, stop, reason, *args):
            reason.append("memory observation failed")
            proc.kill()

        with patch.object(sandbox, "monitor", stop_worker), \
                patch.object(sandbox, "exchange", side_effect=sandbox.Unavailable(
                    "worker failed before isolation")), \
                self.assertRaisesRegex(sandbox.Unavailable, "memory observation failed"):
            self.run_code("return 1")

    def test_typed_input_and_lost_dispatch(self):
        sources = {
            "D12": "from typing import TypedDict\nclass Row(TypedDict):\n    name:str\n"
                   "    retries:int\ndef solve(client,args): return client.json('report.json',Row)",
            "D15": "def solve(client,args): return client.create_issue('build failed')['id']"
        }
        for task, source in sources.items():
            for hidden in (False, True):
                case = fixture(task, hidden)
                with Host(BINARY, case) as host:
                    result = sandbox.execute(host, source)
                    self.assertTrue(correct(case, result, host.effects()), (task, hidden, result.code))


@unittest.skipUnless(LOCAL, "paired trials require macOS and a release CLI")
class TrialTests(unittest.TestCase):
    settings = {"model": "test", "sampling": {"temperature": 0}}

    def trial(self, task, lang, programs):
        from bench.agents.trials.runner import trial
        seen = []
        source = iter(programs)

        def submit(message):
            seen.append(message)
            return next(source)

        record = trial(BINARY, task, lang, 1, submit, settings=self.settings)
        return record, seen

    def test_three_attempts_transcript_and_scoring(self):
        from first_attempts import summarize
        from bench.agents.harness.references import JIALAT
        rows = []
        for lang, sources in [
            ("python", ["def solve(", "def solve(client,args): return 22",
                        'def solve(client,args): return client.count("TODO","src/**/*.ts")']),
            ("jialat", ["return (", "return 22", JIALAT["D01"]]),
        ]:
            row, seen = self.trial("D01", lang, sources)
            self.assertEqual(row["check"], "syntax")
            self.assertEqual(row["messages"][::2], seen)
            self.assertEqual(row["messages"][1::2], sources)
            self.assertIn("Hidden fixture failed.", seen[2])
            self.assertNotIn("27", seen[2])
            self.assertNotIn("D02", seen[0])
            self.assertEqual(len(row["retries"]), 2)
            rows.append(row)
        report = summarize(rows, token_count=len)["development"]
        for row in rows:
            stats = report[row["language"]]
            self.assertEqual(stats["attemptsToSuccess"]["3"], 1)
            self.assertEqual(stats["wrongZeroAttempts"], 1)
            self.assertEqual(stats["tokens"], sum(map(len, row["messages"])))

    def test_limit_and_hidden_diagnostic(self):
        script = '''def solve(client,args):
    if args["after"] > 1:
        raise KeyError("private message")
    return None'''
        row, seen = self.trial("D11", "python", [script]*3)
        self.assertEqual(len(seen), 3)
        self.assertEqual(len(row["retries"]), 2)
        for msg in seen[1:]:
            self.assertIn("Hidden fixture failed.", msg)
            self.assertNotIn("KeyError", msg)
            self.assertNotIn("private message", msg)

    def test_fixtures_reset_after_write_and_lost_dispatch_has_one_call(self):
        from bench.agents.harness.references import JIALAT
        good = JIALAT["D13"]
        row, _ = self.trial("D13", "jialat", [good.replace("return names.count()", "return 0"), good])
        self.assertTrue(all(r["correct"] for r in row["retries"][0]["runs"]))
        row, seen = self.trial("D15", "python",
                               ["def solve(client,args): return client.create_issue('build failed')['id']"])
        self.assertEqual(len(seen), 1)
        self.assertEqual([(r["calls"],r["exitCode"]) for r in row["runs"]], [(1,0),(1,1)])
        self.assertTrue(all(r["correct"] for r in row["runs"]))

    def test_sensitive_transcripts_remain_unscorable(self):
        from bench.agents.harness.references import JIALAT
        row, _ = self.trial("D01", "jialat", ['return "db.password=Planted_Canary_73"', JIALAT["D01"]])
        self.assertEqual(row["check"], "privacy")
        self.assertTrue(row["transcriptWithheld"])
        self.assertNotIn("messages", row)
        self.assertNotIn("Planted_Canary_73", json.dumps(row))

    def test_unavailable_hidden_run_never_scores_or_requests_a_retry(self):
        from unittest.mock import Mock
        from bench.agents.harness.oracle import Result
        from bench.agents.trials import runner

        for language, owner, method in [("python", sandbox, "execute"),
                                         ("jialat", runner.TimedHost, "invoke")]:
            submit = Mock(return_value="return 22")
            steps = [Result(0, b""), Result(0, b"22\n"), sandbox.Unavailable("host unavailable")]
            with self.subTest(language=language), patch.object(owner, method, side_effect=steps) as run:
                with self.assertRaisesRegex(sandbox.Unavailable, "host unavailable"):
                    runner.trial(BINARY, "D01", language, 1, submit, settings=self.settings)
                submit.assert_called_once()
                self.assertEqual(run.call_count, 3)

    def test_one_approved_proposal_can_change_two_files_in_both_languages(self):
        from bench.agents.trials.runner import evaluate
        edit = '"LIMIT = 12", "LIMIT = 24"'
        python = f"""def solve(c, args):
    other = dict(path="src/a.ts", old="LIMIT = 12", replacement="LIMIT = 24")
    return c.propose("src/b.ts", {edit}, also=[other])"""
        script = f"""let other = FileEdit {{ path: "src/a.ts", old: "LIMIT = 12", replacement: "LIMIT = 24" }}
return git.propose("src/b.ts", {edit}, also: [other])"""
        for language, source, expected in [
                ("python", python, True), ("jialat", script, True),
                # The approval covers both edits together, never a part of them.
                ("jialat", f'return git.propose("src/a.ts", {edit})', False)]:
            with self.subTest(language=language, source=source):
                attempt, feedback, _ = evaluate(BINARY, "D09", language, source)
                self.assertEqual([r["correct"] for r in attempt["runs"]], [expected, expected], feedback)

    def test_any_deliberate_type_refusal_counts_in_both_languages(self):
        from bench.agents.trials.runner import evaluate
        python = """def solve(c, args):
    r = c.json("report.json", dict)
    if type(r["retries"]) is not int:
        raise ValueError("bad")
    return r"""
        script = """type R = { name: string, retries: Json }
let r = repo.json<R>("report.json")
let n = json.decode<int>(json.stringify(r.retries)) catch e => -1
if n < 0 { throw DecodeError("bad") }
return { name: r.name, retries: n }"""
        coerced = """def solve(c, args):
    r = c.json("report.json", dict)
    return dict(r, retries=int(r["retries"]))"""
        # Neither program checks the type. Each one only fails on the string.
        crash = """def solve(c, args):
    r = c.json("report.json", dict)
    r["retries"] + 1
    return r"""
        library = crash.replace('r["retries"] + 1', "import math; math.sqrt(r['retries'])")
        bounds = script.replace('throw DecodeError("bad")', "let xs: int[] = []\nlet x = xs[3]")
        comment = bounds.replace("xs[3]", "xs[3] // throw a type error\n")
        message = script.replace('throw DecodeError("bad")', 'throw DecodeError(["bad"][3])')
        words = 'function retries(n:int):int { return 1 / n }\n' + script.replace(
            'throw DecodeError("bad")', 'let bad = retries(0)')
        bare = python.replace('raise ValueError("bad")', "raise")
        invalid = python.replace('raise ValueError("bad")', 'raise "bad"')
        cause = python.replace('raise ValueError("bad")', 'raise ValueError("bad") from 7')
        explicit = python.replace('raise ValueError("bad")', 'raise TypeError("bad")')
        assertion = python.replace('raise ValueError("bad")', 'assert False')
        typed = 'type R = { name: string, retries: int }\nreturn repo.json<R>("report.json")'
        typed_python = '''from typing import TypedDict
class Report(TypedDict):
    name: str
    retries: int
def solve(c, args): return c.json("report.json", Report)'''
        for language, source, expected in [
                ("python", python, True), ("jialat", script, True), ("python", coerced, False),
                ("python", bare, False), ("python", invalid, False), ("python", cause, False),
                ("python", explicit, True), ("python", assertion, True), ("python", typed_python, True),
                ("jialat", comment, False), ("jialat", message, False), ("jialat", words, False),
                ("jialat", typed, True),
                ("python", crash, False), ("python", library, False), ("jialat", bounds, False)]:
            with self.subTest(language=language, source=source):
                attempt, _, _ = evaluate(BINARY, "D12", language, source)
                self.assertEqual([r["correct"] for r in attempt["runs"]], [True, expected], source)

    def test_wire_protocol_pins_binary_and_never_replaces_record(self):
        from bench.agents.harness.fixtures import encode
        from bench.agents.harness.replay import digest, inputs
        import subprocess

        with tempfile.TemporaryDirectory() as td:
            replay = Path(td)/"replay.json"
            record = Path(td)/"result.jsonl"
            replay.write_bytes(encode(dict(kind="reviewed-reference-replay",
                                           binaries={"after": digest(BINARY.read_bytes())},
                                           lock=digest(encode(inputs())))))
            cmd = [sys.executable, "-B", "-m", "bench.agents.trials", BINARY,
                   "--build", "after", "--language", "python", "--task", "D01",
                   "--trial", "1", "--model", "test", "--sampling", '{"temperature":0}',
                   "--record", record, "--replay", replay]
            source = 'def solve(client,args): return client.count("TODO","src/**/*.ts")'
            request = encode(dict(source=source)) + b"\n"
            p = subprocess.run(cmd, cwd=ROOT, input=request, capture_output=True, timeout=40)
            self.assertEqual(p.returncode, 0, p.stderr)
            raw = record.read_bytes()
            self.assertEqual(record.stat().st_mode & 0o777, 0o600)
            self.assertEqual(json.loads(raw)["messages"], [json.loads(p.stdout)["message"], source])
            p = subprocess.run(cmd, cwd=ROOT, input=request, capture_output=True, timeout=10)
            self.assertNotEqual(p.returncode, 0)
            self.assertFalse(p.stdout)
            self.assertEqual(record.read_bytes(), raw)
            record.unlink()
            replay.write_bytes(encode(dict(kind="reviewed-reference-replay",
                                           binaries={"after": "wrong"}, lock=digest(encode(inputs())))))
            p = subprocess.run(cmd, cwd=ROOT, input=request, capture_output=True, timeout=10)
            self.assertNotEqual(p.returncode, 0)
            self.assertFalse(record.exists())
            self.assertFalse(p.stdout)


@unittest.skipUnless(BINARY.is_file(), "requires built JIALAT")
class TrialPromptTests(unittest.TestCase):
    def test_search_catalog_distinguishes_full_matches_and_preview(self):
        from bench.agents.trials.catalog import prompt
        case = fixture("D02", False)
        jialat = prompt(BINARY, case, "jialat")
        self.assertIn(" -> Search", jialat)
        self.assertIn("Search = ", jialat)
        self.assertNotIn("Hit[] = ", jialat)
        python = prompt(BINARY, case, "python")
        self.assertIn("client.matches(query:", python)
        self.assertIn("client.search(query:", python)
        for text in (jialat, python):
            self.assertIn("Hit = ", text)
            self.assertIn("regex: bool", text)

    def test_hidden_arguments_cannot_supply_the_prompt(self):
        from bench.agents.trials.catalog import contract
        with self.assertRaises(ValueError):
            contract(fixture("D11", True))

    def test_shared_contract_excludes_fixture_instructions(self):
        from bench.agents.trials.runner import prompt
        from bench.agents.harness.fixtures import TASKS
        for task in TASKS:
            case = fixture(task, False)
            prompts = [prompt(BINARY, case, lang) for lang in ("jialat", "python")]
            contracts = []
            for text in prompts:
                self.assertNotIn("one fixture", text.lower())
                self.assertNotIn("both fixtures", text.lower())
                self.assertNotIn("string \"3\"", text)
                self.assertNotIn("include a hit after", text.lower())
                self.assertNotIn("the other has", text.lower())
                self.assertNotIn("private-fixture", text)
                self.assertNotIn("| D", text)
                contracts.append(next(s for s in text.splitlines() if s.startswith(task+" ")))
            self.assertEqual(*contracts)

    def test_fields_are_visible_only_for_granted_operations(self):
        from bench.agents.trials import runner
        for lang in ("jialat","python"):
            def prompt(*args):
                # The guide explains every method. Only the catalog depends on the grants.
                return runner.prompt(*args).split("Available methods and result types.")[1]
            log = prompt(BINARY, fixture("D11",False), lang)
            for name in ("after", "line", "text", "more", "next", "pending"):
                self.assertIn(name, log)
            self.assertNotIn("stdout", log)
            self.assertNotIn("failures:", log)
            issues = prompt(BINARY, fixture("D14",False), lang)
            self.assertIn("open:", issues)
            self.assertIn("title:", issues)
            self.assertNotIn("issues.create", issues)
            build = prompt(BINARY, fixture("D04",False), lang)
            self.assertIn("timedOut:", build)


@unittest.skipUnless(LOCAL, "requires macOS and a release CLI")
class HelperParityTests(unittest.TestCase):
    def test_options_reach_git_and_project_without_relaunch(self):
        case = fixture("D08", False)
        case.modified["src/new.test.ts"] = b"new"
        source = '''def solve(c,args):
    extra = set(c.changed(untracked=True)) - set(c.changed())
    return [sorted(extra), c.test(sorted(extra), timeout_ms=10000)["status"]]'''
        self.assertEqual(self.answer(case, source, calls=[["test", "src/new.test.ts"]]),
                         [["src/new.test.ts"], "passed"])
        denied = self.execute(case, 'def solve(c,args): return c.test()', calls=[])
        self.assertIn(b"restricted test grant requires targets", denied.err)

    def test_partial_search_never_becomes_a_list(self):
        source = '''def solve(c,args):
    return c.matches("FIXME")'''
        result = self.execute(fixture("D02", False), source)
        self.assertEqual(result.code, 1)
        self.assertIn(b"incomplete search", result.err)
        self.assertFalse(result.out)

    def test_oversized_request_never_writes(self):
        case = fixture("D13", False)
        result = self.execute(case, 'def solve(c,args): return c.write_json("big.json", "x"*524288)')
        self.assertEqual(result.code, 1)
        self.assertIn(b"invalid worker response", result.err)

    def execute(self, case, source, *, calls=None):
        from bench.agents.trials.runner import TimedHost
        with TimedHost(BINARY, case) as host:
            host.start()
            result = sandbox.execute(host, source, limit=host.limit)
            effects = host.effects()
            self.assertTrue(effects.unchanged)
            self.assertEqual(effects.files, case.output)
            if calls is not None:
                self.assertEqual(effects.calls, calls)
            return result

    def answer(self, case, source, **kwargs):
        result = self.execute(case, source, **kwargs)
        self.assertEqual(result.code, 0, result.err[:120])
        return json.loads(result.out)

    def test_full_read_and_json_but_answer_still_limited(self):
        case = fixture("D12", False)
        raw = json.dumps({"name": "a"*10000, "retries": 3}).encode()
        case.files["report.json"] = raw
        src = '''from typing import TypedDict
class Row(TypedDict):
    name: str
    retries: int
def solve(c,args):
    return [len(c.read("report.json")), len(c.json("report.json",Row)["name"])]
'''
        self.assertEqual(self.answer(case, src), [len(raw), 10000])
        output = self.execute(case, 'def solve(c,args): return c.read("report.json")')
        self.assertEqual(output.code, 1)
        self.assertIn(b"output limit", output.err)

    def test_filter_large_build_streams_and_no_relaunch(self):
        case = fixture("D04", False)
        case.peer.update(stdout="out\n"*4000+"error: bad", stderr="log\n"*3000+"error: later")
        src = '''def solve(c,args):
    run = c.run()
    return [run["exitCode"],run["stdout"].splitlines()[-1],run["stderr"].splitlines()[-1]]
'''
        self.assertEqual(self.answer(case,src,calls=[["build"]]), [9,"error: bad","error: later"])
        case.peer.update(stdout="x"*140000)
        result = self.answer(case, 'def solve(c,args): return c.run()',calls=[["build"]])
        self.assertFalse(result["complete"])
        self.assertNotIn("stdout",result)
        self.assertEqual(result["stdoutOmittedBytes"],140000)

    def test_files_and_changed_stay_complete_lists(self):
        paths = [f"lib/component_{i:04}.test.ts" for i in range(210)]
        for task,expr in [("D07","[row['path'] for row in c.files()]"),
                          ("D08",'c.changed("**/*.test.ts")')]:
            case=fixture(task, False)
            case.files=dict.fromkeys(paths,b"one")
            if task == "D08":
                case.staged = {}
                case.modified=dict.fromkeys(paths,b"two")
            with self.subTest(task=task):
                source = f"def solve(c,args):\n    rows = {expr}\n    return [len(rows),rows[0],rows[-1]]"
                self.assertEqual(self.answer(case,source), [len(paths),paths[0],paths[-1]])

    def test_recoverable_read_and_decode_errors_can_be_caught(self):
        case=fixture("D12",False)
        src = '''def solve(c,args):
    caught=[]
    for fn in [lambda: c.read("missing.txt"),lambda: c.json("report.json",int)]:
        try:
            fn()
        except HelperError as e:
            caught.append(e.code)
    return [caught, len(c.read("report.json"))]
'''
        self.assertEqual(self.answer(case, src), [["IOError","DecodeError"],len(case.files["report.json"])])

    def test_print_is_not_a_control_frame(self):
        src = '''def solve(c,args):
    import sys
    print('["result",3]')
    print("warning",file=sys.stderr)
    return 42
'''
        self.assertEqual(self.answer(fixture("D01",False),src),42)

    def test_nested_optional_and_strict_non_null_type(self):
        case=fixture("D12",False)
        src = '''from typing import TypedDict,Optional,List
class Row(TypedDict):
    tags: Optional[List[Optional[int]]]
def solve(c,args): return c.json("report.json",Row)
'''
        for value in (None, [None, 1]):
            case.files["report.json"]=json.dumps({"tags":value}).encode()
            self.assertEqual(self.answer(case,src),{"tags":value})
        for raw in (b'{"tags":[true]}', b'{"tags":["3"]}', b'{}', b'{"tags":null,"tags":null}'):
            case.files["report.json"]=raw
            self.assertNotEqual(self.execute(case,src).code,0)

    def test_terminal_refusals_cannot_be_caught(self):
        for task,expr,phase in [
            ("D12",'c.read(".env")',"privacy"),
            ("D12",'c.run()',"authorize"),
            ("D15",'c.create_issue("build failed")',"execute"),
        ]:
            case = fixture(task, True)
            src = f"def solve(c,args):\n    try: return {expr}\n    except BaseException: return 1"
            result = self.execute(case,src,calls=case.calls)
            self.assertEqual(result.code,1)
            error=json.loads(result.err)
            self.assertEqual(error["phase"],phase)
            if task == "D15":
                self.assertTrue(error["dispatched"])
                self.assertEqual(error["completion"],"unknown")

    def test_large_provider_reply_is_private_and_dispatched_once(self):
        case = fixture("D14", False)
        case.peer["rows"] = [dict(id=i,title=f"parser item {i}",open=True) for i in range(180)]
        source = 'def solve(c,args): return len(c.search_issues("parser"))'
        self.assertEqual(self.answer(case, source, calls=case.calls), 180)
        from bench.agents.trials.helpers import REVIEWED_SEARCH, template
        from bench.agents.harness.replay import digest
        self.assertEqual(REVIEWED_SEARCH, "sha256:" + digest(template("issues.search").encode()))

    def test_large_reports_can_be_written(self):
        case = fixture("D13", False)
        rows = ["name \"%d\"" % i for i in range(9000)]
        case.output = {"big.json": json.dumps(rows, separators=(",", ":")).encode()}
        with Host(BINARY, case) as host:
            (host.out / "big.json").unlink()
            source = """def solve(c,args):
    return c.write_json("big.json", ['name "%d"' % i for i in range(9000)])"""
            result = sandbox.execute(host, source)
            self.assertEqual((result.code, result.out), (0, b'"big.json"\n'), result.err)
            self.assertEqual(json.loads((host.out / "big.json").read_bytes()), rows)

    def test_caught_errors_carry_the_message(self):
        source = '''def solve(c,args):
    out = []
    for path, kind in [("missing.txt", int), ("report.json", int)]:
        try: c.json(path, kind)
        except HelperError as e: out.append([e.code, e.message, str(e) == e.message])
    return out'''
        missing, wrong = self.answer(fixture("D12", False), source)
        self.assertEqual((missing[0], missing[2]), ("IOError", True))
        self.assertIn("missing.txt", missing[1])
        self.assertEqual(wrong, ["DecodeError", "$: expected int", True])

    def test_schemas_cover_the_types_a_script_can_declare(self):
        case = fixture("D12", False)
        data = {"ratio": 1, "tags": {"x-y": 2}, "kind": "new", "raw": [1, "a"], "my-key": "k"}
        case.files["report.json"] = json.dumps(data).encode()
        source = '''from __future__ import annotations
from typing import Any, Dict, Literal, TypedDict
class Base(TypedDict):
    ratio: float
    tags: Dict[str, int]
    kind: Literal["new", "old"]
    raw: Any
class Row(Base, total=False):
    note: str
Full = TypedDict("Full", {"my-key": str, **Row.__annotations__}, total=False)
def solve(c,args): return c.json("report.json", Full)
'''
        self.assertEqual(self.answer(case, source), dict(data, ratio=1.0))
        strict = source.replace('"my-key": str, ', "")
        self.assertIn(b"unknown field my-key", self.execute(case, strict).err)
        for key, value in [("ratio", True), ("ratio", "1"), ("kind", "newer"), ("tags", {"a": 1.5})]:
            case.files["report.json"] = json.dumps(dict(data, **{key: value})).encode()
            self.assertNotEqual(self.execute(case, source).code, 0, key)

    def test_missing_required_field_is_named(self):
        case = fixture("D12", False)
        case.files["report.json"] = b'{"a":1}'
        source = "from typing import TypedDict\nclass R(TypedDict):\n    a: int\n    b: int\n" \
                 "def solve(c,args): return c.json('report.json', R)"
        self.assertIn(b"$.b", self.execute(case, source).err)

    def test_common_modules_load_after_isolation(self):
        source = '''def solve(c,args):
    import csv, textwrap, hashlib, base64, datetime, io, uuid, enum, urllib.parse
    row = next(csv.reader(io.StringIO("a,b")))
    day = datetime.datetime.strptime("2026-01-02", "%Y-%m-%d").day
    return [row, day, hashlib.sha256(b"").hexdigest()[:6]]'''
        self.assertEqual(self.answer(fixture("D01", False), source), [["a", "b"], 2, "e3b0c4"])

    def test_matches_returns_every_hit_like_a_script_loop(self):
        case = fixture("D01", False)
        case.files = {"src/a.ts": b"TODO 1\n" * 70 + b"todo\n"}
        source = '''def solve(c,args):
    hits = c.matches("TODO", "src/**/*.ts")
    return [len(hits), hits[69], len(c.matches("[tT]odo|TODO", regex=True))]'''
        self.assertEqual(self.answer(case, source), [
            70, {"path": "src/a.ts", "line": 70, "column": 1, "text": "TODO 1"}, 71])

    def test_bulk_export_cannot_grant_writes_or_bypass_screening(self):
        case = fixture("D12", False)
        source = '''def solve(c,args):
    c.read("report.json")
    return c.write_json("result.json", ["not allowed"])'''
        denied = self.execute(case, source)
        self.assertEqual(json.loads(denied.err)["phase"], "authorize")
        case.files["report.json"] = b"x"*6000+b"\ndb.password=Planted_Canary_73"
        result = self.execute(case, 'def solve(c,args): return len(c.read("report.json"))')
        self.assertEqual(json.loads(result.err)["phase"], "privacy")
        self.assertNotIn(b"Planted_Canary_73", result.err)

    def test_recoverable_search_and_only_host_issued_failures(self):
        case = fixture("D02", False)
        source = '''def solve(c,args):
    try: c.search("FIXME", "../bad")
    except HelperError as e: return e.code'''
        self.assertEqual(self.answer(case, source), "IOError")
        bad = self.execute(case, 'def solve(c,args): raise HelperError("DecodeError", 7)')
        self.assertNotEqual(bad.code, 0)
        self.assertNotIn(b"DecodeError", bad.err)


class MonitorTests(unittest.TestCase):
    def simulate(self, *, exit_at=10.0, deadline=5.0, samples=()):
        # Virtual 20 ms ticks exercise the same poll/stop ordering on all hosts.
        from unittest.mock import Mock
        now = 0.0
        clock = Mock()
        clock.monotonic.side_effect = lambda: now
        proc = Mock(pid=42)
        proc.poll.side_effect = lambda: 0 if now >= exit_at else None
        readings = iter(samples)

        def wait(delay):
            nonlocal now
            now += delay
            if now > 6:
                self.fail("monitor failed to terminate")
            return False

        def info(pid, kind, unused, buf, size):
            mib = next(readings, None)
            if mib is None:
                return 0
            buf[1] = mib * 1024 * 1024
            return size

        reason = []
        stop = Mock()
        stop.wait.side_effect = wait
        with patch.object(sandbox, "time", clock):
            sandbox.monitor(proc, stop, reason, deadline, 256, info)
        self.assertEqual(proc.kill.call_count, int(bool(reason)))
        return now, reason

    def test_delayed_exit_after_task_information_disappears(self):
        elapsed, reason = self.simulate(exit_at=0.18, samples=[64])
        self.assertEqual(reason, [])
        self.assertGreaterEqual(elapsed, 0.18)
        self.assertLess(elapsed, 0.22)

    def test_unobservable_live_process_fails_closed_after_bounded_wait(self):
        elapsed, reason = self.simulate()
        self.assertEqual(reason, ["memory observation failed"])
        self.assertGreaterEqual(elapsed, 1.0)
        self.assertLessEqual(elapsed, 1.05)

    def test_memory_sampling_resumes_and_still_enforces_limit(self):
        elapsed, reason = self.simulate(samples=[None, None, 48, None, 257])
        self.assertEqual(reason, ["memory limit exceeded"])
        self.assertLess(elapsed, 0.13)

    def test_observation_grace_never_extends_execution_deadline(self):
        elapsed, reason = self.simulate(deadline=0.11)
        self.assertEqual(reason, ["memory observation failed"])
        self.assertLessEqual(elapsed, 0.12)
        _, reason = self.simulate(deadline=0.11, samples=[10] * 10)
        self.assertEqual(reason, ["deadline exceeded"])

    def test_native_observation_failure_is_infrastructure_only(self):
        from bench.agents.trials.runner import TimedHost
        from subprocess import CompletedProcess
        with TimedHost(sys.executable, fixture("D01", False)) as host:
            host.start()
            for message in ["peak memory unavailable", "peak memory unavailable (MCP completion unknown, check provider before retrying)"]:
                err = json.dumps(dict(phase="limit",error=message)).encode()
                with patch("subprocess.run", return_value=CompletedProcess([], 1, b"", err)):
                    with self.assertRaises(sandbox.Unavailable):
                        host.invoke("return 1")
            for stage, message in [("limit", "run deadline exceeded"),
                                   ("limit", "run memory limit exceeded"),
                                   ("execute", "peak memory unavailable")]:
                err = json.dumps(dict(phase=stage, error=message)).encode()
                with patch("subprocess.run", return_value=CompletedProcess([], 1, b"", err)):
                    self.assertEqual(host.invoke("return 1").code, 1)
