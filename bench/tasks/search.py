from pathlib import Path
print(sum(p.read_text().count("ERROR") for p in Path("src").rglob("*.ts")))
