"""Collect metadata on a fresh reference replay without changing frozen inputs."""
import argparse
import json
from pathlib import Path

from .harness.bridge import Bridge
from .harness.client import Client, Error
from .harness.fixtures import TASKS, encode, fixture
from .harness.host import Host
from .harness.legacy import ALTERNATIVES
from .harness.oracle import Result, correct, parse
from .harness.references import JIALAT, python
from .harness.replay import LOCK, digest, verify


def phase(result):
    """Only trust structured diagnostics produced by the host CLI or bridge."""
    if result.code == 0:
        return None
    if result.code != 1 or result.out:
        raise ValueError("unexpected host termination or partial output")
    try:
        error = parse(result.err)
    except (ValueError, RecursionError):
        raise ValueError("invalid host diagnostic") from None
    if type(error) is not dict or not isinstance(error.get("phase"), str):
        raise ValueError("missing host diagnostic phase")
    return error["phase"]


def observe(binary, case, source):
    with Host(binary, case) as host:
        if source is None:
            try:
                value = python(case.task, Client(Bridge(host).request), case.inputs)
                result = Result(0, encode(value) + b"\n")
            except Error as error:
                result = Result(1, b"", encode(error.diagnostic))
        else:
            rejection = phase(host.invoke(source, inspect=True))
            if rejection:
                if rejection not in ("parse", "check", "privacy"):
                    raise ValueError("unexpected preflight rejection")
                return dict(outcome=rejection, check={"parse": "syntax", "check": "type",
                                                      "privacy": "privacy"}[rejection])
            result = host.invoke(source, case.inputs)
        refused = phase(result) == "privacy"
        passed = correct(case, result, host.effects())
        outcome = "pass" if passed else ("wrongZero" if result.code == 0 else "runtime")
        return dict(outcome=outcome, check="accepted", correct=passed,
                    exitCode=result.code, privacyRefused=refused)


def collect(replay, binaries):
    lock = parse(LOCK.read_bytes())
    verify(lock)
    if replay.get("kind") != "reviewed-reference-replay" or replay.get("lock") != digest(encode(lock)):
        raise ValueError("unexpected replay or lock")
    hashes = {side: digest(path.read_bytes()) for side, path in binaries.items()}
    if hashes != replay.get("binaries"):
        raise ValueError("binary hashes differ from reference replay")
    rows = []
    for side, binary in binaries.items():
        for task in TASKS:
            sources = {"current": JIALAT[task], "python": None}
            if task in ALTERNATIVES:
                sources["legacy"] = ALTERNATIVES[task]
            for label, source in sources.items():
                previous = replay["results"][side][task][label]["runs"]
                for index, stage in enumerate(("visible", "hidden")):
                    record = observe(binary, fixture(task, bool(index)), source)
                    if record["outcome"] != previous[index]["outcome"]:
                        raise ValueError(f"outcome changed for {side} {task} {label} {stage}")
                    rows.append(dict(build=side, task=task, reference=label, stage=stage, **record))
    verify(lock)
    if any(digest(path.read_bytes()) != hashes[side] for side, path in binaries.items()):
        raise ValueError("executable changed during observation")
    return dict(kind="reference-privacy", builds=lock["builds"], binaries=hashes, rows=rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("replay", type=Path)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    args = parser.parse_args()
    print(json.dumps(collect(parse(args.replay.read_bytes()),
                             {"before": args.before, "after": args.after}), sort_keys=True))
