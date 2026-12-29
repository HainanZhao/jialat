"""Compare saved scripts on controlled job reports with known failure positions."""
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import perf_counter_ns

import tiktoken

HERE = Path(__file__).resolve().parent
COMMANDS = {
    "jialat": "jialat build.jlt --root job --wait-ms 5000",
    "filter": "sh filter.sh job",
    "tail": "sh tail.sh job",
}
CASES = [
    ("clean", 0, []),
    ("early", 1, [2]),
    ("late", 17, [9999]),
    ("several", 2, [3, 4, 91, 8325]),
    ("unrecognized", 1, []),
]


def check(name, output, code, expected):
    if name == "jialat":
        doc = json.loads(output)
        assert doc["exitCode"] == code
        assert doc["more"] == bool(doc["next"]) == (len(expected) > 3)
        selected = [(r["line"], r["text"]) for r in doc["failures"]]
    else:
        status, *lines = output.splitlines()
        assert int(status) == code
        if name == "tail":
            return sum(text.rstrip() not in lines for _, text in expected[:3])
        assert lines.pop() == ("more" if len(expected) > 3 else "done")
        selected = [(int(n), text + "\n") for n, text in (s.split(" ", 1) for s in lines)]
    assert selected == expected[:3], (name, selected, expected)
    return 0


def main(binary):
    if os.name != "posix" or binary.name != "jialat":
        raise SystemExit("Use a POSIX host with sh, awk, cat, tail and a release jialat")
    enc = tiktoken.get_encoding("o200k_base")
    env = dict(PATH=str(binary.parent) + os.pathsep + os.defpath, LC_ALL="C")
    with TemporaryDirectory() as directory:
        cwd = Path(directory)
        job = cwd / "job"
        job.mkdir()
        shutil.copy(HERE.parents[2] / "examples/build.jlt", cwd)
        for script in ("filter.sh", "tail.sh"):
            shutil.copy(HERE / script, cwd)
        print("case method command_tokens output_tokens median_ms missed_rows")
        for case, code, positions in CASES:
            rows = [f"step {i} completed successfully\n" for i in range(1, 10001)]
            if case == "unrecognized":
                rows[123] = "fixture terminated unexpectedly\n"
            for i in positions:
                rows[i - 1] = f"ERROR: fixture failure at step {i}\n"
            expected = [(i, rows[i - 1]) for i in positions]
            (job / "job.log").write_text("".join(rows))
            (job / "job.exit").write_text(f"{code}\n")
            samples = {k: [] for k in COMMANDS}
            answers = {}
            for trial in range(12):
                keys = list(COMMANDS)
                start = trial % len(keys)
                for k in keys[start:] + keys[:start]:
                    t = perf_counter_ns()
                    proc = subprocess.run(["/bin/sh", "-c", COMMANDS[k]], cwd=cwd, env=env,
                                          capture_output=True, check=True, timeout=10)
                    samples[k].append((perf_counter_ns() - t) / 1e6)
                    assert not proc.stderr, proc.stderr
                    answer = proc.stdout.decode()
                    missed = check(k, answer, code, expected)
                    answers[k] = len(enc.encode_ordinary(answer)), missed
            for k, command in COMMANDS.items():
                size, missed = answers[k]
                print(case, k, len(enc.encode_ordinary(command)), size,
                      round(median(samples[k][1:]), 2), missed)


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve(strict=True))
