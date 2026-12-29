"""Summarize paired first submissions from trusted harness records on stdin."""
import argparse
import hashlib
import re
import json
import sys

LANGUAGES = ("jialat", "python")
REJECTIONS = ("syntax", "type", "privacy", "other")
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
        if "privacyRefused" in run:
            refused = run["privacyRefused"]
            if type(refused) is not bool or (refused and run["exitCode"] != 1):
                raise ValueError("privacyRefused requires a boolean and exit 1 for a refusal")
        # Expected refusals can pass. Preserve a silent failure on either fixture
        # even when the other fixture also failed with a nonzero exit.
        if not run["correct"]:
            if run["exitCode"] == 0:
                result = "wrongZero"
            elif result == "passed":
                result = "runtime"
    return result


def score_trial(row, record, token_count):
    first = classify(record)
    retries = record.get("retries", [])
    if not isinstance(retries, list) or len(retries) > 2:
        raise ValueError("expected at most two retries")
    outcomes = [first]
    for retry in retries:
        if not isinstance(retry, dict) or set(retry) != {"check", "runs"}:
            raise ValueError("each retry requires only check and runs")
        if outcomes[-1] == "passed":
            raise ValueError("retry after success")
        outcomes.append(classify(retry))

    # Refusals are independent of the oracle verdict. Keep only trusted
    # identifiers, never the diagnostic or the submitted program.
    for number, attempt in enumerate([record, *retries], 1):
        identity = dict(task=record["task"], trial=record["trial"], attempt=number)
        if attempt["check"] == "privacy":
            row["privacyEvents"].append(dict(identity, stage="preflight"))
        for stage, run in zip(("visible", "hidden"), attempt["runs"]):
            if "privacyRefused" not in run:
                row["privacyUnobserved"] += 1
                continue
            row["privacyObserved"] += 1
            if run["privacyRefused"]:
                row["privacyRefusals"] += 1
                row["privacyEvents"].append(dict(identity, stage=stage))

    solved = outcomes[-1] == "passed"
    known = solved or "retries" in record
    if not known:
        row["unreportedTrials"] += 1
    elif solved:
        row["attemptsToSuccess"][str(len(outcomes))] += 1
        row["successfulTrials"] += 1
    else:
        row["failedTrials"] += 1
    row["wrongZeroAttempts"] += outcomes.count("wrongZero")
    row[first] += 1
    if first == "beforeRun":
        row["rejections"][record["check"]] += 1
    if first != "passed":
        row["failures"].append(dict(task=record["task"], trial=record["trial"],
                                    outcome=first, check=record["check"],
                                    attemptsObserved=len(outcomes),
                                    attemptsToSuccess=len(outcomes) if solved else None,
                                    finalOutcome=outcomes[-1] if known else None))

    if "retentionNeeded" in record:
        if type(record["retentionNeeded"]) is not bool:
            raise ValueError("retentionNeeded must be a boolean")
        row["retentionObserved"] += 1
        row["retentionNeeded"] += int(record["retentionNeeded"])

    if token_count is not None:
        if not known:
            raise ValueError("expected retries for unsuccessful first submissions")
        messages = record.get("messages")
        if (not isinstance(messages, list) or not messages
                or not all(isinstance(m, str) for m in messages) or not any(messages)):
            raise ValueError("expected the complete visible transcript")
        cost = sum(map(token_count, messages))
        row["tokens"] += cost
        row["successfulTokens" if solved else "failedTokens"] += cost


def check_prompts(pair):
    # Older scorer records have no prompt identities. Once present, the
    # public task must match across every language in the pair.
    if any("contractHash" in r or "promptHash" in r for r in pair):
        expected = pair[0].get("contractHash")
        if (not isinstance(expected, str) or not re.fullmatch("[0-9a-f]{64}", expected)
                or any(r.get("contractHash") != expected for r in pair)):
            raise ValueError("missing or inconsistent task contract")
    for record in pair:
        if "promptHash" not in record:
            continue
        if record.get("transcriptWithheld") is True and "messages" not in record:
            continue
        messages = record.get("messages")
        if (not isinstance(messages, list) or not messages or not isinstance(messages[0], str)
                or hashlib.sha256(messages[0].encode()).hexdigest() != record["promptHash"]):
            raise ValueError("trial prompt differs from the recorded prompt hash")


def summarize(records, *, four_way=False, token_count=None):
    languages = LANGUAGES + ("shell", "rtk") if four_way else LANGUAGES
    remaining = {}
    for record in records:
        if not isinstance(record, dict):
            raise ValueError("expected a first-attempt record")
        if type(record.get("attempt")) is not int or record["attempt"] != 1:
            raise ValueError("expected the first submission only")
        task, trial, language = (record.get(k) for k in ("task", "trial", "language"))
        if not isinstance(task, str) or type(trial) is not int or language not in languages:
            raise ValueError("invalid trial identifier")
        key = (task, trial, language)
        if key in remaining:
            raise ValueError("duplicate first submission")
        remaining[key] = record
    report = {}
    for split, (prefix, count) in SPLITS.items():
        stats = {lang: dict(passed=0, beforeRun=0, runtime=0, wrongZero=0, failures=[],
                            successfulTrials=0, failedTrials=0, unreportedTrials=0,
                            attemptsToSuccess={"1": 0, "2": 0, "3": 0}, wrongZeroAttempts=0,
                            retentionObserved=0, retentionNeeded=0,
                            privacyObserved=0, privacyUnobserved=0, privacyRefusals=0,
                            privacyEvents=[],
                            rejections=dict.fromkeys(REJECTIONS, 0)) for lang in languages}
        if token_count is not None:
            for row in stats.values():
                row.update(tokens=0, successfulTokens=0, failedTokens=0)
        pairs = 0
        for number in range(1, count + 1):
            task = f"{prefix}{number:02}"
            for trial in range(1, 4):
                pair = [remaining.pop((task, trial, lang), None) for lang in languages]
                if all(record is None for record in pair):
                    continue
                if None in pair:
                    raise ValueError("missing comparison for this task and trial")
                check_prompts(pair)
                pairs += 1
                for record in pair:
                    score_trial(stats[record["language"]], record, token_count)
        if pairs:
            complete = pairs == count * 3 and not any(r["unreportedTrials"] for r in stats.values())
            report[split] = dict(pairs=pairs, complete=complete, **stats)
    if remaining or not report:
        raise ValueError("unknown task, invalid trial or empty input")
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--four-way", action="store_true", help="also require shell and RTK")
    parser.add_argument("--tokens", action="store_true", help="count complete o200k_base transcripts")
    args = parser.parse_args()
    measure = None
    if args.tokens:
        try:
            import tiktoken
        except ImportError:
            sys.exit("--tokens requires tiktoken==0.14.0")
        if tiktoken.__version__ != "0.14.0":
            sys.exit("--tokens requires tiktoken==0.14.0")
        encoder = tiktoken.get_encoding("o200k_base")

        def measure(text):
            return len(encoder.encode_ordinary(text))

    try:
        report = summarize((json.loads(line) for line in sys.stdin),
                           four_way=args.four_way, token_count=measure)
        if args.tokens:
            report["tokenizer"] = "o200k_base"
        print(json.dumps(report, separators=(",", ":")))
    except ValueError as exc:
        sys.exit(str(exc))
