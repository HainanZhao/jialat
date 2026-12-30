"""Independent macOS client smoke test. No login, network, or inference."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import time


def ask(process, request_id, method, params):
    message = dict(jsonrpc="2.0", method=method, params=params)
    if request_id is not None:
        message["id"] = request_id
    process.stdin.write(json.dumps(message).encode() + b"\n")
    process.stdin.flush()
    if request_id is None:
        return
    deadline = time.monotonic() + 25
    while time.monotonic() < deadline:
        if not select.select([process.stdout], [], [], max(0, deadline - time.monotonic()))[0]:
            break
        line = process.stdout.readline(1 << 20)
        if not line or not line.endswith(b"\n"):
            raise RuntimeError("incomplete Codex response")
        reply = json.loads(line)
        if reply.get("id") == request_id:
            if "error" in reply:
                raise RuntimeError(f"Codex rejected {method}")
            return reply["result"]
    raise RuntimeError(f"Codex timeout in {method}")


def pipe_client(folder):
    # JIALAT answers one request at a time and emits no unsolicited events.
    if not all((folder / name).is_fifo() for name in ("requests", "replies")):
        raise RuntimeError("expected test pipes")
    with (folder / "requests").open("wb") as send, (folder / "replies").open("rb") as receive:
        for frame in sys.stdin.buffer:
            send.write(frame)
            send.flush()
            if "id" in json.loads(frame):
                sys.stdout.buffer.write(receive.readline())
                sys.stdout.buffer.flush()


@contextmanager
def host(command, root, env):
    # macOS refuses nested sandbox_init. Keep the client offline and start
    # the real MCP host independently so it can isolate each task itself.
    for name in ("requests", "replies"):
        os.mkfifo(root / name, 0o600)
    with (root / "requests").open("r+b", buffering=0) as source, \
            (root / "replies").open("r+b", buffering=0) as sink, \
            subprocess.Popen(command, cwd=root, env=env, stdin=source, stdout=sink) as process:
        try:
            yield
        finally:
            process.terminate()


def exercise_codex(process, thread, report=None):
    def call(number, tool, args, reject=False):
        result = ask(process, number, "mcpServer/tool/call", {
            "threadId": thread, "server": "jialat", "tool": "jialat_" + tool, "arguments": args,
        })
        item, = result["content"]
        if item["type"] != "text" or bool(result.get("isError")) != reject:
            raise RuntimeError(f"unexpected Codex {tool} outcome on call {number}")
        return item["text"] if reject else json.loads(item["text"])

    index = call(4, "discover", {})
    if set(index["repo"].split()) != {"read", "json"} or "out" in index:
        raise RuntimeError("unexpected method exposure")
    plan = call(5, "plan", {
        "source": 'permissions { repo.read }\ntask size(path: string) needs repo: ReadDir {\n'
                  '  return try repo.read(path).text.lines().count()\n}',
        "args": {"path": "build.log"},
    })
    if plan["effects"] != {"repo.read": "read"} or plan["limits"]["calls"] != 1:
        raise RuntimeError("unexpected plan")
    key = {"planId": plan["planId"]}
    if call(6, "run", key) != 2:
        raise RuntimeError("wrong Codex result")
    if "consumed" not in call(7, "run", key, reject=True):
        raise RuntimeError("missing replay refusal")
    denied = call(8, "plan", {"source": 'return repo.files()'}, reject=True)
    if "repo.files" not in denied:
        raise RuntimeError("missing grant diagnostic")
    print("Codex planned and ran a typed read, refused replay and denied an ungranted method")
    if report is not None:
        planned = call(9, "plan", {"source": 'permissions {}\nreturn {count: 2}'})
        if planned["publication"]["path"] != report.name or report.exists():
            raise RuntimeError("unexpected publication plan")
        published = call(10, "publish", {"planId": planned["planId"]})
        receipt = call(11, "receipt", {})
        if (published["status"] != "completed"
                or receipt["status"] != "completed"
                or receipt["calls"] != {"out.writeJson": 1}
                or json.loads(report.read_text(encoding="utf-8")) != {"count": 2}):
            raise RuntimeError("unexpected publication result")
        print("Codex published an exact JSON result and retrieved its receipt")


def check(binary, root, publish):
    env = dict(PATH="/usr/bin:/bin", HOME=str(root), CODEX_HOME=str(root / "codex"),
               CLAUDE_CONFIG_DIR=str(root / "claude"), CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
    for directory in ("codex", "claude", "workspace"):
        (root / directory).mkdir()
    (root / "workspace" / "build.log").write_bytes(b"starting\r\nfinished\n")
    sandbox = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)(deny network*)"]
    codex = [*sandbox, shutil.which("codex")]
    claude = [*sandbox, shutil.which("claude")]
    server = ["jialat", "--", str(binary), "mcp", "--root", str(root / "workspace"),
              "--allow", "repo.read"]

    def run(command):
        return subprocess.run(command, cwd=root, env=env, capture_output=True,
                              timeout=30, check=True, text=True).stdout

    expected = {"jialat_plan", "jialat_run", "jialat_discover"}
    report = None
    if publish:
        output = root / "output"
        output.mkdir()
        journal = root / "journal"
        run([str(binary), "journal", "init", str(journal)])
        report = output / "report.json"
        server += ["--publish", report.name, "--write-root", str(output),
                   "--journal", str(journal), "--request-id", "smoke-report"]
        expected.update({"jialat_publish", "jialat_receipt"})
    server += ["--max-calls", "1"]

    run([*codex, "mcp", "add", "jialat", "--", sys.executable, "-I", "-B",
         str(Path(__file__).resolve()), "--pipe-client", str(root)])
    app = [*codex, "app-server", "--listen", "stdio://"]
    with host(server[2:], root, env), subprocess.Popen(
            app, cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, bufsize=0) as process:
        try:
            ask(process, 1, "initialize", {"clientInfo": {"name": "jialat-check", "version": "1"},
                                           "capabilities": {"experimentalApi": True}})
            ask(process, None, "initialized", {})
            # Use one ephemeral connection. Never send a turn/start request.
            thread = ask(process, 2, "thread/start", {
                "ephemeral": True, "cwd": str(root), "approvalPolicy": "never", "sandbox": "read-only",
            })["thread"]["id"]
            response = ask(process, 3, "mcpServerStatus/list",
                           {"threadId": thread, "serverName": "jialat", "detail": "toolsAndAuthOnly"})
            server_info, = [s for s in response["data"] if s["name"] == "jialat"]
            if server_info.get("toolsError") or set(server_info["tools"]) != expected:
                raise RuntimeError("Codex could not discover the configured JIALAT tools")
            print(f"Codex discovered all {len(expected)} tools")
            exercise_codex(process, thread, report)
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
    run([*claude, "mcp", "add", "--scope", "local", "--transport", "stdio", *server])
    health = run([*claude, "mcp", "list"])
    if not any("jialat:" in line and "Connected" in line for line in health.splitlines()):
        raise RuntimeError("Claude Code did not connect")
    print("Claude Code connected")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--pipe-client":
        sys.exit(pipe_client(Path(sys.argv[2])))
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--publish", action="store_true", help="also exercise fixed-result publication")
    args = parser.parse_args()
    if not all(shutil.which(name) for name in ("codex", "claude", "/usr/bin/sandbox-exec")):
        parser.error("requires macOS with sandbox-exec, Codex and Claude Code")
    with tempfile.TemporaryDirectory() as directory:
        check(args.binary.resolve(strict=True), Path(directory).resolve(), args.publish)
