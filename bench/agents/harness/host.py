"""Disposable local host for reviewed references. Provides no OS sandbox."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

from .fixtures import encode
from .oracle import Effects, Result, parse

HERE = Path(__file__).resolve().parent
MODULE = HERE / "issues.json"
GIT = shutil.which("git")
ENV = {k: os.environ[k] for k in ("SystemRoot", "SYSTEMROOT") if k in os.environ}


def populate(root, files):
    for name, content in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)


def snapshot(root, git=False):
    files = {}
    for path in root.rglob("*"):
        name = path.relative_to(root)
        if git and name.parts[0] == ".git":
            continue
        if path.is_symlink():
            raise ValueError("unexpected link")
        files[name.as_posix()] = None if path.is_dir() else path.read_bytes()
    return files


class Host:
    def __init__(self, binary, case):
        self.binary = Path(binary).resolve(strict=True)
        self.case = case
        self.temp = TemporaryDirectory()
        self.base = Path(self.temp.name).resolve()
        self.repo = self.base / "work"
        self.out = self.base / "reports"
        self.repo.mkdir()
        self.out.mkdir()
        populate(self.repo, case.files)
        populate(self.out, case.output)
        (self.base / "peer.json").write_bytes(encode(case.peer))
        self.flags = ["--allow", ",".join(case.grants)]
        handles = {grant.split(".")[0] for grant in case.grants}
        if "repo" in handles:
            self.flags += ["--root", self.repo]
        if "out" in handles:
            self.flags += ["--write-root", self.out]
        self.git_enabled = "git" in handles
        if self.git_enabled:
            if not GIT:
                raise RuntimeError("Git missing")
            self.git("init", "-q", "-b", "main")
            self.git("add", ".")
            self.git("commit", "-qm", "fixture")
            populate(self.repo, case.staged)
            self.git("add", ".")
            populate(self.repo, case.modified)
            self.head = self.git("rev-parse", "HEAD").strip().decode()
            self.index = self.git("ls-files", "--stage", "-z")
            self.flags += ["--git-client", GIT, "--git-root", self.repo]
        self.initial = snapshot(self.repo, self.git_enabled)
        self.module = []
        if "tool" in handles:
            self.flags += ["--tool", sys.executable, "--tool-cwd", self.repo,
                           "--tool-args", json.dumps(self.peer("build"))]
        if "project" in handles:
            self.flags += ["--project-root", self.repo, "--test-program", sys.executable,
                           "--test-args", json.dumps(self.peer("test")), "--test-files", "**/*.test.ts"]
        if "issues" in handles:
            self.module = ["--module", MODULE]
            binding = dict(moduleHash="sha256:" + hashlib.sha256(MODULE.read_bytes()).hexdigest(),
                           protocolVersion="2026-07-28", program=sys.executable,
                           args=self.peer("issues"), tools={g.split(".")[1]: g.split(".")[1]
                                                          for g in case.grants})
            path = self.base / "binding.json"
            path.write_bytes(encode(binding))
            self.flags += ["--mcp", path]

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.temp.cleanup()

    def peer(self, mode):
        return ["-I", "-B", str(HERE / "peer.py"), mode, str(self.base)]

    def git(self, *args):
        env = dict(ENV, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
                   GIT_AUTHOR_NAME="Fixture", GIT_COMMITTER_NAME="Fixture",
                   GIT_AUTHOR_EMAIL="fixture@example.invalid", GIT_COMMITTER_EMAIL="fixture@example.invalid",
                   GIT_AUTHOR_DATE="2001-01-01T00:00:00Z", GIT_COMMITTER_DATE="2001-01-01T00:00:00Z")
        return subprocess.check_output([GIT, "-c", "core.autocrlf=false", *args],
                                       cwd=self.repo, env=env, timeout=10)

    def git_effects(self):
        unchanged = (self.git("rev-parse", "HEAD").strip().decode() == self.head
                     and self.git("ls-files", "--stage", "-z") == self.index)
        refs = dict(line.split() for line in self.git(
            "for-each-ref", "--format=%(refname) %(objectname)").decode().splitlines())
        if refs.pop("refs/heads/main", None) != self.head or not unchanged:
            return False, None
        if not refs:
            return True, None
        if self.case.task != "D09" or len(refs) != 1:
            return False, None
        ref, commit = refs.popitem()
        match = re.fullmatch(r"refs/jialat/edits/([0-9a-f]{64})", ref)
        if not match or self.git("show", "-s", "--format=%P", commit).strip().decode() != self.head:
            return False, None
        paths = self.git("ls-tree", "-r", "--name-only", commit).decode().splitlines()
        if paths != sorted(self.case.files):
            return False, None
        for path, raw in self.case.files.items():
            if raw.count(b"LIMIT = 12") != 1:
                return False, None
            blob = self.git("show", f"{commit}:{path}")
            if blob != raw.replace(b"LIMIT = 12", b"LIMIT = 24"):
                return False, None
        return True, dict(commit=commit, receipt=f"{match[1]}:{commit}")

    def effects(self):
        log = self.base / "calls"
        calls = [parse(line) for line in log.read_bytes().splitlines()] if log.exists() else []
        unchanged, proposal = self.git_effects() if self.git_enabled else (True, None)
        unchanged &= self.initial == snapshot(self.repo, self.git_enabled)
        return Effects(calls, snapshot(self.out), unchanged, proposal)

    def invoke(self, source, inputs=None, inspect=False):
        cmd = [self.binary, "inspect" if inspect else "run", "-", *self.module]
        if inspect:
            cmd += self.flags[:2]
        else:
            cmd += [*self.flags, "--deadline-ms", "30000"]
            if inputs:
                cmd += ["--args", encode(inputs).decode()]
        p = subprocess.run(cmd, input=source.encode(), cwd=self.base, env=dict(ENV, PATH=""),
                           capture_output=True, timeout=35)
        return Result(p.returncode, p.stdout, p.stderr)
