import { statfsSync } from "node:fs"
const disk = statfsSync(".")
console.log(disk.bavail * disk.bsize > 1073741824)
