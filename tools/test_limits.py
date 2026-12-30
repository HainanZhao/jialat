"""Run the independent host monitor against the built CLI on native workers."""
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release" / (
    "jialat.exe" if os.name == "nt" else "jialat")


class NativeLimitsTest(unittest.TestCase):
    @unittest.skipUnless(BINARY.is_file(), "requires a release build")
    def test_both_limits_stop_cleanly_and_report_peak_memory(self):
        output = subprocess.check_output([
            sys.executable, "-B", ROOT / "bench/limits/check.py", BINARY, "--rounds", "2"
        ], timeout=70)
        report = json.loads(output)
        self.assertEqual(report["rounds"], 2)
        self.assertGreater(report["maxRssBytes"], 32 << 20)
        self.assertEqual(report["maxOvershootBytes"], report["maxRssBytes"] - (32 << 20))
        self.assertGreaterEqual(report["medianDeadlineMs"], 99)
        self.assertGreaterEqual(report["maxDeadlineMs"], report["medianDeadlineMs"])
        print("Native limit probe", output.decode().strip())
