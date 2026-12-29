"""Helpers available to trial submissions. The pinned harness client stays unchanged."""
from typing import List, Optional, TypedDict

try:
    from ..harness.client import Client
except ImportError:  # the isolated worker loads both files as plain modules
    from client import Client


class Hit(TypedDict):
    path: str
    line: int
    column: int
    text: str


class Surface(Client):
    def search(self, query: str, pattern: str = "**/*", regex: bool = False) -> dict:
        return self._request("repo.search", dict(query=query, pattern=pattern, regex=regex))

    def matches(self, query: str, pattern: str = "**/*", regex: bool = False) -> List[Hit]:
        return self._request("repo.search.all", dict(query=query, pattern=pattern, regex=regex))

    def count(self, query: str, pattern: str = "**/*", regex: bool = False) -> int:
        return self._request("repo.search.count", dict(query=query, pattern=pattern, regex=regex))

    def changed(self, pattern: str = "**/*", untracked: bool = False) -> List[str]:
        return self._request("git.changed", dict(pattern=pattern, untracked=untracked))

    def test(self, targets: Optional[List[str]] = None, timeout_ms: int = 120000) -> dict:
        return self._request("project.test", dict(targets=targets, timeout=timeout_ms))
