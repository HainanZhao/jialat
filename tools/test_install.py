"""Exercise install.sh against a local mirror. Installs only into temporary folders."""
import functools
import hashlib
import http.server
import io
import os
from pathlib import Path
import platform
import subprocess
import tarfile
from tempfile import TemporaryDirectory
import threading
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "install.sh"


class Quiet(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/latest":
            self.send_response(302)
            self.send_header("Location", "/tag/v0.4.0")
            self.end_headers()
        else:
            if self.path.endswith(".tar.gz") and hasattr(self.server, "before_asset"):
                self.server.before_asset()
            super().do_GET()

    def log_message(self, *args):
        pass


@unittest.skipIf(os.name == "nt", "install.sh supports macOS and Linux")
class InstallTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory(prefix="jialat install ")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.site = self.root / "site"
        (self.site / "tag").mkdir(parents=True)
        (self.site / "tag/v0.4.0").write_text("page")
        self.system = "macos" if platform.system() == "Darwin" else "linux"
        for version in ("0.3.0", "0.4.0"):
            self.publish(version, version)
        handler = functools.partial(Quiet, directory=str(self.site))
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.link = self.root / "home/.local/bin/jialat"
        self.home = self.root / "home/.local/share/jialat"

    def publish(self, version, reported):
        program = f"#!/bin/sh\necho jialat {reported}\n".encode()
        folder = self.site / f"download/v{version}"
        folder.mkdir(parents=True, exist_ok=True)
        for arch in ("x86_64", "aarch64"):
            path = folder / f"jialat-{version}-{self.system}-{arch}.tar.gz"
            with tarfile.open(path, "w:gz") as out:
                for name, data in (("jialat", program), ("LICENSE", b"MIT")):
                    entry = tarfile.TarInfo(name)
                    entry.size, entry.mode = len(data), 0o755 if name == "jialat" else 0o644
                    out.addfile(entry, io.BytesIO(data))
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            Path(f"{path}.sha256").write_text(f"{digest}  {path.name}\n")

    def install(self, source=None, **settings):
        env = dict(PATH=os.environ["PATH"], HOME=str(self.root / "home"),
                   JIALAT_BASE_URL=f"http://127.0.0.1:{self.server.server_port}", **settings)
        # Read the script from stdin, as `curl ... | sh` does.
        return subprocess.run(["sh"], input=source or SCRIPT.read_bytes(), env=env,
                              capture_output=True, timeout=30)

    def version(self, name="jialat"):
        return subprocess.check_output([self.link.with_name(name), "--version"],
                                       text=True, timeout=10).strip()

    def leftovers(self):
        return list(self.home.glob(".install.*")) if self.home.exists() else []

    def test_latest_upgrade_and_rollback(self):
        result = self.install(JIALAT_VERSION="0.3.0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.version(), "jialat 0.3.0")
        self.assertIn(b"export PATH=", result.stdout)
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual(self.version(), "jialat 0.4.0")
        self.assertEqual(self.version("jlt"), "jialat 0.4.0")
        self.assertTrue((self.home / "0.4.0/LICENSE").is_file())
        # Switching back uses the copy already on disk.
        self.server.shutdown()
        self.assertEqual(self.install(JIALAT_VERSION="v0.3.0").returncode, 0)
        self.assertEqual(self.version(), "jialat 0.3.0")
        self.assertEqual(self.version("jlt"), "jialat 0.3.0")
        self.assertEqual(self.leftovers(), [])

    def test_failed_downloads_keep_the_working_version(self):
        self.assertEqual(self.install(JIALAT_VERSION="0.3.0").returncode, 0)
        for path in self.site.glob("download/v0.4.0/*.tar.gz"):
            path.write_bytes(path.read_bytes() + b"x")
        self.publish("0.5.0", "0.1.0")
        for version, message in (("0.4.0", b"checksum mismatch"), ("0.5.0", b"expected jialat 0.5.0"),
                                 ("9.9.9", b"could not download"), ("../../x", b"invalid version")):
            result = self.install(JIALAT_VERSION=version)
            self.assertNotEqual(result.returncode, 0, version)
            self.assertIn(message, result.stderr)
            self.assertEqual(self.version(), "jialat 0.3.0")
            self.assertEqual(self.leftovers(), [])
        self.assertEqual([p.name for p in self.home.iterdir()], ["0.3.0"])

    def test_never_replaces_a_file_it_did_not_install(self):
        self.link.parent.mkdir(parents=True)
        self.link.write_text("mine")
        result = self.install()
        self.assertIn(b"was not installed by this script", result.stderr)
        self.assertEqual(self.link.read_text(), "mine")

    def test_short_name_never_replaces_another_program(self):
        short = self.link.with_name("jlt")
        short.parent.mkdir(parents=True)
        for target in ("/somewhere/else/jlt", None):
            if target:
                short.symlink_to(target)
            else:
                short.unlink()
                short.write_text("mine")
            result = self.install()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(b"Kept your existing", result.stdout)
            self.assertEqual(self.version(), "jialat 0.4.0")
        self.assertEqual(short.read_text(), "mine")

    def test_program_created_during_download_is_preserved(self):
        self.link.parent.mkdir(parents=True)
        self.server.before_asset = lambda: self.link.write_text("another install")
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.link.read_text(), "another install")

    def test_foreign_symlinks_are_preserved_even_when_broken(self):
        self.link.parent.mkdir(parents=True)
        foreign = self.home / "0.2.0/jialat"
        foreign.parent.mkdir(parents=True)
        self.link.symlink_to(foreign)
        for exists in (False, True):
            if exists:
                foreign.write_text("mine")
            self.assertNotEqual(self.install().returncode, 0)
            self.assertEqual(self.link.readlink(), foreign)
        self.link.unlink()
        short = self.link.with_name("jlt")
        short.symlink_to(foreign)
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual(short.readlink(), foreign)

    def test_foreign_or_modified_version_is_never_activated(self):
        self.assertEqual(self.install(JIALAT_VERSION="0.3.0").returncode, 0)
        program = self.home / "0.4.0/jialat"
        program.parent.mkdir()
        program.write_text("#!/bin/sh\necho jialat 0.4.0\n")
        program.chmod(0o755)
        self.assertNotEqual(self.install().returncode, 0)
        program.unlink()
        program.parent.rmdir()
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual(self.install(JIALAT_VERSION="0.3.0").returncode, 0)
        program.write_text("tampered")
        self.assertNotEqual(self.install().returncode, 0)
        self.assertEqual(self.version(), "jialat 0.3.0")

    def test_multiline_version_rejected_before_download(self):
        result = self.install(JIALAT_VERSION="0.3.0\n/../../x")
        self.assertIn(b"invalid version", result.stderr)
        self.assertFalse(self.home.exists())

    def test_partial_script_does_nothing(self):
        source = SCRIPT.read_bytes()
        cut = source.index(b'main "$@"')
        self.assertEqual(self.install(source[:cut]).stdout, b"")
        self.assertNotEqual(self.install(source[:cut // 2 * 2 - 400]).returncode, 0)
        self.assertFalse((self.root / "home").exists())


if __name__ == "__main__":
    unittest.main()
