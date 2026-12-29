"""Reproduce the two-build reference comparison using only synthetic open cases."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import sys

from .bridge import Bridge
from .client import Client, Error
from .fixtures import TASKS, encode, fixture
from .host import HERE, Host
from .legacy import ALTERNATIVES
from .oracle import Result, correct, parse
from .references import JIALAT, python

ROOT = HERE.parent
LOCK = ROOT / "replay-v1.json"
BUILDS = {"before": "621b1cade229b0a4c72006e264a58b07d22dbddb",
          "after": "8cbaef7494c817d58b41dbb7f308b7138327b350"}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def inputs():
    docs = ["development.md", "protocol.md", "guides/jialat.md", "guides/python.md"]
    guides = [(ROOT / name).read_text(encoding="utf8") for name in docs[2:]]
    sizes = [len(text.split()) for text in guides]
    if sizes[0] != sizes[1] or not 0 < sizes[0] <= 500:
        raise ValueError("unequal or oversized guides")
    files = [ROOT / name for name in docs] + sorted(HERE.glob("*.py")) + [HERE / "issues.json"]
    # Keep checkouts with native CRLF line endings comparable for source files.
    return dict(builds=BUILDS, guideWords=sizes[0], tokenizer="tiktoken==0.14.0/o200k_base",
                files={f.relative_to(ROOT).as_posix(): digest(f.read_text(encoding="utf8").encode())
                       for f in files},
                fixtures={task: [fixture(task, hidden).digest() for hidden in (False, True)]
                          for task in TASKS})


def verify(lock):
    if lock != inputs():
        raise ValueError("frozen inputs differ from replay-v1.json")


def attempt(binary, case, source, count):
    with Host(binary, case) as host:
        if source is None:
            try:
                value = python(case.task, Client(Bridge(host).request), case.inputs)
                result = Result(0, encode(value) + b"\n")
            except Error as error:
                result = Result(1, b"", encode(error.diagnostic))
        else:
            preflight = host.invoke(source, inspect=True)
            if preflight.code:
                phase = parse(preflight.err)["phase"]
                if phase not in ("parse", "check"):
                    raise RuntimeError("unexpected preflight failure")
                return dict(outcome=phase, outputTokens=count(preflight.err))
            result = host.invoke(source, case.inputs)
        if result.code not in (0, 1):
            raise RuntimeError("unexpected process termination")
        passed = correct(case, result, host.effects())
        outcome = "pass" if passed else ("wrongZero" if result.code == 0 else "runtime")
        return dict(outcome=outcome, exitCode=result.code,
                    outputTokens=count(result.out) + count(result.err))


def replay(binary, count):
    rows = {}
    for task in TASKS:
        rows[task] = {}
        sources = {"current": JIALAT[task], "python": None}
        if task in ALTERNATIVES:
            sources["legacy"] = ALTERNATIVES[task]
        for label, source in sources.items():
            runs = [attempt(binary, fixture(task, hidden), source, count) for hidden in (False, True)]
            record = dict(runs=runs, passed=all(r["outcome"] == "pass" for r in runs))
            if source is not None:
                record["sourceTokens"] = count(source.encode())
            rows[task][label] = record
    return rows


def summarize(before, after):
    def passes(rows, label):
        return [t for t in TASKS if rows[t][label]["passed"]]

    def old(task):
        return before[task].get("legacy", before[task]["current"])

    paired = [t for t in TASKS if old(t)["passed"] and after[t]["current"]["passed"]]
    result = dict(fixedBefore=passes(before, "current"), fixedAfter=passes(after, "current"),
                  adaptedBefore=[t for t in TASKS if old(t)["passed"]],
                  pythonBefore=passes(before, "python"), pythonAfter=passes(after, "python"),
                  common=paired)
    for key, records in (("before", [old(t) for t in paired]),
                         ("after", [after[t]["current"] for t in paired])):
        result[key] = dict(sourceTokens=sum(row["sourceTokens"] for row in records),
                           outputTokens=sum(run["outputTokens"] for row in records for run in row["runs"]))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    args = parser.parse_args()
    verify(parse(LOCK.read_bytes()))
    import tiktoken
    if tiktoken.__version__ != "0.14.0":
        parser.error("install tiktoken==0.14.0")
    enc = tiktoken.get_encoding("o200k_base")

    def count(data):
        return len(enc.encode_ordinary(data.decode("utf8")))

    paths = {key: getattr(args, key).resolve(strict=True) for key in BUILDS}
    hashes = {key: digest(path.read_bytes()) for key, path in paths.items()}
    if hashes["before"] == hashes["after"]:
        parser.error("expected two distinct executables")
    results = {key: replay(path, count) for key, path in paths.items()}
    verify(parse(LOCK.read_bytes()))
    if any(digest(path.read_bytes()) != hashes[k] for k, path in paths.items()):
        sys.exit("executable changed during replay")
    print(json.dumps(dict(kind="reviewed-reference-replay", lock=digest(encode(inputs())),
                          python=platform.python_version(), binaries=hashes,
                          summary=summarize(**results), results=results), sort_keys=True))


if __name__ == "__main__":
    main()
