"""Host-owned templates. Neither operation names nor arguments become source text."""
from .client import Error
from .oracle import parse

# Handle type, parameters, expression. All programs are fixed by the host.
METHODS = {
    "repo.read": ("ReadDir", "path:string", "repo.read(path).text"),
    "repo.search": ("ReadDir", "query:string,pattern:string", "repo.search(query,inFiles:pattern)"),
    "repo.search.count": ("ReadDir", "query:string,pattern:string",
                          "repo.search(query,inFiles:pattern).count()"),
    "repo.files": ("ReadDir", "pattern:string,minimum:int", "repo.files(pattern,minBytes:minimum)"),
    "repo.log": ("ReadDir", "path:string,after:string,limit:int,finished:bool",
                 "repo.log(path,after:after,limit:limit,finished:finished)"),
    "tool.run": ("Tool", "", "tool.run()"),
    "git.changed": ("Git", "pattern:string", "git.changed(pattern)"),
    "project.test": ("Project", "targets:string[]", "project.test(targets:targets)"),
    "git.plan": ("Git", "path:string,old:string,replacement:string", "git.plan(path,old,replacement)"),
    "git.propose": ("Git", "path:string,old:string,replacement:string", "git.propose(path,old,replacement)"),
    "out.writeJson": ("WriteDir", "path:string,data:string",
                      "out.writeJson(path,try json.decode<Json>(data))"),
    "issues.search": ("Issues", "query:string", "issues.search(query)"),
    "issues.create": ("Issues", "title:string", "issues.create(title)"),
}


class Bridge:
    def __init__(self, host):
        self.host = host
        self.terminal = None

    def request(self, name, args):
        if self.terminal:
            raise self.terminal
        if name not in METHODS or ".".join(name.split(".")[:2]) not in self.host.case.grants:
            self.terminal = Error(dict(phase="authorize", error="operation outside grant"))
            raise self.terminal
        kind, params, expr = METHODS[name]
        alias = name.split(".")[0]
        source = f"task request({params}) needs {alias}:{kind} {{ return try {expr} }}"
        result = self.host.invoke(source, args)
        if result.code:
            error = Error(parse(result.err))
            if error.diagnostic.get("dispatched") or error.diagnostic.get("phase") == "privacy":
                self.terminal = error
            raise error
        return parse(result.out)
