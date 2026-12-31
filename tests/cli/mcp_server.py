"""Independent stdio peer used by the native CLI integration tests."""
from pathlib import Path
import json
import os
import sys
import time

mode = sys.argv[1]
marker = Path(sys.argv[2])
assert "HOME" not in os.environ
with marker.open("a") as stream:
    stream.write("started")
integer = {"type": "integer"}
tool = {"name": "add_numbers", "inputSchema": {
    "type": "object", "required": ["y", "x"], "additionalProperties": False,
    "properties": {"x": dict(integer, title="First"), "y": integer}},
    "outputSchema": {"type": "object", "required": ["sum"], "additionalProperties": False,
                     "properties": {"sum": integer}}}
for line in sys.stdin.buffer:
    req = json.loads(line)
    params = req["params"]
    assert params["_meta"]["io.modelcontextprotocol/protocolVersion"] == "2026-07-28"
    result = dict(resultType="complete")
    packet = dict(jsonrpc="2.0", id=req["id"], result=result)
    if req["method"] == "tools/list":
        result["tools"] = [tool]
        if mode == "schema":
            tool["inputSchema"]["properties"]["x"]["minimum"] = 0
        elif mode == "cursor":
            result.update(tools=[], nextCursor="same")
        elif mode == "duplicate":
            result["tools"].append(tool)
        elif mode == "unknown":
            tool["name"] = "other"
        elif mode == "rpc":
            del packet["result"]
            packet["error"] = {"code": -32603, "message": "private-marker"}
        elif mode == "malformed":
            print('{"jsonrpc":"2.0","id":1,"id":1}', flush=True)
            continue
        elif mode == "oversize":
            result["junk"] = "x" * 1048576
    else:
        assert req["method"] == "tools/call" and params["name"] == "add_numbers"
        with marker.open("a") as stream:
            stream.write(" called")
        args = params["arguments"]
        if mode in ("parallel", "parallel-drop"):
            # Neither child can reply until both requests have arrived.
            marker.with_suffix(f".{args['x']}").touch()
            deadline = time.monotonic() + 5
            while not marker.with_suffix(f".{3 - args['x']}").exists():
                assert time.monotonic() < deadline
                time.sleep(0.01)
            if mode == "parallel-drop" and args["x"] == 2:
                break
        else:
            assert args == {"x": 9, "y": 3}
        result.update(structuredContent={"sum": args["x"] + args["y"]},
                      content=[dict(type="text", text="private-marker")])
        print("private-marker", file=sys.stderr, flush=True)
        if mode == "shape":
            result["structuredContent"]["sum"] = True
        elif mode == "extra":
            result["structuredContent"]["private-marker"] = 42
        elif mode == "sensitive":
            result["structuredContent"]["sum"] = "password=synthetic"
        elif mode.startswith("error"):
            result["isError"] = True
            if mode == "error-malformed":
                result["content"] = [None]
            if mode == "error-sensitive":
                result["content"][0]["text"] = "password=synthetic"
        elif mode == "input":
            result["resultType"] = "input_required"
        elif mode == "text":
            del result["structuredContent"]
        elif mode == "wrong-id":
            packet["id"] = 0
        elif mode == "drop":
            break
        elif mode in ("hang", "deadline"):
            time.sleep(30)
    print(json.dumps(packet), flush=True)
    if req["method"] == "tools/call":
        if mode == "error-trailing":
            print("private-marker", flush=True)
        if mode in ("exit", "error-exit"):
            sys.exit(1)
        if mode == "linger":
            time.sleep(30)
