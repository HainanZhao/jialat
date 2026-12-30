"""Build evidence must describe the exact package and fail closed on tag drift."""
import hashlib
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

import build_record


class BuildRecordTests(unittest.TestCase):
    def setUp(self):
        work = TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.lock = self.root / "Cargo.lock"
        self.lock.write_bytes(b"locked")
        (self.root / "src").mkdir()
        (self.root / "src/main.rs").write_bytes(b"fn main() {}")

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
             "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", *args],
            cwd=self.root, stderr=subprocess.PIPE, text=True).strip()

    def test_tag_must_point_at_clean_checkout(self):
        self.git("init")
        self.git("add", ".")
        self.git("commit", "-m", "first")
        sha = self.git("rev-parse", "HEAD")
        with self.assertRaises(ValueError):
            build_record.revision(self.root, "v0.1.0", sha)
        self.git("tag", "v0.1.0")
        self.assertEqual(build_record.revision(self.root, "v0.1.0", sha), sha)
        with self.assertRaises(ValueError):
            build_record.revision(self.root, "v0.1.0", "0" * 40)
        self.lock.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            build_record.revision(self.root, "v0.1.0", sha)
        self.assertIsNone(build_record.revision(self.root, None, None))
        self.git("commit", "-am", "second")
        with self.assertRaises(ValueError):
            build_record.revision(self.root, "v0.1.0", None)

    def test_snapshot_binds_paths_and_bytes_without_public_local_paths(self):
        source = build_record.snapshot(self.root, ["Cargo.lock"])
        self.assertIsNone(source["commit"])
        path = self.root / "src/main.rs"
        path.rename(self.root / "src/lib.rs")
        self.assertNotEqual(source, build_record.snapshot(self.root, ["Cargo.lock"]))
        self.lock.write_bytes(b"changed")
        self.assertNotEqual(source["lockSha256"],
                            build_record.snapshot(self.root, ["Cargo.lock"])["lockSha256"])
        self.assertNotIn(str(self.root), json.dumps(source))

    def test_tampering_and_mixed_outputs_fail_verification(self):
        archive = self.root / "jialat-0.2.0-macos-x86_64.tar.gz"
        archive.write_bytes(b"fixture")
        source = build_record.snapshot(self.root, ["Cargo.lock"])
        record = build_record.write(archive, b"runner", source, "x86_64-apple-darwin")
        data = record.read_bytes()
        pin = hashlib.sha256(data).hexdigest()
        original = build_record.verify(archive, pin)
        self.assertEqual(original["runnerSha256"], hashlib.sha256(b"runner").hexdigest())
        self.assertFalse(original["signed"])
        self.assertNotIn(str(self.root).encode(), data)
        with self.assertRaises(ValueError):
            build_record.verify(archive, "0" * 64)
        record.write_bytes(data + b" ")
        with self.assertRaises(ValueError):
            build_record.verify(archive, pin)
        record.write_bytes(data)
        archive.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            build_record.verify(archive, pin)
