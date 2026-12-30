"""Compare multi-step saved tasks and validate every report outside the timer."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import random
import shlex
import shutil
from statistics import median
import subprocess
import tempfile
from time import perf_counter_ns

from run import HERE, LANGS, tokens, tiktoken

SUITE = HERE / "workflows"
ROOT = HERE.parents[1]
CASES = ("audit", "assets", "triage", "triage-large", "latency")


def save(path, data):
    path.write_text(json.dumps(data, separators=(",", ":")), encoding="utf8")


def fixture(work, case, root, audit_scope="checkout"):
    """Return expected stdout, any artifact to check, and input details."""
    (work / "out").mkdir()
    if case == "audit":
        if audit_scope == "fixture":
            # A fully shareable corpus with literal matches on both sides
            # of the configured limits. Every engine gets the same files.
            (work / "src" / "nested").mkdir(parents=True)
            for i in range(24):
                body = ["fn check() {}", "// unwrap()"]
                if i % 5 == 0:
                    body.append("// unsafe {")
                if i % 7 == 0:
                    body.append("// unreachable!( ignored branch")
                if i == 0:
                    body.append("// TODO FIXME FIXME")
                (work / "src" / "nested" / f"file_{i:02}.rs").write_bytes(
                    ("\n".join(body) + "\n").encode()
                )
        else:
            for src in (root / "src").rglob("*.rs"):
                if src.is_file() and not src.is_symlink():
                    dest = work / src.relative_to(root)
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(src, dest)
        paths = sorted((work / "src").rglob("*.rs"))
        if not paths:
            raise ValueError("source tree has no Rust files")
        rules = {"unwrap()": 10, "unsafe {": 2, "todo!(": 0, "panic!(": 0,
                 "unreachable!(": 5, "dbg!(": 0, "FIXME": 0, "TODO": 0}
        save(work / "policy.json", [dict(literal=k, limit=v) for k, v in rules.items()])
        blob = b"\n".join(p.read_bytes() for p in paths)
        counts = {k: blob.count(k.encode()) for k in rules}
        return (dict(rules=len(rules), hits=sum(counts.values()),
                     over=sum(n > rules[k] for k, n in counts.items())), None,
                dict(scope=audit_scope, files=len(paths), counts=counts,
                     sha256=hashlib.sha256(blob).hexdigest()))
    if case == "assets":
        save(work / "budget.json", dict(perFile=65536, total=33554432))
        expected = []
        total = 0
        rng = random.Random(17)
        for i in range(1200):
            folder = work / "build" / f"chunk {i % 24:02}"
            folder.mkdir(parents=True, exist_ok=True)
            name = folder / f"app-{i:04}.js"
            size = 65536 if i % 40 == 0 else rng.randrange(4096, 80000)
            with name.open("wb") as f:
                f.truncate(size)
            total += size
            if size > 65536:
                expected.append(dict(path=name.relative_to(work).as_posix(), bytes=size))
        (folder / "ignored.js.map").write_bytes(b"x" * 100000)
        expected.sort(key=lambda row: row["path"])
        return (dict(bytes=total, oversized=len(expected), blocked=True),
                ("large.json", expected), dict(bundles=1200))
    if case.startswith("triage"):
        n = 2000 if case == "triage" else 100000
        rng = random.Random(13)
        expected = []
        rows = []
        for i in range(n):
            name = f"suite {i % 80}/case-{i}" + (' "π"' if i % 11 == 0 else '')
            failed = rng.randrange(20) == 0
            skip = rng.randrange(7) == 0
            attempts = rng.randint(1, 3) if failed else 1
            if failed and not skip and attempts in (1, 2):
                expected.append(name)
            rows.append(dict(name=name, status="failed" if failed else "passed",
                             attempts=attempts, quarantined=skip))
        save(work / "tests.json", rows)
        return (dict(tests=n, rerun=len(expected)), ("rerun.json", expected),
                dict(rows=n, bytes=(work / "tests.json").stat().st_size))
    (work / "metrics").mkdir()
    services = []
    rng = random.Random(91)
    missed = excess = failing = 0
    for i in range(20):
        name = f"service-{i:02}"
        limit = 50 + 10 * (i % 5)
        allowed = 250
        services.append(dict(name=name, limit=limit, allowed=allowed))
        # Work in integer quarter milliseconds for an independent exact oracle.
        count = 0
        values = []
        for _ in range(25000):
            ticks = rng.randrange(limit * 4 + 1)
            if rng.randrange(1000) < i + 1:
                ticks = 4 * limit + rng.randint(1, 1000)
                count += 1
                excess += ticks - 4 * limit
            values.append(ticks / 4)
        missed += count
        failing += int(count > allowed)
        save(work / "metrics" / (name + ".json"), values)
    save(work / "services.json", services)
    return (dict(misses=missed, failing=failing, excessMs=excess / 4), None,
            dict(services=20, values=500000))


def programs(work, case, args, write):
    stem = case.split("-")[0]
    for suffix in ("jlt", "py", "ts"):
        filename = f"{stem}.{suffix}"
        shutil.copyfile(SUITE / filename, work / filename)
    strip = 'process.stdout.write(require("node:module").stripTypeScriptTypes(require("node:fs").readFileSync(0,"utf8")))'
    js = subprocess.check_output([args.node, "--no-warnings", "-e", strip],
                                 input=(work / f"{stem}.ts").read_bytes())
    (work / f"{stem}.mjs").write_bytes(js)
    calls = [[args.binary, f"{stem}.jlt", "--root", "."] + (["--write-root", "out"] if write else []),
             [args.python, f"{stem}.py"], [args.node, f"{stem}.ts"], [args.node, f"{stem}.mjs"]]
    result = {}
    for lang, call, suffix, exe in zip(LANGS, calls, ("jlt", "py", "ts", "ts"),
                                       ("jialat", "python3", "node", "node")):
        text = (work / f"{stem}.{suffix}").read_text()
        command = shlex.join([exe, *call[1:]]) + "\n"
        result[lang] = (call, dict(command=command, source=tokens(text), invocation=tokens(command), ms=[]))
    return result


def check(work, expected, report, proc, key):
    out = work / "out"
    paths = list(out.iterdir())
    if (key == ("audit", "JIALAT") and proc.returncode == 1 and not proc.stdout
            and not paths and report is None):
        error = json.loads(proc.stderr)
        if (isinstance(error, dict) and error.get("phase") == "execute"
                and isinstance(error.get("error"), str)
                and "incomplete search (" in error["error"]):
            return "refused"
    if proc.returncode or proc.stderr:
        raise ValueError((key, proc.returncode, "unexpected process error"))
    actual = json.loads(proc.stdout)
    if actual != expected or any(isinstance(actual[k], bool) != isinstance(v, bool) for k, v in expected.items()):
        raise ValueError((proc.args, proc.returncode, proc.stderr, proc.stdout, expected))
    if report:
        path = out / report[0]
        if paths != [path] or json.loads(path.read_bytes()) != report[1]:
            raise ValueError((proc.args, "artifact mismatch"))
        path.unlink()
    elif paths:
        raise ValueError((proc.args, "unexpected write"))
    return "ok"


def run(args):
    env = {k: v for k, v in os.environ.items() if k not in
           ("NODE_OPTIONS", "NODE_COMPILE_CACHE", "PYTHONPATH", "PYTHONHOME")}
    meta = dict(rounds=args.rounds,
                tokenizer=dict(library="tiktoken", version=tiktoken.__version__, encoding="o200k_base"),
                versions={lang: subprocess.check_output([exe, "--version"], text=True, env=env).strip()
                          for lang, exe in zip(LANGS, (args.binary, args.python, args.node))})
    print(meta, flush=True)
    results = {}
    complete = True
    with tempfile.TemporaryDirectory(prefix="jia workflows ") as temp:
        runs = {}
        for case in CASES:
            work = Path(temp) / case
            work.mkdir()
            expected, report, inputs = fixture(work, case, args.root, args.audit_scope)
            results[case] = dict(expected=expected, inputs=inputs, runs={})
            for lang, (cmd, row) in programs(work, case, args, bool(report)).items():
                results[case]["runs"][lang] = row
                runs[case, lang] = work, cmd, expected, report, row
        rng = random.Random(70)
        for i in range(args.rounds + 1):
            order = list(runs)
            rng.shuffle(order)
            for key in order:
                work, cmd, expected, report, row = runs[key]
                if row.get("status") == "refused":
                    continue
                start = perf_counter_ns()
                proc = subprocess.run(cmd, cwd=work, capture_output=True, env=env, timeout=30)
                ms = (perf_counter_ns() - start) / 1e6
                status = check(work, expected, report, proc, key)
                if not i:
                    output = proc.stdout.decode()
                    row.update(status=status, exit=proc.returncode, stdout=output,
                               output=tokens(output), diagnostics=tokens(proc.stderr.decode()))
                    row["exchange"] = {k: sum(row[p][k] for p in ("source", "invocation", "output", "diagnostics"))
                                       for k in row["source"]}
                    if status == "refused":
                        complete = False
                else:
                    if status != row["status"] or proc.stdout.decode() != row["stdout"]:
                        raise ValueError("unstable stdout")
                    row["ms"].append(round(ms, 4))
        for case, result in results.items():
            print(case, end=" ")
            for lang, row in result["runs"].items():
                row["median_ms"] = round(median(row["ms"]), 2) if row["status"] == "ok" else None
                timing = row["median_ms"] if row["status"] == "ok" else "refused"
                print(lang, timing, row["source"]["o200k_base"], row["exchange"]["o200k_base"], end=" | ")
            print()
    totals = {}
    for lang in results[CASES[0]]["runs"]:
        sources = {}
        calls = solved = 0
        for case, result in results.items():
            row = result["runs"][lang]
            sources[case.split("-")[0]] = row["source"]["o200k_base"]
            calls += sum(row[field]["o200k_base"] for field in ("invocation", "output", "diagnostics"))
            solved += row["status"] == "ok"
        source = sum(sources.values())
        totals[lang] = dict(solved=solved, source=source, calls=calls, total=source + calls)
    print("o200k_base", totals)
    data = dict(meta=meta, complete=complete, results=results, totals=totals)
    args.output.write_text(json.dumps(data, indent=2) + "\n")
    if not complete:
        raise SystemExit("Incomplete comparison. Refusals count toward tokens and have no timing.")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("binary", type=lambda path: str(Path(path).resolve(strict=True)))
    p.add_argument("--node", default="node")
    p.add_argument("--python", default="python3")
    p.add_argument("--rounds", type=int, default=11)
    p.add_argument("--root", type=Path, default=ROOT)
    p.add_argument("--audit-scope", choices=("checkout", "fixture"), default="checkout",
                   help="use the actual checkout or a deterministic synthetic audit corpus")
    p.add_argument("--output", type=Path, default=SUITE / "samples.json")
    args = p.parse_args()
    if args.rounds < 1:
        p.error("rounds must be positive")
    run(args)
