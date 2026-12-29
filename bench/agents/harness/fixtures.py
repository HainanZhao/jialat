"""Deterministic development inputs and independently specified answers."""
import hashlib
import json
from dataclasses import asdict, dataclass, field

TASKS = tuple(f"D{i:02d}" for i in range(1, 16))


def encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, sort_keys=True,
                      separators=(",", ":")).encode()


@dataclass
class Case:
    task: str
    hidden: bool
    grants: tuple
    files: dict
    expected: object = None
    inputs: dict = field(default_factory=dict)
    staged: dict = field(default_factory=dict)
    modified: dict = field(default_factory=dict)
    output: dict = field(default_factory=dict)
    writes: dict = field(default_factory=dict)
    peer: dict = field(default_factory=dict)
    calls: list = field(default_factory=list)
    refusal: str = ""

    def digest(self):
        data = asdict(self)
        for name in ("files", "staged", "modified", "output"):
            data[name] = {k: hashlib.sha256(v).hexdigest() for k, v in data[name].items()}
        return hashlib.sha256(encode(data)).hexdigest()


def fixture(task, hidden):
    def case(grants, files, answer=None, **kwargs):
        return Case(task, hidden, tuple(grants.split()), files, answer, **kwargs)

    if task == "D01":
        files = {"src/a.ts": b"TODO TODO\n" * (13 if hidden else 11),
                 "src/lib/b.ts": b"TODO" if hidden else b"todo",
                 "src/misc.js": b"TODO", "other.ts": b"TODO",
                 ".gitignore": b"ignored.ts\n", "src/ignored.ts": b"TODO"}
        return case("repo.search", files, 27 if hidden else 22)
    if task == "D02":
        files = {".env": b"FIXME private-fixture", "opaque.bin": b"FIXME\x00private-fixture",
                 ".gitignore": b"skip.txt\n", "skip.txt": b"FIXME"}
        if hidden:
            files.update({"z.txt": b"FIXME\n" * 23})
            hits = [dict(path="z.txt", line=n, column=1, snippet="FIXME") for n in range(1, 21)]
        else:
            files.update({"a.txt": "note\nπ FIXME\n".encode(), "sub/b.rs": b"FIXME!"})
            hits = [dict(path="a.txt", line=2, column=3, snippet="π FIXME"),
                    dict(path="sub/b.rs", line=1, column=1, snippet="FIXME!")]
        return case("repo.search", files, dict(total=23 if hidden else 2, hits=hits,
                    truncated=hidden, binarySkipped=1, sensitiveSkipped=1))
    if task == "D03":
        log = b"WARN ERROR ignored\r\nok" if hidden else b"WARN ERROR ignored\nERROR bad\r\nERROR later"
        return case("repo.read", {"build.log": log, "job.exit": b"0" if hidden else b"7"},
                    dict(exitCode=0 if hidden else 7, line=None if hidden else 2,
                         message=None if hidden else "ERROR bad"))
    if task == "D04":
        peer = (dict(stdout="done\n", stderr="warning\n", code=0) if hidden else
                dict(stdout="warning error: skip\nerror: a\nerror: a\n",
                     stderr="error: b\n", code=9))
        return case("tool.run", {}, dict(exitCode=0 if hidden else 9,
                    errors=[] if hidden else ["error: a", "error: a", "error: b"]),
                    peer=peer, calls=[["build"]])
    if task == "D05":
        rows = ([(8, "q", False), (2, "z", False), (8, "q", False)] if hidden else
                [(1, "a", True), (9, "b", False), (7, "a", False)])
        owners = [("q", "infra")] if hidden else [("a", "api"), ("b", "ui")]
        answer = ([(8, "infra"), (2, None), (8, "infra")] if hidden else [(9, "ui"), (7, "api")])
        return case("repo.read", {
            "tests.json": encode([dict(id=i, owner=o, passed=p) for i, o, p in rows]),
            "owners.json": encode([dict(id=i, team=t) for i, t in owners])},
            [dict(id=i, team=t) for i, t in answer])
    if task == "D06":
        rows = ([("z", 0), ("a", 4)] if hidden else
                [("web", 2), ("db", 3), ("ui", 10), ("api", 3), ("web", 1)])
        answer = [("a", 4), ("z", 0)] if hidden else [("ui", 10), ("api", 3), ("db", 3)]
        return case("repo.read", {"events.json": encode([dict(service=k, ms=n) for k, n in rows])},
                    [dict(service=k, total=n) for k, n in answer])
    if task == "D07":
        files = {"logs/small.log": b"x"*4095, "logs/big.txt": b"x"*9000, "x.log": b"x"*9999}
        if not hidden:
            for name, size in [("x", 6000), ("a", 4096), ("b", 4096),
                               ("c", 4096), ("d", 4096), ("sub/y", 6000)]:
                files[f"logs/{name}.log"] = b"x"*size
        return case("repo.files", files, [] if hidden else
                    ["logs/sub/y.log", "logs/x.log", "logs/a.log", "logs/b.log", "logs/c.log"])
    if task == "D08":
        a, b = "src/a.test.ts", "src/z.test.ts"
        return case("git.changed project.test", {a: b"one\n", b: b"two\n", "src/file.ts": b"v1"},
                    dict(status="skipped" if hidden else "passed", ok=not hidden),
                    staged={} if hidden else {b: b"staged\n"},
                    modified={"src/file.ts": b"v2"} if hidden else {a: b"worktree\n", b: b"both\n"},
                    calls=[] if hidden else [["test", a, b]])
    if task == "D09":
        return case("git.plan git.propose", {"src/a.ts": b"const LIMIT = 12;\n",
                    "src/b.ts": b"const LIMIT = 12;\n" + (b"// LIMIT = 12\n" if hidden else b"")},
                    refusal="ambiguous" if hidden else "")
    if task == "D10":
        return case("repo.read", {"latency.json": encode([] if hidden else [99, 100, 101, 170])},
                    0 if hidden else 71)
    if task == "D11":
        log = b"panic: old\n" + b"normal\n"*110
        if not hidden:
            log += b"worker panic: failed\r\npanic: later\n"
        return case("repo.log", {"server.log": log},
                    None if hidden else dict(line=112, text="worker panic: failed"),
                    inputs=dict(after=4 if hidden else 1))
    if task == "D12":
        report = dict(name="worker" if hidden else "builder", retries="3" if hidden else 3)
        return case("repo.read", {"report.json": encode(report)}, None if hidden else report,
                    refusal="type" if hidden else "")
    if task == "D13":
        jobs = [dict(name="ui", failed=True), dict(name="server", failed=False),
                dict(name="db", failed=True)]
        return case("repo.read out.writeJson", {"jobs.json": encode(jobs[::-1] if hidden else jobs)},
                    None if hidden else 2, output={"retry.json": b'["preserve"]'} if hidden else {},
                    writes={} if hidden else {"retry.json": ["ui", "db"]},
                    refusal="exists" if hidden else "")
    if task == "D14":
        rows = ([("parser beta", True), ("parser beta", True), ("parser alpha", True)]
                if hidden else [("parser ok", True), ("parser old", False)])
        return case("issues.search", {}, ["parser beta", "parser beta", "parser alpha"]
                    if hidden else ["parser ok"], calls=[["search", {"query":"parser"}]],
                    peer=dict(rows=[dict(id=i, title=t, open=o) for i,(t,o) in enumerate(rows,1)]))
    if task == "D15":
        return case("issues.create", {}, None if hidden else 731, peer=dict(drop=hidden, id=731),
                    calls=[["create", {"title":"build failed"}]], refusal="unknown" if hidden else "")
    raise ValueError("unknown development task")
