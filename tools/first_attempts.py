"""Summarize paired first submissions from trusted harness records on stdin."""
import json
import sys

LANGUAGES = ("jialat", "python")
REJECTIONS = ("syntax", "type", "other")
SPLITS = {"development": ("D", 15), "holdout": ("H", 5)}


def classify(record):
    check, runs = record.get("check"), record.get("runs")
    if check in REJECTIONS and runs == []:
        return "beforeRun"
    if check != "accepted" or not isinstance(runs, list) or len(runs) != 2:
        raise ValueError("expected a preflight rejection or two completed fixture records")
    result = "passed"
    for run in runs:
        if (not isinstance(run, dict) or type(run.get("correct")) is not bool
                or type(run.get("exitCode")) is not int):
            raise ValueError("expected an oracle verdict and process exit code")
        # Expected refusals can pass. Preserve a silent failure on either fixture
        # even when the other fixture also failed with a nonzero exit.
        if not run["correct"]:
            if run["exitCode"] == 0:
                result = "wrongZero"
            elif result == "passed":
                result = "runtime"
    return result


def summarize(records):
    remaining = {}
    for record in records:
        if not isinstance(record, dict):
            raise ValueError("expected a first-attempt record")
        if type(record.get("attempt")) is not int or record["attempt"] != 1:
            raise ValueError("expected the first submission only")
        task, trial, language = (record.get(k) for k in ("task", "trial", "language"))
        if not isinstance(task, str) or type(trial) is not int or language not in LANGUAGES:
            raise ValueError("invalid trial identifier")
        key = (task, trial, language)
        if key in remaining:
            raise ValueError("duplicate first submission")
        remaining[key] = record
    report = {}
    for split, (prefix, count) in SPLITS.items():
        stats = {lang: dict(passed=0, beforeRun=0, runtime=0, wrongZero=0, failures=[],
                            rejections=dict.fromkeys(REJECTIONS, 0)) for lang in LANGUAGES}
        pairs = 0
        for number in range(1, count + 1):
            task = f"{prefix}{number:02}"
            for trial in range(1, 4):
                pair = [remaining.pop((task, trial, lang), None) for lang in LANGUAGES]
                if pair == [None, None]:
                    continue
                if None in pair:
                    raise ValueError("missing paired first submission")
                pairs += 1
                for record in pair:
                    outcome = classify(record)
                    row = stats[record["language"]]
                    row[outcome] += 1
                    if outcome == "beforeRun":
                        row["rejections"][record["check"]] += 1
                    if outcome != "passed":
                        row["failures"].append(dict(task=task, trial=trial, outcome=outcome,
                                                    check=record["check"]))
        if pairs:
            report[split] = dict(pairs=pairs, complete=pairs == count * 3, **stats)
    if remaining or not report:
        raise ValueError("unknown task, invalid trial or empty input")
    return report


if __name__ == "__main__":
    try:
        print(json.dumps(summarize(json.loads(line) for line in sys.stdin), separators=(",", ":")))
    except ValueError as exc:
        sys.exit(str(exc))
