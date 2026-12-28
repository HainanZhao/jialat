"""Compare lossless model-facing views of the same flat typed results."""
import json
import re


def compact(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def table(rows):
    if not rows or not isinstance(rows[0], dict) or not rows[0]:
        return None
    header = list(rows[0])
    if any(not isinstance(key, str) or not re.fullmatch(r"[a-zA-Z_][a-zA-Z_0-9]*", key)
           for key in header):
        return None
    if any(not isinstance(row, dict) or row.keys() != rows[0].keys() for row in rows):
        return None
    for key in header:
        kinds = {type(row[key]) for row in rows if row[key] is not None}
        if len(kinds) > 1 or not kinds <= {str, int, float, bool}:
            return None
        if str in kinds and any(re.search(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]", row[key] or "")
                                for row in rows):
            return None
    return [header, *[[row[key] for key in header] for row in rows]]


def field(value):
    # The schema supplies the column type. Reserve backslash-N for null.
    if not isinstance(value, str):
        return r"\N" if value is None else compact(value)
    return (value.replace("\\", "\\\\").replace("\t", "\\t")
            .replace("\n", "\\n").replace("\r", "\\r"))


def parse_field(text, kind):
    if text == r"\N":
        return None
    if kind != str:
        value = json.loads(text)
        assert type(value) is kind
        return value
    chars = iter(text)
    escapes = {"t": "\t", "n": "\n", "r": "\r", "\\": "\\"}
    return "".join(escapes[next(chars)] if c == "\\" else c for c in chars)


def render(rows):
    data = table(rows)
    if data is None:
        return (compact(rows),) * 3
    header, *values = data
    kinds = [type(next((v for v in column if v is not None), "")) for column in zip(*values)]
    assert all(type(v) is kind or v is None for row in values for v, kind in zip(row, kinds))
    string = "\n".join("\t".join(map(field, row)) for row in [header, *values])
    # Check exact round trips for both shared-header encodings.
    columns, *data = json.loads(compact([header, *values]))
    assert [dict(zip(columns, row)) for row in data] == rows
    first, *lines = string.split("\n")
    assert first.split("\t") == header
    cells = [line.split("\t") for line in lines]
    assert all(len(row) == len(header) for row in cells)
    assert [dict(zip(header, (parse_field(v, k) for v, k in zip(row, kinds))))
            for row in cells] == rows
    return compact(rows[0] if len(rows) == 1 else rows), compact([header, *values]), string


def cases():
    yield "test summary", [dict(status="failed", passed=200, failed=1, log="run/1")]
    hits = [dict(path=f"src/module{i // 5}/parser.ts", line=i * 3 + 1, column=7,
                 snippet="const value = parse(text)") for i in range(100)]
    for n in (1, 5, 20, 100):
        yield f"hits x{n}", hits[:n]
    yield "paths only x20", [dict(path=hit["path"]) for hit in hits[:20]]
    yield "git x20", [dict(path=f"src/file{i}.ts", staged=False, modified=True,
                            original=None if i else "src/old.ts") for i in range(20)]
    yield "escaping", [dict(path="src/a b/猫.ts", line=2, snippet="a\tb\nc\rd"),
                       dict(path='src/"tag".ts', line=4, snippet=r"\N"),
                       dict(path="src/x.ts", line=6, snippet=""),
                       dict(path="src/y.ts", line=8, snippet=None)]


if __name__ == "__main__":
    import tiktoken
    for name in ("o200k_base", "cl100k_base"):
        enc = tiktoken.get_encoding(name)
        print(name, "object(s) / JSON table / escaped TSV")
        for label, rows in cases():
            print(label, *(len(enc.encode_ordinary(v)) for v in render(rows)))
        rows = dict(cases())["hits x20"]
        print("JSON text envelope x20", *(len(enc.encode_ordinary(compact({"text": v})))
                                           for v in render(rows)))
