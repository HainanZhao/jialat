"""Typed Python helper surface. The host supplies the request transport."""
import json
from typing import Callable, List, Optional, Type, TypedDict, TypeVar, get_args, get_origin

T = TypeVar("T")


class Error(Exception):
    def __init__(self, diagnostic):
        self.diagnostic = diagnostic
        super().__init__(diagnostic.get("error", "request failed"))


class File(TypedDict):
    path: str
    bytes: int


class Line(TypedDict):
    line: int
    text: str


class Page(TypedDict):
    lines: List[Line]
    more: bool
    pending: bool
    next: str
    redactions: int


class Issue(TypedDict):
    id: int
    title: str
    open: bool


class Run(TypedDict, total=False):
    complete: bool
    exitCode: int
    timedOut: bool
    stdout: str
    stderr: str
    stdoutOmittedBytes: Optional[int]
    stderrOmittedBytes: Optional[int]


def decode(value, schema, path="$"):
    if get_origin(schema) is list and type(value) is list:
        item, = get_args(schema)
        return [decode(v, item, f"{path}[{i}]") for i, v in enumerate(value)]
    if isinstance(schema, type) and issubclass(schema, dict) and hasattr(schema, "__annotations__"):
        fields = schema.__annotations__
        if type(value) is dict and value.keys() == fields.keys():
            return {k: decode(value[k], t, f"{path}.{k}") for k, t in fields.items()}
    if type(value) is schema and (schema in (bool, str) or
                                  schema is int and -(2**63) <= value < 2**63):
        return value
    raise Error(dict(phase="execute", error=f"{path}: expected {schema.__name__}"))


class Client:
    def __init__(self, request: Callable[[str, dict], object]):
        self._request = request

    def read(self, path: str) -> str:
        return self._request("repo.read", dict(path=path))

    def json(self, path: str, schema: Type[T]) -> T:
        def unique(pairs):
            if len(dict(pairs)) != len(pairs):
                raise ValueError("duplicate key")
            return dict(pairs)
        try:
            data = json.loads(self.read(path), object_pairs_hook=unique)
        except ValueError:
            raise Error(dict(phase="execute", error="invalid JSON")) from None
        return decode(data, schema)

    def search(self, query: str, pattern: str = "**/*") -> dict:
        return self._request("repo.search", dict(query=query, pattern=pattern))

    def count(self, query: str, pattern: str = "**/*") -> int:
        return self._request("repo.search.count", dict(query=query, pattern=pattern))

    def files(self, pattern: str = "**/*", min_bytes: int = 0) -> List[File]:
        return self._request("repo.files", dict(pattern=pattern, minimum=min_bytes))

    def log(self, path: str, after: str = "", limit: int = 20, finished: bool = False) -> Page:
        return self._request("repo.log", dict(path=path, after=after, limit=limit, finished=finished))

    def write_json(self, path: str, value: object) -> str:
        data = json.dumps(value, allow_nan=False, ensure_ascii=False)
        return self._request("out.writeJson", dict(path=path, data=data))

    def run(self) -> Run:
        return self._request("tool.run", {})

    def changed(self, pattern: str) -> List[str]:
        return self._request("git.changed", dict(pattern=pattern))

    def test(self, targets: List[str]) -> dict:
        return self._request("project.test", dict(targets=targets))

    def plan(self, path: str, old: str, replacement: str) -> dict:
        return self._request("git.plan", dict(path=path, old=old, replacement=replacement))

    def propose(self, path: str, old: str, replacement: str) -> dict:
        return self._request("git.propose", dict(path=path, old=old, replacement=replacement))

    def search_issues(self, query: str) -> List[Issue]:
        return self._request("issues.search", dict(query=query))

    def create_issue(self, title: str) -> dict:
        return self._request("issues.create", dict(title=title))
