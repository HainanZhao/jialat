"""Measure explicit schema usage in prepared scripts without calling a model."""
import argparse
import json
from pathlib import Path
import re
import subprocess

from run import HERE, tokens

ROOT = HERE.parents[1]
WORKFLOWS = tuple(sorted((HERE / "workflows").glob("*.jlt")))
EXAMPLES = ("examples/report.jlt", "examples/triage.jlt", "examples/latency.jlt")


def inventory(path):
    source = path.read_text(encoding="utf-8")
    # The prepared benchmark declares each record type on one line.
    declarations = re.findall(r"^type (\w+) = [^\n]+", source, re.MULTILINE)
    if any(not re.search(rf"repo\.json<{name}(?:\[\])?>", source) for name in declarations):
        raise ValueError(f"unclassified declaration in {path.name}")
    return {"inputSchemas": len(declarations), "sourceTokens": tokens(source)["o200k_base"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", default="7c8158d",
                        help="git revision before the example simplifications")
    args = parser.parse_args()
    baseline = subprocess.check_output(
        ["git", "rev-parse", "--verify", "--end-of-options", f"{args.baseline}^{{commit}}"],
        cwd=ROOT, text=True, timeout=15,
    ).strip()
    examples = {}
    for name in EXAMPLES:
        old = subprocess.check_output(["git", "show", f"{baseline}:{name}"], cwd=ROOT,
                                      timeout=15).decode("utf-8")
        current = (ROOT / name).read_text(encoding="utf-8")
        examples[Path(name).name] = [tokens(s)["o200k_base"] for s in (old, current)]
    print(json.dumps({"encoding": "o200k_base", "baseline": baseline,
                      "workflows": {p.name: inventory(p) for p in WORKFLOWS},
                      "examplesBeforeAfter": examples}, sort_keys=True))


if __name__ == "__main__":
    main()
