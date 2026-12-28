import { readFileSync } from "node:fs"

const rows = JSON.parse(readFileSync("diagnostics.json", "utf8"))
const errors = rows.filter((row: { severity: string }) => row.severity === "error")
console.log(JSON.stringify(errors))
