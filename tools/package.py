"""Build and smoke-test an unsigned native JIALAT candidate. No publishing."""
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

import acceptance
import build_record
import notices
import smoke_install

ROOT = Path(__file__).resolve().parents[1]
# Keep an explicit distribution list. A stray local file in examples/
# must never end up in a release archive.
FILES = (
    "LICENSE", "runtime.md", "tools/check_local.py", "tools/local_ssh.py",
    "integrations/README.md", "integrations/agent.md", "tools/check_mcp_hosts.py",
    "examples/rank.jlt", "examples/events.json",
    "examples/triage.jlt", "examples/owners.json", "examples/checks.json",
    "examples/issues.jlt", "examples/related.jlt", "examples/lookup.jlt", "modules/issues.json", "tools/issues_server.py",
    "examples/handoff.jlt", "modules/release.json", "tools/release_servers.py",
    "examples/audit.jlt", "examples/build.jlt", "examples/changed.jlt", "examples/cleanup.jlt",
    "examples/compute.jlt", "examples/cron.jlt", "examples/diagnostics.jlt",
    "examples/find.jlt", "examples/health.jlt", "examples/input.jlt",
    "examples/latency.jlt", "examples/latency.json", "examples/log.jlt",
    "examples/oversized.jlt", "examples/plan.jlt", "examples/propose.jlt",
    "examples/ready.jlt", "examples/remote.jlt",
    "examples/report.jlt", "examples/review.jlt", "examples/verify.jlt", "examples/workspace.jlt",
)

INPUTS = (*FILES, "Cargo.toml", "Cargo.lock", "build.rs", "tools/package.py", "tools/build_record.py",
          "tools/notices.py", "tools/acceptance.py", "tools/smoke_install.py",
          "install.sh", "install.ps1", "tools/check_debian.py", "tools/test_install.py",
          "bench/journal/check.py")


def inputs():
    return build_record.snapshot(ROOT, INPUTS, release_tag(), os.environ.get("GITHUB_SHA"))


def release_tag():
    ref = os.environ.get("GITHUB_REF", "")
    return ref[len("refs/tags/"):] if ref.startswith("refs/tags/") else None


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
    args = ["cargo", "build", "--release", "--locked", "--target-dir", target]
    static = sys.platform == "linux" and (release_tag() is not None or
                                         os.environ.get("JIALAT_LINUX_MUSL") == "1")
    if static:
        arch = platform.machine()
        if arch not in ("x86_64", "aarch64"):
            raise ValueError("unsupported Linux release architecture")
        triple = f"{arch}-unknown-linux-musl"
        args.extend(["--target", triple])
        remap.extend(["-C", "target-feature=+crt-static", "-C", "link-self-contained=yes"])
        env[f"CARGO_TARGET_{triple.upper().replace('-', '_')}_LINKER"] = "rust-lld"
        target = target / triple
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(remap)
    subprocess.run(args, cwd=ROOT, env=env, check=True)
    binary = target / "release" / ("jialat.exe" if os.name == "nt" else "jialat")
    if static:
        headers = subprocess.check_output(["readelf", "-l", "-d", binary], text=True,
                                          env=dict(env, LC_ALL="C"))
        if "INTERP" in headers or "NEEDED" in headers:
            raise ValueError("Linux release requires a dynamic loader or shared library")
    data = binary.read_bytes()
    if any(os.fsencode(path) in data for path, _ in paths):
        raise ValueError("native binary contains a local build path")
    return binary, data, triple if static else build_record.toolchain()[1]


def candidate_name(binary):
    version = subprocess.check_output([binary, "--version"], text=True, timeout=15).strip()
    if not re.fullmatch(r"jialat [0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("unexpected executable version")
    manifest = (ROOT / "Cargo.toml").read_text(encoding="utf8")
    if f'version = "{version.split()[1]}"' not in manifest.split("[dependencies]")[0].splitlines():
        raise ValueError("executable version differs from Cargo.toml")
    info = json.loads(subprocess.check_output([binary, "info"], timeout=15))
    return artifact_name(version.split()[1], info["platform"], info["architecture"], release_tag())


def artifact_name(version, system, arch, tag=None):
    if tag is not None and tag != f"v{version}":
        raise ValueError("release tag differs from executable version")
    if system not in ("linux", "macos", "windows") or arch not in ("x86_64", "aarch64"):
        raise ValueError("unsupported package target")
    extension = "zip" if system == "windows" else "tar.gz"
    return f"jialat-{version}-{system}-{arch}.{extension}"


def archive(path, executable, payload):
    if path.name.endswith(".tar.gz"):
        with path.open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as stream:
            with tarfile.open(fileobj=stream, mode="w", format=tarfile.USTAR_FORMAT) as out:
                for name, data in sorted(payload.items()):
                    entry = tarfile.TarInfo(name)
                    entry.size = len(data)
                    entry.mode = 0o755 if name == executable else 0o644
                    out.addfile(entry, io.BytesIO(data))
        return
    if path.suffix != ".zip":
        raise ValueError("unsupported archive format")
    with ZipFile(path, "w") as out:
        for name, data in sorted(payload.items()):
            entry = ZipInfo(name)  # Fixed timestamp, independent of the checkout.
            entry.create_system = 3
            entry.external_attr = (0o100755 if name == executable else 0o100644) << 16
            out.writestr(entry, data, compress_type=ZIP_DEFLATED)


def unpack(path, digest, executable, expected, destination):
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise ValueError("checksum mismatch")
    is_zip = path.suffix == ".zip"
    with (ZipFile(path) if is_zip else tarfile.open(path, "r:gz")) as package:
        members = package.namelist() if is_zip else package.getnames()
        if members != sorted(expected) or executable not in expected:
            raise ValueError("archive members differ from manifest")
        for required in ("LICENSE", notices.FILENAME):
            if not expected.get(required):
                raise ValueError(f"missing or empty {required}")
        for name, original in expected.items():
            mode = 0o755 if name == executable else 0o644
            if is_zip:
                entry = package.getinfo(name)
                if entry.external_attr >> 16 != (0o100000 | mode) or entry.file_size != len(original):
                    raise ValueError("incorrect ZIP member type, mode or size")
                data = package.read(name)
            else:
                entry = package.getmember(name)
                if entry.type != tarfile.REGTYPE or entry.mode != mode or entry.size != len(original):
                    raise ValueError("incorrect tar member type, mode or size")
                with package.extractfile(entry) as stream:
                    data = stream.read()
            if data != original:
                raise ValueError("archive bytes differ from build")
    # Materialize only the verified, trusted manifest. No archive-directed extraction.
    for name, data in expected.items():
        output = destination / name
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_bytes(data)
        if name == executable:
            output.chmod(0o755)


def main():
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-debian", action="store_true",
                        help="also run the Linux musl candidate on Debian 12 using Docker")
    args = parser.parse_args()
    source = inputs()
    binary, data, triple = build()
    if args.check_debian and not triple.endswith("-linux-musl"):
        parser.error("--check-debian requires a static Linux build (JIALAT_LINUX_MUSL=1)")
    payload = {name: (ROOT / name).read_bytes() for name in FILES}
    payload[notices.FILENAME] = notices.render(notices.locked_packages())
    payload[binary.name] = data
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=dist) as work, TemporaryDirectory(prefix="jialat smoke ") as clean:
        package = Path(work) / candidate_name(binary)
        archive(package, binary.name, payload)
        digest = hashlib.sha256(package.read_bytes()).hexdigest()
        checksum = package.with_name(package.name + ".sha256")
        checksum.write_bytes(f"{digest}  {package.name}\n".encode("ascii"))
        unpack(package, checksum.read_text().split()[0], binary.name, payload, Path(clean))
        for name in FILES:
            if name.endswith(".jlt"):
                extra = []
                if name in ("examples/issues.jlt", "examples/related.jlt", "examples/lookup.jlt"):
                    extra = ["--module", "modules/issues.json"]
                elif name == "examples/handoff.jlt":
                    extra = ["--module", "modules/release.json"]
                subprocess.run([Path(clean) / binary.name, "inspect", name, "--require-permissions", *extra],
                               cwd=clean, env=dict(PATH=""), capture_output=True,
                               timeout=15, check=True)
        acceptance.main(Path(clean) / binary.name, Path(clean))
        smoke_install.check(package, checksum, package.name.split('-')[1])
        if args.check_debian:
            import check_debian
            check_debian.check(package, checksum)
        if source != inputs():
            raise ValueError("source changed during packaging")
        record = build_record.write(package, data, source, triple)
        pin = build_record.digest(record.read_bytes())
        evidence = build_record.verify(package, pin)
        if evidence["archiveSha256"] != digest or evidence["runnerSha256"] != build_record.digest(data):
            raise ValueError("package differs from tested build")
        package.replace(dist / package.name)
        checksum.replace(dist / checksum.name)
        record.replace(dist / record.name)
        print("Checked unsigned candidate", package.name)
        print("Build record SHA-256", pin)


if __name__ == "__main__":
    main()
