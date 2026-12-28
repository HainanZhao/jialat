import { globSync, statSync } from "node:fs"
const files = globSync("src/**/*.ts")
console.log(files.filter(path => statSync(path).size >= 4096).length)
