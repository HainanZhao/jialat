"""Exercise the installed CLI against disposable jobs and a local Git workspace."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import local_ssh

EXAMPLES = Path(__file__).resolve().parents[1] / "examples"


def require(condition, description):
    if not condition:
        raise RuntimeError(description)


def check(binary, node, root):
    git = local_ssh.executable("git")
    repo = root / "work tree"
    out = root / "reports"
    repo.mkdir()
    out.mkdir()
    checked = set()

    def script(name, *flags, args=None, ask=False):
        cmd = [binary] + (["ask"] if ask else [])
        cmd += [EXAMPLES / f"{name}.jlt", "--deadline-ms", "20000", *flags]
        if sys.platform in ("darwin", "linux"):
            cmd += ["--max-memory-mib", "256"]
        if not ask:
            cmd.append("--require-permissions")
        if args is not None:
            cmd += ["--args", json.dumps(args)]
        run = subprocess.run(cmd, cwd=root, env=dict(PATH=""), capture_output=True, timeout=25)
        require(run.returncode == 0, f"{name} failed with status {run.returncode}")
        checked.add(name)
        return json.loads(run.stdout)

    (repo / "src").mkdir()
    (repo / "src/main.rs").write_text("// TODO add tests\n")
    (repo / "AGENTS.md").write_text("local fixture\n")
    (repo / "Cargo.toml").write_text("")
    (repo / "request.json").write_text('{"id":1,"name":"sample"}')
    (repo / "job.log").write_text("begin\nERROR: example\n")
    (repo / "job.exit").write_text("7\n")
    with (repo / "artifact.bin").open("wb") as f:
        f.truncate(11 * 1024 * 1024)
    shutil.copyfile(EXAMPLES / "latency.json", repo / "latency.json")
    read = ["--root", repo]
    provider = EXAMPLES.parent / "tools/issues_server.py"
    binding = root / "issues-binding.json"
    binding.write_bytes(subprocess.check_output(
        [sys.executable, "-I", "-B", provider, "--binding"], timeout=10))
    issues = script("issues", "--module", EXAMPLES.parent / "modules/issues.json",
                    "--mcp", binding, "--allow", "issues.search", args={"query": "parser"})
    require(issues == ["Parser rejects tabs", "Parser accepts trailing bytes"], "MCP titles")
    binding.write_bytes(subprocess.check_output(
        [sys.executable, "-I", "-B", provider, "--related-binding"], timeout=10))
    related = script("related", "--module", EXAMPLES.parent / "modules/issues.json",
                     "--mcp", binding, "--allow", "issues.get,issues.search", args={"id": 12})
    require(related == [27], "MCP composition")
    lookup = script("lookup", "--module", EXAMPLES.parent / "modules/issues.json",
                    "--mcp", binding, "--allow", "issues.get", "--parallel-allow", "issues.get",
                    args={"ids": [12, 999, 27]})
    require(lookup == {"succeeded": 2, "failures": [
        {"kind": "Failed", "id": 999, "code": "ModuleError"}]}, "MCP result handling")
    servers = EXAMPLES.parent / "tools/release_servers.py"
    module = EXAMPLES.parent / "modules/release.json"
    routes = root / "routes.json"
    routes.write_bytes(subprocess.check_output(
        [sys.executable, "-I", "-B", servers, "--routes"], timeout=10))
    discovered = subprocess.check_output([binary, "mcp", "import", routes], timeout=30)
    require(json.loads(discovered) == json.loads(module.read_bytes()), "MCP contract drift")
    binding.write_bytes(subprocess.check_output(
        [sys.executable, "-I", "-B", servers, "--binding"], timeout=10))
    result = script("handoff", "--module", module, "--mcp", binding,
                    "--allow", "release.issue,release.owner,release.builds",
                    "--parallel-allow", "release.owner,release.builds", args={"id": 12})
    require(result == {"id": 12, "team": "compiler", "failed": [82]}, "MCP handoff")
    require(script("rank", "--root", EXAMPLES) == [
        {"service": "api", "total": 150}, {"service": "billing", "total": 120},
        {"service": "search", "total": 120}
    ], "service ranking and alphabetical ties")
    (repo / "events.json").write_text('[{"service":"web","ms":0}]', encoding="utf-8")
    require(script("rank", "--root", repo) == [{"service": "web", "total": 0}],
            "preserve zero totals in a short ranking")
    (repo / "events.json").unlink()
    require(script("triage", "--root", EXAMPLES) == [
        {"id": 2, "team": "frontend"}, {"id": 3, "team": None}
    ], "typed map join")
    require(script("compute", args={"values": [2, 3, 4]}) == 29, "JIT")
    require(script("latency", *read, args={"path": "latency.json", "limitMs": 100}) == 55,
            "typed decode")
    require(script("input", *read) == {"id": 1, "name": "sample", "limit": 10}, "typed request")
    require(script("cleanup", *read)[0]["path"] == "artifact.bin", "file listing")
    require(script("oversized", *read, "--allow", "repo.files", ask=True), "boolean question")
    require(script("workspace", *read)["todos"] == 1, "workspace search")
    require(script("audit", *read, "--allow", "repo.search") == {
        "complete": True, "redactionVisits": 0, "skippedFileVisits": 0,
        "visibleHits": 1, "visibleOver": 1,
    }, "complete audit")
    masked = repo / "src/contact.rs"
    masked.write_bytes(b"// FIXME person@example.invalid\n")
    require(script("audit", *read, "--allow", "repo.search") == {
        "complete": False, "redactionVisits": 8, "skippedFileVisits": 0,
        "visibleHits": 2, "visibleOver": 2,
    }, "screened audit")
    masked.unlink()
    report = script("report", *read, "--write-root", out, args={"minBytes": 1})
    require(report[0]["path"] == "job.log" and
            json.loads((out / "large.json").read_text()) == report, "published report")
    require(script("ready", *read, "--allow", "repo.waitText", "--wait-ms", "100",
                   args={"path": "job.log", "marker": "ERROR"}, ask=True), "marker")
    result = script("build", *read)
    require(result["exitCode"] == 7 and result["failures"][0]["line"] == 2, "failure evidence")
    cursor = script("log", *read, args={"path": "job.log"})["next"]
    with (repo / "job.log").open("ab") as f:
        f.write(b"done  \r\n")
    page = script("log", *read, args={"path": "job.log", "after": cursor})
    require(page["lines"] == [{"line": 3, "text": "done  "}], "incremental log")
    require(script("health", "--os", "--os-root", repo)["availableBytes"] > 0, "disk")
    require(not script("cron", "--cron-program", "/bin/echo")["installed"], "cron preview")
    run = script("diagnostics", "--tool", sys.executable, "--tool-args",
                 json.dumps(["-c", "print('error: example')"]))
    require(run["complete"] and run["errors"] == ["error: example"], "child diagnostics")

    def git_run(*args):
        return subprocess.run([git, *args], cwd=repo, env=dict(PATH=os.defpath, HOME=str(root),
                       GIT_CONFIG_NOSYSTEM="1"), check=True, capture_output=True, timeout=10)

    git_run("init", "-q")
    for suite, expected in (("suite.cjs", "add coverage"), ("baseline.cjs", "add tests")):
        (repo / suite).write_text(
            "const fs = require('node:fs');\n"
            "const test = require('node:test');\n"
            "const assert = require('node:assert/strict');\n"
            "test('tracked source', () => {\n"
            "  const code = fs.readFileSync('src/main.rs', 'utf8');\n"
            f"  assert.equal(code.includes('{expected}'), true);\n"
            "});\n")
    git_run("add", "--", "src/main.rs", "suite.cjs", "baseline.cjs")
    vcs = ["--git-client", git, "--git-root", repo]
    require("src/main.rs" in script("review", *vcs)["staged"], "Git staged paths")
    git_run("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "-qm", "initial")
    edit = dict(path="src/main.rs", old="add tests", replacement="add coverage")
    draft = script("plan", *vcs, "--allow", "git.plan", args=edit)
    require(draft["line"] == 1 and draft["column"] == 9, "exact match")
    receipt = script("propose", *vcs, "--allow", "git.propose", "--approve-edit", draft["id"],
                     args=edit)
    require(git_run("show", receipt["commit"] + ":src/main.rs").stdout ==
            b"// TODO add coverage\n", "proposal content")
    require(git_run("rev-parse", "HEAD").stdout.decode().strip() == draft["base"] and
            (repo / edit["path"]).read_text() == "// TODO add tests\n", "checkout unchanged")
    for suite, local_status, draft_status in (("suite.cjs", "failed", "passed"),
                                               ("baseline.cjs", "passed", "failed")):
        command = ["--test-program", node, "--test-args",
                   json.dumps(["--test", "--test-reporter=tap", suite])]
        current = subprocess.run([binary, "eval", "project.test()", "--project-root", repo,
                                  "--allow", "project.test", *command], cwd=root, env=dict(PATH=""),
                                 capture_output=True, timeout=20, check=True)
        inputs = ["--test-inputs", json.dumps(["src", suite])] if suite == "suite.cjs" else []
        checked_draft = script("verify", *vcs, *command, "--allow", "project.verify",
                               "--test-proposal", receipt["receipt"], *inputs)
        require(json.loads(current.stdout)["status"] == local_status and
                checked_draft["scoped"] == bool(inputs) and
                checked_draft["files"] == (2 if inputs else 3) and
                checked_draft["commit"] == receipt["commit"] and
                checked_draft["tests"]["status"] == draft_status, "proposal suite")
    withdrawal = subprocess.run([binary, "eval", "git.withdraw()", *vcs, "--allow", "git.withdraw",
                                 "--withdraw-edit", receipt["receipt"]], cwd=root, env=dict(PATH=""),
                                capture_output=True, timeout=20, check=True)
    require(json.loads(withdrawal.stdout) == draft["id"] and
            not git_run("for-each-ref", "refs/jialat/edits").stdout, "withdraw proposal")
    runner = [*vcs, "--test-program", node, "--test-args", '["--test","--test-reporter=tap"]',
              "--test-files", "**/*.test.ts", "--project-root", repo]
    require(script("changed", *runner)["status"] == "skipped", "empty test selection")
    path = repo / "src/-sample π.test.ts"
    for condition, status in (("true", "passed"), ("false", "failed")):
        path.write_text("const test = require('node:test');\n"
                        "test('example', () => { if (!" + condition + ") throw Error('ERROR'); });\n")
        git_run("add", "--", str(path.relative_to(repo)))
        require(script("changed", *runner)["status"] == status, "changed test " + status)
    require(script("find", *read, args={"text": "ERROR"}) == 1, "literal search")
    # The SSH fixture runs separately.
    names = {p.stem for p in EXAMPLES.glob("*.jlt")} - {"remote"}
    require(checked == names, f"Update smoke checks for {sorted(names ^ checked)}")
    print(f"{len(checked)} local examples passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", default="jialat")
    parser.add_argument("--node", default="node")
    parser.add_argument("--ssh", action="store_true", help="run isolated loopback OpenSSH checks")
    opts = parser.parse_args()
    cli = local_ssh.executable(opts.binary)
    with tempfile.TemporaryDirectory(prefix="jialat-local-") as tmp:
        check(cli, local_ssh.executable(opts.node), Path(tmp))
    if opts.ssh:
        local_ssh.main(cli)
