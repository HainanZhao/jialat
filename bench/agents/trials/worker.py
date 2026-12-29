"""Trusted bootstrap. The parent sends no submission until isolation is active."""
import ctypes
import json
import os
from pathlib import Path
import resource
import sys
import typing
import types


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


class HelperError(Exception):
    def __init__(self, code, ticket, message=""):
        self.code = code
        self.ticket = ticket
        self.message = message
        super().__init__(message or code)


def send(*args):
    data = json.dumps(args, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()
    protocol.write(data + b"\n")
    protocol.flush()


def receive():
    return json.loads(sys.stdin.buffer.readline())


def request(name, args):
    send("call", name, args)
    reply = receive()
    if reply[0] == "error":
        raise HelperError(*reply[1:])
    return reply[1]


def schema(t):
    if t in (str, bool, int, float):
        return t.__name__
    if t in (typing.Any, object):
        return "any"
    if t in (dict, typing.Dict):
        return ["map", "any"]
    if t in (list, typing.List):
        return ["list", "any"]
    kind, args = typing.get_origin(t), typing.get_args(t)
    if kind in (typing.Union, getattr(types, "UnionType", typing.Union)):
        if len(args) == 2 and type(None) in args:
            return ["optional", schema(next(v for v in args if v is not type(None)))]
    if kind is list:
        return ["list", schema(args[0])]
    if kind is dict and args[0] is str:
        return ["map", schema(args[1])]
    if kind is typing.Literal and all(type(v) is str for v in args):
        return ["enum", list(args)]
    if isinstance(t, type) and issubclass(t, dict) and hasattr(t, "__annotations__"):
        # Resolve names, so that postponed annotations work too.
        hints = typing.get_type_hints(t, scope, scope)
        return ["row", {k: schema(v) for k, v in hints.items()}, sorted(t.__required_keys__)]
    raise TypeError("unsupported schema")


scope = {}


def main():
    # Only the fixed client and computation modules are loaded before lockdown.
    import bisect, collections, collections.abc, dataclasses, datetime, decimal
    import fractions, functools, heapq, itertools, math, operator, re, statistics, string
    import __future__, _strptime, base64, binascii, contextlib, copy, csv, difflib, enum, fnmatch, hashlib
    import io, numbers, pathlib, pprint, random, shlex, struct, textwrap, unicodedata
    import urllib.parse, uuid
    from opcode import opmap
    import socket, subprocess  # isolation probes can test actual OS denials
    here = Path(__file__).resolve().parent
    sys.path[:0] = [str(here.parent / "harness"), str(here)]
    from surface import Surface
    del sys.path[:2]

    class Remote(Surface):
        def json(self, path, kind):
            return request("repo.json", dict(path=path, schema=schema(kind)))

    # Use a separate descriptor for protocol frames. Even native writes
    # to stdout/stderr are discarded, never parsed or copied to logs.
    global protocol
    protocol = os.fdopen(os.dup(1), "wb")
    with open(os.devnull, "wb") as sink:
        os.dup2(sink.fileno(), 1)
        os.dup2(sink.fileno(), 2)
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
        scope.update(__name__="__main__", Client=Surface, HelperError=HelperError)
        exec(code, scope)
        value = scope["solve"](Remote(request), inputs)
        send("result", value)
    except HelperError as exc:
        send("unhandled", exc.ticket)
    except BaseException as exc:
        # A message, repr or source line may contain input data.
        line = 0
        deliberate = False
        tb = exc.__traceback__
        while tb:
            code = tb.tb_frame.f_code
            inside = code.co_filename == "<submission>"
            if inside:
                line = tb.tb_lineno
            # True for raise and assert in the submission. A crash stops at
            # another instruction or inside a library.
            offset = tb.tb_lasti
            deliberate = (inside and 0 <= offset < len(code.co_code) - 1
                          and code.co_code[offset] == opmap["RAISE_VARARGS"]
                          and code.co_code[offset + 1] in (1, 2))
            tb = tb.tb_next
        # CPython raises TypeError at the same opcode for invalid raise
        # operands. Check those diagnostics locally without exporting them.
        if type(exc) is TypeError and exc.args in (
                ("exceptions must derive from BaseException",),
                ("exception causes must derive from BaseException",)):
            deliberate = False
        send("exception", type(exc).__name__, line, deliberate)


if __name__ == "__main__":
    main()
    os._exit(0)
