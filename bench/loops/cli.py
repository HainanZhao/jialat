"""Cold start and JSON input costs, measured separately from prepared calls."""
import argparse
import inspect
import json
from pathlib import Path
from statistics import median
import subprocess
import sys
from time import perf_counter_ns

from run import CASES, GROUPS, LINES, inputs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", choices=CASES, help="profile one cold CLI workload")
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    print("type     items    JIALAT ms   Python ms")
    for kind, fn in CASES.items():
        if args.case and kind != args.case:
            continue
        size = 200_000 if kind in (*GROUPS, *LINES, "record", "pick") else 1_000_000
        values = inputs(kind, size)
        expected = fn(values)
        raw = json.dumps({"xs": values}, separators=(",", ":")).encode()
        del values
        script = Path(__file__).resolve().with_name(kind + ".jlt")
        code = ("import json,sys\n" + inspect.getsource(fn)
                + f'\nprint(json.dumps({fn.__name__}(json.load(sys.stdin.buffer)["xs"])))')
        commands = [
            [args.binary.resolve(strict=True), script, "--args", "-", "--allow", "none",
             "--max-steps", str(size)],
            [sys.executable, "-I", "-B", "-S", "-c", code],
        ]
        samples = [[], []]
        for trial in range(6):
            for i in (trial % 2, 1 - trial % 2):
                start = perf_counter_ns()
                p = subprocess.run(commands[i], input=raw, capture_output=True, timeout=60, check=True)
                samples[i].append((perf_counter_ns() - start) / 1e6)
                result = json.loads(p.stdout)
                if type(result) is not type(expected) or result != expected:
                    raise ValueError(f"incorrect {kind} result")
        print(f"{kind:6} {size:7} {median(samples[0]):12.3f} {median(samples[1]):11.3f}", flush=True)


if __name__ == "__main__":
    main()
