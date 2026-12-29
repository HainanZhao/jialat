"""Reviewed alternatives expressed in the language available at 621b1ca."""

# Keep the same input schemas, toolkit grants and result contracts.
ALTERNATIVES = {
    "D05": '''type Check = {id:int, owner:string, passed:bool}
type Owner = {id:string, team:string}
type Joined = {id:int, team:string?}
let checks = repo.json<Check[]>("tests.json")
let owners = repo.json<Owner[]>("owners.json")
return [Joined {id:c.id, team:[o.team for o in owners if o.id == c.owner].get(0)} for c in checks if not c.passed]''',
    # repo.files supplies path order. Keeping the first largest item
    # preserves alphabetical ties, and an empty path cannot be a file.
    "D07": '''function largest(rows:FileInfo[]): string {
  let size = -1
  let path = ""
  for row in rows {
    if row.bytes > size {
      size = row.bytes
      path = row.path
    }
  }
  return path
}
let logs = repo.files("logs/**/*.log", minBytes:4096)
let a = largest(logs)
logs = [f for f in logs if f.path != a]
let b = largest(logs)
logs = [f for f in logs if f.path != b]
let c = largest(logs)
logs = [f for f in logs if f.path != c]
let d = largest(logs)
logs = [f for f in logs if f.path != d]
let e = largest(logs)
return [p for p in [a,b,c,d,e] if p != ""]''',
    "D10": '''let ms = repo.json<int[]>("latency.json")
let total = 0
for n in ms {
  if n > 100 { total += n - 100 }
}
return total''',
}
