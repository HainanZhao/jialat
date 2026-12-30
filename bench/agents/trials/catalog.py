"""Build one public task description. Never pass oracle notes to a session."""
import inspect
from pathlib import Path
import subprocess

from ..harness.fixtures import encode
from ..harness.host import ENV, MODULE
from ..harness.oracle import parse
from ..harness.replay import ROOT
from .helpers import METHODS, call_limit
from .surface import Surface

GUIDES = Path(__file__).with_name("guides")

PYTHON = {
    "repo.read": ("read", "json"), "repo.search": ("matches", "search", "count"),
    "repo.log": ("log",), "repo.files": ("files",), "out.writeJson": ("write_json",),
    "tool.run": ("run",), "git.changed": ("changed",), "project.test": ("test",),
    "git.plan": ("plan",), "git.propose": ("propose",), "issues.search": ("search_issues",),
    "issues.create": ("create_issue",),
}


def contract(case):
    if case.hidden:
        raise ValueError("private fixture cannot supply a session prompt")
    spec = (ROOT / "development.md").read_text(encoding="utf8").splitlines()
    row, = (s for s in spec if s.startswith(f"| {case.task} |"))
    # Only the public prompt column is allowed. The last column describes
    # specific fixture construction and belongs exclusively to the evaluator.
    task = row.split("|")[2].strip()
    shape = parse(Path(__file__).with_name("contracts.json").read_bytes())[case.task]
    args = f"Visible arguments {encode(case.inputs).decode()}." if case.inputs else "No task inputs."
    return "\n".join([spec[2], f"{case.task} {task} {shape}", args])


def typename(schema):
    if type(schema.get("const")) is bool:
        return "bool"
    if "$ref" in schema:
        return schema["$ref"].split("/")[-1]
    if "anyOf" in schema:
        inner, = [x for x in schema["anyOf"] if x.get("type") != "null"]
        return typename(inner) + "?"
    if schema.get("type") == "array":
        return typename(schema["items"]) + "[]"
    if "enum" in schema:
        return " | ".join(encode(v).decode() for v in schema["enum"])
    return {"integer":"int", "boolean":"bool", "string":"string", "number":"float64"}[schema["type"]]


def legacy_fields(binary, op, flags):
    # Older pinned builds support schema, but tools has no field descriptions.
    if op == "repo.read":
        return {"Document": "{ path: string, text: string }"}
    if op == "repo.search":
        return {"Hit[]": "only .count(), or return the whole search"}
    kind, params, expr = METHODS[op]
    source = f"task fields({params}) needs {op.split('.')[0]}:{kind} {{ return try {expr} }}"
    data = parse(subprocess.check_output([binary, "schema", "-", *flags], input=source.encode(),
                                        env=ENV, timeout=10))
    fields = {}
    for name, definition in data["outputSchema"].get("$defs", {}).items():
        if name == "Run" and "oneOf" in definition:
            # Only the complete capture variant exposes the stream fields
            # available to scripts. Omitted byte counts are display metadata.
            definition, = (v for v in definition["oneOf"]
                           if v["properties"]["complete"].get("const") is True)
        if "properties" in definition:
            pairs = (f"{k}: {typename(v)}" for k, v in definition["properties"].items())
            fields[name] = "{ " + ", ".join(pairs) + " }"
        else:
            fields[name] = typename(definition)
    return fields


def _sections(binary, case, language):
    public = contract(case)
    if language not in ("python", "jialat"):
        raise ValueError("unsupported language")
    guides = {name: (GUIDES / f"{name}.md").read_text(encoding="utf8")
              for name in ("python", "jialat")}
    sizes = [len(text.split()) for text in guides.values()]
    if not 0 < sizes[0] == sizes[1] <= 500:
        raise ValueError("trial guides must have equal word counts between 1 and 500")
    guide = guides[language]

    def tools(*flags):
        return parse(subprocess.check_output([binary, "tools", *flags], env=ENV, timeout=10))

    def shapes(fields):
        lines = []
        for name, shape in sorted(fields.items()):
            line = f"{name} = {shape}"
            if language == "python":
                for old, new in (("FileInfo", "File"), ("LogPage", "Page"), ("LogLine", "Line")):
                    line = line.replace(old, new)
            lines.append(line)
        return lines

    catalog, fields, pages = [], {}, {}
    for op in case.grants:
        handle, name = op.split(".")
        flags = ["--module", MODULE] if handle == "issues" else []
        data = tools(op, *flags)
        definitions = {}
        if op not in ("repo.read", "repo.search") or language == "jialat":
            definitions = data["types"] if "types" in data else legacy_fields(binary, op, flags)
        elif op == "repo.search":
            definitions["Hit"] = data.get("types", {}).get("Hit", "{ path: string, line: int, column: int, text: string }")
        fields.update(definitions)
        start = len(catalog)
        if language == "python":
            names = ["client." + method for method in PYTHON[op]]
            for method in PYTHON[op]:
                sig = str(inspect.signature(getattr(Surface, method)))
                sig = sig.replace("self, ", "").replace("(self)", "()")
                catalog.append("client." + method + sig.replace("bench.agents.harness.client.", "")
                               .replace("bench.agents.trials.surface.", "").replace("typing.", ""))
        else:
            names = [op]
            catalog.append(op + (data["methods"][op] if flags else data[handle][name]))
        for key, signature in zip(names, catalog[start:]):
            related = {} if key in ("client.count", "client.search") else definitions
            pages["?" + key] = "\n".join([signature, *shapes(related)])
    if language == "jialat":
        builtins = tools()
        if "repo.read" in case.grants:
            catalog.append("repo.json" + builtins["repo"]["json"])
            pages["?repo.json"] = catalog[-1]
        for handle in ("text", "json"):
            catalog.extend(f"{handle}.{k}{v}" for k, v in builtins[handle].items())
    if language == "python":
        catalog.append("Recoverable failures raise HelperError with .code and .message. Prints are discarded.")
        if "repo.read" in case.grants:
            catalog.append("Use typing.Optional[T] for nullable values. Declare optional keys in a TypedDict with total=False.")
        if fields:
            catalog.append("Records are dictionaries. T[] means a list and T? permits None.")
    limits = (f"Three attempts, 30 seconds per execution, tool call limit {call_limit(case.task)}, "
              "4096 output bytes. The second fixture is private.")
    pages["?guide"] = guide.strip()
    pages["?tools"] = "\n".join(["Available methods and result types.", *catalog, *shapes(fields)])
    return public, limits, pages


def prompt(binary, case, language):
    public, limits, pages = _sections(binary, case, language)
    return "\n".join([pages["?guide"], public, pages["?tools"], "Submit raw source only. " + limits])


def progressive(binary, case, language):
    public, limits, pages = _sections(binary, case, language)
    names = " ".join(q[1:] for q in pages if q not in ("?tools", "?guide"))
    intro = "Submit JIALAT source." if language == "jialat" else "Submit Python def solve(client, inputs)."
    message = "\n".join([intro, public, "Granted methods " + (names or "none"), limits,
                         "Up to four help requests per trial. Send ?guide, ?tools or ? followed "
                         "immediately by a listed method name. Other replies count as source."])
    return message, pages
