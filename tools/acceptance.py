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


def main(binary, project=ROOT):
    env = dict(os.environ, PATH="")
    with TemporaryDirectory(prefix="jialat acceptance ") as temp:
        root = Path(temp)
        (root / "src").mkdir()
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
                            {"exitCode": 17, "failures": [{"line": 2, "text": "error: fixture failed\n"}],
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
