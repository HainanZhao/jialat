# Python helper client

Submit one Python 3.9 module defining `solve(client, inputs)`. `inputs` is a dict of the named arguments. The return value is the answer.

```python
from typing import List, Optional, TypedDict

class Step(TypedDict):
    name: str
    ms: int
    owner: Optional[str]

def read_log(client, path):
    lines, after = [], ""
    while True:
        page = client.log(path, after=after, limit=100, finished=True)
        lines += page["lines"]
        if not page["more"]:
            return lines
        after = page["next"]

def solve(client, inputs):
    try:
        steps = client.json(inputs["steps"], List[Step])
    except HelperError as e:  # predefined, no import
        if e.code != "IOError":
            raise
        steps = []  # missing file
    slow = sorted((s for s in steps if s["ms"] > inputs["limit"]),
                  key=lambda s: (-s["ms"], s["name"]))
    errors = [l["line"] for l in read_log(client, inputs["log"])
              if l["text"].startswith("ERROR")]
    saved = client.write_json("slow.json", slow)
    return {"saved": saved, "count": len(slow), "errors": errors}
```

## Decoding

Schemas combine `str`, `int`, `float`, `bool`, `Any`, `List`, `Dict[str, T]`, `Optional`, string `Literal` and TypedDicts. Rows are dicts: `s["ms"]`, not `s.ms`. Declare every key in the file, even unused ones. Missing, extra or duplicate keys and wrong types raise `DecodeError`; `1.0` and `true` are not `int`. `Optional` permits null, not absence: put keys that may be absent in a TypedDict with `total=False`. Names that are not identifiers need `TypedDict("Row", {"my-key": str})`.

Dataclasses and `X | None` fail as schemas (Python 3.9).

## Failures

`HelperError` has `code` and `message`. The code is `"IOError"` for missing files, bad arguments or existing outputs. Catch it only when the task defines a fallback; uncaught errors report useful details. Privacy refusals, ungranted operations and uncertain external calls end the program despite `except`. Call `run`, `test`, `propose`, `search_issues` and `create_issue` once, never in a retry loop.

`write_json` takes a bare `.json` filename and never overwrites. Finish validation first.

## Results

`matches`, `read`, `json`, `files`, `changed` and `search_issues` return everything. File, change and match lists arrive sorted by path; sort explicitly for any other order.

Searches are literal and case-sensitive unless `regex=True`. `search` shows at most 20 hits:

```python
rows = [(h["path"], h["line"], h["text"]) for h in client.matches("deprecated", "docs/**/*.md")]
r = client.search("deprecated")  # r["hits"] have path, line, column, snippet
partial = r["truncated"] or any(
    r.get(k) for k in ("redactions", "sensitiveSkipped", "binarySkipped"))
```

`r["total"]` counts occurrences, not lines, beyond the 20 shown. `matches` and `count` end the program if anything was skipped or redacted.

Globs match whole paths: `**/*.log` includes root, `*.log` is root only.

Log text has no line ending. Use `finished=True` only for closed logs; otherwise `pending` means an unterminated last line was withheld.

A nonzero exit can be useful evidence. Check the `complete` flag before reading either output stream. For incomplete results, report uncertainty instead of assuming success.

Test counts can be `None`; trust `status`.

## Limits

Return plain JSON values with exact types: `2` differs from `2.0`; sets and NaN fail. Answers over 4,096 bytes fail.

Each helper launches a separate process. Prefer a single search to reading every file when the task permits it.

No files, network, subprocesses or environment. Common pure modules import. `fromisoformat` rejects `Z`.
