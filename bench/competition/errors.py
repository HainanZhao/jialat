from pathlib import Path
print(sum(s.startswith("ERROR ") for s in Path("build.log").read_text().splitlines()))
