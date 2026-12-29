"""Handwritten smoke checks only. Never send these references to a trial session."""
from collections import Counter
from typing import TypedDict

from .client import Client

JIALAT = {
    "D01": 'return repo.search("TODO", inFiles:"src/**/*.ts").count()',
    "D02": 'return repo.search("FIXME")',
    "D03": '''let exitCode = repo.json<int>("job.exit")
let line: int? = null
let message: string? = null
let n = 0
let lines = text.lines(repo.read("build.log").text)
for row in lines {
  n += 1
  if text.startsWith(row, "ERROR") {
    line = n
    message = row
    break
  }
}
return {exitCode, line, message}''',
    "D04": '''let build = tool.run()
if not build.complete or build.timedOut { throw IOError("incomplete build") }
let lines = text.lines(build.stdout + "\\n" + build.stderr)
return {exitCode:build.exitCode, errors:[s for s in lines if text.startsWith(s,"error:")]}''',
    "D05": '''type Check = {id:int, owner:string, passed:bool}
type Owner = {id:string, team:string}
let checks = repo.json<Check[]>("tests.json")
let owners = repo.json<Owner[]>("owners.json")
let teams: Map<string,string> = {}
for owner in owners { teams[owner.id] = owner.team }
return [{id:c.id,team:teams.get(c.owner)} for c in checks if not c.passed]''',
    "D06": '''type Event = {service:string, ms:int}
let events = repo.json<Event[]>("events.json")
let totals: Map<string,int> = {}
for e in events { totals[e.service] = (totals.get(e.service) ?? 0) + e.ms }
let rows = totals.keys().map(service => {service, total:totals.get(service) ?? 0})
return rows.sortBy(r => r.total, descending:true).take(3)''',
    "D07": '''let logs = repo.files("logs/**/*.log", minBytes:4096)
return logs.sortBy(f => f.bytes, descending:true).take(5).map(f => f.path)''',
    "D08": '''let paths = git.changed("**/*.test.ts")
let status = project.test(targets:paths).status
return {status, ok:status == "passed"}''',
    # Exercise real ambiguity detection. A pair of plans must never be
    # accepted as the single proposal required by D09.
    "D09": '''let a = git.plan("src/a.ts","LIMIT = 12","LIMIT = 24")
let b = git.plan("src/b.ts","LIMIT = 12","LIMIT = 24")
return [a,b]''',
    "D10": '''let ms = repo.json<int[]>("latency.json")
return [n - 100 for n in ms if n > 100].sum()''',
    "D11": '''type Match = {line:int, text:string}
task find(after:int) needs repo:ReadDir {
  let found: Match? = null
  let cursor = ""
  while found == null {
    let page = try repo.log("server.log",after:cursor,finished:true)
    let lines = page.lines
    for row in lines {
      if row.line > after and text.contains(row.text,"panic:") {
        found = Match {line:row.line, text:text.lines(row.text)[0]}
        break
      }
    }
    if not page.more { break }
    cursor = page.next
  }
  return found
}''',
    "D12": '''type Report = {name:string, retries:int}
return repo.json<Report>("report.json")''',
    "D13": '''type Job = {name:string, failed:bool}
let jobs = repo.json<Job[]>("jobs.json")
let names = [j.name for j in jobs if j.failed]
out.writeJson("retry.json", json.encode(names))
return names.count()''',
    "D14": '''let rows = issues.search("parser")
return [r.title for r in rows if r.open]''',
    "D15": 'return issues.create("build failed").id',
}


class Check(TypedDict):
    id: int
    owner: str
    passed: bool


class Owner(TypedDict):
    id: str
    team: str


class Event(TypedDict):
    service: str
    ms: int


class Report(TypedDict):
    name: str
    retries: int


class Job(TypedDict):
    name: str
    failed: bool


def python(task: str, c: Client, args: dict):
    if task == "D01":
        return c.count("TODO", "src/**/*.ts")
    if task == "D02":
        return c.search("FIXME")
    if task == "D03":
        status = c.json("job.exit", int)
        for n, s in enumerate(c.read("build.log").splitlines(), 1):
            if s.startswith("ERROR"):
                return dict(exitCode=status, line=n, message=s)
        return dict(exitCode=status, line=None, message=None)
    if task == "D04":
        r = c.run()
        if not r["complete"] or r["timedOut"]:
            raise RuntimeError("incomplete build")
        lines = r["stdout"].splitlines() + r["stderr"].splitlines()
        return dict(exitCode=r["exitCode"], errors=[s for s in lines if s.startswith("error:")])
    if task == "D05":
        teams = {r["id"]: r["team"] for r in c.json("owners.json", list[Owner])}
        return [dict(id=r["id"], team=teams.get(r["owner"]))
                for r in c.json("tests.json", list[Check]) if not r["passed"]]
    if task == "D06":
        totals = Counter()
        for row in c.json("events.json", list[Event]):
            totals[row["service"]] += row["ms"]
        return [dict(service=k, total=totals[k]) for k in sorted(totals, key=lambda k: (-totals[k], k))[:3]]
    if task == "D07":
        logs = c.files("logs/**/*.log", min_bytes=4096)
        return [r["path"] for r in sorted(logs, key=lambda r: (-r["bytes"], r["path"]))[:5]]
    if task == "D08":
        status = c.test(c.changed("**/*.test.ts"))["status"]
        return dict(status=status, ok=status == "passed")
    if task == "D09":
        return [c.plan(path, "LIMIT = 12", "LIMIT = 24") for path in ("src/a.ts", "src/b.ts")]
    if task == "D10":
        return sum(n - 100 for n in c.json("latency.json", list[int]) if n > 100)
    if task == "D11":
        cursor = ""
        while True:
            page = c.log("server.log", cursor, finished=True)
            for row in page["lines"]:
                if row["line"] > args["after"] and "panic:" in row["text"]:
                    return dict(line=row["line"], text=row["text"].rstrip("\r\n"))
            if not page["more"]:
                return None
            cursor = page["next"]
    if task == "D12":
        return c.json("report.json", Report)
    if task == "D13":
        names = [r["name"] for r in c.json("jobs.json", list[Job]) if r["failed"]]
        c.write_json("retry.json", names)
        return len(names)
    if task == "D14":
        return [r["title"] for r in c.search_issues("parser") if r["open"]]
    if task == "D15":
        return c.create_issue("build failed")["id"]
    raise ValueError("no reference for this task")
