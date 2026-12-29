from pathlib import Path
print(sum(not Path(p).exists() for p in Path("manifest.txt").read_text().splitlines()))
