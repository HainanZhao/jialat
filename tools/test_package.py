import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from package import FILES, ROOT, archive, unpack


class PackagingTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        self.package = self.folder / "example.zip"
        self.payload = {
            "LICENSE": (ROOT / "LICENSE").read_bytes(),
            "THIRD-PARTY-NOTICES.txt": b"dependency terms",
            "jialat": b"bin", "examples/run.jlt": b"return 1",
        }
        archive(self.package, "jialat", self.payload)
        self.data = self.package.read_bytes()
        self.digest = hashlib.sha256(self.data).hexdigest()

    def test_license_required_even_if_omitted_from_manifest(self):
        self.assertIn("LICENSE", FILES)
        self.assertIn(b"MIT License", self.payload["LICENSE"])
        del self.payload["LICENSE"]
        archive(self.package, "jialat", self.payload)
        digest = hashlib.sha256(self.package.read_bytes()).hexdigest()
        with self.assertRaisesRegex(ValueError, "LICENSE"):
            unpack(self.package, digest, "jialat", self.payload, self.folder)
        self.assertFalse((self.folder / "jialat").exists())

    def test_notices_required_even_if_omitted_from_manifest(self):
        del self.payload["THIRD-PARTY-NOTICES.txt"]
        archive(self.package, "jialat", self.payload)
        digest = hashlib.sha256(self.package.read_bytes()).hexdigest()
        with self.assertRaisesRegex(ValueError, "THIRD-PARTY-NOTICES"):
            unpack(self.package, digest, "jialat", self.payload, self.folder)
        self.assertFalse((self.folder / "jialat").exists())

    def test_all_runnable_examples_are_packaged(self):
        expected = {"examples/" + p.name for p in (ROOT / "examples").glob("*.jlt")}
        self.assertEqual({name for name in FILES if name.endswith(".jlt")}, expected)
        self.assertIn("examples/latency.json", FILES)

    def test_stable_archive_and_verified_round_trip(self):
        archive(self.package, "jialat", dict(reversed(list(self.payload.items()))))
        self.assertEqual(self.data, self.package.read_bytes())
        unpack(self.package, self.digest, "jialat", self.payload, self.folder)
        for name, data in self.payload.items():
            self.assertEqual((self.folder / name).read_bytes(), data)

    def test_changed_archive_rejected_before_extraction(self):
        self.package.write_bytes(self.data + b"unexpected")
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            unpack(self.package, self.digest, "jialat", self.payload, self.folder)
        self.assertFalse((self.folder / "jialat").exists())

    def test_exact_member_list_required(self):
        with self.assertRaisesRegex(ValueError, "manifest"):
            unpack(self.package, self.digest, "jialat", {"jialat": b"bin"}, self.folder)
        self.assertFalse((self.folder / "jialat").exists())
