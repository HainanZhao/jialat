"""Measure equivalent evidence. Fail if any reader loses or changes a cell."""
import argparse
import json
from pathlib import Path
import shlex
import subprocess
import tempfile
import tiktoken

HERE = Path(__file__).resolve().parent


def fixture(case):
    rows = []
    for i in range(24):
        group = i // 6
        code = ["TS2322", "TS18048", "TS2554", "TS2345"][group]
        message = ['Type "string" is not assignable to type "number".',
                   "'profile' is possibly undefined.", "Expected 2 arguments, but got 1.",
                   "Argument of type 'null' is not assignable to parameter of type 'User'."][group]
        path = f"packages/ui/src/components/Form {group}.tsx"
        if case == "mixed":
            path = f"src/ui/Component{i}.tsx"
            message = f"Property 'field{i}' does not exist on type 'Model{i}'."
            code = f"R{i + 100}"
        rows.append(dict(path=path, line=10 + i*3, column=i % 5 + 1, code=code,
                         message=message, severity="warning" if i % 6 == 0 else "error"))
    return rows


def parse_table(text):
    table = json.loads(text)
    rows = []
    for group in table["groups"]:
        for cells in group["rows"]:
            if len(cells) != len(table["columns"]):
                raise ValueError("missing column")
            rows.append({**group["fields"], **dict(zip(table["columns"], cells))})
    return rows


def implementations(args):
    yield "JIALAT", "jia", args.binary, "jialat", "run diagnose.jia --root ."
    yield "Python", "py", args.python, "python3", "diagnose.py"
    yield "TypeScript", "ts", args.node, "node", "diagnose.ts"


def main(args):
    enc = tiktoken.get_encoding("o200k_base")
    def tokens(text):
        return len(enc.encode_ordinary(text))
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        for case in ["repeated", "mixed"]:
            rows = fixture(case)
            expected = [row for row in rows if row["severity"] == "error"]
            (work / "diagnostics.json").write_text(json.dumps(rows))
            results = {}
            for mode in ("json", "columns", "table"):
                for lang, ext, exe, name, call in implementations(args):
                    source = (HERE / f"diagnose.{ext}").read_text()
                    if mode == "columns":
                        if ext == "jia":
                            continue
                        render = {
                            "py": 'keys = sorted(errors[0])\nprint(json.dumps([keys, *[[row[k] for k in keys] for row in errors]], separators=(",", ":")))',
                            "ts": 'const keys = Object.keys(errors[0]).sort()\nconsole.log(JSON.stringify([keys, ...errors.map((row: Record<string, unknown>) => keys.map(k => row[k]))]))',
                        }
                        source = source.rstrip().rsplit("\n", 1)[0] + "\n" + render[ext] + "\n"
                    if mode == "table":
                        if ext == "jia":
                            call += " --compact"
                        else:
                            source = source.rstrip().rsplit("\n", 1)[0] + "\n\n" + (HERE / f"table.{ext}").read_text()
                    (work / f"diagnose.{ext}").write_text(source)
                    command = [exe, *shlex.split(call)]
                    child = subprocess.run(command, cwd=work, capture_output=True, timeout=30, check=True)
                    if child.stderr:
                        raise ValueError(child.stderr)
                    text = child.stdout.decode().replace("\r\n", "\n")
                    decoded = parse_table(text) if mode == "table" else json.loads(text)
                    if mode == "columns":
                        keys, *records = decoded
                        decoded = [dict(zip(keys, row)) for row in records]
                    if decoded != expected:
                        raise ValueError((case, mode, lang, "data mismatch"))
                    results[lang,mode] = (tokens(source), tokens(name+" "+call+"\n"), tokens(text))
            print(case, len(expected), "rows (source, command, stdout)")
            for k, counts in results.items():
                print(*k, *counts, "total", sum(counts))


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("binary", type=lambda name: str(Path(name).resolve(strict=True)))
    p.add_argument("--python", default="python3")
    p.add_argument("--node", default="node")
    main(p.parse_args())
