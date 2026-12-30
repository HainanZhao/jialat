"""Independent storage fault probe. Only fill a new, bounded test volume."""
from contextlib import contextmanager
import errno
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

SIZE = 96 << 20


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


@contextmanager
def mounted(image, mount):
    subprocess.run(["hdiutil", "attach", "-quiet", "-nobrowse", "-owners", "on",
                    "-mountpoint", mount, image], check=True)
    try:
        stats = os.statvfs(mount)
        require(mount.is_mount() and mount.stat().st_dev != mount.parent.stat().st_dev
                and 0 < stats.f_blocks * stats.f_frsize <= SIZE, "unexpected volume")
        yield
    finally:
        subprocess.run(["hdiutil", "detach", "-quiet", mount], check=True)


def exhaust(path):
    # Cap even a misdirected write. Finish with individual allocation units.
    total = 0
    with path.open("xb", buffering=0) as stream:
        for block in (bytes(1 << 20), bytes(os.statvfs(path).f_frsize)):
            while total < SIZE:
                try:
                    # tmpfs can return a partial final block before ENOSPC.
                    # Retry within the remaining cap to observe the error.
                    count = stream.write(block[:SIZE - total])
                except OSError as error:
                    if error.errno != errno.ENOSPC:
                        raise
                    break
                require(count > 0, "empty write")
                total += count
            else:
                raise RuntimeError("image never returned ENOSPC")


def probe(binary, base, mount, volume):
    journal = mount / "records"
    out, inputs = base / "out", base / "inputs"
    out.mkdir()
    inputs.mkdir()
    first, last = base / "first.jlt", base / "last.jlt"
    first.write_text('permissions { out.create }\nout.create("first", "one")\nreturn true')
    last.write_text('permissions { repo.waitFile, out.create }\n'
                    'if repo.waitFile("ready") { return out.create("last", "two") }\n'
                    'return "timeout"')

    def command(*args, ok=True):
        result = subprocess.run([binary, *args], capture_output=True, timeout=40)
        require(result.returncode == (0 if ok else 1)
                and not (result.stderr if ok else result.stdout),
                f"unexpected {args[0]} result {result.stderr!r}")
        return json.loads(result.stdout if ok else result.stderr)

    query = ["--request-id", "interrupt", "--journal", journal]
    steps = [first, last, *query, "--allow-create", "--write-root", out,
             "--root", inputs, "--wait-ms", "30000", "--allow", "repo.waitFile,out.create"]
    with volume():
        command("journal", "init", journal)
        # First distinguish the logical cache quota from a failed reservation.
        filler = journal / (".jialat-receipt-" + "a" * 64 + ".ffffffffffffffff.answer")
        with filler.open("xb") as stream:
            stream.truncate(64 << 20)
        flags = [first, "--journal", journal, "--request-id", "quota",
                 "--allow-create", "--write-root", out, "--allow", "out.create"]
        plan = command("plan", *flags)
        flags += ["--approve-plan", plan["planId"]]
        require(command("run", *flags) is True, "lost answer at cache quota")
        filler.unlink()
        receipt = command("receipt", plan["planId"], "--journal", journal)
        require(receipt["status"] == "completed" and receipt["answerState"] == "quota"
                and not receipt["resumable"], "lost completion at cache quota")
        (out / "first").unlink()
        command("run", *flags, ok=False)

        plan = command("workflow", "plan", *steps)
        steps += ["--approve-plan", plan["planId"]]
        fill = mount / "pressure"
        exhaust(fill)
        before = set(journal.iterdir())
        command("workflow", "run", *steps, ok=False)
        require(set(journal.iterdir()) == before and not list(out.iterdir()),
                "effect or partial record after refused reservation")
        fill.unlink()
        paused = command("workflow", "run", *steps, "--one")
        require(paused["completed"] == 1 and paused["status"] == "paused"
                and (out / "first").read_text() == "one", "missing checkpoint")
        (out / "first").unlink()
        claim = journal / (".jialat-receipt-" + plan["steps"][1]["planId"] + ".claim")
        with subprocess.Popen([binary, "workflow", "resume", *steps],
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            try:
                deadline = time.monotonic() + 15
                while not claim.exists():
                    require(child.poll() is None and time.monotonic() < deadline, "no reservation")
                    time.sleep(0.01)
                exhaust(fill)
                (inputs / "ready").touch()
                stdout, stderr = child.communicate(timeout=15)
                require(child.returncode == 1 and not stdout and b"do not repeat" in stderr,
                        "unconfirmed result reported as success")
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
        require((out / "last").read_text() == "two", "missing external effect")
        (out / "last").unlink()
        fill.unlink()
        for action in ("run", "resume"):
            command("workflow", action, *steps, ok=False)
        require(not list(out.iterdir()), "repeated an effect")
        uncertain = command("receipt", *query)
        require(uncertain["status"] == "unknown" and uncertain["next"] == "reconcile"
                and uncertain["completed"] == 1 and uncertain["step"] == 2, "unsafe recovery")
    with volume():
        require(command("receipt", *query) == uncertain, "lost reservation on reopen")
        command("resume", *query, ok=False)
        require(command("receipt", receipt["planId"], "--journal", journal) == receipt,
                "lost completion on reopen")
    print("Journal quota, ENOSPC before and after effects, replay and reopen passed")


@contextmanager
def linux_volume(mount):
    entries = [line.split() for line in Path("/proc/self/mounts").read_text().splitlines()]
    require([r[2] for r in entries if r[1] == str(mount)] == ["tmpfs"]
            and mount.is_mount() and mount.stat().st_dev != mount.parent.stat().st_dev,
            "expected a dedicated tmpfs")
    stats = os.statvfs(mount)
    require(stats.f_blocks * stats.f_frsize == SIZE, "unexpected tmpfs capacity")
    yield


def linux(binary):
    # Only the isolated Debian package test supplies this disposable filesystem.
    mount = Path("/journal-test")
    require(sys.platform == "linux" and not any(mount.iterdir()), "expected empty journal volume")
    with tempfile.TemporaryDirectory(prefix="jialat-probe-") as temp:
        probe(binary, Path(temp), mount, lambda: linux_volume(mount))


def main(binary):
    require(sys.platform == "darwin", "requires macOS disk images")
    # Keep the mount point outside recursive temporary directory cleanup.
    mount = Path(tempfile.mkdtemp(prefix="jialat-volume-")).resolve()
    try:
        with tempfile.TemporaryDirectory(prefix="jialat-probe-") as temp:
            root = Path(temp).resolve()
            image = root / "journal.dmg"
            subprocess.run(["hdiutil", "create", "-quiet", "-size", "96m", "-fs", "HFS+",
                            "-layout", "NONE", "-volname", "JialatTest", image], check=True)
            probe(binary, root, mount, lambda: mounted(image, mount))
            print("Journal remount passed")
    finally:
        if mount.exists() and not mount.is_mount():
            mount.rmdir()


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve(strict=True))
