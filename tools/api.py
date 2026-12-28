"""Query signatures directly from toolkit.md, without a compiler or dependencies."""
import argparse
import json
import re
from pathlib import Path

from modules import Module, ModuleError, reachable_types

SPEC = Path(__file__).resolve().parents[1] / "toolkit.md"


def catalog():
    source = SPEC.read_text(encoding="utf8")
    types, methods = {}, {}
    for kind, block in re.findall(r"^```(api|types)\n(.*?)^```", source, re.M | re.S):
        for line in block.splitlines():
            if kind == "types":
                name, body = line.removeprefix("type ").split(" = ")
                if name in types:
                    raise ValueError(name)
                types[name] = body
                continue
            call, result = line.split("): ")
            name, params = call.split("(")
            if name in methods:
                raise ValueError(name)
            result, _, errors = result.partition(" throws ")
            inputs = {}
            for param in params.split(", ") if params else []:
                key, value = param.split(": ")
                t, sep, default = value.partition(" = ")
                inputs[key] = {"type": t}
                if sep:
                    inputs[key]["default"] = json.loads(default)
            methods[name] = dict(signature=line, inputs=inputs, returns=result,
                                 throws=errors.split(" | ") if errors else [])
    return methods, types


def lookup(query, modules=()):
    methods, types = catalog()
    names = set(types) | {key.split(".")[0] for key in methods}
    for module in modules:
        extra, records = module.catalog()
        if module.name in records or names.intersection({module.name, *records}):
            raise ModuleError("NameConflict", module.name)
        names.update({module.name, *records})
        methods.update(extra)
        types.update(records)
    selected = {key: method for key, method in methods.items()
                if not query or query in (key, *key.split("."))}
    if query in types and not selected:
        return {"types": {query: types[query]}}
    if not selected:
        raise KeyError(query)
    return {"methods": selected, "types": reachable_types(selected, types)}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("query", nargs="?", help="Type, method, or Type.method")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--module", action="append", type=Path, default=[], help="Local contract JSON")
    args = parser.parse_args()
    try:
        extensions = [Module.load(path) for path in args.module]
    except (OSError, ModuleError) as exc:
        parser.error(f"Invalid module contract: {exc}")
    try:
        data = lookup(args.query, extensions)
    except ModuleError as exc:
        parser.error(str(exc))
    except KeyError:
        parser.error("Unknown API name. Omit the query to list all signatures.")
    if args.json:
        print(json.dumps(data, separators=(",", ":")))
    else:
        for method in data.get("methods", {}).values():
            print(method["signature"])
        for key, body in data["types"].items():
            print(f"type {key} = {body}")
