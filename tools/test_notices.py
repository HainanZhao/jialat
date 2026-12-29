import re
import unittest

import notices


class NoticeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.packages = notices.locked_packages()
        cls.output = notices.render(cls.packages).decode("utf8")

    def test_each_locked_version_has_terms_and_order_is_stable(self):
        lock = (notices.ROOT / "Cargo.lock").read_text(encoding="utf8")
        locked = re.findall(r'\[\[package\]\]\nname = "([^"]+)"\nversion = "([^"]+)"', lock)
        expected = sorted(f"{name} {version}" for name, version in locked if name != "jialat")
        index, *documents = self.output.split("\n===== Document ")
        rows = [row.split(" | ") for row in index.splitlines() if " | " in row]
        self.assertEqual(sorted(row[0] for row in rows), expected)
        for _, declared, selected, references in rows:
            self.assertTrue(declared and selected)
            for ref in references.split(", "):
                self.assertIn(int(ref), range(1, len(documents) + 1))
        self.assertEqual(notices.render(self.packages[::-1]), self.output.encode("utf8"))

    def test_license_options_and_additional_notices(self):
        self.assertRegex(self.output, r"r-efi [^\n]+LGPL-2.1-or-later \| Apache-2.0 \|")
        for required in ("LLVM Exceptions", "MIT AND Unicode-3.0", "UNICODE LICENSE V3",
                         "Red Hat, Inc.", "3rd Party Notices", "Orson Peters"):
            self.assertIn(required, self.output)

    def test_unreviewed_terms_fail_closed(self):
        for license_id in (None, "MIT AND LicenseRef-Custom", "GPL-3.0-only"):
            packages = [dict(self.packages[0], license=license_id), *self.packages[1:]]
            with self.assertRaisesRegex(ValueError, "review license"):
                notices.render(packages)
