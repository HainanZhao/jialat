"""Run only the reviewed, built-in smoke references. This is not a trial runner."""
import argparse
import json
from pathlib import Path

from .bridge import Bridge
from .client import Client, Error
from .fixtures import TASKS, encode, fixture
from .host import Host
from .oracle import Result, correct, parse
from .references import JIALAT, python


def reference(binary, case, language):
    with Host(binary, case) as host:
        if language == "jialat":
            source = JIALAT[case.task]
            if host.invoke(source, inspect=True).code:
                return "preflight failed"
            result = host.invoke(source, case.inputs)
        elif language == "python":
            try:
                answer = python(case.task, Client(Bridge(host).request), case.inputs)
                result = Result(0, encode(answer) + b"\n")
            except Error as error:
                result = Result(1, b"", encode(error.diagnostic))
        else:
            raise ValueError("unexpected language")
        effects = host.effects()
        if correct(case, result, effects):
            return "ok"
        if (case.task == "D09" and not case.hidden and result.code == 0 and not result.err
                and effects.unchanged and not effects.calls and not effects.files
                and effects.proposal is None):
            plans = parse(result.out)
            if (isinstance(plans, list) and len(plans) == 2 and
                    all(p["path"] == path and p["base"] == host.head and p["old"] == "LIMIT = 12"
                        and p["replacement"] == "LIMIT = 24" for p, path in zip(plans, sorted(case.files)))):
                return "unsupported atomic two-file proposal"
        return "oracle failed"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--manifest", action="store_true", help="Print fixture digests only")
    parser.add_argument("--require-all", action="store_true",
                        help="Also fail on known unsupported capabilities")
    args = parser.parse_args()
    passed = unavailable = 0
    for task in TASKS:
        for hidden in (False, True):
            case = fixture(task, hidden)
            label = "hidden" if hidden else "visible"
            if args.manifest:
                print(json.dumps(dict(task=task, variant=label, digest=case.digest())))
                continue
            for language in ("jialat", "python"):
                result = reference(args.binary, case, language)
                unavailable += result.startswith("unsupported")
                passed += result == "ok"
                print(task, label, language, result, flush=True)
    if not args.manifest:
        total = len(TASKS) * 4
        print(f"Reference checks only: {passed}/{total} matched, {unavailable} unsupported")
        return int(passed + unavailable != total or (args.require_all and unavailable > 0))


if __name__ == "__main__":
    raise SystemExit(main())
