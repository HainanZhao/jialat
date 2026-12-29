"""Measure byte-for-byte preservation on pinned public source without executing it."""
import argparse
import concurrent.futures
import hashlib
import json
import re
from pathlib import Path
import subprocess
import tarfile
import tempfile
import urllib.request

HERE = Path(__file__).resolve().parent
ARCHIVES = json.loads((HERE / "sources.json").read_text())


def files(cache):
    for spec in ARCHIVES:
        archive = cache / spec["archive"]
        if not archive.exists():
            cache.mkdir(parents=True, exist_ok=True)
            with urllib.request.urlopen(spec["url"], timeout=60) as response:
                archive.write_bytes(response.read())
        if hashlib.sha256(archive.read_bytes()).hexdigest() != spec["sha256"]:
            raise ValueError("source archive checksum mismatch")
        with tarfile.open(archive) as source:
            for entry in source:
                if (entry.isfile() and entry.name.startswith(tuple(spec["paths"]))
                        and entry.name.endswith("." + spec["ext"]) and "/testdata/" not in entry.name
                        and not entry.name.endswith("_test.go")):
                    yield entry.name, source.extractfile(entry).read()


def measure(binary, item, verbose):
    name, data = item
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / "out").mkdir()
        path = Path(name).name
        (root / path).write_bytes(data)
        script = 'return out.copy(repo.read(' + json.dumps(path) + '), "copy")'
        result = subprocess.run([binary, "run", "-", "--root", directory, "--write-root",
                                 root / "out", "--allow-create"], input=script.encode(),
                                capture_output=True, timeout=30)
        changed = result.returncode != 0 or (root / "out/copy").read_bytes() != data
        if result.returncode and json.loads(result.stderr)["phase"] != "privacy":
            raise ValueError("unexpected CLI failure on " + name)
        contact = bool(re.search(rb"[a-zA-Z0-9._+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}", data))
        if contact and result.returncode == 0:
            raise ValueError("source with a contact address was released")
        if changed and verbose:
            category = json.loads(result.stderr).get("category", "blocked") if result.returncode else "redacted"
            print("address" if contact else "ordinary", name, category, flush=True)
        return Path(name).suffix[1:], int(changed), contact


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--cache", type=Path, default=HERE.parents[1] / "target/privacy-lab")
    parser.add_argument("--verbose", action="store_true")
    args = parser.parse_args()
    totals = {}
    overall = {}
    binary = args.binary.resolve(strict=True)
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for language, changed, contact in pool.map(lambda item: measure(binary, item, args.verbose),
                                          files(args.cache)):
            for group in ([overall] if contact else [overall, totals]):
                altered, count = group.get(language, (0, 0))
                group[language] = altered + changed, count + 1
    print("all files (altered or refused, total)", overall)
    for language, (altered, count) in sorted(totals.items()):
        print(f"{language}: {altered}/{count} altered or refused ({100 * altered / count:.3f}%)")
    if {lang: n for lang, (_, n) in overall.items()} != {"go": 286, "py": 227, "rs": 294, "ts": 357}:
        raise ValueError("public sample changed")
    if len(totals) != 4 or any(a * 200 >= n for a, n in totals.values()):
        raise SystemExit(1)
