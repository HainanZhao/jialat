"""Run the native installer offline against the actual unsigned candidate."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]


def install_command():
    if os.name == "nt":
        return ["powershell.exe", "-NoProfile", "-NonInteractive",
                "-File", str(ROOT / "install.ps1")]
    return ["sh", str(ROOT / "install.sh")]


def check(package, checksum, version, installed_check=None):
    with TemporaryDirectory(prefix="jialat install ") as temp:
        root = Path(temp)
        mirror = root / "mirror"
        folder = mirror / "download" / f"v{version}"
        folder.mkdir(parents=True)
        for source in (package, checksum):
            shutil.copyfile(source, folder / source.name)
        bin_dir = root / "bin"
        env = dict(os.environ, HOME=str(root), LOCALAPPDATA=str(root), USERPROFILE=str(root),
                   JIALAT_HOME=str(root / "versions"), JIALAT_BIN=str(bin_dir),
                   JIALAT_VERSION=version, JIALAT_BASE_URL=mirror.as_uri())
        subprocess.run(install_command(), env=env, cwd=root, check=True, timeout=60)
        # Verify the pinned version also works offline from the installed cache.
        shutil.rmtree(mirror)
        subprocess.run(install_command(), env=env, cwd=root, check=True, timeout=60)
        suffix = ".exe" if os.name == "nt" else ""
        binary, alias = [bin_dir / (name + suffix) for name in ("jialat", "jlt")]
        env["PATH"] = ""

        def run(*args):
            return subprocess.check_output(args, env=env, cwd=root, text=True, timeout=15).strip()

        for command in (binary, alias):
            if run(command, "--version") != f"jialat {version}":
                raise ValueError("installed command reports the wrong version")
        compute = root / "versions" / version / "examples" / "compute.jlt"
        if json.loads(run(alias, compute, "--args", '{"values":[2,3,4]}')) != 29:
            raise ValueError("installed JIT check failed")
        result = json.loads(run(binary, "eval", "tool.run()", "--tool", alias,
                                "--tool-args", '["--version"]'))
        if not result["complete"] or result["exitCode"] or result["stdout"].strip() != f"jialat {version}":
            raise ValueError("installed child launch failed")
        result = json.loads(run(alias, "eval", "tool.run()", "--tool", sys.executable,
                                "--tool-args", '["-c","import time; time.sleep(5)"]',
                                "--timeout-ms", "100"))
        if not result["timedOut"] or result["complete"] or result["exitCode"] != -1:
            raise ValueError("installed child timeout failed")
        if installed_check is not None:
            installed_check(binary)
