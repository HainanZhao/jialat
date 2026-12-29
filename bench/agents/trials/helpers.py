"""Host-only helper transport for synthetic trials. Never accept source from the worker."""
import copy
import math
from pathlib import Path
from tempfile import TemporaryDirectory

from ..harness.bridge import METHODS as PINNED
from ..harness.client import Error, decode
from ..harness.oracle import parse

DEFAULT_CALLS = 10_000


def call_limit(task):
    return 1 if task in {"D04", "D14", "D15"} else DEFAULT_CALLS


class Recoverable(Error):
    def __init__(self, code, message):
        super().__init__(dict(phase="execute", error=message))
        self.code = code


def mismatch(path, expected):
    return Error(dict(phase="execute", error=f"{path}: expected {expected}"))


def check_json(value, schema, path="$", depth=0):
    """Check a value against a schema from the worker. Raise ValueError if the schema is invalid."""
    if depth > 12:
        raise ValueError("schema nested too deeply")
    if schema == "any":
        return value
    if schema == "float":
        # As in JIALAT, a whole number is a valid float64.
        if type(value) in (int, float) and math.isfinite(value):
            return float(value)
        raise mismatch(path, "float")
    if schema in ("str", "bool", "int"):
        return decode(value, {"str": str, "bool": bool, "int": int}[schema], path)
    if not isinstance(schema, list) or not schema:
        raise ValueError("invalid schema")
    kind, *rest = schema
    if kind == "optional" and len(rest) == 1:
        return None if value is None else check_json(value, rest[0], path, depth+1)
    if kind == "list" and len(rest) == 1:
        if type(value) is not list:
            raise mismatch(path, "array")
        return [check_json(v, rest[0], f"{path}[{i}]", depth+1) for i, v in enumerate(value)]
    if kind == "map" and len(rest) == 1:
        if type(value) is not dict:
            raise mismatch(path, "object")
        return {k: check_json(v, rest[0], f"{path}.{k}", depth+1) for k, v in value.items()}
    if (kind == "enum" and len(rest) == 1 and isinstance(rest[0], list)
            and rest[0] and all(type(v) is str for v in rest[0])):
        if type(value) is str and value in rest[0]:
            return value
        raise mismatch(path, " | ".join(rest[0]))
    if kind == "row" and len(rest) == 2 and isinstance(rest[0], dict):
        fields, required = rest
        if not isinstance(required, list) or not all(
                isinstance(k, str) and k in fields for k in required):
            raise ValueError("invalid required keys")
        if type(value) is not dict:
            raise mismatch(path, "object")
        for key in required:
            if key not in value:
                raise mismatch(f"{path}.{key}", "a value, the field is missing")
        for key in value:
            if key not in fields:
                raise mismatch(path, f"declared fields, found unknown field {key}")
        return {k: check_json(v, fields[k], f"{path}.{k}", depth+1) for k, v in value.items()}
    raise ValueError("invalid schema")


# Give Python every option that a JIALAT script has. The pinned harness keeps
# its own templates, because the reference replay depends on them.
SEARCH = "query:string,pattern:string,regex:bool"
FIND = "repo.search(query,inFiles:pattern,regex:regex)"
EDIT = "path:string,old:string,replacement:string,also:FileEdit[]"
METHODS = {
    **PINNED,
    "git.plan": ("Git", EDIT, "git.plan(path,old,replacement,also:also)"),
    "git.propose": ("Git", EDIT, "git.propose(path,old,replacement,also:also)"),
    "repo.search": ("ReadDir", SEARCH, FIND),
    "repo.search.count": ("ReadDir", SEARCH, FIND + ".count()"),
    "repo.search.all": ("ReadDir", SEARCH, FIND + ".map(h => h)"),
    "git.changed": ("Git", "pattern:string,untracked:bool",
                    "git.changed(pattern,untracked:untracked)"),
    "project.test": ("Project", "targets:string[]?,timeout:int",
                     "project.test(targets:targets,timeoutMs:timeout)"),
}


# Fixed templates use a single host-owned reply file for operations whose
# results could be shortened by the CLI. No worker path selects this target.
BULK = {"repo.read", "repo.files", "git.changed", "tool.run", "issues.search",
        "repo.search.all"}
# This fixed source pairs the synthetic issues provider with a local sink.
# Editing it must invalidate the approval until the replacement is reviewed.
REVIEWED_SEARCH = "sha256:4ef8ead44eb076d3c008666a2385c2dafa54215a3a2e9a7a3aae427df152efaf"


def template(name):
    kind, params, expr = METHODS[name]
    alias = name.split(".")[0]
    args = ",".join(p.split(":")[0] for p in params.split(",") if p)
    handle = f"{alias}:{kind}"
    if name == "repo.search":
        # A returned search is a bounded preview. Encoding it would erase its
        # exclusion counts. Counts and complete lists have their own methods.
        return f"task request({params}) needs {handle} {{ return try {expr} }}"
    helper_args = handle + ("," + params if params else "")
    call = alias + ("," + args if args else "")
    if name in BULK:
        handle += ", reply:WriteDir"
        finish = 'return try reply.writeJson("result.json", envelope)'
    else:
        finish = "return envelope"
    return f"""function fetch({helper_args}):Json throws IOError | EncodeError | DecodeError | ModuleError {{
    let result = try {expr}
    return try json.encode({{value:result}})
}}
task request({params}) needs {handle} {{
    let envelope = fetch({call}) catch err => try json.encode({{failure:err}})
    {finish}
}}"""


class Helpers:
    def __init__(self, host):
        self.host = host

    def bulk(self, name, source, args):
        # Only the host's fixed exporter can write here. Neither the fixture
        # nor a worker-requested write can name the private reply directory.
        with TemporaryDirectory(prefix="reply-", dir=self.host.base) as folder:
            export = copy.copy(self.host)
            export.flags = self.host.flags.copy()
            export.flags[1] = ".".join(name.split(".")[:2]) + ",out.writeJson"
            if "--write-root" in export.flags:
                export.flags[export.flags.index("--write-root")+1] = folder
            else:
                export.flags += ["--write-root", folder]
            if hasattr(export, "limit"):
                export.limit = 2  # one requested operation and its private export
            if name == "issues.search":
                export.flags += ["--reviewed", REVIEWED_SEARCH]
            result = export.invoke(source, args)
            if result.code:
                raise Error(parse(result.err))
            if parse(result.out) != "result.json":
                raise Error(dict(phase="execute", error="missing helper result"))
            return parse((Path(folder)/"result.json").read_bytes())

    def request(self, name, args):
        if name not in METHODS or ".".join(name.split(".")[:2]) not in self.host.case.grants:
            raise Error(dict(phase="authorize", error="operation outside grant"))
        source = template(name)
        if name in BULK:
            reply = self.bulk(name, source, args)
        else:
            result = self.host.invoke(source, args)
            if result.code:
                failure = parse(result.err)
                # An opaque search preview cannot be wrapped in a Json
                # envelope. The read-only search has no dispatch or writes.
                if (name == "repo.search" and failure.get("phase") == "execute"
                        and not failure.get("dispatched")):
                    raise Recoverable("IOError", failure["error"])
                raise Error(failure)
            reply = parse(result.out)
        if name == "repo.search":
            return reply
        if "failure" in reply:
            error = reply["failure"]
            raise Recoverable(error["code"], error["message"])
        return reply["value"]

    def json(self, path, schema):
        raw = self.request("repo.read", dict(path=path))
        try:
            value = parse(raw.encode())
        except (ValueError, OverflowError, RecursionError):
            raise Recoverable("DecodeError", "invalid JSON") from None
        # An invalid schema is a protocol error, not a decoding failure.
        try:
            return check_json(value, schema)
        except Error as e:
            raise Recoverable("DecodeError", str(e)) from None
