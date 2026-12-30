"""Independent oracle for prepared CLI programs. No agent sessions or network."""
import argparse
from functools import lru_cache
import hashlib
from importlib.metadata import version
import json
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
GUIDE = HERE.parents[1] / "integrations/agent.md"
FIXTURE_SIZES = (0, 2048)
GRANTS = {"startup": "none", "errors": "repo.read", "delay": "repo.read",
          "missing": "repo.read,repo.exists"}


@lru_cache(maxsize=1)
def tokenizer():
    import tiktoken
    return tiktoken.get_encoding("o200k_base")


def tokens(text):
    return len(tokenizer().encode_ordinary(text))


def file_digest(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def manifest_digest(items):
    return hashlib.sha256(json.dumps(items, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def fixture_digest(root):
    files = {}
    for path in root.iterdir():
        if path.is_symlink() or not path.is_file():
            raise ValueError("unexpected fixture entry")
        files[path.name] = file_digest(path)
    return manifest_digest(files)


def fixture(root, n):
    logs = ["ERROR task" if i % 11 == 0 else "INFO no ERROR" for i in range(n)]
    times = [(i * 37) % 201 for i in range(n)]
    names = [f"report-{i}.txt" for i in range(min(n, 64))]
    for filename, lines in [("build.log", logs), ("times.txt", map(str, times)),
                            ("manifest.txt", names)]:
        (root / filename).write_bytes("".join(s + "\n" for s in lines).encode())
    for name in names[::3]:
        (root / name).touch()
    return {"startup": 42, "errors": (n + 10) // 11,
            "delay": sum(max(0, t - 100) for t in times),
            "missing": len(names) - len(names[::3])}


def script(engine, task, husk_dir):
    ext = {"jialat": "jlt", "python": "py", "monty": "py", "bash": "sh", "husk": "husk"}[engine]
    return (husk_dir if engine == "husk" else HERE) / f"{task}.{ext}"


def inputs(engines, husk_dir):
    runtimes = {key: file_digest(Path(path)) if path else None for key, path in engines.items()}
    programs = {}
    for engine in engines:
        for task in GRANTS:
            path = script(engine, task, husk_dir)
            programs[f"{engine}/{task}"] = file_digest(path) if path.is_file() else None
    return dict(judge=file_digest(Path(__file__)), guide=file_digest(GUIDE),
                runtimes=runtimes, programs=programs)


def program(engine, exe, task, root, husk_dir):
    src = script(engine, task, husk_dir)
    if not exe or not src.is_file():
        return None
    cmd = [exe]
    if engine == "monty" and task != "startup":
        cmd += ["--mount", f"{root}::/data::ro"]
    if engine == "husk":
        cmd += ["run"]
    cmd.append(str(src))
    if engine == "jialat":
        cmd += ["--allow", GRANTS[task]]
        if task != "startup":
            cmd += ["--root", "."]
    return cmd, tokens(src.read_text(encoding="utf-8"))


def measure(cmd, root, answer):
    start = time.perf_counter_ns()
    result = subprocess.run(cmd, cwd=root, capture_output=True, timeout=15,
                            stdin=subprocess.DEVNULL, env={"PATH": ""})
    ms = (time.perf_counter_ns() - start) / 1e6
    out, err = result.stdout.decode(), result.stderr.decode()
    exact = out in (str(answer), f"{answer}\n", f"{answer}\r\n")
    return {"ms": ms, "stdout": tokens(out), "stderr": tokens(err),
            "exit": result.returncode, "correct": result.returncode == 0 and exact}


def main():
    cli = argparse.ArgumentParser()
    cli.add_argument("--jialat", default="target/release/jialat")
    cli.add_argument("--monty", default="monty")
    cli.add_argument("--husk", help="path to a verified husk.sh executable")
    cli.add_argument("--husk-dir", type=Path, default=HERE)
    cli.add_argument("--rounds", type=int, default=7)
    cli.add_argument("--require-all", action="store_true")
    cli.add_argument("--expect-inputs", help="require the inputsSha256 from a previous report")
    args = cli.parse_args()
    if args.rounds < 1:
        cli.error("rounds must be positive")
    engines = {}
    for engine, name in [("jialat", args.jialat), ("python", sys.executable),
                         ("bash", "bash"), ("monty", args.monty), ("husk", args.husk)]:
        path = shutil.which(name) if name else None
        engines[engine] = str(Path(path).absolute()) if path else None
    if not engines["jialat"]:
        cli.error("build JIALAT first")
    husk_dir = args.husk_dir.resolve()
    pinned = inputs(engines, husk_dir)
    versions = {k: subprocess.check_output([p, "--version"], text=True, timeout=10).splitlines()[0]
                if p else "unavailable" for k, p in engines.items()}
    discovery = {name: tokens(subprocess.check_output([engines["jialat"], "tools", *flags],
                                                      text=True, timeout=10))
                 for name, flags in [("catalog", []), ("index", ["--index"]),
                                     ("method", ["repo.read"])]}
    discovery["guide"] = tokens(GUIDE.read_text(encoding="utf-8"))
    failed, incomplete = False, False
    with tempfile.TemporaryDirectory() as folder:
        fixtures = {}
        for n in FIXTURE_SIZES:
            root = Path(folder).resolve() / str(n)
            root.mkdir()
            fixtures[n] = (root, fixture(root, n), fixture_digest(root))
        evidence = dict(**pinned, fixtures={str(n): f[2] for n, f in fixtures.items()},
                        tokenizerVersion="tiktoken " + version("tiktoken"), rounds=args.rounds)
        fingerprint = manifest_digest(evidence)
        if args.expect_inputs is not None and args.expect_inputs != fingerprint:
            cli.error("benchmark inputs differ from expected digest")
        print(json.dumps(dict(versions=versions, tokenizer="o200k_base", discovery=discovery,
                              inputs=evidence, inputsSha256=fingerprint)))
        for n, (root, answers, digest) in fixtures.items():
            for task, answer in answers.items():
                programs = {}
                for engine, exe in engines.items():
                    pair = program(engine, exe, task, root, husk_dir)
                    if pair:
                        programs[engine] = pair
                    else:
                        incomplete = True
                        print(json.dumps(dict(engine=engine, task=task, rows=n,
                                              unavailable="program" if exe else "runtime")))
                samples = {key: [] for key in programs}
                order = list(programs)
                for _ in range(args.rounds if n else 1):
                    for key in order:
                        samples[key].append(measure(programs[key][0], root, answer))
                        if fixture_digest(root) != digest:
                            cli.error(f"{key} changed the {task} fixture")
                    order = order[1:] + order[:1]
                for engine, runs in samples.items():
                    ok = all(r["correct"] for r in runs)
                    failed |= not ok
                    summary = {key: round(statistics.median(r[key] for r in runs), 3)
                               for key in ("ms", "stdout", "stderr")}
                    print(json.dumps(dict(task=task, rows=n, engine=engine, correct=ok,
                                          runs=len(runs), source=programs[engine][1],
                                          exits=sorted({r["exit"] for r in runs}), **summary)))
    if inputs(engines, husk_dir) != pinned:
        cli.error("benchmark inputs changed during execution")
    return int(failed or (args.require_all and incomplete))


if __name__ == "__main__":
    sys.exit(main())
