"""Shared synthetic test-run fixture."""
log = "".join(f"PASS tests/module{i}.test.ts (12 ms)\n" for i in range(200))
log += "FAIL tests/parser.test.ts:42 expected 3, got 4\n200 passed, 1 failed\n"
