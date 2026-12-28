import json

with open("tests.json") as file:
    tests = json.load(file)
names = [t["name"] for t in tests
         if t["status"] == "failed" and not t["quarantined"] and t["attempts"] < 3]
with open("out/rerun.json", "x") as report:
    json.dump(names, report, separators=(",", ":"))
print(json.dumps(dict(tests=len(tests), rerun=len(names)), separators=(",", ":")))
