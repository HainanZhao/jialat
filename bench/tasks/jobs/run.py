"""Compare saved scripts on controlled job reports with known failure positions."""
import argparse
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess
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
        if (doc["exitCode"] != code or type(doc["exitCode"]) is not int
                or doc["more"] is not (len(expected) > 3) or bool(doc["next"]) != doc["more"]):
            raise ValueError("wrong job status or cursor")
        selected = [(r["line"], r["text"]) for r in doc["failures"]]
    else:
        status, *lines = output.splitlines()
        if int(status) != code:
            raise ValueError("wrong job status")
        if name in ("tail", "rtk"):
            evidence = [s.lstrip() if name == "rtk" else s for s in lines]
            wanted = [text for _, text in expected[:3]]
            found = [s for s in evidence if s.startswith("ERROR:")]
            return sum(text not in found for text in wanted), found[:3] == wanted
        if lines.pop() != ("more" if len(expected) > 3 else "done"):
            raise ValueError("wrong shell continuation marker")
        selected = [(int(n), text) for n, text in (s.split(" ", 1) for s in lines)]
    if selected != expected[:3]:
        raise ValueError(f"incorrect ordered failure evidence from {name}")
    return 0, True


def main(binary, rtk=None):
    if os.name != "posix" or binary.name != "jialat":
        raise SystemExit("Use a POSIX host with sh, awk, cat, tail and a release jialat")
    enc = tiktoken.get_encoding("o200k_base")
    env = dict(PATH=str(binary.parent) + os.pathsep + os.defpath, LC_ALL="C")
    with TemporaryDirectory() as directory:
        cwd = Path(directory)
        commands = COMMANDS.copy()
        if rtk:
            # A dedicated home keeps measurements out of the operator's
            # history. Only the explicitly selected binary enters this run.
            tools = cwd / "tools"
            tools.mkdir()
            shutil.copy(rtk, tools / "rtk")
            home = cwd / "home"
            home.mkdir()
            env.update(HOME=str(home), PATH=str(tools) + os.pathsep + env["PATH"],
                       RTK_TELEMETRY_DISABLED="1", NO_COLOR="1")
            version = subprocess.check_output(["rtk", "--version"], cwd=cwd, env=env, timeout=10, text=True)
            print("RTK", version.strip())
            commands["rtk"] = "cat job/job.exit && rtk log job/job.log"
        job = cwd / "job"
        job.mkdir()
        shutil.copy(HERE.parents[2] / "examples/build.jlt", cwd)
        for script in ("filter.sh", "tail.sh"):
            shutil.copy(HERE / script, cwd)
        print("case method command_tokens output_tokens median_ms missed_rows ordered_runs")
        for case, code, positions in CASES:
            rows = [f"step {i} completed successfully\n" for i in range(1, 10001)]
            if case == "unrecognized":
                rows[123] = "fixture terminated unexpectedly\n"
            for i in positions:
                rows[i - 1] = f"ERROR: fixture failure at step {i}\n"
            expected = [(i, rows[i - 1].removesuffix("\n")) for i in positions]
            (job / "job.log").write_text("".join(rows))
            (job / "job.exit").write_text(f"{code}\n")
            samples = {k: [] for k in commands}
            answers = {}
            for trial in range(12):
                keys = list(commands)
                start = trial % len(keys)
                for k in keys[start:] + keys[:start]:
                    t = perf_counter_ns()
                    proc = subprocess.run(["/bin/sh", "-c", commands[k]], cwd=cwd, env=env,
                                          capture_output=True, check=True, timeout=10)
                    samples[k].append((perf_counter_ns() - t) / 1e6)
                    if proc.stderr:
                        raise ValueError(f"unexpected stderr from {k}")
                    answer = proc.stdout.decode()
                    missed, ordered = check(k, answer, code, expected)
                    answers.setdefault(k, []).append((len(enc.encode_ordinary(answer)), missed, ordered))
            for k, command in commands.items():
                measured = answers[k][1:]
                size = median(sample[0] for sample in measured)
                missed = max(sample[1] for sample in measured)
                print(case, k, len(enc.encode_ordinary(command)), size,
                      round(median(samples[k][1:]), 2), missed, sum(s[2] for s in measured))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("binary", type=Path)
    cli.add_argument("--rtk", type=Path, help="path to a separately verified RTK executable")
    args = cli.parse_args()
    main(args.binary.resolve(strict=True), args.rtk.resolve(strict=True) if args.rtk else None)
