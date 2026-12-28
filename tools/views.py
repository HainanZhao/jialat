"""Local experiment with grouped hits and a strict synthetic test adapter."""
from itertools import groupby
import re

from fixture import log
from results import cases, compact, field, render, table


def grouped(rows):
    """Keep consecutive runs in order. Never merge distinct locations."""
    lines = ["path / line:column\tsnippet"]
    for path, hits in groupby(rows, key=lambda hit: hit["path"]):
        lines.append(field(path))
        for snippet, items in groupby(hits, key=lambda hit: hit["snippet"]):
            locations = ",".join(f'{hit["line"]}:{hit["column"]}' for hit in items)
            lines.append(f"  {locations}\t{field(snippet)}")
    return "\n".join(lines)


def byte_cost(text):
    return len(text.encode("utf8"))


def bounded(text, budget, cost):
    if cost(text) > budget:
        raise ValueError("BudgetTooSmall")
    return text


def preview(rows, reference, *, budget=1024, cost=byte_cost, search=False):
    """Select a complete page. The host retains rows under the supplied reference."""
    if not rows:
        return bounded("[]", budget, cost)
    for size in range(min(20, len(rows)), 0, -1):
        page = rows[:size]
        prefix = ""
        if size < len(rows):
            prefix = compact(dict(shown=size, total=len(rows), result=reference)) + "\n"
        if size == 1:
            body = compact(page)
        else:
            body = render(page)[2]
            if search and table(page) and set(page[0]) == {"path", "line", "column", "snippet"}:
                candidate = grouped(page)
                if cost(candidate) < cost(body):
                    body = candidate
        if cost(prefix + body) <= budget:
            return prefix + body
    return bounded(compact(dict(shown=0, total=len(rows), result=reference)), budget, cost)


def tests_view(raw, exit_code, reference, complete=True, *, budget=1024, cost=byte_cost):
    """Recognize only the fixture grammar. Preserve status on a bounded fallback."""
    def fallback():
        meta = dict(status="unknown" if exit_code == 0 else "failed",
                    exitCode=exit_code, complete=complete, log=reference)
        full = compact(meta) + "\n" + raw
        if cost(full) <= budget:
            return full
        return bounded(compact(dict(meta, truncated=True)), budget, cost)

    lines = raw.splitlines()
    footer = re.fullmatch(r"([0-9]{1,12}) passed, ([0-9]{1,12}) failed", lines[-1]) if lines else None
    if not complete or not footer:
        return fallback()
    passed, failed = map(int, footer.groups())
    passes = 0
    failures = []
    for line in lines[:-1]:
        if re.fullmatch(r"PASS .+ \(\d+ ms\)", line):
            passes += 1
        elif line.startswith("FAIL ") and len(line) > 5:
            failures.append(line[5:])
        else:
            return fallback()
    if (passes, len(failures)) != (passed, failed) or not (passed or failed):
        return fallback()
    if (exit_code != 0) != (failed != 0):
        return fallback()
    meta = dict(status="failed" if failed else "passed", exitCode=exit_code,
                passed=passed, failed=failed)
    full = compact(dict(meta, failures=failures, log=reference))
    if cost(full) <= budget:
        return full
    return bounded(compact(dict(meta, log=reference, truncated=True)), budget, cost)


if __name__ == "__main__":
    import tiktoken
    rows = dict(cases())["hits x20"]
    unique = [dict(row, snippet=f"parse(item{i})") for i, row in enumerate(rows)]
    summary = tests_view(log, 1, "run/1")
    print(grouped(rows[:5]))
    print(summary)
    for encoding in ("o200k_base", "cl100k_base"):
        enc = tiktoken.get_encoding(encoding)

        def cost(text):
            return len(enc.encode_ordinary(text))

        print(encoding, "TSV / grouped")
        for label, sample in [("repeated", rows), ("distinct", unique)]:
            print(label, cost(render(sample)[2]), cost(grouped(sample)))
        print("test log / summary", cost(log), cost(summary))
        request = 'output.read("run/1", first: 199, count: 4)'
        follow_up = "\n".join(log.splitlines()[198:202])
        print("summary + request + four lines", cost(summary) + cost(request) + cost(follow_up))
        print("summary + request + full log", cost(summary) + cost('output.read("run/1", count: 202)') + cost(log))
