from pathlib import Path
print(sum(max(0, int(s)-100) for s in Path("times.txt").read_text().splitlines()))
