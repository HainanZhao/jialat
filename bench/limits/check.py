"""Independent process measurements for the deadline and peak RSS probes."""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
MIB = 1 << 20
CASES = {
    "memory": (["--max-memory-mib", "32"], "run memory limit exceeded"),
    "deadline": (["--max-steps", "2000000000", "--deadline-ms", "100"], "run deadline exceeded"),
}


def measure_peak(proc):
    if os.name == "nt":
        import ctypes
        from ctypes import wintypes

        class Counters(ctypes.Structure):
            _fields_ = [("cb", wintypes.DWORD), ("pageFaults", wintypes.DWORD),
                        ("peakWorkingSet", ctypes.c_size_t), ("rest", ctypes.c_size_t * 7)]

        counters = Counters()
        counters.cb = ctypes.sizeof(counters)
        query = ctypes.WinDLL("kernel32", use_last_error=True).K32GetProcessMemoryInfo
        query.argtypes = [wintypes.HANDLE, ctypes.POINTER(Counters), wintypes.DWORD]
        query.restype = wintypes.BOOL
        proc.wait(timeout=15)
        if not query(int(proc._handle), ctypes.byref(counters), counters.cb):
            raise ctypes.WinError(ctypes.get_last_error())
        return counters.peakWorkingSet
    end = time.monotonic() + 15
    while time.monotonic() < end:
        pid, status, usage = os.wait4(proc.pid, os.WNOHANG)
        if pid:
            proc.returncode = os.waitstatus_to_exitcode(status)
            return usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
        time.sleep(0.001)
    raise TimeoutError("watchdog did not stop the child")


def probe(binary, name):
    flags, expected = CASES[name]
    env = {"PATH": ""}
    if os.name == "nt":
        env["SystemRoot"] = os.environ["SystemRoot"]
    start = time.monotonic_ns()
    with subprocess.Popen([binary, HERE / (name + ".jlt"), "--allow", "none", *flags],
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          env=env) as proc:
        try:
            peak = measure_peak(proc)
            elapsed = (time.monotonic_ns() - start) / 1e6
            out, err = proc.communicate(timeout=5)
        finally:
            if proc.poll() is None:
                proc.kill()
    if (proc.returncode != 1 or out or peak <= 0 or
            json.loads(err) != {"phase": "limit", "error": expected}):
        raise RuntimeError(f"{name} did not produce a controlled limit exit")
    return elapsed, peak


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--rounds", type=int, default=10)
    parser.add_argument("--max-overshoot-mib", type=int, help="optional threshold for the growing array")
    args = parser.parse_args()
    if args.rounds < 1 or (args.max_overshoot_mib is not None and args.max_overshoot_mib < 0):
        parser.error("invalid rounds or overshoot")
    binary = args.binary.resolve(strict=True)
    results = {name: [] for name in CASES}
    for _ in range(args.rounds):
        for name in CASES:
            results[name].append(probe(binary, name))
    memory = [peak for _, peak in results["memory"]]
    deadline = [elapsed for elapsed, _ in results["deadline"]]
    print(json.dumps(dict(rounds=args.rounds, maxRssBytes=max(memory),
                          maxOvershootBytes=max(0, max(memory) - 32 * MIB),
                          medianDeadlineMs=round(statistics.median(deadline), 2),
                          maxDeadlineMs=round(max(deadline), 2))))
    if args.max_overshoot_mib is not None and max(memory) > (32 + args.max_overshoot_mib) * MIB:
        raise SystemExit("growing-array peak exceeded the requested tolerance")


if __name__ == "__main__":
    main()
