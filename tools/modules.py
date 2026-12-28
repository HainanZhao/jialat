"""Prototype typed modules and a transport-independent MCP tools adapter."""
from copy import deepcopy
from itertools import count
import json
import re

PRIMITIVES = {"string": str, "bool": bool, "int": int}
JSON_TYPES = {"string": "string", "bool": "boolean", "int": "integer"}


class ModuleError(Exception):
    def __init__(self, code, detail=""):
        self.code = code
        super().__init__(f"{code}: {detail}" if detail else code)


def require(ok, code, detail=""):
    if not ok:
        raise ModuleError(code, detail)


def identifier(name, upper=False):
    prefix = "[A-Z]" if upper else "[a-z]"
    require(isinstance(name, str) and re.fullmatch(prefix + "[A-Za-z0-9]*", name),
            "InvalidName", name)


def unique_object(pairs):
    data = {}
    for key, value in pairs:
        require(key not in data, "DuplicateKey", key)
        data[key] = value
    return data


def describe(fields):
    return ", ".join(f"{k}: {v}" for k, v in fields.items())


class Module:
    """A small contract vocabulary. Arguments are closed, required, named fields."""
    @classmethod
    def load(cls, path):
        try:
            return cls(json.loads(path.read_text(encoding="utf8"), object_pairs_hook=unique_object))
        except (ValueError, RecursionError) as exc:
            raise ModuleError("InvalidJSON", str(path)) from exc

    def __init__(self, spec):
        require(type(spec) is dict and set(spec) == {"name", "version", "types", "methods"},
                "InvalidContract")
        self.name, self.version = spec["name"], spec["version"]
        identifier(self.name, upper=True)
        require(type(self.version) is str and self.version.strip(), "MissingVersion")
        require(type(spec["types"]) is dict and type(spec["methods"]) is dict
                and spec["methods"], "InvalidContract")
        require(self.name not in spec["types"], "NameConflict", self.name)
        self.types = deepcopy(spec["types"])
        self.methods = deepcopy(spec["methods"])
        for name, fields in self.types.items():
            identifier(name, upper=True)
            self.check_fields(fields)
        for name, method in self.methods.items():
            identifier(name)
            require(type(method) is dict and set(method) == {"inputs", "returns"},
                    "InvalidMethod", name)
            self.check_fields(method["inputs"])
            require(type(method["returns"]) is str, "UnsupportedType", name)
        # Bound work even for short contracts with exponentially nested records.
        self._remaining = 10000
        for name in self.types:
            self.schema(name)
        self.schemas = {
            name: dict(inputSchema=self.record(method["inputs"]),
                       outputSchema=self.schema(method["returns"]))
            for name, method in self.methods.items()
        }

    @staticmethod
    def check_fields(fields):
        require(type(fields) is dict, "InvalidFields")
        for name, kind in fields.items():
            identifier(name)
            require(type(kind) is str, "UnsupportedType", name)

    def record(self, fields, stack=()):
        properties = {name: self.schema(kind, stack) for name, kind in fields.items()}
        return {"type": "object", "properties": properties,
                "required": list(fields), "additionalProperties": False}

    def schema(self, kind, stack=()):
        self._remaining -= 1
        require(len(stack) < 32 and self._remaining >= 0, "ContractTooLarge")
        if kind.endswith("[]"):
            return {"type": "array", "items": self.schema(kind[:-2], stack + ("[]",))}
        if kind in PRIMITIVES:
            return {"type": JSON_TYPES[kind]}
        require(kind in self.types and kind not in stack, "UnsupportedType", kind)
        return self.record(self.types[kind], stack + (kind,))

    def catalog(self):
        methods = {}
        for key, method in self.methods.items():
            name = f"{self.name}.{key}"
            args, result = method["inputs"], method["returns"]
            methods[name] = dict(signature=f"{name}({describe(args)}): {result} throws ModuleError",
                                 inputs={k: {"type": v} for k, v in args.items()},
                                 returns=result, throws=["ModuleError"])
        types = {name: "{ " + describe(fields) + " }" for name, fields in self.types.items()}
        return methods, types


def validate(schema, value, path):
    kind = schema["type"]
    if kind == "object":
        fields = schema["properties"]
        require(type(value) is dict and value.keys() == fields.keys(), "InvalidShape", path)
        for key, field in fields.items():
            validate(field, value[key], f"{path}.{key}")
    elif kind == "array":
        require(type(value) is list, "InvalidShape", path)
        for index, item in enumerate(value):
            validate(schema["items"], item, f"{path}[{index}]")
    else:
        expected = {"integer": int, "boolean": bool, "string": str}[kind]
        require(type(value) is expected, "InvalidShape", path)
        if kind == "integer":
            require(-(2**63) <= value < 2**63, "InvalidShape", path)


def reachable_types(methods, types):
    definitions = {}
    pending = []
    for method in methods.values():
        pending.append(method["returns"])
        pending.extend(p["type"] for p in method["inputs"].values())
    while pending:
        for key in re.findall(r"\b[A-Z]\w*", pending.pop()):
            if key in types and key not in definitions:
                definitions[key] = types[key]
                pending.append(types[key])
    return definitions


class Binding:
    """The trusted host supplies a provider and grants independently of the manifest."""
    def __init__(self, module, routes, provider):
        # Only the trusted host maps a public method to a provider operation.
        require(type(routes) is dict and routes.keys() <= module.methods.keys(), "UnknownGrant")
        require(all(type(t) is str and t.strip() for t in routes.values()), "InvalidTarget")
        self.name = module.name
        self.grants = frozenset(routes)
        self.tools = {name: dict(name=target, **deepcopy(module.schemas[name]))
                      for name, target in routes.items()}
        self.provider = provider
        provider.bind(deepcopy(list(self.tools.values())))
        methods, types = module.catalog()
        self._methods = {key: method for key, method in methods.items()
                         if key.split(".")[1] in self.grants}
        self._types = reachable_types(self._methods, types)

    def catalog(self):
        return deepcopy((self._methods, self._types))

    def call(self, method, /, **arguments):
        require(method in self.grants, "Denied", method)
        tool = self.tools[method]
        validate(tool["inputSchema"], arguments, "arguments")
        value = self.provider.invoke(tool["name"], deepcopy(arguments))
        validate(tool["outputSchema"], value, "result")
        return deepcopy(value)


def normalized_schema(schema, depth=0):
    """Ignore presentation annotations only at schema nodes, never within field names."""
    require(depth < 32 and type(schema) is dict, "SchemaMismatch")
    out = dict(schema)
    for key in ("title", "description"):
        if type(out.get(key)) is str:
            del out[key]
    if "required" in out:
        names = out["required"]
        require(type(names) is list and all(type(n) is str for n in names), "SchemaMismatch")
        out["required"] = sorted(names)
    if "properties" in out:
        require(type(out["properties"]) is dict, "SchemaMismatch")
        out["properties"] = {k: normalized_schema(v, depth + 1)
                             for k, v in out["properties"].items()}
    if "items" in out:
        out["items"] = normalized_schema(out["items"], depth + 1)
    return out


class MCP:
    """Synchronous complete results only. Exchange is supplied by a trusted host."""
    def __init__(self, exchange):
        self.exchange = exchange
        self.ids = count(1)

    def request(self, method, **params):
        request_id = next(self.ids)
        params["_meta"] = {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "jialat-demo", "version": "0.1"},
            "io.modelcontextprotocol/clientCapabilities": {},
        }
        try:
            response = self.exchange(dict(jsonrpc="2.0", id=request_id, method=method, params=params))
        except (TimeoutError, OSError) as exc:
            raise ModuleError("TransportError", method) from exc
        require(isinstance(response, dict) and response.get("jsonrpc") == "2.0"
                and type(response.get("id")) is int and response["id"] == request_id
                and (("error" in response) != ("result" in response)), "ProtocolError")
        require("error" not in response, "RpcError")
        result = response["result"]
        require(isinstance(result, dict), "ProtocolError")
        require(result.get("resultType") != "input_required", "InputRequired")
        require(result.get("resultType") == "complete", "UnsupportedResult")
        return result

    def bind(self, expected):
        if not expected:
            return
        tools, seen, params = {}, set(), {}
        while True:
            result = self.request("tools/list", **params)
            require(type(result.get("tools")) is list, "ProtocolError")
            for item in result["tools"]:
                require(isinstance(item, dict) and type(item.get("name")) is str, "ProtocolError")
                require(item["name"] not in tools, "DuplicateTool")
                tools[item["name"]] = item
            if "nextCursor" not in result:
                break
            cursor = result["nextCursor"]
            require(type(cursor) is str and cursor not in seen and len(seen) < 99, "BadCursor")
            seen.add(cursor)
            params = {"cursor": cursor}
        for tool in expected:
            remote = tools.get(tool["name"])
            require(remote is not None, "MissingTool", tool["name"])
            for key in ("inputSchema", "outputSchema"):
                actual = json.dumps(normalized_schema(remote.get(key)), sort_keys=True)
                wanted = json.dumps(normalized_schema(tool[key]), sort_keys=True)
                require(actual == wanted,
                        "SchemaMismatch", tool["name"])

    def invoke(self, target, arguments):
        result = self.request("tools/call", name=target, arguments=arguments)
        require(type(result.get("isError", False)) is bool, "ProtocolError")
        require(not result.get("isError"), "ToolFailed", target)
        require("structuredContent" in result, "MissingStructuredContent", target)
        return result["structuredContent"]
