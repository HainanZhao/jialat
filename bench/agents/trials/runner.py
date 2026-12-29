"""One fresh development trial. Only result metadata for the hidden fixture leaves the host."""
import inspect
import math
import re
from pathlib import Path
import platform
import subprocess
import tempfile
import time

from ..harness.client import Client
from ..harness.fixtures import TASKS, encode, fixture
from ..harness.host import ENV, MODULE, Host
from ..harness.oracle import Result, correct, parse
from ..harness.replay import LOCK, ROOT, digest, verify
from ..observe import phase
from . import sandbox

PYTHON = {
    "repo.read": ("read", "json"), "repo.search": ("search", "count"),
    "repo.log": ("log",), "repo.files": ("files",), "out.writeJson": ("write_json",),
    "tool.run": ("run",), "git.changed": ("changed",), "project.test": ("test",),
    "git.plan": ("plan",), "git.propose": ("propose",), "issues.search": ("search_issues",),
    "issues.create": ("create_issue",),
}
ONCE = {"D04", "D14", "D15"}


class TimedHost(Host):
    def start(self):
        self.deadline = time.monotonic() + 30
        self.limit = 1 if self.case.task in ONCE else 256

    def invoke(self, source, inputs=None, inspect=False):
        remaining = int((self.deadline - time.monotonic()) * 1000)
        if remaining < 1:
            raise TimeoutError
        cmd = [self.binary, "inspect" if inspect else "run", "-", *self.module,
               "--deadline-ms", str(remaining), "--max-memory-mib", "256"]
        if inspect:
            cmd += self.flags[:2]
        else:
            cmd += [*self.flags, "--max-calls", str(self.limit)]
            if inputs:
                cmd += ["--args", encode(inputs).decode()]
        try:
            proc = subprocess.run(cmd, input=source.encode(), env=dict(ENV, PATH=""),
                                  cwd=self.base, capture_output=True, timeout=remaining/1000 + 1)
        except subprocess.TimeoutExpired:
            # Do not retry if a dispatched operation's outcome is uncertain.
            raise sandbox.Unavailable("CLI did not terminate after its host deadline") from None
        return Result(proc.returncode, proc.stdout, proc.stderr)


def prompt(binary, case, language):
    spec = (ROOT / "development.md").read_text(encoding="utf8")
    row, = (line for line in spec.splitlines() if line.startswith(f"| {case.task} |"))
    guide = (ROOT / "guides" / f"{language}.md").read_text(encoding="utf8")
    if language == "python":
        catalog = []
        for op in case.grants:
            for name in PYTHON[op]:
                sig = str(inspect.signature(getattr(Client, name))).replace("self, ", "").replace("(self)", "()")
                catalog.append(name + sig.replace("client.", "").replace("bench.agents.harness.", ""))
    else:
        def tools(*flags):
            return parse(subprocess.check_output([binary, "tools", *flags], env=ENV, timeout=10))
        builtins = tools()
        methods = tools("--module", MODULE)["methods"] if "issues" in case.grants[0] else {}
        catalog = []
        for op in case.grants:
            handle, name = op.split(".")
            catalog.append(op + (methods[op] if op in methods else builtins[handle][name]))
        for handle in ("text", "json"):
            catalog.extend(f"{handle}.{k}{v}" for k, v in builtins[handle].items())
    args = f"Visible arguments {encode(case.inputs).decode()}." if case.inputs else "No task inputs."
    return "\n".join([guide.strip(), spec.splitlines()[2], row, args,
                      "Use only these methods and the granted operations.",
                      *catalog, "Submit raw source only. Three attempts, 30 seconds per execution, "
                      "4096 output bytes. The second fixture is private."])


def screen(binary, text):
    # Use the installed policy on a disposable, unstructured text file. No
    # submission, child output or diagnostic is included in an error message.
    with tempfile.TemporaryDirectory() as folder:
        Path(folder, "message.txt").write_bytes(text.encode())
        p = subprocess.run([binary, "eval", 'text.length(repo.read("message.txt").text)',
                            "--root", folder, "--allow", "repo.read"],
                           env=ENV, capture_output=True, timeout=10)
        if p.returncode == 0:
            return True
        if p.returncode == 1 and parse(p.stderr).get("phase") == "privacy":
            return False
        raise sandbox.Unavailable("could not screen trial message")


def diagnostic(binary, result):
    if result.code == -1:
        return "Execution budget exceeded."
    if result.code != 1:
        return "Visible answer or effects did not match."
    error = parse(result.err)
    if error.get("phase") == "privacy":
        return "Privacy policy refused this operation."
    text = error.get("error", "execution failed")
    if (not isinstance(text, str) or len(text.encode()) > 700 or not screen(binary, text)
            or str(Path.home()) in text or tempfile.gettempdir() in text):
        return "Diagnostic withheld."
    if error.get("dispatched") is True:
        text += " Already dispatched. Do not repeat."
    return text


def evaluate(binary, task, language, source):
    if language not in ("jialat", "python"):
        raise ValueError("invalid language")
    if len(source.encode()) > 65536:
        raise ValueError("submission exceeds 64 KiB")
    if not screen(binary, source):
        return dict(check="privacy", runs=[]), "Submission withheld for privacy.", False
    runs = []
    visible = ""
    for hidden in (False, True):
        case = fixture(task, hidden)
        with TimedHost(binary, case) as host:
            host.start()
            if not hidden:
                check = (sandbox.execute(host, source, inspect=True) if language == "python"
                         else host.invoke(source, inspect=True))
                if check.code:
                    stage = {"parse":"syntax", "check":"type", "privacy":"privacy"}.get(
                        phase(check) if check.code == 1 else None, "other")
                    return dict(check=stage, runs=[]), diagnostic(binary, check), stage != "privacy"
            host.start()
            start = time.monotonic()
            if language == "python":
                result = sandbox.execute(host, source, case.inputs, limit=host.limit)
            else:
                result = host.invoke(source, case.inputs)
            elapsed = round(1000 * (time.monotonic() - start))
            effects = host.effects()
            passed = correct(case, result, effects)
            run = dict(correct=passed, exitCode=result.code, milliseconds=elapsed,
                       calls=len(effects.calls))
            if result.code in (0, 1):
                run["privacyRefused"] = phase(result) == "privacy"
            runs.append(run)
            if not hidden:
                if passed:
                    visible = "Visible fixture passed."
                elif result.code == 0 and effects.calls != case.calls:
                    visible = "Visible call count, arguments or order did not match."
                elif result.code == 0 and not effects.unchanged:
                    visible = "Visible workspace or Git state changed unexpectedly."
                else:
                    visible = diagnostic(binary, result)
    # Never construct feedback from a hidden diagnostic or output.
    feedback = visible if runs[1]["correct"] else visible + " Hidden fixture failed."
    return dict(check="accepted", runs=runs), feedback, True


def trial(binary, task, language, number, submit, *, settings):
    """submit receives the next visible message and returns one complete script."""
    if task not in TASKS or language not in ("jialat", "python") or number not in (1, 2, 3):
        raise ValueError("invalid trial identifier")
    if (type(settings) is not dict or set(settings) != {"model", "sampling"}
            or not isinstance(settings["model"], str)
            or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_./:-]{0,127}", settings["model"])
            or not isinstance(settings["sampling"], dict)
            or not all(re.fullmatch(r"[a-z_]{1,32}", k) and type(v) in (float, int)
                       and abs(v) <= 2**64 and math.isfinite(v)
                       for k, v in settings["sampling"].items())):
        raise ValueError("model identifier and numeric sampling settings required")
    if language == "python" and platform.system() != "Darwin":
        raise sandbox.Unavailable("Python worker requires macOS")
    lock = parse(LOCK.read_bytes())
    verify(lock)
    binary = Path(binary).resolve(strict=True)
    fingerprint = digest(binary.read_bytes())
    if not screen(binary, encode(settings).decode()):
        raise ValueError("sensitive trial metadata")
    message = prompt(binary, fixture(task, False), language)
    messages, attempts = [], []
    complete = True
    for _ in range(3):
        source = submit(message)
        if type(source) is not str:
            raise ValueError("expected one complete source string")
        attempt, feedback, retain = evaluate(binary, task, language, source)
        attempts.append(attempt)
        if retain and not any(run.get("privacyRefused") for run in attempt["runs"]):
            messages.extend((message, source))
        else:
            complete = False
        if attempt["runs"] and all(run["correct"] for run in attempt["runs"]):
            break
        message = feedback + " Submit a complete revised program."
    if fingerprint != digest(binary.read_bytes()):
        raise sandbox.Unavailable("executable changed during trial")
    verify(lock)
    record = dict(task=task, trial=number, language=language, attempt=1,
                  **attempts[0], retries=attempts[1:], binary=fingerprint,
                  lock=digest(encode(lock)), fixtures=lock["fixtures"][task],
                  python=platform.python_version(), settings=settings)
    if complete:
        record["messages"] = messages
    else:
        record["transcriptWithheld"] = True
    return record
