"""Exercise the same contract against a local provider and an in-memory MCP fixture."""
import json
from pathlib import Path

from modules import Binding, MCP, Module, ModuleError
from views import preview

CONTRACT = Path(__file__).resolve().parents[1] / "modules" / "issues.json"
# Host configuration. Never derive this grant from a project manifest.
SEARCH_ONLY = {"search": "search_issues"}
ROWS = [
    {"id": 12, "title": "Parser rejects tabs", "open": True},
    {"id": 18, "title": "Parser drops comments", "open": False},
    {"id": 27, "title": "Parser accepts trailing bytes", "open": True},
]


class LocalIssues:
    def bind(self, tools):
        if any(tool["name"] not in {"search_issues", "get_issue"} for tool in tools):
            raise ModuleError("MissingTool")

    def invoke(self, target, args):
        if target == "search_issues":
            return [row for row in ROWS if args["query"].lower() in row["title"].lower()]
        if target == "get_issue":
            for row in ROWS:
                if row["id"] == args["id"]:
                    return row
        raise ModuleError("ToolFailed")


class Fixture:
    """A JSON round trip for each message. No network, credentials or subprocess."""
    def __init__(self):
        # Independent service schema. Different key order and documentation are intentional.
        issue = {
            "type": "object", "required": ["title", "open", "id"],
            "properties": {"title": {"type": "string"}, "open": {"type": "boolean"},
                           "id": {"type": "integer", "description": "Issue number"}},
            "additionalProperties": False,
        }
        self.tools = [
            {"name": "get_issue",
             "inputSchema": {"type": "object", "properties": {"id": {"type": "integer"}},
                             "required": ["id"], "additionalProperties": False},
             "outputSchema": issue},
            {"name": "search_issues",
             "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}},
                             "required": ["query"], "additionalProperties": False},
             "outputSchema": {"type": "array", "items": issue}},
        ]
        self.requests = []

    def __call__(self, request):
        request = json.loads(json.dumps(request))
        self.requests.append(request)
        params = request["params"]
        if request["method"] == "tools/list":
            index = int(params.get("cursor", "0"))
            result = dict(resultType="complete", tools=[self.tools[index]])
            if index == 0:
                result["nextCursor"] = "1"
        elif request["method"] == "tools/call":
            try:
                data = LocalIssues().invoke(params["name"], params["arguments"])
                result = dict(resultType="complete", isError=False, structuredContent=data,
                              content=[dict(type="text", text=json.dumps(data))])
            except ModuleError:
                result = dict(resultType="complete", isError=True,
                              content=[dict(type="text", text="Issue unavailable")])
        else:
            raise ValueError(request["method"])
        return json.loads(json.dumps(dict(jsonrpc="2.0", id=request["id"], result=result)))


if __name__ == "__main__":
    module = Module.load(CONTRACT)
    fixture = Fixture()
    providers = [LocalIssues(), MCP(fixture)]
    local, remote = [Binding(module, SEARCH_ONLY, p).call("search", query="parser") for p in providers]
    assert local == remote
    print(preview(remote, "issues/1"))
    print("Open titles:", [row["title"] for row in remote if row["open"]])
    print("MCP fixture:", " → ".join(request["method"] for request in fixture.requests))
