import json
from pathlib import Path

budget = json.loads(Path("budget.json").read_text())
total = 0
large = []
for path in sorted(Path("build").rglob("*.js")):
    size = path.stat().st_size
    total += size
    if size > budget["perFile"]:
        large.append(dict(path=path.as_posix(), bytes=size))
with open("out/large.json", "x") as report:
    json.dump(large, report, separators=(",", ":"))
blocked = bool(large) or total > budget["total"]
print(json.dumps(dict(bytes=total, oversized=len(large), blocked=blocked), separators=(",", ":")))
