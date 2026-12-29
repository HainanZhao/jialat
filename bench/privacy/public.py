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
SAMPLES = {
    "sources": {"go": 286, "py": 227, "rs": 294, "ts": 357},
    "extended": {"go": 223, "py": 883, "rs": 595, "ts": 251},
}


def files(cache, sample="sources"):
    for spec in json.loads((HERE / (sample + ".json")).read_text(encoding="utf8")):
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
        copy = b"" if result.returncode else (root / "out/copy").read_bytes()
        refused = result.returncode != 0
        changed = refused or copy != data
        if result.returncode and json.loads(result.stderr)["phase"] != "privacy":
            raise ValueError("unexpected CLI failure on " + name)
        address = rb"[a-zA-Z0-9._+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}"
        contact = bool(re.search(address, data))
        if re.search(address, copy):
            raise ValueError("source with a contact address was released")
        if changed and verbose:
            diagnostic = json.loads(result.stderr) if result.returncode else {}
            category = diagnostic.get("category", "blocked" if refused else "redacted")
            print("address" if contact else "ordinary", name, diagnostic.get("line", "-"), category, flush=True)
        return Path(name).suffix[1:], int(refused), int(changed and not refused)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--cache", type=Path, default=HERE.parents[1] / "target/privacy-lab")
    parser.add_argument("--verbose", action="store_true")
    parser.add_argument("--sample", choices=SAMPLES, default="sources")
    args = parser.parse_args()
    totals = {}
    binary = args.binary.resolve(strict=True)
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for language, refused, masked in pool.map(lambda item: measure(binary, item, args.verbose),
                                                  files(args.cache, args.sample)):
            row = totals.setdefault(language, [0, 0, 0])
            for i, n in enumerate((refused, masked, 1)):
                row[i] += n
    for language, (refused, masked, count) in sorted(totals.items()):
        print(f"{language}: {refused}/{count} refused ({100 * refused / count:.2f}%), {masked} masked")
    print("total: {}/{} refused, {} masked".format(*(sum(r[i] for r in totals.values()) for i in (0, 2, 1))))
    if {lang: row[2] for lang, row in totals.items()} != SAMPLES[args.sample]:
        raise ValueError("public sample changed")
    # A masked file is still usable. The target covers refusals of clean files.
    if any(refused * 200 >= count for refused, _, count in totals.values()):
        raise SystemExit(1)
