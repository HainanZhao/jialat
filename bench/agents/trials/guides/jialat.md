# Writing JIALAT

No semicolons, one statement per line, `//` comments, `"…"` strings only. Order: types, functions, then **either** top-level statements **or** one `task`. All bodies end with an unconditional `return`, even after exhaustive `if`/`else`.

**Script** (`repo`, `out`… are ambient; `try` unnecessary):

```
type Row = { id: int, team: string, ms: int, note: string? = null }

function label(row: Row): string {
  let note = row.note
  if note == null { return "#{row.id}" }
  return "#{row.id} {note}"
}

let rows = repo.json<Row[]>("rows.json")
let totals: Map<string, int> = {}
for row in rows {
  totals[row.team] = (totals.get(row.team) ?? 0) + row.ms
}
let ranked = totals.keys().map(team => { team, ms: totals.get(team) ?? 0 })
return {
  top: ranked.sortBy(r => r.ms, descending: true).take(3),
  slow: [label(r) for r in rows if r.ms > 100],
}
```

**Task**: use for named inputs. Fallible calls (handle methods, `json.decode`, throwing functions) need `try` or `catch`, never both:

```
function load(files: ReadDir, path: string): string throws IOError {
  return try files.read(path).text
}

task main(path: string, limit: int = 10) needs repo: ReadDir {
  if limit < 1 { throw DecodeError("bad limit {limit}") }
  let body = load(repo, path) catch e => ""
  let size = json.decode<int>(body.trim()) catch e => -1
  return { size, found: try repo.exists(path), lines: body.lines().take(limit) }
}
```

Functions see only parameters: pass handles in; `try` applies there too. `catch e => value` directly follows the call (not `.text`), matching its type. Throw only `IOError`, `DecodeError` or `EncodeError`; functions declare `throws`.

An optional first line, `permissions { repo.read, repo.search }`, names every method used. `repo.read` covers `repo.json`.

## Rules

- `let` is reassignable (same type); parameters, loop variables are not. No shadowing, even by callback parameters.
- `and or not`; conditions must be `bool`. No ternary or `else if`: nest `else { if … }`.
- `for x in xs` takes any array expression. No ranges; use `while`. Comprehensions have one `for`.
- Append to a local array with the statement `xs.push(x)`. No concat, spread or index assignment.
- Empty `[]`/`{}` need a type: `let xs: int[] = []`. Read maps with `.get(k)` (nullable), never `m[k]`; write `m[k] = v`, not `+=`. `{ "a": 1 }` is a map, `{ a: 1 }` a record.
- Maps have `keys() values() count()`. Array methods: `count get take map filter sortBy sum min max`; `min`/`max` are nullable. Callbacks: `x => expression`.
- Null checks narrow variables, not fields: bind first, or `r.note ?? ""`. Unwrap before comparing.
- Decoding rejects undeclared fields; type unneeded ones `Json`. Optional fields need `T? = null`.
- Typed positions need `Row { id: 1, … }`. Records are immutable.
- `int` and `float64` never mix; `7 / 2` is 3. Convert: `json.decode<float64>("{n}")`. No `%`: `a - a / b * b`.
- `"{expr}"` takes non-null scalars, no nested quotes; literal braces are `{{ }}`. `<` compares numbers only.
- `for h in repo.search(…)` visits every match (`h.path h.line h.text`). Returned whole: 20 shown. Output over 4096 bytes fails.
