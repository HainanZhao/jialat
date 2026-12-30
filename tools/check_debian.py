"""Offline acceptance of the static Linux candidate in an older user space."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
# Docker Official Images, python:3.11-bookworm multi-platform manifest.
IMAGE = "python@sha256:59ce5371bb6eb927616f5882ac7a38a9230df547ef128c25f2e52327c2639fc6"


def command(folder, name):
    return ["docker", "run", "--rm", "--network=none", "--read-only",
            "--user=65534:65534", "--cap-drop=ALL", "--security-opt=no-new-privileges",
            "--memory=768m", "--pids-limit=128",
            "--tmpfs=/tmp:rw,nosuid,nodev,exec,size=384m,mode=1777",
            "--tmpfs=/journal-test:rw,nosuid,nodev,noexec,size=96m,mode=1777",
            "--mount", f"type=bind,source={folder},target=/checks,readonly",
            "--workdir=/checks", IMAGE, "python3", "-B", "tools/check_debian.py", name]


def check(package, checksum):
    # Give the container just the candidate and its independent tests. No
    # checkout, credentials, Docker socket or writable host mounts.
    with TemporaryDirectory(prefix="jialat-debian-") as folder:
        stage = Path(folder)
        for name in ("install.sh", "tools/check_debian.py", "tools/test_install.py",
                     "tools/smoke_install.py", "bench/journal/check.py"):
            path = stage / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, path)
            path.chmod(0o444)
        for source in (package, checksum):
            path = stage / source.name
            shutil.copyfile(source, path)
            path.chmod(0o444)
        for path in (stage / "tools", stage / "bench", stage / "bench/journal", stage):
            path.chmod(0o755)
        subprocess.run(command(stage, package.name), check=True, timeout=360)


def inside(name):
    if (ROOT != Path("/checks") or os.getuid() == 0 or Path(name).name != name
            or platform_release() != ("debian", "12")):
        raise RuntimeError("expected the isolated Debian 12 test container")
    import smoke_install
    sys.path.insert(0, str(ROOT / "bench/journal"))
    import check as journal
    package = ROOT / name
    smoke_install.check(package, ROOT / (name + ".sha256"), name.split("-")[1],
                        installed_check=journal.linux)
    # The offline installer checks above execute the packaged runner. The
    # switch and rollback tests serve two synthetic versions over loopback.
    subprocess.run([sys.executable, "-B", "tools/test_install.py"], check=True, timeout=120)
    print("Debian 12 candidate and installer checks passed")


def platform_release():
    import platform
    info = platform.freedesktop_os_release()
    return info["ID"], info["VERSION_ID"]


if __name__ == "__main__":
    inside(sys.argv[1])
