from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import check_debian
from bench.journal import check as journal


class DebianTest(unittest.TestCase):
    def test_read_only_inputs_and_separate_storage_limit(self):
        def inspect(command, **kwargs):
            self.assertIn("--network=none", command)
            self.assertIn("--read-only", command)
            self.assertIn("--cap-drop=ALL", command)
            self.assertIn("--user=65534:65534", command)
            self.assertIn("--tmpfs=/journal-test:rw,nosuid,nodev,noexec,size=96m,mode=1777",
                          command)
            self.assertEqual(command.count("--mount"), 1)
            spec = command[command.index("--mount") + 1]
            self.assertTrue(spec.endswith(",target=/checks,readonly"))
            root = Path(spec.split("source=")[1].split(",target=")[0])
            self.assertEqual({p.relative_to(root).as_posix() for p in root.rglob("*")
                              if p.is_file()}, {"install.sh", "tools/check_debian.py",
                                               "tools/smoke_install.py", "tools/test_install.py",
                                               "bench/journal/check.py", "test", "test.sha256"})
            self.assertTrue(kwargs["check"])

        with TemporaryDirectory() as temp:
            archive = Path(temp) / "test"
            checksum = Path(temp) / "test.sha256"
            for path in (archive, checksum, Path(temp) / "unrelated"):
                path.touch()
            with patch.object(check_debian.subprocess, "run", side_effect=inspect) as run:
                check_debian.check(archive, checksum)
                run.assert_called_once()

    def test_volume_guard_refuses_ordinary_directory(self):
        with TemporaryDirectory() as temp, patch.object(Path, "read_text", return_value=""):
            with self.assertRaisesRegex(RuntimeError, "dedicated tmpfs"):
                with journal.linux_volume(Path(temp)):
                    self.fail("accepted a host directory")
