"""Count public opening messages and help. Never start a worker or model."""
import argparse
import hashlib
import json
from pathlib import Path

from ..harness.fixtures import TASKS, fixture
from .catalog import progressive, prompt


def measure(binary, count):
    identity = hashlib.sha256(binary.read_bytes()).hexdigest()
    results = {}
    for language in ("jialat", "python"):
        totals = dict(eager=0, initial=0, withTools=0, withBoth=0)
        for task in TASKS:
            case = fixture(task, False)
            opening, pages = progressive(binary, case, language)
            initial = count(opening)
            tools = count("?tools") + count(pages["?tools"])
            guide = count("?guide") + count(pages["?guide"])
            totals["eager"] += count(prompt(binary, case, language))
            totals["initial"] += initial
            totals["withTools"] += initial + tools
            totals["withBoth"] += initial + tools + guide
        results[language] = totals
    if hashlib.sha256(binary.read_bytes()).hexdigest() != identity:
        raise ValueError("runner changed during measurement")
    return dict(tasks=len(TASKS), runner=identity, results=results)


if __name__ == "__main__":
    import tiktoken

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    if tiktoken.__version__ != "0.14.0":
        parser.error("requires tiktoken 0.14.0")
    encoding = tiktoken.get_encoding("o200k_base")
    report = measure(args.binary.resolve(strict=True), lambda text: len(encoding.encode_ordinary(text)))
    print(json.dumps(dict(scope="public prompts only", encoding="o200k_base", **report)))
