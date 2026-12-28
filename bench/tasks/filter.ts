import { readFileSync } from "node:fs"
const values: number[] = JSON.parse(readFileSync("values.json", "utf8"))
let count = 0
for (const x of values) if (x > 100) count++
console.log(count)
