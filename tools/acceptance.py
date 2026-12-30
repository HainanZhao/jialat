"""Exercise a packaged binary as a child with no tools on PATH. Standard library only."""
import json
import os
from pathlib import Path
import random
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]


def recovery(binary, project, root, env):
    """Exercise a handoff across fresh processes from the actual package."""
    def run(*command, success=True):
        result = subprocess.run([binary, *command], cwd=project, env=env, capture_output=True,
                                timeout=20)
        if result.returncode != (0 if success else 1) or (result.stderr if success else result.stdout):
            raise RuntimeError("unexpected workflow exit or output stream")
        return json.loads(result.stdout if success else result.stderr)

    data, out, journal = root / "inputs", root / "outputs", root / "journal"
    data.mkdir()
    out.mkdir()
    run("journal", "init", journal)
    first, last = root / "prepare.jlt", root / "finish.jlt"
    first.write_text('permissions { repo.read, out.copy }\n'
                     'out.copy(repo.read("request.txt"), "queued.txt")\nreturn true\n')
    last.write_text('permissions { out.writeJson }\nreturn out.writeJson("done.json", 42)\n')
    source = data / "request.txt"
    source.write_bytes(b"original")
    lookup = ["--request-id", "job-1", "--journal", journal]
    options = [first, last, *lookup, "--root", data, "--write-root", out, "--allow-create",
               "--allow", "repo.read,out.copy,out.writeJson", "--pin-reads", "--require-static-writes"]
    plan = run("workflow", "plan", *options)
    options += ["--approve-plan", plan["planId"]]
    source.write_bytes(b"modified")
    run("workflow", "run", *options, success=False)
    if any(out.iterdir()) or any(journal.iterdir()):
        raise RuntimeError("changed input caused an effect")
    source.write_bytes(b"original")
    paused = run("workflow", "run", *options, "--one")
    queued = out / "queued.txt"
    if (paused["status"] != "paused" or paused["completed"] != 1
            or queued.read_bytes() != b"original" or paused != run("receipt", *lookup)):
        raise RuntimeError("invalid checkpoint")
    queued.unlink()
    if run("workflow", "resume", *options) != "done.json" or queued.exists():
        raise RuntimeError("repeated a completed step")
    answer = out / "done.json"
    if json.loads(answer.read_bytes()) != 42:
        raise RuntimeError("wrong workflow output")
    answer.unlink()
    if run("resume", *lookup) != "done.json":
        raise RuntimeError("lost completion")
    run("workflow", "run", *options, success=False)
    if any(out.iterdir()):
        raise RuntimeError("repeat attempt caused an effect")
    print("Workflow handoff, input pin and replay checks passed")


def screened_audit(binary, project, root, env):
    (root / "src" / "rules.rs").write_bytes(b"// TODO use a boundary\n")
    (root / "src" / "contact.rs").write_bytes(b"// FIXME person@example.invalid\n")
    result = subprocess.run(
        [binary, "examples/audit.jlt", "--root", root, "--allow", "repo.search",
         "--require-permissions"], cwd=project, env=env, capture_output=True, timeout=20,
    )
    expected = {"complete": False, "visibleHits": 2, "visibleOver": 2,
                "redactionVisits": 8, "skippedFileVisits": 0}
    if result.returncode or result.stderr or json.loads(result.stdout) != expected:
        raise ValueError("packaged audit did not report the screened counts and exclusions")


def main(binary, project=ROOT):
    env = dict(os.environ, PATH="")
    with TemporaryDirectory(prefix="jialat acceptance ") as temp:
        root = Path(temp)
        recovery(binary, project, root, env)
        (root / "src").mkdir()
        screened_audit(binary, project, root, env)
        (root / "src" / "a file.ts").write_bytes(b"ERROR ERROR\r\nOK\r\n" * 50000)
        rng = random.Random(42)
        values = [rng.randrange(1024) / 4 for _ in range(1000000)]
        (root / "values.json").write_text(json.dumps(values, separators=(",", ":")))
        excess = sum(max(0, v - 100) for v in values)
        del values
        (root / "job.exit").write_bytes(b"17\n")
        (root / "job.log").write_bytes(b"starting\nerror: fixture failed\n" + b"cleanup\n"*200)
        cases = {
            "job summary": (["examples/build.jlt", "--root", temp, "--allow",
                             "repo.read,repo.failures,repo.waitFile", "--require-permissions"],
                            {"exitCode": 17, "failures": [{"line": 2, "text": "error: fixture failed"}],
                             "more": False, "next": ""}),
            "version": (["--version"], None),
            "toolkit": (["examples/find.jlt", "--root", temp,
                         "--args", '{"text":"ERROR"}'], 100000),
            "JIT": (["examples/compute.jlt", "--args", '{"values":[2,3,4]}'], 29),
            "JSON + JIT": (["examples/latency.jlt", "--root", temp,
                            "--args", '{"path":"values.json","limitMs":100}'], excess),
        }
        times = {key: [] for key in cases}
        for _ in range(11):
            order = list(cases)
            rng.shuffle(order)
            for name in order:
                args, expected = cases[name]
                start = perf_counter_ns()
                out = subprocess.run([binary, *args], cwd=project, env=env, capture_output=True,
                                     timeout=30, check=True)
                times[name].append((perf_counter_ns()-start)/1e6)
                if expected is not None and json.loads(out.stdout) != expected:
                    raise ValueError((name, expected, out.stdout))
        for name, samples in times.items():
            print(f"{name}: {median(samples[1:]):.2f} ms")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve(strict=True))
