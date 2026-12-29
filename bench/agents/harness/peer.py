"""Disposable build, test and MCP peers. Only synthetic data crosses these pipes."""
import json
from pathlib import Path
import sys


def record(**props):
    return dict(type="object", properties=props, required=list(props), additionalProperties=False)


def serve(config, log):
    text = dict(type="string")
    integer = dict(type="integer")
    issue = record(id=integer, title=text, open=dict(type="boolean"))
    tools = [
        dict(name="search", inputSchema=record(query=text),
             outputSchema=dict(type="array", items=issue)),
        dict(name="create", inputSchema=record(title=text), outputSchema=record(id=integer)),
    ]
    for line in sys.stdin.buffer:
        request = json.loads(line)
        if request["method"] == "tools/list":
            response = dict(resultType="complete", tools=tools)
        elif request["method"] == "tools/call":
            params = request["params"]
            name = params["name"]
            log([name, params["arguments"]])
            print("fixture-provider-log", file=sys.stderr, flush=True)
            if config.get("drop"):
                return
            data = config["rows"] if name == "search" else dict(id=config["id"])
            response = dict(resultType="complete", isError=False, structuredContent=data,
                            content=[dict(type="text", text=json.dumps(data))])
        else:
            raise ValueError("unexpected MCP request")
        print(json.dumps(dict(jsonrpc="2.0", id=request["id"], result=response)), flush=True)


def main(mode, folder, *targets):
    folder = Path(folder)
    config = json.loads((folder / "peer.json").read_bytes())

    def log(entry):
        with (folder / "calls").open("a", encoding="utf8") as f:
            print(json.dumps(entry), file=f)

    if mode == "build":
        log(["build"])
        sys.stdout.write(config["stdout"])
        sys.stderr.write(config["stderr"])
        return config["code"]
    if mode == "test":
        log(["test", *(Path(p).relative_to(Path.cwd()).as_posix() for p in targets)])
        print(json.dumps(dict(passed=len(targets), failed=0)))
    elif mode == "issues":
        serve(config, log)
    else:
        raise ValueError("invalid peer")


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
