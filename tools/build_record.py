"""Local package evidence. A trusted record digest must come from outside the download."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess


def digest(data):
    return hashlib.sha256(data).hexdigest()


def file_digest(path):
    value = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            value.update(block)
    return value.hexdigest()


def encode(data):
    return (json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n").encode()


def revision(root, tag, expected):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, stderr=subprocess.DEVNULL,
                                       timeout=30).strip()

    if tag is not None and not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError("invalid release tag")
    try:
        if git("rev-parse", "--show-prefix") or git("status", "--porcelain", "--untracked-files=all"):
            if tag is not None:
                raise ValueError("release requires a clean repository root")
            return None
        head = git("rev-parse", "--verify", "HEAD").decode("ascii")
        if tag is not None:
            tagged = git("rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}").decode("ascii")
            if tagged != head or (expected is not None and head != expected):
                raise ValueError("release tag or build revision differs from checkout")
        return head
    except (OSError, subprocess.SubprocessError):
        if tag is not None:
            raise ValueError("cannot verify release checkout and tag") from None
        return None


def snapshot(root, files, tag=None, expected=None):
    names = set(files)
    names.update(p.relative_to(root).as_posix() for p in (root / "src").rglob("*.rs"))
    inputs = {}
    for name in sorted(names):
        path = root / name
        if not path.is_file() or path.is_symlink():
            raise ValueError("expected regular build input")
        inputs[name] = file_digest(path)
    return dict(commit=revision(root, tag, expected), tag=tag,
                lockSha256=inputs["Cargo.lock"], inputsSha256=digest(encode(inputs)))


def toolchain():
    data = subprocess.check_output([os.environ.get("RUSTC", "rustc"), "-vV"],
                                   text=True, timeout=30)
    fields = dict(line.split(": ", 1) for line in data.splitlines() if ": " in line)
    release, host = fields["release"], fields["host"]
    if not all(re.fullmatch("[a-zA-Z0-9._-]+", value)
               for value in (release, host)):
        raise ValueError("unexpected compiler identity")
    return release, host


def sidecar(archive):
    return archive.with_name(archive.name + ".build.json")


def write(archive, runner, source, target):
    record = dict(schema=1, signed=False, source=source, target=target, rustc=toolchain()[0],
                  archive=archive.name, archiveSha256=file_digest(archive),
                  runnerSha256=digest(runner))
    path = sidecar(archive)
    path.write_bytes(encode(record))
    return path


def verify(archive, pin):
    with sidecar(archive).open("rb") as stream:
        data = stream.read(4097)
    if len(data) > 4096 or digest(data) != pin:
        raise ValueError("build record differs from trusted digest")
    record = json.loads(data)
    if (not isinstance(record, dict) or encode(record) != data
            or record.get("schema") != 1 or record.get("signed") is not False
            or record.get("archive") != archive.name
            or record.get("archiveSha256") != file_digest(archive)):
        raise ValueError("archive differs from build record")
    return record


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--record-sha256", required=True)
    args = parser.parse_args()
    try:
        checked = verify(args.archive, args.record_sha256)
    except (OSError, ValueError) as error:
        raise SystemExit("Build record verification failed") from error
    print(json.dumps(checked, sort_keys=True))
