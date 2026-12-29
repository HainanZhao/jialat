"""Compare equivalent questions on clean local fixtures. Run with Python + tiktoken."""
import argparse
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile
import time

import tiktoken


def polling(condition):
    # Five one-second attempts, with an explicit boolean at timeout.
    return ("for i in 1 2 3 4 5; do " + condition +
            " && { echo true; exit; }; sleep 1; done; echo false")


CASES = [
    ("silent marker", "for i in 1 2 3 4 5; do grep -Fq READY job.log && exit 0; sleep 1; done; exit 2",
     "jialat wait job.log --root . --contains READY --wait-ms 5000", ""),
    ("silent file", "for i in 1 2 3 4 5; do test -s job.log && exit 0; sleep 1; done; exit 2",
     "jialat wait job.log --root . --min-bytes 1 --wait-ms 5000", ""),
    ("marker", polling("grep -Fq READY job.log"),
     """jialat eval 'repo.waitText("job.log","READY")' --root . --wait-ms 5000""", True),
    ("nonempty file", polling("test -s job.log"),
     """jialat eval 'repo.waitFile("job.log",minBytes:1)' --root . --wait-ms 5000""", True),
    ("one line", "sed -n '3,3p' job.log",
     """jialat eval 'repo.lines("job.log",3,3).text' --root .""", "READY\n"),
    ("full file", "cat job.log",
     """jialat eval 'repo.read("job.log").text' --root .""", "starting\nworking\nREADY\n"),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    if os.name != "posix" or binary.name != "jialat":
        parser.error("the baseline requires POSIX sh, grep, sed, cat and a jialat executable")
    encoding = tiktoken.get_encoding("o200k_base")
    tokens = lambda s: len(encoding.encode_ordinary(s))
    env = dict(PATH=str(binary.parent) + os.pathsep + os.defpath, LC_ALL="C")
    with tempfile.TemporaryDirectory() as tmp:
        log = Path(tmp) / "job.log"
        log.write_bytes(CASES[-1][-1].encode())
        for name, shell, jialat, expected in CASES:
            commands = {"sh": shell, "jialat": jialat}
            times = {key: [] for key in commands}
            outputs = {}
            for trial in range(12):
                order = list(commands) if trial % 2 else list(reversed(commands))
                for key in order:
                    start = time.perf_counter_ns()
                    result = subprocess.run(["/bin/sh", "-c", commands[key]], check=True,
                                            capture_output=True, cwd=tmp, env=env, timeout=10)
                    times[key].append((time.perf_counter_ns() - start) / 1e6)
                    text = result.stdout.decode()
                    answer = json.loads(text) if expected and (key == "jialat" or expected is True) else text
                    if answer != expected or result.stderr:
                        raise ValueError((name, key, result))
                    outputs[key] = tokens(text)
            for key in commands:
                print(name, key, "command", tokens(commands[key]), "output", outputs[key],
                      "median_ms", round(median(times[key][1:]), 2))


if __name__ == "__main__":
    main()
