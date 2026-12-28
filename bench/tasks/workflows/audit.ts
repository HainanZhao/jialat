import { globSync, readFileSync } from "node:fs"

type Rule = { literal: string, limit: number }

const rules: Rule[] = JSON.parse(readFileSync("policy.json", "utf8"))
const files = globSync("src/**/*.rs").map(path => readFileSync(path, "utf8"))
let hits = 0, over = 0
for (const { literal, limit } of rules) {
  let count = 0
  for (const text of files) count += text.split(literal).length - 1
  hits += count
  if (count > limit) over++
}
console.log(JSON.stringify({ rules: rules.length, hits, over }))
