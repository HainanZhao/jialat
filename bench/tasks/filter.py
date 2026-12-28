import json
with open("values.json") as file:
    values = json.load(file)
print(sum(x > 100 for x in values))
