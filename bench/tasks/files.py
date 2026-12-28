from pathlib import Path
print(sum(p.stat().st_size >= 4096 for p in Path("src").rglob("*.ts")))
