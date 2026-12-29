"""Recreate the two cli-suite-corpus-v3 inputs, checking upstream byte identity.

Adapted from anomalyco/blood v0.0.19, apps/bdev/bench/cli/corpus.blood.
See BLOOD-LICENSE for the upstream MIT terms.
"""
import hashlib


def numbers(a, b):
    while True:
        a = (251 * a + 11) % 32749
        b = (241 * b + 7) % 32719
        yield a * 32719 + b


def generate(root):
    log = root / "log50m.txt"
    words = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu".split()
    with log.open("xb") as out:
        for i, r in zip(range(500_000), numbers(7, 11)):
            level = ("ERROR", "WARN", "DEBUG", "INFO")[min(3, r % 20)]
            marker = " NEEDLE_A" if i % 997 == 0 else ""
            line = (f"2026-12-10T12:{i // 60 % 60:02}:{i % 60:02}Z level={level} "
                    f"svc=svc-{r % 32:02} host=node-{r % 128:03} req={i:07} "
                    f"ms={r % 900 + 1:03} trace={r:08x} msg={words[r % 12]}{marker}\n")
            out.write(line.encode("ascii"))
    events = root / "array15m.json"
    with events.open("xb") as out:
        out.write(b"[")
        for i, r in zip(range(1, 100_001), numbers(23, 17)):
            status = 500 if r % 10 == 0 else 404 if r % 5 == 0 else 200
            level = ("info", "warn", "error", "debug")[r % 4]
            ok = "true" if status == 200 else "false"
            row = (f'{{"id":{i},"level":"{level}","status":{status},"ms":{r % 900 + 1},'
                   f'"user":"u{r % 99999:05}","path":"/api/v1/items/{r % 5000}",'
                   f'"shard":{r % 64},"ok":{ok},"message":"request {i} completed"}}')
            if i > 1:
                out.write(b",")
            out.write(row.encode("ascii"))
        out.write(b"]\n")
    for path, expected in [
        (log, "5cd8bb327d8124c941add4ff761722957628528ea7ac02b142b62b2ff62663a4"),
        (events, "5953804a64bacc258fb5e09f4c6d46663cb25acbdb90eca970b05aaf0f0a4edc"),
    ]:
        if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
            raise ValueError(f"{path.name} differs from the Blood CLI corpus")
