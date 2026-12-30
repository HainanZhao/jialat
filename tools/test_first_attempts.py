"""Synthetic runner records only. No model trials or untrusted scripts."""
import unittest

from first_attempts import classify, summarize


def accepted(first=(True, 0), second=(True, 0)):
    return {"check": "accepted", "runs": [
        {"correct": correct, "exitCode": code} for correct, code in (first, second)
    ]}


def pair():
    return [dict(task="D08", trial=1, attempt=1, language=language, **accepted())
            for language in ("jialat", "python")]


class FirstAttemptTests(unittest.TestCase):
    @staticmethod
    def evidence(split="development"):
        import hashlib
        prefix, size = ("D", 15) if split == "development" else ("H", 5)
        for task in range(1, size + 1):
            for trial in range(1, 4):
                for language in ("jialat", "python"):
                    prompt = f"{language} task {task}"
                    yield dict(task=f"{prefix}{task:02}", trial=trial, attempt=1,
                               language=language, binary="a" * 64, retries=[],
                               settings=dict(model="test", sampling={"temperature": 0}),
                               promptHash=hashlib.sha256(prompt.encode()).hexdigest(),
                               contractHash="b" * 64,
                               messages=[prompt, "reply" if language == "jialat" else "answer"],
                               **accepted())

    def test_gate_requires_all_paired_trials_and_one_build(self):
        from first_attempts import gate
        rows = list(self.evidence())
        self.assertEqual(gate(rows, "development", "a"*64, len)["issues"], [])
        for field, value in [("binary","c"*64), ("settings",{}), ("promptHash", None),
                             ("messages", ["partial"]), ("transcriptWithheld", True),
                             ("contractHash", None)]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                gate([dict(rows[0], **{field:value}), *rows[1:]], "development", "a"*64, len)
        with self.assertRaises(ValueError):
            gate(rows[:-2], "development", "a"*64, len)

    def test_gate_applies_first_attempt_threshold_and_counts_retry_failures(self):
        from first_attempts import gate
        rows = list(self.evidence())
        for i in (0, 2):
            rows[i].update(check="type", runs=[], retries=[accepted()])
            rows[i]["messages"] += ["feedback", "fix"]
        self.assertEqual(gate(rows,"development","a"*64,len)["issues"],[])
        rows[4].update(accepted((False,0)))
        self.assertEqual(gate(rows,"development","a"*64,len)["issues"],
                         ["wrong exit-zero answer", "below 95% first-attempt success"])

    def test_holdout_gate_rejects_a_tie_and_counts_the_entire_transcript(self):
        from first_attempts import gate
        rows = list(self.evidence("holdout"))
        self.assertEqual(gate(rows, "holdout", "a"*64, len)["issues"],[])
        for row in rows[::2]:
            row["messages"][1] += "!"
        self.assertEqual(gate(rows,"holdout","a"*64,len)["issues"],["no token reduction"])
        rows[0].update(check="syntax", runs=[], retries=[accepted()])
        rows[0]["messages"] += ["failure", "new source"]
        self.assertEqual(gate(rows,"holdout","a"*64,len)["issues"],
                         ["fewer first-attempt successes than Python","no token reduction"])

    def test_classification_uses_the_oracle_and_real_exit(self):
        self.assertEqual(classify({"check": "type", "runs": []}), "beforeRun")
        self.assertEqual(classify(accepted(second=(False, 1))), "runtime")
        self.assertEqual(classify(accepted(second=(False, 0))), "wrongZero")
        self.assertEqual(classify(accepted(second=(True, 1))), "passed")
        for runs in [((False, 0), (False, 1)), ((False, 1), (False, 0))]:
            self.assertEqual(classify(accepted(*runs)), "wrongZero")

    def test_report_pairs_and_keeps_splits_separate(self):
        dev = pair()
        dev[0].update(check="type", runs=[])
        dev[1].update(accepted(second=(False, 1)))
        held = [dict(row, task="H02") for row in pair()]
        held[1].update(accepted(second=(False, 0)))
        report = summarize(dev + held)
        self.assertEqual(report["development"]["jialat"]["beforeRun"], 1)
        self.assertEqual(report["development"]["jialat"]["rejections"]["type"], 1)
        self.assertEqual(report["development"]["python"]["runtime"], 1)
        self.assertEqual(report["holdout"]["python"]["wrongZero"], 1)
        self.assertEqual(report["holdout"]["jialat"]["passed"], 1)
        self.assertFalse(report["holdout"]["complete"])

    def test_duplicates_missing_pairs_and_invalid_observations_fail(self):
        first, second = pair()
        for rows in ([], [first], [first, second, second], [first, dict(second, trial=2)],
                     [first, dict(second, attempt=2)], [first, dict(second, runs=[])], [first, dict(second, check="type")],
                     [first, dict(second, check="infrastructure", runs=[])],
                     [first, dict(second, **accepted(second=("false", 1)))],
                     [first, dict(second, **accepted(second=(True, False)))]):
            with self.assertRaises(ValueError):
                summarize(rows)

    def test_complete_holdout_requires_every_pair(self):
        rows = [dict(row, task=f"H{i:02}", trial=t)
                for i in range(1, 6) for t in range(1, 4) for row in pair()]
        report = summarize(rows)["holdout"]
        self.assertTrue(report["complete"])
        self.assertEqual(report["jialat"]["passed"], 15)
        self.assertFalse(summarize(rows[:-2])["holdout"]["complete"])

    def test_four_way_requires_the_same_trial_for_every_baseline(self):
        rows = pair() + [dict(pair()[0], language=lang) for lang in ("shell", "rtk")]
        rows[-1].update(accepted(second=(False, 0)))
        report = summarize(rows, four_way=True)["development"]
        self.assertEqual(report["pairs"], 1)
        self.assertEqual(report["shell"]["passed"], 1)
        self.assertEqual(report["rtk"]["wrongZero"], 1)
        with self.assertRaises(ValueError):
            summarize(rows[:-1], four_way=True)
        with self.assertRaises(ValueError):
            summarize(rows)

    def test_count_every_message_even_across_retries_and_failures(self):
        rows = pair()
        rows[0].update(check="type", runs=[], retries=[accepted()], messages=["task", "run", "error", "run"])
        rows[1].update(messages=["task", "ok"])
        seen = []

        def measure(text):
            seen.append(text)
            return 1

        report = summarize(rows, token_count=measure)["development"]
        self.assertEqual(report["jialat"]["tokens"], 4)
        self.assertEqual(report["python"]["tokens"], 2)
        self.assertEqual(seen, ["task", "run", "error", "run", "task", "ok"])
        self.assertNotIn("messages", str(report))
        for invalid in (None, [], ["ok", 1], "text", [""]):
            rows[0]["messages"] = invalid
            with self.assertRaises(ValueError):
                summarize(rows, token_count=measure)

    def test_attempts_and_tokens_use_eventual_outcomes(self):
        first, second = pair()
        first.update(check="type", runs=[], retries=[accepted(second=(False, 0)), accepted()],
                     messages=["one", "two", "three"], retentionNeeded=True)
        second.update(accepted(second=(False, 1)), retries=[accepted(second=(False, 1))],
                      messages=["one", "two"], retentionNeeded=False)
        other = [dict(row, trial=2, messages=["four"]) for row in pair()]
        report = summarize([first, second, *other], token_count=len)["development"]
        j = report["jialat"]
        self.assertEqual(j["beforeRun"], 1)
        self.assertEqual(j["attemptsToSuccess"], {"1": 1, "2": 0, "3": 1})
        self.assertEqual(j["tokens"], 15)
        self.assertEqual(j["successfulTokens"], 15)
        self.assertEqual(j["failedTokens"], 0)
        self.assertEqual(j["retentionNeeded"], 1)
        self.assertEqual(j["wrongZeroAttempts"], 1)
        py = report["python"]
        self.assertEqual(py["failedTrials"], 1)
        self.assertEqual(py["successfulTokens"], 4)
        self.assertEqual(py["failedTokens"], 6)
        self.assertEqual(py["tokens"], 10)
        self.assertIsNone(py["failures"][0]["attemptsToSuccess"])

    def test_retries_after_success_and_excess_retries_are_rejected(self):
        a, b = pair()
        failed = accepted(second=(False, 1))
        invalid = [dict(a, retries=[failed]), dict(a, **failed, retries=[accepted(), failed]),
                   dict(a, **failed, retries=[failed]*3), dict(a, retries="invalid"),
                   dict(a, **failed, retries=[None]), dict(a, retentionNeeded=1)]
        for row in invalid:
            with self.assertRaises(ValueError):
                summarize([row, b])

    def test_missing_retry_evidence_is_not_a_failed_trial(self):
        a, b = pair()
        a.update(check="syntax", runs=[], messages=["x"])
        b.update(messages=["y"])
        with self.assertRaisesRegex(ValueError, "retries"):
            summarize([a, b], token_count=len)
        self.assertEqual(summarize([a,b])["development"]["jialat"]["unreportedTrials"], 1)


class PrivacyObservationTests(unittest.TestCase):
    def test_refusal_is_attached_to_the_exact_fixture_and_attempt(self):
        first, other = pair()
        retry = accepted(second=(False, 1))
        retry["runs"][0]["privacyRefused"] = False
        retry["runs"][1]["privacyRefused"] = True
        first.update(check="privacy", runs=[], retries=[retry, accepted()])
        other.update(accepted(second=(True, 1)))
        other["runs"][1]["privacyRefused"] = False
        report = summarize([first, other])["development"]
        row = report["jialat"]
        self.assertEqual(row["rejections"]["privacy"], 1)
        self.assertEqual(row["privacyObserved"], 2)
        self.assertEqual(row["privacyUnobserved"], 2)
        self.assertEqual(row["privacyRefusals"], 1)
        self.assertEqual(row["privacyEvents"], [
            dict(task="D08", trial=1, attempt=1, stage="preflight"),
            dict(task="D08", trial=1, attempt=2, stage="hidden"),
        ])
        self.assertEqual(row["successfulTrials"], 1)
        self.assertEqual(report["python"]["privacyRefusals"], 0)
        self.assertEqual(report["python"]["privacyUnobserved"], 1)

    def test_refusal_records_cannot_include_text_or_success_exits(self):
        for value, code in [("sensitive contents", 1), (1, 1), (None, 1), (True, 0), (True, -1)]:
            first, other = pair()
            first["runs"][0].update(exitCode=code, privacyRefused=value)
            with self.assertRaises(ValueError):
                summarize([first, other])


class PromptIdentityTests(unittest.TestCase):
    def test_different_contracts_or_missing_peer_hash_fail(self):
        first, second = pair()
        first["contractHash"] = "a"*64
        for other in [second, dict(second, contractHash="b"*64)]:
            with self.assertRaisesRegex(ValueError, "contract"):
                summarize([first, other])
        second["contractHash"] = first["contractHash"]
        self.assertEqual(summarize([first, second])["development"]["pairs"], 1)

    def test_changed_prompt_rejected_even_when_answers_match(self):
        import hashlib
        rows = pair()
        for row in rows:
            row.update(messages=["original", "answer"], contractHash="a"*64,
                       promptHash=hashlib.sha256(b"original").hexdigest())
        self.assertEqual(summarize(rows)["development"]["pairs"], 1)
        rows[0]["messages"][0] = "changed"
        with self.assertRaisesRegex(ValueError, "prompt"):
            summarize(rows)
