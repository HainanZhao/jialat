"""Build and smoke-test an unsigned native JIALAT candidate. No publishing."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

import acceptance
import notices

ROOT = Path(__file__).resolve().parents[1]
# Keep an explicit distribution list. A stray local file in examples/
# must never end up in a release archive.
FILES = (
    "LICENSE", "runtime.md", "tools/check_local.py", "tools/local_ssh.py",
    "examples/rank.jlt", "examples/events.json",
    "examples/triage.jlt", "examples/owners.json", "examples/checks.json",
    "examples/issues.jlt", "modules/issues.json", "tools/issues_server.py",
    "examples/build.jlt", "examples/changed.jlt", "examples/cleanup.jlt",
    "examples/compute.jlt", "examples/cron.jlt", "examples/diagnostics.jlt",
    "examples/find.jlt", "examples/health.jlt", "examples/input.jlt",
    "examples/latency.jlt", "examples/latency.json", "examples/log.jlt",
    "examples/oversized.jlt", "examples/plan.jlt", "examples/propose.jlt",
    "examples/ready.jlt", "examples/remote.jlt",
    "examples/report.jlt", "examples/review.jlt", "examples/verify.jlt", "examples/workspace.jlt",
)


def build():
    home = Path.home()
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).absolute()
    paths = [(home, "home/build"),
             (Path(os.environ.get("RUSTUP_HOME", home / ".rustup")), "rustup"),
             (Path(os.environ.get("CARGO_HOME", home / ".cargo")), "cargo"),
             (target, "build"), (ROOT, "src")]
    # Last matching prefix takes precedence. Cargo's encoded form allows spaces.
    env = os.environ.copy()
    remap = [f"--remap-path-prefix={path}=/{alias}" for path, alias in paths]
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(remap)
    subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", target],
                   cwd=ROOT, env=env, check=True)
    binary = target / "release" / ("jialat.exe" if os.name == "nt" else "jialat")
    data = binary.read_bytes()
    if any(os.fsencode(path) in data for path, _ in paths):
        raise ValueError("native binary contains a local build path")
    return binary, data


def candidate_name(binary):
    version = subprocess.check_output([binary, "--version"], text=True, timeout=15).strip()
    if not re.fullmatch(r"jialat [0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("unexpected executable version")
    manifest = (ROOT / "Cargo.toml").read_text(encoding="utf8")
    if f'version = "{version.split()[1]}"' not in manifest.split("[dependencies]")[0].splitlines():
        raise ValueError("executable version differs from Cargo.toml")
    info = json.loads(subprocess.check_output([binary, "info"], timeout=15))
    name = f"{version.replace(' ', '-')}-{info['platform']}-{info['architecture']}"
    if not re.fullmatch(r"[a-zA-Z0-9_.-]+", name):
        raise ValueError("invalid package name")
    return name + ".zip"


def archive(path, executable, payload):
    with ZipFile(path, "w") as out:
        for name, data in sorted(payload.items()):
            entry = ZipInfo(name)  # Fixed timestamp, independent of the checkout.
            entry.create_system = 3
            entry.external_attr = (0o100755 if name == executable else 0o100644) << 16
            out.writestr(entry, data, compress_type=ZIP_DEFLATED)


def unpack(path, digest, executable, expected, destination):
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise ValueError("checksum mismatch")
    with ZipFile(path) as package:
        if package.namelist() != sorted(expected):
            raise ValueError("archive members differ from manifest")
        for required in ("LICENSE", notices.FILENAME):
            if not expected.get(required):
                raise ValueError(f"missing or empty {required}")
        for name, original in expected.items():
            data = package.read(name)
            if data != original:
                raise ValueError("archive bytes differ from build")
            output = destination / name
            output.parent.mkdir(parents=True, exist_ok=True)
            output.write_bytes(data)
            if name == executable:
                if package.getinfo(name).external_attr >> 16 != 0o100755:
                    raise ValueError("missing executable mode")
                output.chmod(0o755)


def main():
    binary, data = build()
    payload = {name: (ROOT / name).read_bytes() for name in FILES}
    payload[notices.FILENAME] = notices.render(notices.locked_packages())
    payload[binary.name] = data
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=dist) as work, TemporaryDirectory(prefix="jialat smoke ") as clean:
        package = Path(work) / candidate_name(binary)
        archive(package, binary.name, payload)
        digest = hashlib.sha256(package.read_bytes()).hexdigest()
        checksum = package.with_suffix(".zip.sha256")
        checksum.write_bytes(f"{digest}  {package.name}\n".encode("ascii"))
        unpack(package, checksum.read_text().split()[0], binary.name, payload, Path(clean))
        for name in FILES:
            if name.endswith(".jlt"):
                extra = ["--module", "modules/issues.json"] if name == "examples/issues.jlt" else []
                subprocess.run([Path(clean) / binary.name, "inspect", name, "--require-permissions", *extra],
                               cwd=clean, env=dict(PATH=""), capture_output=True,
                               timeout=15, check=True)
        acceptance.main(Path(clean) / binary.name, Path(clean))
        package.replace(dist / package.name)
        checksum.replace(dist / checksum.name)
        print("Checked unsigned candidate", package.name)


if __name__ == "__main__":
    main()
