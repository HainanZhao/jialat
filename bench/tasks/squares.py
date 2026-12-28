import json
with open("values.json") as file:
    values = json.load(file)
print(sum(x * x for x in values))
