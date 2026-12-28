import json

with open("diagnostics.json") as file:
    rows = json.load(file)
errors = [row for row in rows if row["severity"] == "error"]
print(json.dumps(errors, ensure_ascii=False, separators=(",", ":")))
