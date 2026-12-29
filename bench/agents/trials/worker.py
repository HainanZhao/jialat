"""Trusted bootstrap. The parent sends no submission until isolation is active."""
import ctypes
import json
import os
from pathlib import Path
import resource
import sys
import typing


def isolate():
    if sys.platform != "darwin" or not sys.flags.isolated or not sys.flags.no_site:
        raise RuntimeError("unsupported worker configuration")
    for limit, value in [(resource.RLIMIT_CORE, 0), (resource.RLIMIT_CPU, 30),
                         (resource.RLIMIT_NOFILE, 32)]:
        resource.setrlimit(limit, (value, value))
    start = ctypes.CDLL("/usr/lib/libsandbox.1.dylib").sandbox_init
    start.argtypes = [ctypes.c_char_p, ctypes.c_uint64, ctypes.POINTER(ctypes.c_char_p)]
    start.restype = ctypes.c_int
    error = ctypes.c_char_p()
    if start(b"(version 1)(deny default)", 0, ctypes.byref(error)):
        raise RuntimeError("sandbox initialization failed")
    try:
        os.listdir("/")
    except PermissionError:
        return
    raise RuntimeError("sandbox read probe failed")


def send(*args):
    data = json.dumps(args, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()
    sys.stdout.buffer.write(data + b"\n")
    sys.stdout.buffer.flush()


def receive():
    return json.loads(sys.stdin.buffer.readline())


def request(name, args):
    send("call", name, args)
    return receive()


def schema(t):
    if t in (str, bool, int):
        return t.__name__
    if typing.get_origin(t) is list:
        return [schema(typing.get_args(t)[0])]
    if isinstance(t, type) and issubclass(t, dict) and hasattr(t, "__annotations__"):
        return {k: schema(v) for k, v in t.__annotations__.items()}
    raise TypeError("unsupported schema")


def main():
    # Only the fixed client and computation modules are loaded before lockdown.
    import bisect, collections, collections.abc, dataclasses, datetime, decimal
    import fractions, functools, heapq, itertools, math, operator, re, statistics, string
    import socket, subprocess  # isolation probes can test actual OS denials
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "harness"))
    from client import Client
    sys.path.pop(0)

    class Remote(Client):
        def json(self, path, kind):
            return request("repo.json", dict(path=path, schema=schema(kind)))

    isolate()
    send("ready")
    source, inputs, inspect = receive()
    try:
        code = compile(source, "<submission>", "exec", dont_inherit=True)
    except SyntaxError as exc:
        send("syntax", exc.lineno or 0)
        return
    if inspect:
        send("checked")
        return
    try:
        scope = {"__name__": "__main__", "Client": Client}
        exec(code, scope)
        value = scope["solve"](Remote(request), inputs)
        send("result", value)
    except BaseException as exc:
        # A message, repr or source line may contain input data.
        line = 0
        tb = exc.__traceback__
        while tb:
            if tb.tb_frame.f_code.co_filename == "<submission>":
                line = tb.tb_lineno
            tb = tb.tb_next
        send("exception", type(exc).__name__, line)


if __name__ == "__main__":
    main()
    os._exit(0)
