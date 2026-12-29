"""Host-only helper transport for synthetic trials. Never accept source from the worker."""
import copy
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Union, get_args, get_origin

from ..harness.bridge import METHODS
from ..harness.client import Error, decode
from ..harness.oracle import parse


class Recoverable(Error):
    def __init__(self, code, message):
        super().__init__(dict(phase="execute", error=message))
        self.code = code


def check_json(value, schema, path="$"):
    if get_origin(schema) is list:
        if type(value) is not list:
            raise Error(dict(phase="execute", error=f"{path}: expected array"))
        item, = get_args(schema)
        return [check_json(v, item, f"{path}[{i}]") for i, v in enumerate(value)]
    if get_origin(schema) is Union:
        return None if value is None else check_json(value, get_args(schema)[0], path)
    fields = getattr(schema, "__annotations__", None)
    if fields is not None:
        if type(value) is not dict or value.keys() != fields.keys():
            raise Error(dict(phase="execute", error=f"{path}: expected declared fields"))
        return {k: check_json(value[k], t, f"{path}.{k}") for k, t in fields.items()}
    return decode(value, schema, path)


# Fixed templates use a single host-owned reply file for operations whose
# results could be shortened by the CLI. No worker path selects this target.
BULK = {"repo.read", "repo.files", "git.changed", "tool.run", "issues.search"}
# This fixed source pairs the synthetic issues provider with a local sink.
# Editing it must invalidate the approval until the replacement is reviewed.
REVIEWED_SEARCH = "sha256:4ef8ead44eb076d3c008666a2385c2dafa54215a3a2e9a7a3aae427df152efaf"


def template(name):
    kind, params, expr = METHODS[name]
    alias = name.split(".")[0]
    args = ",".join(p.split(":")[0] for p in params.split(",") if p)
    handle = f"{alias}:{kind}"
    if name == "repo.search":
        # Hit[] is an opaque, bounded preview; encoding it would erase
        # exclusion counts. Count requests have their own checked method.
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
            export.flags[1] = name + ",out.writeJson"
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
            return check_json(parse(raw.encode()), schema)
        except Error as e:
            raise Recoverable("DecodeError", str(e)) from None
        except (ValueError, OverflowError, RecursionError):
            raise Recoverable("DecodeError", "invalid JSON") from None
