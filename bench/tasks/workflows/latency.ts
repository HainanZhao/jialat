import { readFileSync } from "node:fs"

type Service = { name: string, limit: number, allowed: number }
const services: Service[] = JSON.parse(readFileSync("services.json", "utf8"))
let failing = 0, misses = 0, excessMs = 0
for (const { name, limit, allowed } of services) {
  const values: number[] = JSON.parse(readFileSync(`metrics/${name}.json`, "utf8"))
  let count = 0
  for (const v of values) {
    if (v > limit) {
      count++
      excessMs += v - limit
    }
  }
  misses += count
  if (count > allowed) failing++
}
console.log(JSON.stringify({ failing, misses, excessMs }))
