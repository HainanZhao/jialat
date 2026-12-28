"""Fresh CLI invocations with checked answers. Only the driver imports tiktoken."""
import argparse
import json
import os
from pathlib import Path
import platform
import random
import shlex
import shutil
from statistics import median
import subprocess
import tempfile
from time import perf_counter_ns
import tiktoken

HERE = Path(__file__).resolve().parent
LANGS = ("JIALAT", "Python", "TypeScript", "Stripped")
CASES = ("disk", "files", "search", "squares", "filter")


def fixtures(work):
    hits = large = 0
    for i in range(512):
        folder = work / "src" / f"d {i % 16}"
        folder.mkdir(parents=True, exist_ok=True)
        n = (i % 5 + 1) * 100
        text = "ERROR ERROR\nOK\n" * n
        (folder / f"{i}.ts").write_bytes(text.encode())
        hits += 2 * n
        large += len(text) >= 4096
    (folder / "excluded.js").write_bytes(b"ERROR" * 1000)
    rng = random.Random(42)
    values = [rng.randrange(1024) / 4 for _ in range(1_000_000)]
    (work / "values.json").write_text(json.dumps(values, separators=(",", ":")))
    return dict(disk=shutil.disk_usage(work).free > 1073741824, files=large, search=hits,
                squares=sum(x*x for x in values), filter=sum(x > 100 for x in values))


def tokens(text):
    return {name: len(tiktoken.get_encoding(name).encode_ordinary(text))
            for name in ("o200k_base", "cl100k_base")}


def prepare(work, case, args):
    # A one-expression JIALAT file is the exact text sent to eval.
    base = HERE
    jia = (base / f"{case}.jia").read_text()
    py, ts = [(HERE / f"{case}.{ext}").read_text() for ext in ("py", "ts")]
    for ext, text in (("py", py), ("ts", ts), ("jia", jia)):
        (work / f"{case}.{ext}").write_text(text)
    strip = 'const fs=require("node:fs");process.stdout.write(require("node:module").stripTypeScriptTypes(fs.readFileSync(0,"utf8")))'
    js = subprocess.check_output([args.node, "--no-warnings", "-e", strip], input=ts, text=True)
    (work / f"{case}.mjs").write_text(js)
    call = ["run", f"{case}.jia"] if "task " in jia else ["eval", jia.rstrip("\n")]
    grant = ["--os"] if case == "disk" else ["--root", "."]
    commands = [[args.binary, *call, *grant], [args.python, f"{case}.py"],
                [args.node, f"{case}.ts"], [args.node, f"{case}.mjs"]]
    return {lang: (cmd, src) for lang, cmd, src in zip(LANGS, commands, [jia, py, ts, ts])}


def main():
    p = argparse.ArgumentParser()
    p.add_argument("binary", type=lambda path: str(Path(path).resolve(strict=True)))
    p.add_argument("--node", default="node")
    p.add_argument("--python", default="python3")
    p.add_argument("--rounds", type=int, default=11)
    p.add_argument("--output", type=Path, default=None,
                   help="optional sample path, e.g. for an independent rerun")
    args = p.parse_args()
    if args.rounds < 1:
        p.error("--rounds must be positive")
    env = {k: v for k, v in os.environ.items() if k not in
           ("NODE_OPTIONS", "NODE_COMPILE_CACHE", "PYTHONPATH", "PYTHONHOME")}
    meta = dict(os=platform.platform(), tiktoken=tiktoken.__version__, rounds=args.rounds,
                versions={name: subprocess.check_output(
                    [binary, "--version"], text=True, env=env).strip()
                    for name, binary in zip(LANGS, (args.binary, args.python, args.node))})
    print(meta, flush=True)
    with tempfile.TemporaryDirectory(prefix="jia bench ") as temp:
        work = Path(temp)
        expected = fixtures(work)
        runs = {(case, lang): entry for case in CASES
                for lang, entry in prepare(work, case, args).items()}
        results = {case: {lang: dict(ms=[], source=tokens(runs[case, lang][1]))
                          for lang in LANGS} for case in CASES}
        rng = random.Random(7)
        for i in range(args.rounds + 1):
            order = list(runs)
            rng.shuffle(order)
            for case, lang in order:
                cmd, _ = runs[case, lang]
                start = perf_counter_ns()
                proc = subprocess.run(cmd, cwd=work, capture_output=True, env=env, timeout=30)
                elapsed = (perf_counter_ns() - start) / 1e6
                if proc.returncode:
                    raise RuntimeError((cmd, proc.stderr))
                output = proc.stdout.decode()
                # Python prints capitalized bool literals.
                actual = json.loads(output.lower() if case == "disk" else output)
                if actual != expected[case] or isinstance(actual, bool) != (case == "disk"):
                    raise ValueError((case, lang, expected[case], output))
                row = results[case][lang]
                if i == 0:
                    name = {"JIALAT": "jialat", "Python": "python3"}.get(lang, "node")
                    command = shlex.join([name, *cmd[1:]]) + "\n"
                    # An eval argv already contains its program. Saved scripts need
                    # their source plus the short command that calls the file.
                    parts = [command, output, proc.stderr.decode()]
                    if cmd[1] != "eval":
                        parts.append(runs[case, lang][1])
                    cost = {key: sum(tokens(piece)[key] for piece in parts)
                            for key in row["source"]}
                    row.update(command=command, exchange=cost,
                               stdout=output, stderr=proc.stderr.decode(),
                               output=tokens(output), diagnostics=tokens(proc.stderr.decode()))
                else:
                    if output != row["stdout"] or proc.stderr.decode() != row["stderr"]:
                        raise ValueError("unstable output")
                    row["ms"].append(round(elapsed, 4))
        for case in CASES:
            print(case, end=" ")
            for lang, row in results[case].items():
                row["median_ms"] = round(median(row["ms"]), 2)
                print(lang, row["median_ms"], row["source"]["o200k_base"], end=" | ")
            print()
        target = args.output or HERE / "samples.json"
        target.write_text(json.dumps(dict(meta=meta, results=results), indent=2)+"\n")


if __name__ == "__main__":
    main()
