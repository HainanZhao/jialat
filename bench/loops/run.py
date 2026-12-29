"""Compare prepared JIALAT calls and equivalent Python functions, outside CLI startup."""
import argparse
import json
from pathlib import Path
import platform
from statistics import median
import subprocess
from timeit import Timer

ROOT = Path(__file__).resolve().parents[2]


def positive(xs):
    total = 0
    for x in xs:
        if x > 0:
            total += x
    return total


def count_true(xs):
    total = 0
    for x in xs:
        if x:
            total += 1
    return total


def selected(xs):
    total = 0
    for x in xs:
        if x["keep"]:
            total += x["value"]
    return total


def squares(xs):
    total = 0.0
    for x in xs:
        total += x * x
    return total


def count_errors(xs):
    total = 0
    for x in xs:
        if "ERROR" in x:
            total += 1
    return total


def grouped(xs):
    totals = {}
    for x in xs:
        team = x["team"]
        totals[team] = totals.get(team, 0) + x["value"]
    return totals


def selected_sum(xs):
    kept = []
    for x in xs:
        if x > 0:
            kept.append(x)
    return sum(kept)


def selected_rows(xs):
    kept = []
    for x in xs:
        if x["keep"]:
            kept.append(x)
    return len(kept)


def retained_lines(xs):
    kept = []
    for x in xs:
        if "ERROR" in x:
            kept.append(x)
    return len(kept)


def both_loop(xs):
    total = 0
    for x in xs:
        if "worker" in x and "ERROR" in x:
            total += 1
    return total


def branch_loop(xs):
    total = other = 0
    for x in xs:
        if "ERROR" in x:
            total += 1
        else:
            other += 1
    return total + 2 * other


def capture_loop(xs):
    word = "ERROR"
    total = 0
    for x in xs:
        if word in x:
            total += 1
    return total


def filtered_loop(xs):
    return len([x for x in xs if "ERROR" in x])


def frequency_loop(xs):
    totals = {}
    for x in xs:
        team = x["team"]
        totals[team] = totals.get(team, 0) + 1
    return totals


def conditional_loop(xs):
    totals = {}
    for x in xs:
        if x["value"] >= 0:
            team = x["team"]
            totals[team] = totals.get(team, 0) + x["value"]
    return totals


def alternate_loop(xs):
    total = 0
    for x in xs:
        if not x.endswith("ok") or x.startswith("worker 1 "):
            total += 1
    return total


def selected_loop(xs):
    total = 0
    for x in xs:
        if x["team"] != "team3" and x["value"] >= 0:
            total += x["value"]
    return total


def projected_loop(xs):
    return len([x.endswith("ok") for x in xs])


def length_total(xs):
    total = 0
    for x in xs:
        total += len(x)
    return total


def indexed_sum(xs):
    total = 0
    i = 0
    while i < len(xs):
        total += xs[i]
        i += 1
    return total


def first_field(xs):
    total = 0
    for x in xs:
        if x.split(" ")[0] == "worker":
            total += 1
    return total


LINES = ("lines", "retain", "both", "branch", "capture", "filtered", "alternate", "projected",
         "length", "first")
GROUPS = ("group", "frequency", "conditional", "selected")
CASES = {"int": positive, "bool": count_true, "record": selected, "float": squares,
         "lines": count_errors, "group": grouped, "push": selected_sum, "pick": selected_rows,
         "retain": retained_lines,
         "both": both_loop,
         "branch": branch_loop,
         "capture": capture_loop,
         "filtered": filtered_loop,
         "frequency": frequency_loop,
         "conditional": conditional_loop,
         "alternate": alternate_loop,
         "selected": selected_loop,
         "projected": projected_loop,
         "length": length_total,
         "indexed": indexed_sum,
         "first": first_field,
         }
SIZES = (0, 1000, 100_000, 1_000_000)


def inputs(kind, n):
    values = (i % 100 - 50 for i in range(n))
    if kind == "first":
        return [("worker" if (i % 100) % 3 == 0 else "client") + f" {i % 100} ready"
                for i in range(n)]
    if kind in LINES:
        return [f"worker {i % 100} " + ("ERROR" if i % 5 == 0 else "ok") for i in range(n)]
    if kind in GROUPS:
        return [dict(team=f"team{i % 10}", value=x) for i, x in enumerate(values)]
    if kind in ("record", "pick"):
        return [dict(keep=x % 2 == 0, value=x) for x in values]
    if kind == "bool":
        return [x % 2 == 0 for x in values]
    if kind == "float":
        return list(map(float, values))
    return list(values)


def measure(row):
    fn = CASES[row["kind"]]
    xs = inputs(row["kind"], row["n"])
    expected = fn(xs)
    if expected != row["value"] or type(expected) is not type(row["value"]):
        raise ValueError(f"answer mismatch: {row['kind']} at {row['n']}")
    timer = Timer(lambda: fn(xs))
    count = 1
    while timer.timeit(count) < 0.002 and count < 2048:
        count *= 2
    return round(median(timer.repeat(repeat=5, number=count)) * 1e9 / count)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--from-log", type=Path, help="reuse a saved Rust benchmark run")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--check", action="store_true", help="fail on any loop slower than or tied with Python")
    args = parser.parse_args()
    if args.from_log:
        log = args.from_log.read_text(encoding="utf8")
    else:
        log = subprocess.check_output([
            "cargo", "test", "--release", "--locked", "--bin", "jialat",
            "loop_bench::prepared", "--", "--exact", "--ignored", "--nocapture",
        ], cwd=ROOT, text=True)
    rows = [json.loads(line[5:]) for line in log.splitlines() if line.startswith("LOOP ")]
    if ([(r["kind"], r["n"]) for r in rows] != [(k, n) for k in CASES for n in SIZES]
            or "test result: ok. 1 passed" not in log):
        raise ValueError("incomplete or invalid benchmark")
    misses = []
    for row in rows:
        row["python_ns"] = measure(row)
        if row["n"] and row["ns"] >= row["python_ns"]:
            misses.append([row["kind"], row["n"]])
    if args.json:
        print(json.dumps(dict(python=platform.python_version(), rows=rows, misses=misses)))
    else:
        print(f"Python {platform.python_version()} | medians of five samples | prepared calls")
        print("type     items    JIALAT ms   Python ms   allocations  first ms  decode ms")
        for r in rows:
            print(f"{r['kind']:6} {r['n']:7} {r['ns']/1e6:12.5f} {r['python_ns']/1e6:11.5f}"
                  f" {r['allocations']:13} {r['first_ns']/1e6:9.4f} {r['decode_ns']/1e6:10.4f}")
        print(f"{len(misses)} of {len(CASES)*(len(SIZES)-1)} nonempty cases missed the speed target")
    if args.check and misses:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
