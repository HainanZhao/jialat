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
