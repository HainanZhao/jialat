"""Drive one open task over JSON lines. No model or network integration."""
import argparse
import os
import subprocess
from pathlib import Path
import sys

from ..harness.fixtures import TASKS, encode
from ..harness.oracle import parse
from ..harness.replay import LOCK, digest
from .runner import trial
from .sandbox import Unavailable


def exchange(message):
    sys.stdout.buffer.write(encode({"message": message}) + b"\n")
    sys.stdout.buffer.flush()
    line = sys.stdin.buffer.readline(512 * 1024 + 1)
    if not line.endswith(b"\n") or len(line) > 512 * 1024:
        raise ValueError("invalid reply framing")
    reply = parse(line)
    if not isinstance(reply, dict) or set(reply) != {"source"}:
        raise ValueError("expected one source field")
    return reply["source"]


def run(args):
    replay = parse(args.replay.read_bytes())
    if (replay.get("kind") != "reviewed-reference-replay"
            or replay.get("lock") != digest(encode(parse(LOCK.read_bytes())))
            or replay["binaries"][args.build] != digest(args.binary.read_bytes())):
        raise Unavailable("replay and executable do not match")
    settings = dict(model=args.model, sampling=parse(args.sampling.encode()))
    # Reserve a private destination before the first effect. Never overwrite a trial.
    fd = os.open(args.record, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as output:
        record = trial(args.binary, args.task, args.language, args.trial, exchange,
                       settings=settings, progressive=args.progressive)
        if record["binary"] != replay["binaries"][args.build]:
            raise Unavailable("binary changed")
        record["build"] = args.build
        output.write(encode(record) + b"\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--build", choices=("before","after"), required=True)
    parser.add_argument("--replay", type=Path, required=True)
    parser.add_argument("--record", type=Path, required=True)
    parser.add_argument("--language", choices=("jialat","python"), required=True)
    parser.add_argument("--progressive", action="store_true", help="load guide and signatures on demand")
    parser.add_argument("--task", choices=TASKS, required=True)
    parser.add_argument("--trial", type=int, choices=(1,2,3), required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--sampling", help="JSON object of numeric sampling parameters", required=True)
    args = parser.parse_args()
    try:
        run(args)
    except FileExistsError:
        sys.exit("Record already exists. No submission started.")
    except (OSError, RuntimeError, ValueError, TypeError, KeyError, subprocess.SubprocessError):
        sys.exit("Trial incomplete. Exclude the pair and check the host before running again.")


if __name__ == "__main__":
    main()
