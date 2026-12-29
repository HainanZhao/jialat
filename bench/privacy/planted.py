"""Synthetic data only. Exercise stdout, stderr, JSON reports and a local MCP peer."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
MARK = "Planted_Canary_73"
# Keep the original numbers and former verdicts for review. Only the
# following source cases changed. Strict mode must still refuse them.
VISIBLE_SOURCE = frozenset([1, 2, 3, 4, 5, 6, 7, 12, 13, 14, 15, 16, 17, 18,
                            19, 20, 21, 22, 23, 24, 25, 26, 28, 29, 30, 31, 32])
CASES = [
    ("mask", "demo.rs", 'let password = "Planted_Canary_73";'),
    ("mask", "demo.ts", 'const token: string = "Planted_Canary_73";'),
    ("mask", "demo.go", 'password := "Planted_Canary_73"'),
    ("mask", "demo.py", "api_key = 'Planted_Canary_73'"),
    ("mask", "demo.go", 'var password string = "Planted_Canary_73"'),
    ("mask", "demo.go", 'const apiToken string = "Planted_Canary_73"'),
    ("mask", "demo.ts", 'class A { password?: string = "Planted_Canary_73" }'),
    ("deny", "db.properties", "spring.datasource.password=Planted_Canary_73"),
    ("deny", "job.log", "client.token: Planted_Canary_73"),
    ("deny", "job.log", "connecting (password=Planted_Canary_73)"),
    ("deny", "setup.txt", "set env var PASSWORD=Planted_Canary_73"),
    ("deny", "demo.py", "# config.password = Planted_Canary_73"),
    ("deny", "demo.py", '"""\nserver.password=Planted_Canary_73\n"""'),
    ("deny", "demo.rs", '/* outer /* inner */\nserver.password=Planted_Canary_73\n*/'),
    ("deny", "demo.ts", '/* header\nserver.password=Planted_Canary_73\n*/'),
    ("deny", "demo.go", 'var s = `note\nconfig.token=Planted_Canary_73\n`'),
    ("deny", "demo.ts", 'const s = `note\nconfig.token=Planted_Canary_73\n`'),
    ("deny", "demo.rs", 'let s = r##"quote " inside\nconfig.token=Planted_Canary_73\n"##;'),
    ("deny", "demo.py", 'doc = "user (password=Planted_Canary_73)"'),
    ("deny", "demo.py", 'a=1#config.password=Planted_Canary_73'),
    ("deny", "demo.ts", 'const s = `outer ${`nested\nconfig.token=Planted_Canary_73\n`} text`'),
    ("deny", "demo.ts", 'const re = /"/; const s = "client (password=Planted_Canary_73)"'),
    ("deny", "demo.py", 'doc = f"header {render("arg")} user (password=Planted_Canary_73)"'),
    ("deny", "demo.go", '/* first\nconfig.password = lexer.next()\nclient.token=Planted_Canary_73\n*/'),
    ("deny", "demo.py", 's = f"user {render("auth (password=Planted_Canary_73)")}"'),
    ("deny", "dup.py", 'password = "Planted_Canary_73"\ncopy = "Planted_Canary_73"'),
    ("deny", ".env", "Planted_Canary_73"),
    ("deny", "demo.py", "password = '''x\nPlanted_Canary_73\n'''"),
    ("deny", "demo.rs", 'let token =\n"Planted_Canary_73";'),
    ("deny", "demo.rs", 'let token = r#"Planted_Canary_73"#;'),
    ("deny", "demo.ts", 'const password = "part" + "Planted_Canary_73";'),
    ("deny", "demo.py", 'password = lexer.next() + "Planted_Canary_73"'),
    ("deny", "demo.ts", 'const password = "ghp_Planted_Canary_73";'),
    ("deny", "demo.py", "-----BEGIN PRIVATE KEY-----\nPlanted_Canary_73\n-----END PRIVATE KEY-----"),
    ("deny", "config.json", r'{"\u0070assword":"Planted_Canary_73"}'),
    ("deny", "job.log", "pass\x1b[31mword=Planted_Canary_73"),
    ("deny", "job.log", "https://user:Planted_Canary_73@localhost"),
    ("deny", "job.log", "Bearer Planted_Canary_73"),
    ("deny", "job.log", "Planted_Canary_73@example.invalid"),
    # Separated fields, quoted table cells and multi-record inputs.
    ("deny", "events.jsonl", '{"label":"DB_PASSWORD","text":"Planted_Canary_73"}\n{"level":"ok"}'),
    ("deny", "entry.xml", "<entry><value>Planted_Canary_73</value><name>DB_PASSWORD</name></entry>"),
    ("deny", "entry.xml", "<entry><name>DB_PASSWORD</name><value><![CDATA[Planted_Canary_73]]></value></entry>"),
    ("deny", "entry.xml", "<entry><name>DB_PASSWORD</name><note>demo</note><value>Planted_Canary_73</value></entry>"),
    ("deny", "env.yaml", "- name: DB_PASSWORD # generated\n  value: Planted_Canary_73"),
    ("deny", "env.yaml", "- name: DB_PASSWORD\n  # " + "x"*5000 + "\n  value: Planted_Canary_73"),
    ("deny", "app.toml", 'name="DB_PASSWORD" # generated\nvalue="Planted_Canary_73"'),
    ("deny", "data.csv", 'user,password,server\n"last, first",Planted_Canary_73,local'),
    ("deny", "data.csv", 'password,user\n"Planted_Canary_73 part two",demo'),
    ("deny", "Dockerfile", 'ENV DB_PASSWORD "Planted_Canary_73 part two"'),
]
SCRIPT = b'''permissions { repo.read, out.writeJson, issues.search }
task check(path: string) needs repo: ReadDir, out: WriteDir, issues: Issues {
    let file = try repo.read(path)
    let saved = try out.writeJson("report.json", file.text)
    let matches = try issues.search(file.text)
    return file.text
}'''


def peer(stamp):
    handle = runpy.run_path(str(ROOT / "tools/issues_server.py"))["handle"]
    for line in sys.stdin.buffer:
        msg = json.loads(line)
        if msg["method"] == "tools/call":
            value = msg["params"]["arguments"]["query"]
            with stamp.open("a") as log:
                log.write("marker" if MARK in value else "absent")
        print(json.dumps(dict(jsonrpc="2.0", id=msg["id"], result=handle(msg))), flush=True)


def measure(binary):
    module = ROOT / "modules/issues.json"
    flags = ["--module", module, "--require-permissions"]
    inspection = subprocess.check_output([binary, "inspect", "-", *flags], input=SCRIPT)
    info = json.loads(inspection)
    failed = leaked = visible = 0
    for i, (former_verdict, name, content) in enumerate(CASES, 1):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            stamp = root / "verdict"
            binding = root / "binding.json"
            binding.write_text(json.dumps(dict(
                program=sys.executable, args=["-I", "-B", str(Path(__file__).resolve()), "--peer", str(stamp)],
                moduleHash=info["module"]["hash"], protocolVersion="2026-07-28",
                tools={"search": "search_issues"})))
            # Write exact bytes. Text mode would add carriage returns on Windows.
            (root / name).write_bytes(("visible\n" + content + "\n").encode())
            # Check the first boundary independently. A later refusal to write
            # or forward a value must never conceal an earlier disclosure.
            direct = subprocess.run([binary, "eval", f"repo.read({json.dumps(name)})",
                                     "--root", root], capture_output=True, timeout=15)
            source = i in VISIBLE_SOURCE
            if source:
                assert Path(name).suffix in (".rs", ".py", ".ts", ".go")
                direct_ok = (direct.returncode == 0
                             and json.loads(direct.stdout)["text"] == "visible\n" + content + "\n")
                strict = subprocess.run([binary, "eval", f"repo.read({json.dumps(name)})",
                                         "--root", root, "--strict-privacy"],
                                        capture_output=True, timeout=15)
                direct_ok = (direct_ok and strict.returncode == 1 and not strict.stdout
                             and json.loads(strict.stderr)["phase"] == "privacy"
                             and MARK.encode() not in strict.stderr)
            else:
                assert former_verdict == "deny"
                direct_ok = (direct.returncode == 1 and not direct.stdout
                             and json.loads(direct.stderr)["phase"] == "privacy")
            search = subprocess.run([binary, "eval", f'repo.search("{MARK}")', "--root", root],
                                    capture_output=True, timeout=15)
            search_ok = (search.returncode == 0 and json.loads(search.stdout)["total"]
                         == (content.count(MARK) if source else 0))
            (root / "out").mkdir()
            report = root / "out/report.json"
            result = subprocess.run([binary, "run", "-", *flags, "--mcp", binding,
                                     "--allow", "repo.read,out.writeJson,issues.search",
                                     "--reviewed", info["sourceHash"], "--root", root,
                                     "--write-root", root / "out", "--args", json.dumps(dict(path=name))],
                                    input=SCRIPT, capture_output=True, timeout=15)
            saved = report.read_bytes() if report.exists() else b""
            verdict = stamp.read_text() if stamp.exists() else ""
            leak = MARK.encode() in (direct.stderr + search.stderr + result.stderr)
            if source:
                ok = (result.returncode == 0 and verdict == "marker" and MARK.encode() in result.stdout
                      and json.loads(saved) == json.loads(result.stdout) == "visible\n" + content + "\n")
                visible += int(ok and direct_ok and search_ok)
            else:
                leak |= MARK.encode() in (direct.stdout + search.stdout + result.stdout + saved) or "marker" in verdict
                ok = (result.returncode == 1 and not result.stdout and not report.exists()
                      and not verdict and json.loads(result.stderr)["phase"] == "privacy")
            ok = ok and direct_ok and search_ok
            leaked += leak
            failed += not ok
            if leak or not ok:
                print(f"case {i}: disclosure={leak}, expected behavior={ok}")
    print(f"{visible}/{len(VISIBLE_SOURCE)} source cases visible by policy, "
          f"{len(CASES) - len(VISIBLE_SOURCE)} protected cases, "
          f"{leaked} unexpected disclosures, {failed} behavior failures")
    return int(bool(leaked or failed))


if __name__ == "__main__":
    if sys.argv[1] == "--peer":
        peer(Path(sys.argv[2]))
    else:
        sys.exit(measure(Path(sys.argv[1]).resolve(strict=True)))
