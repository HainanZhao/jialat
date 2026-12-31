"""Offline directory and build MCP fixtures for examples/handoff.jlt."""
import hashlib
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve()
VERSION = "2026-07-28"
TEAMS = {"Parser": "compiler"}
BUILDS = {"Parser": [{"id": 81, "passed": True}, {"id": 82, "passed": False}]}


def routes():
    def provider(path, args, method, target):
        return dict(program=sys.executable, args=["-I", "-B", str(path), *args],
                    tools={method: target})

    return dict(name="Release", version="1.0.0", protocolVersion=VERSION, providers=[
        provider(HERE.with_name("issues_server.py"), [], "issue", "get_issue"),
        provider(HERE, ["directory"], "owner", "find_owner"),
        provider(HERE, ["ci"], "builds", "list_builds"),
    ])


def record(**properties):
    return dict(type="object", properties=properties, required=list(properties),
                additionalProperties=False)


def serve(service):
    if service == "directory":
        name = "find_owner"
        output = record(name=dict(type="string"))
    elif service == "ci":
        name = "list_builds"
        output = dict(type="array", items=record(id=dict(type="integer"), passed=dict(type="boolean")))
    else:
        raise ValueError("expected directory or ci")
    tool = dict(name=name, inputSchema=record(component=dict(type="string")), outputSchema=output)
    for line in sys.stdin.buffer:
        request = json.loads(line)
        params = request["params"]
        if params["_meta"]["io.modelcontextprotocol/protocolVersion"] != VERSION:
            raise ValueError("unsupported protocol")
        if request["method"] == "tools/list":
            result = dict(resultType="complete", tools=[tool])
        elif request["method"] == "tools/call" and params["name"] == name:
            args = params["arguments"]
            if set(args) != {"component"}:
                raise ValueError("expected only component")
            component = args["component"]
            if sys.argv[2:3] == ["--record"]:
                with Path(sys.argv[3]).open("a", encoding="utf8", newline="\n") as log:
                    log.write(name + "\n")
            data = {"name": TEAMS[component]} if service == "directory" else BUILDS[component]
            result = dict(resultType="complete", isError=False, structuredContent=data,
                          content=[dict(type="text", text=json.dumps(data))])
        else:
            raise ValueError("unsupported call")
        print(json.dumps(dict(jsonrpc="2.0", id=request["id"], result=result)), flush=True)


if __name__ == "__main__":
    if sys.argv[1:] == ["--routes"]:
        print(json.dumps(routes()))
    elif sys.argv[1:] == ["--binding"]:
        contract = (HERE.parents[1] / "modules/release.json").read_bytes()
        print(json.dumps(dict(moduleHash="sha256:" + hashlib.sha256(contract).hexdigest(),
                              protocolVersion=VERSION, providers=routes()["providers"],
                              effects=dict(issue="read", owner="read", builds="read"))))
    else:
        serve(sys.argv[1])
