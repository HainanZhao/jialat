"""Local stdio MCP example with two discovery pages and no network access."""
import hashlib
import json
from pathlib import Path
import sys

VERSION = "2026-07-28"
HERE = Path(__file__).resolve()
ROWS = [
    {"id": 12, "title": "Parser rejects tabs", "open": True},
    {"id": 18, "title": "Parser drops comments", "open": False},
    {"id": 27, "title": "Parser accepts trailing bytes", "open": True},
]


def binding(related=False):
    contract = (HERE.parents[1] / "modules/issues.json").read_bytes()
    return dict(moduleHash="sha256:" + hashlib.sha256(contract).hexdigest(),
                protocolVersion=VERSION, program=sys.executable,
                args=["-I", "-B", str(HERE)],
                effects=({"get": "read", "search": "read"} if related else {"search": "read"}),
                tools=({"get": "get_issue", "search": "search_issues"}
                       if related else {"search": "search_issues"}))


def record(**properties):
    return dict(type="object", properties=properties, required=list(properties),
                additionalProperties=False)


# Describe the provider independently of the client-side contract.
ISSUE = record(title=dict(type="string"), open=dict(type="boolean"),
               id=dict(type="integer", description="Issue number"))
GET = dict(name="get_issue", inputSchema=record(id=dict(type="integer")), outputSchema=ISSUE)
SEARCH = dict(name="search_issues", inputSchema=record(query=dict(type="string")),
              outputSchema=dict(type="array", items=ISSUE))


def handle(request):
    params = request["params"]
    if params["_meta"]["io.modelcontextprotocol/protocolVersion"] != VERSION:
        raise ValueError("unsupported version")
    if request["method"] == "tools/list":
        if "cursor" not in params:
            return dict(resultType="complete", tools=[GET], nextCursor="page2")
        if params["cursor"] == "page2":
            return dict(resultType="complete", tools=[SEARCH])
        raise ValueError("bad cursor")
    if request["method"] != "tools/call":
        raise ValueError("unsupported method")
    args = params["arguments"]
    if params["name"] == SEARCH["name"]:
        data = [row for row in ROWS if args["query"].lower() in row["title"].lower()]
    elif params["name"] == GET["name"]:
        data = next((row for row in ROWS if args["id"] == row["id"]), None)
    else:
        raise ValueError("unsupported tool")
    if data is None:
        return dict(resultType="complete", isError=True,
                    content=[dict(type="text", text="Issue unavailable")])
    return dict(resultType="complete", isError=False, structuredContent=data,
                content=[dict(type="text", text=json.dumps(data))])


if __name__ == "__main__":
    if sys.argv[1:] in (["--binding"], ["--related-binding"]):
        print(json.dumps(binding(sys.argv[1] == "--related-binding")))
    else:
        for line in sys.stdin.buffer:
            message = json.loads(line)
            if sys.argv[1:2] == ["--record"] and message["method"] == "tools/call":
                assert message["params"]["name"] == sys.argv[2]
                with Path(sys.argv[3]).open("a", encoding="utf8", newline="\n") as log:
                    log.write(sys.argv[2] + "\n")
            print(json.dumps(dict(jsonrpc="2.0", id=message["id"], result=handle(message))),
                  flush=True)
