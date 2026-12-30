"""macOS worker control. The worker never receives a workspace or executable path."""
import ctypes
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import threading
import time

from .helpers import DEFAULT_CALLS, Helpers, Recoverable
from ..harness.client import Error
from ..harness.fixtures import encode
from ..harness.oracle import Result, parse

SAMPLE_SECONDS = 0.02
OBSERVATION_GRACE = 1.0
# Leave room for write_json. The CLI receives the value as one argument, and
# macOS limits all arguments of a process to 1 MiB.
FRAME_BYTES = 512 * 1024
WORKER = Path(__file__).with_name("worker.py").resolve()
EXCEPTIONS = {"TypeError", "KeyError", "IndexError", "NameError", "AttributeError",
              "ValueError", "OverflowError", "PermissionError", "ImportError", "ZeroDivisionError",
              "ModuleNotFoundError", "AssertionError", "RecursionError", "StopIteration"}


class Unavailable(RuntimeError):
    """Infrastructure failure. Never score or automatically resubmit."""


class InvalidFrame(Exception):
    pass


def failure(message, code=1, phase="execute"):
    return Result(code, b"", encode(dict(phase=phase, error=message)))


def bounded_line(frame):
    if type(frame) is not int or not 0 <= frame <= 65536:
        raise InvalidFrame
    return frame


class Channel:
    def __init__(self, proc, deadline):
        self.proc = proc
        self.deadline = deadline
        self.buf = bytearray()
        os.set_blocking(proc.stdin.fileno(), False)

    def remaining(self):
        remaining = self.deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError
        return remaining

    def send(self, message):
        data = memoryview(encode(message) + b"\n")
        while data:
            fd = self.proc.stdin.fileno()
            if not select.select([], [fd], [], self.remaining())[1]:
                raise TimeoutError
            data = data[os.write(fd, data):]

    def read(self, final=False):
        fd = self.proc.stdout.fileno()
        while b"\n" not in self.buf:
            if not select.select([fd], [], [], self.remaining())[0]:
                raise TimeoutError
            chunk = os.read(fd, 8192)
            if not chunk:
                if final and not self.buf:
                    return
                raise InvalidFrame
            self.buf.extend(chunk)
            if len(self.buf) > FRAME_BYTES:
                raise InvalidFrame
        if final:
            raise InvalidFrame
        line, _, self.buf = self.buf.partition(b"\n")
        msg = parse(line)
        if not isinstance(msg, list) or not msg:
            raise InvalidFrame
        return msg


def monitor(proc, stop, reason, deadline, memory_mib, info):
    # Darwin PROC_PIDTASKINFO, second uint64 is resident bytes.
    buf = (ctypes.c_uint64 * 12)()
    missing_until = None
    while True:
        until = deadline if missing_until is None else min(deadline, missing_until)
        delay = min(SAMPLE_SECONDS, max(0, until - time.monotonic()))
        if stop.wait(delay) or proc.poll() is not None:
            return
        now = time.monotonic()
        if now >= until:
            reason.append("deadline exceeded" if missing_until is None else "memory observation failed")
        else:
            # Darwin can discard the task before waitpid observes its exit.
            # Poll throughout a bounded gap and enforce any recovered sample.
            try:
                observed = info(proc.pid, 4, 0, buf, ctypes.sizeof(buf)) == ctypes.sizeof(buf)
            except OSError:
                observed = False
            if not observed:
                if missing_until is None:
                    missing_until = now + OBSERVATION_GRACE
                continue
            missing_until = None
            if buf[1] <= memory_mib * 1024 * 1024:
                continue
            reason.append("memory limit exceeded")
        proc.kill()
        return


def exchange(channel, host, source, inputs, inspect, limit):
    try:
        ready = channel.read()
    except (InvalidFrame, ValueError, RecursionError):
        raise Unavailable("worker failed before isolation") from None
    if ready != ["ready"]:
        raise Unavailable("worker did not confirm isolation")
    channel.send([source, inputs, inspect])
    bridge = Helpers(host)
    failures = {}
    calls = 0
    while True:
        msg = channel.read()
        tag = msg[0]
        if tag == "call" and not inspect and len(msg) == 3:
            calls += 1
            if calls > limit:
                return failure("helper call limit exceeded")
            _, op, args = msg
            if type(op) is not str or not isinstance(args, dict):
                raise InvalidFrame
            try:
                if op == "repo.json":
                    if set(args) != {"path", "schema"}:
                        raise InvalidFrame
                    result = bridge.json(args["path"], args["schema"])
                else:
                    result = bridge.request(op, args)
            except Recoverable as error:
                # A script can read the code and message, as in JIALAT's catch.
                # A ticket stands for an uncaught failure, so that only the
                # parent supplies the reported diagnostic.
                failures[calls] = error.diagnostic
                channel.send(["error", error.code, calls, error.diagnostic["error"]])
            else:
                channel.send(["value", result])
            continue
        if tag == "unhandled" and len(msg) == 2:
            if type(msg[1]) is not int or msg[1] not in failures:
                raise InvalidFrame
            return Result(1, b"", encode(failures[msg[1]]))
        if tag == "syntax" and inspect and len(msg) == 2:
            result = failure(f"invalid syntax at line {bounded_line(msg[1])}", phase="parse")
        elif inspect and msg == ["checked"]:
            result = Result(0, b"")
        elif (tag == "exception" and not inspect and len(msg) == 4 and type(msg[1]) is str
              and type(msg[3]) is bool):
            kind = msg[1] if msg[1] in EXCEPTIONS else "Python error"
            detail = dict(phase="execute", error=f"{kind} at line {bounded_line(msg[2])}")
            if msg[3]:
                detail["deliberate"] = True
            result = Result(1, b"", encode(detail))
        elif tag == "result" and not inspect and len(msg) == 2:
            raw = encode(msg[1]) + b"\n"
            result = Result(0, raw) if len(raw) <= 4096 else failure("output limit exceeded")
        else:
            raise InvalidFrame
        channel.read(final=True)
        if channel.proc.wait(timeout=channel.remaining()) != 0:
            raise InvalidFrame
        return result


def execute(host, source, inputs=None, *, inspect=False, seconds=30, memory_mib=256, limit=DEFAULT_CALLS):
    if sys.platform != "darwin":
        raise Unavailable("isolated Python trials require macOS")
    if len(source.encode()) > 65536:
        return failure("submission exceeds 64 KiB", phase="parse")
    deadline = time.monotonic() + min(seconds, 30)
    info = ctypes.CDLL("/usr/lib/libproc.dylib").proc_pidinfo
    stop, reason = threading.Event(), []
    unavailable = None
    with subprocess.Popen([sys.executable, "-I", "-B", "-S", "-u", WORKER],
                          env={}, cwd="/", close_fds=True, start_new_session=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, bufsize=0) as proc:
        watcher = threading.Thread(target=monitor,
                                   args=(proc, stop, reason, deadline, memory_mib, info))
        watcher.start()
        try:
            channel = Channel(proc, deadline)
            try:
                result = exchange(channel, host, source, inputs or {}, inspect, limit)
            except Unavailable as error:
                # A monitor kill can close the pipe before the worker's
                # ready frame. Wait for the monitor's authoritative reason.
                unavailable = error
            except Error as e:
                # Only the trusted host can issue an operation refusal.
                result = Result(1, b"", encode(e.diagnostic))
            except (TimeoutError, subprocess.TimeoutExpired):
                result = failure("deadline exceeded", -1)
            except (InvalidFrame, ValueError, RecursionError, BrokenPipeError):
                result = failure("invalid worker response")
        finally:
            stop.set()
            if proc.poll() is None:
                proc.kill()
            proc.wait()
            watcher.join()
    if reason and reason[0] == "memory observation failed":
        raise Unavailable(reason[0])
    if unavailable is not None:
        raise unavailable
    if reason:
        return failure(reason[0], -1)
    return result
