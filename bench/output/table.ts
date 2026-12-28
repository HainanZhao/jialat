function table(rows: Record<string, unknown>[]) {
  const keys = Object.keys(rows[0])
  const shared = keys.filter(k =>
    rows.filter((r, i) => i && r[k] !== rows[i - 1][k]).length < Math.max(1, Math.floor(rows.length / 3))
  )
  const columns = keys.filter(k => !shared.includes(k)).sort()
  const groups = []
  for (const row of rows) {
    const prev = groups.at(-1)
    if (!prev || shared.some(k => row[k] !== prev.fields[k])) {
      const fields = Object.fromEntries(shared.map(k => [k, row[k]]))
      groups.push({ fields, rows: [] as unknown[][] })
    }
    groups.at(-1)!.rows.push(columns.map(k => row[k]))
  }
  return { columns, groups }
}

console.log(JSON.stringify(table(errors)))
