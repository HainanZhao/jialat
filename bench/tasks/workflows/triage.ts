import { readFileSync, writeFileSync } from "node:fs"

type Test = { name: string, status: string, quarantined: boolean, attempts: number }

const tests: Test[] = JSON.parse(readFileSync("tests.json", "utf8"))
const names = tests
  .filter(t => t.status === "failed" && !t.quarantined && t.attempts < 3)
  .map(t => t.name)
writeFileSync("out/rerun.json", JSON.stringify(names), { flag: "wx" })
console.log(JSON.stringify({ tests: tests.length, rerun: names.length }))
