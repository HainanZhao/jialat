import { globSync, readFileSync, statSync, writeFileSync } from "node:fs"
import { sep } from "node:path"

const budget = JSON.parse(readFileSync("budget.json", "utf8"))
let total = 0
const large = []
for (const path of globSync("build/**/*.js").sort()) {
  const bytes = statSync(path).size
  total += bytes
  if (bytes > budget.perFile) large.push({ path: path.split(sep).join("/"), bytes })
}
writeFileSync("out/large.json", JSON.stringify(large), { flag: "wx" })
const blocked = large.length > 0 || total > budget.total
console.log(JSON.stringify({ bytes: total, oversized: large.length, blocked }))
