import json
from pathlib import Path

rules = json.loads(Path("policy.json").read_text())
files = [p.read_text() for p in Path("src").rglob("*.rs")]
hits = over = 0
for rule in rules:
    count = sum(text.count(rule["literal"]) for text in files)
    hits += count
    over += count > rule["limit"]
print(json.dumps(dict(rules=len(rules), hits=hits, over=over), separators=(",", ":")))
