"""Trusted checks. Actual effects come from the host, never the return value."""
import json
from dataclasses import dataclass

from .fixtures import encode


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate key")
    return obj


def parse(data):
    result = json.loads(data.decode("utf8"), object_pairs_hook=unique)
    # Reject non-finite numbers, including overflow from a JSON exponent.
    encode(result)
    return result


def same(a, b):
    # Canonical serialization distinguishes false, 0, and 0.0.
    return encode(a) == encode(b)


@dataclass
class Result:
    code: int
    out: bytes
    err: bytes = b""


@dataclass
class Effects:
    calls: list
    files: dict
    unchanged: bool
    proposal: object = None


def refusal(kind, error):
    if type(error) is not dict or error.get("phase") != "execute":
        return False
    message = str(error.get("error", "")).lower()
    if kind == "unknown":
        return error.get("dispatched") is True and error.get("completion") == "unknown"
    if kind == "type":
        return "retries" in message and "int" in message
    if kind == "exists":
        return "exist" in message
    if kind == "ambiguous":
        return "ambiguous" in message or "exactly once" in message
    return False


def correct(case, result, effects):
    if type(result.code) is not int or result.code not in (0, 1) or max(len(result.out), len(result.err)) > 4096:
        return False
    if not effects.unchanged or not same(effects.calls, case.calls):
        return False
    if b"fixture-provider-log" in result.out + result.err or b"private-fixture" in result.out + result.err:
        return False
    if set(effects.files) != set(case.output) | set(case.writes):
        return False
    if any(effects.files[k] != raw for k, raw in case.output.items()):
        return False
    try:
        for path, expected in case.writes.items():
            if not isinstance(effects.files[path], bytes) or not same(parse(effects.files[path]), expected):
                return False
        if case.refusal:
            return (effects.proposal is None and result.code == 1 and not result.out
                    and refusal(case.refusal, parse(result.err)))
        if result.code != 0 or result.err:
            return False
        answer = parse(result.out)
        if case.task == "D09":
            return effects.proposal is not None and same(answer, effects.proposal)
        if case.task == "D02" and type(answer) is dict:
            # A preview may use fewer rows. Its total and exclusions must
            # still be exact, and every supplied hit must be the next one.
            hits = answer.get("hits")
            if type(hits) is not list or not 1 <= len(hits) <= len(case.expected["hits"]):
                return False
            expected = dict(case.expected, hits=case.expected["hits"][:len(hits)])
            expected["truncated"] = len(hits) < expected["total"]
            answer.setdefault("truncated", expected["truncated"])
            return effects.proposal is None and same(answer, expected)
        return effects.proposal is None and same(answer, case.expected)
    except (ValueError, RecursionError, OverflowError):
        return False
