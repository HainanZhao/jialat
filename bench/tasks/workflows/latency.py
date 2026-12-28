import json
from pathlib import Path

services = json.loads(Path("services.json").read_text())
misses = failing = 0
excess = 0.0
for service in services:
    limit = service["limit"]
    with open(f"metrics/{service['name']}.json") as file:
        values = json.load(file)
    late = [v - limit for v in values if v > limit]
    misses += len(late)
    excess += sum(late)
    failing += len(late) > service["allowed"]
print(json.dumps(dict(failing=failing, misses=misses, excessMs=excess), separators=(",", ":")))
