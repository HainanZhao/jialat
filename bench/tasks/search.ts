import { globSync, readFileSync } from "node:fs"
let hits = 0
for (const path of globSync("src/**/*.ts")) {
  hits += readFileSync(path, "utf8").split("ERROR").length - 1
}
console.log(hits)
