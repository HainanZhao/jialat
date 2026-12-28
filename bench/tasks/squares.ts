import { readFileSync } from "node:fs"
const values: number[] = JSON.parse(readFileSync("values.json", "utf8"))
let total = 0
for (const x of values) total += x * x
console.log(total)
