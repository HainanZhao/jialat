"""Independent macOS client smoke test. No login, network, or inference."""
import argparse
import json
from pathlib import Path
import select
import shutil
import subprocess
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


def check(binary, root):
    env = dict(PATH="/usr/bin:/bin", HOME=str(root), CODEX_HOME=str(root / "codex"),
               CLAUDE_CONFIG_DIR=str(root / "claude"), CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
    for directory in ("codex", "claude", "workspace"):
        (root / directory).mkdir()
    sandbox = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)(deny network*)"]
    codex = [*sandbox, shutil.which("codex")]
    claude = [*sandbox, shutil.which("claude")]
    server = ["jialat", "--", str(binary), "mcp", "--root", str(root / "workspace"),
              "--allow", "repo.read", "--max-calls", "1"]

    def run(command):
        return subprocess.run(command, cwd=root, env=env, capture_output=True,
                              timeout=30, check=True, text=True).stdout

    run([*codex, "mcp", "add", *server])
    with subprocess.Popen([*codex, "app-server", "--listen", "stdio://"], cwd=root, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, bufsize=0) as process:
        try:
            ask(process, 1, "initialize", {"clientInfo": {"name": "jialat-check", "version": "1"}})
            ask(process, None, "initialized", {})
            response = ask(process, 2, "mcpServerStatus/list",
                           {"serverName": "jialat", "detail": "toolsAndAuthOnly"})
            server_info, = [s for s in response["data"] if s["name"] == "jialat"]
            expected = {"jialat_plan", "jialat_run", "jialat_discover"}
            if server_info.get("toolsError") or set(server_info["tools"]) != expected:
                raise RuntimeError("Codex could not discover the three JIALAT tools")
            print("Codex discovered all three tools")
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
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    if not all(shutil.which(name) for name in ("codex", "claude", "/usr/bin/sandbox-exec")):
        parser.error("requires macOS with sandbox-exec, Codex and Claude Code")
    with tempfile.TemporaryDirectory() as directory:
        check(args.binary.resolve(strict=True), Path(directory).resolve())
