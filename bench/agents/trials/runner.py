"""One fresh development trial. Only result metadata for the hidden fixture leaves the host."""
import hashlib
import json
import math
import re
from pathlib import Path
import platform
import subprocess
import tempfile
import time

from ..harness.client import Client
from ..harness.fixtures import TASKS, encode, fixture
from ..harness.host import ENV, Host
from ..harness.oracle import Result, correct, parse
from ..harness.replay import LOCK, digest, verify
from ..observe import phase
from . import sandbox
from .catalog import contract, prompt
from .helpers import call_limit


def approval(host):
    """The id that git.plan returns for the two edits in D09. The host approves nothing else."""
    edits = [[path, "LIMIT = 12", "LIMIT = 24"] for path in sorted(host.case.files)]
    binding = ["jialat-edits-v1", str(host.repo), host.head, edits]
    return hashlib.sha256(json.dumps(binding, ensure_ascii=False, separators=(",", ":"))
                          .encode()).hexdigest()


class TimedHost(Host):
    def __init__(self, binary, case):
        super().__init__(binary, case)
        if case.task == "D09":
            self.flags += ["--approve-edit", approval(self)]

    def start(self):
        self.deadline = time.monotonic() + 30
        self.limit = call_limit(self.case.task)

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
        if proc.returncode == 1:
            # Only the CLI watchdog can produce this phase. A user-thrown
            # error with the same text still belongs to the submission.
            error = parse(proc.stderr)
            if (error.get("phase") == "limit"
                    and error.get("error", "").startswith("peak memory unavailable")):
                raise sandbox.Unavailable("CLI memory observation failed")
        return Result(proc.returncode, proc.stdout, proc.stderr)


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


def deliberate(source, error):
    """Whether the program itself refused, with raise in Python or throw in JIALAT."""
    if error.get("deliberate") is True:
        return True
    lines = re.match(r"(?:(?:line \d+|in \w+): )*", error["error"])[0]
    numbers = re.findall(r"line (\d+)", lines)
    rows = source.split("\n")
    return bool(numbers) and 0 < int(numbers[-1]) <= len(rows) and "throw " in rows[int(numbers[-1])-1]


def accepted(case, result, effects, source):
    # The public contract asks for a refusal, not for a wording. A program that
    # checks the type itself and raises refuses as correctly as a typed decoder.
    # A crash on the unexpected value earns nothing.
    if (case.refusal == "type" and result.code == 1 and not result.out
            and phase(result) == "execute" and deliberate(source, parse(result.err))):
        result = Result(1, b"", encode(dict(phase="execute", error="retries: expected int")))
    return correct(case, result, effects)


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
            passed = accepted(case, result, effects, source)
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
    case = fixture(task, False)
    message = prompt(binary, case, language)
    contract_hash = digest(contract(case).encode())
    prompt_hash = digest(message.encode())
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
                  contractHash=contract_hash, promptHash=prompt_hash,
                  python=platform.python_version(), settings=settings)
    if complete:
        record["messages"] = messages
    else:
        record["transcriptWithheld"] = True
    return record
