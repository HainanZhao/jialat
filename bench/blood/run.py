"""Compare complete results on the Blood CLI suite corpus. No downloads."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter_ns

from corpus import generate

HERE = Path(__file__).resolve().parent
CASES = {
    "lines": ("rg", "bgrep", ["-j1", "svc-(0[0-9]|1[0-5]).*ms=[89][0-9]{2}", "log50m.txt"],
              "ddf22ccd0ed11ebbf06c36470c816a7ebd2d9a10dd953b90d7ec583e90e2e0d5"),
    "ids": ("jq", "bjq", ["-r", ".[] | select(.status >= 500) | .id", "array15m.json"],
            "745647943717b4cb9ef3e64cd2505667fc128c9a070896a1d51ca63c21d8b625"),
}


def bench(case, args, root, work):
    rival, blood, argv, expected = CASES[case]
    dest = work / (case + ".txt")
    commands = {
        "jialat": [args.jialat, HERE / (case + ".jlt"), "--root", root, "--write-root", work,
                   "--allow-create", "--allow", "repo.read,out.create", "--require-permissions"],
        rival: [getattr(args, rival), *argv],
    }
    if getattr(args, blood):
        commands[blood] = [getattr(args, blood), *argv]
    env = dict(os.environ, LC_ALL="C")
    env.pop("RIPGREP_CONFIG_PATH", None)
    timings = {name: [] for name in commands}

    def run(name):
        cmd = commands[name]
        if dest.exists():
            dest.unlink()
        start = perf_counter_ns()
        if name == "jialat":
            output = subprocess.check_output(cmd, env=env, cwd=root, timeout=90)
        else:
            with dest.open("xb") as file:
                subprocess.run(cmd, env=env, cwd=root, check=True, stdout=file, stderr=subprocess.PIPE, timeout=90)
        ms = (perf_counter_ns() - start) / 1e6
        if name == "jialat" and json.loads(output) != dest.name:
            raise ValueError("unexpected export receipt")
        if hashlib.sha256(dest.read_bytes()).hexdigest() != expected:
            raise ValueError(f"{name} produced different {case}")
        return ms

    for _ in range(args.warmup):
        for name in commands:
            run(name)
    for i in range(args.runs):
        for name in (reversed(commands) if i % 2 else commands):
            timings[name].append(run(name))
    print(case, "complete bytes", dest.stat().st_size)
    for name, samples in timings.items():
        m = median(samples)
        mad = median(abs(t - m) for t in samples)
        print(f"  {name:<8} median {m:.2f} ms   MAD {mad:.2f} ms", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=10)
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument("--jialat", default=HERE.parents[1] / "target/release/jialat")
    for tool in ("rg", "jq", "bgrep", "bjq"):
        parser.add_argument("--" + tool, default=tool if tool in ("rg", "jq") else None)
    args = parser.parse_args()
    if args.runs < 2 or args.runs % 2 or args.warmup < 1:
        parser.error("use an even number of runs and at least one warmup")
    for tool in ("jialat", "rg", "jq", "bgrep", "bjq"):
        path = getattr(args, tool)
        if path:
            binary = shutil.which(str(path))
            if not binary:
                parser.error(f"missing executable for {tool}")
            binary = Path(binary).resolve()
            setattr(args, tool, binary)
            print(subprocess.check_output([binary, "--version"], text=True, timeout=15).splitlines()[0])
    print(f"{args.warmup} warmups and {args.runs} timed runs per command", flush=True)
    with TemporaryDirectory(prefix="jialat blood ") as temp:
        work = Path(temp)
        root = work / "inputs"
        root.mkdir()
        generate(root)
        for case in CASES:
            bench(case, args, root, work)
        # A different question, outside the timed export comparison.
        output = subprocess.check_output(
            [args.jialat, HERE / "triage.jlt", "--root", root, "--allow", "repo.read",
             "--require-permissions"], timeout=90)
        if json.loads(output) != {"requests": 100000, "failures": 9867, "sample": [1, 3, 8]}:
            raise ValueError("incorrect triage result")
        print(f"Read-only triage ({len(output)} bytes including newline)", output.decode().strip())


if __name__ == "__main__":
    main()
