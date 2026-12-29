"""Windows-only installer checks use a local ZIP mirror and small native test programs."""
import hashlib
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

from smoke_install import install_command


@unittest.skipUnless(os.name == "nt", "install.ps1 runs on Windows")
class WindowsInstallTest(unittest.TestCase):
    def test_install_switch_back_and_preserve_other_programs(self):
        with TemporaryDirectory(prefix="jialat windows ") as temp:
            work = Path(temp)
            mirror = work / "mirror"
            bin_dir = work / "bin"
            versions = work / "versions"
            primary = bin_dir / "jialat.exe"
            short = bin_dir / "jlt.exe"
            arch = os.getenv("PROCESSOR_ARCHITEW6432") or os.environ["PROCESSOR_ARCHITECTURE"]
            arch = {"AMD64": "x86_64", "ARM64": "aarch64"}[arch.upper()]

            def publish(version):
                output = work / f"{version}.exe"
                code = ('public class Fixture { public static void Main() { '
                        f'System.Console.WriteLine("jialat {version}"); }} }}')
                subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
                                f"Add-Type -TypeDefinition '{code}' -OutputType ConsoleApplication "
                                f"-OutputAssembly ./{output.name}"], cwd=work, check=True, timeout=60)
                folder = mirror / "download" / ("v" + version)
                folder.mkdir(parents=True)
                path = folder / f"jialat-{version}-windows-{arch}.zip"
                with ZipFile(path, "w") as package:
                    package.write(output, "jialat.exe")
                digest = hashlib.sha256(path.read_bytes()).hexdigest()
                Path(f"{path}.sha256").write_bytes(f"{digest}  {path.name}\n".encode("ascii"))
                return path

            def install(version, success=True):
                env = dict(os.environ, JIALAT_VERSION=version, JIALAT_BIN=str(bin_dir),
                           JIALAT_HOME=str(versions), JIALAT_BASE_URL=mirror.as_uri())
                result = subprocess.run(install_command(), env=env, cwd=work, timeout=60,
                                        capture_output=True)
                self.assertEqual(result.returncode == 0, success, result.stderr)

            def verify(version):
                for command in (primary, short):
                    self.assertEqual(subprocess.check_output([command, "--version"], text=True,
                                                             timeout=15).strip(), f"jialat {version}")

            first = publish("0.3.0")
            second = publish("0.4.0")
            install("0.3.0")
            verify("0.3.0")
            data = second.read_bytes()
            second.write_bytes(data + b"changed")
            install("0.4.0", success=False)
            verify("0.3.0")
            second.write_bytes(data)
            install("0.4.0")
            verify("0.4.0")
            first.unlink()
            install("v0.3.0")
            verify("0.3.0")
            short.write_bytes(b"unrelated")
            install("0.4.0")
            self.assertEqual(short.read_bytes(), b"unrelated")
            primary.write_bytes(b"mine")
            install("0.3.0", success=False)
            self.assertEqual(primary.read_bytes(), b"mine")
            self.assertFalse(list(versions.glob(".install.*")))
