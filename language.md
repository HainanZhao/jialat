# JIALAT language proposal

The [runtime guide](runtime.md) lists the features implemented in version 0.2. This proposal also covers planned features.

The unit of optimization is a completed task, including tool descriptions, code, diagnostics and retries. Prefer familiar words when token counts tie. Spend tokens on the contracts that let an agent call code correctly without reading its implementation. Infer details inside those contracts.

## Permission header

An optional `permissions { repo.files, out.writeJson }` at the start of the file limits all calls from the entry point. Use `permissions {}` for pure computation. Handle types identify resources and the header limits their operations. The [host policy](runtime.md#permissions) independently decides what the program may access.

## Three ways to start

A saved script can declare types, use top-level statements and finish with `return`. The runner infers its result and needed handles. For a single expression use `jialat eval`. The runner displays the last expression using a [type-aware view](results.md). A script has no ambient OS access. In an interactive host session, explicit grants bind handles once. Each submission runs as an implicit task with top-level error propagation. The host displays only the final expression. A failed submission does not commit new local bindings. External effects may already have occurred.

```jialat
[value * value for value in [1, 2, 3]]
```

A function gives reusable logic a name. Local types and private return types can be inferred.

```jialat
permissions {}

function sumSquares(values: float64[]): float64 {
  let total = 0.0
  for value in values {
    total += value * value
  }
  return total
}
```

A task is an entry point the host can discover and invoke. Declare typed inputs and use conventional handles directly, or bind specific handles with `needs`. The checker derives the result, propagated errors and reachable host operations from the body.

```jialat
permissions { out.writeJson, repo.files }

task report(minBytes: int = 1000000)
  needs logs: ReadDir, reports: WriteDir {
  let large = try logs.files("**/*.log", minBytes: minBytes)
  try reports.writeJson("large.json", large)
  return large
}
```

An agent supplies only the threshold. The host binds the two directories separately. A caller cannot smuggle a directory handle into a JSON argument. The same task can run against an in-memory filesystem in tests. For a read-only variant, remove the encoding and write statements, and the reports binding. Leaving the write call in place is a compile error.

## Reading and writing code

- UTF-8 source with the extension `.jlt`. Use `//` for comments and `///` for API documentation. Use lowerCamelCase for values and UpperCamelCase for declared types and variants.
- Braces delimit blocks. Newlines separate statements. Continue inside delimiters, after an operator or comma, before a leading dot, or while a declaration still needs its body. A return value starts on the same line as `return`. No semicolons.
- Use `let` for every local declaration. Update an existing local with `=`, `+=` or another compound assignment. Assignment never declares a name. Reject redeclarations and shadowing of a visible local. Reassignment preserves the inferred type. Parameters and host bindings are read-only. The compiler tracks writes and invalidates narrowing on assignment. Ordinary data has value semantics. Updating a local cannot change a caller's value through an alias. The compiler can reuse storage when unobservable. Handles are opaque references with explicit authority.
- Double quotes interpolate expressions with `{expr}`. Double the braces for literal braces. Interpolation produces text and never executes commands.
- Use `if`, `else`, `for item in items`, `while`, `break`, `continue` and explicit `return`. Conditions require bool. Use `and`, `or`, `not` with short-circuit evaluation. Equality is `==` with no coercion.
- Use `[expression for item in values if condition]` for filtering and mapping. The condition is optional. Evaluate the source once, then each predicate before the projection in source order. Support one loop per comprehension. A leading `try` in the source applies to the source call only. Use `item => expression` for `map`, `filter` and `sortBy`. Infer the parameter from the array element type. Check predicates as booleans and sort keys as numbers or strings. Stable sorting evaluates each key once. No implicit current item, separate pipeline syntax or alternate lambda spelling.
- Calls evaluate left to right. Positional arguments come first. Use named arguments for optional settings, as in `files.sortBy(file => file.bytes, descending: true)`. Duplicate or unknown argument names fail at compile time.
- `import { median } from "./stats"` imports a public declaration. Imports have no execution side effects. Use `export function` or `export type` for library APIs. Tasks are discoverable by default. A module with tasks has no executable top-level statements.

- Use `ensure condition` to require a boolean at that point in a task or function. False ends the run even inside a helper called with `catch`. See [verification and errors](runtime.md#functions-and-errors).

## Types

| Write | Meaning |
| --- | --- |
| `bool`, `string`, `bytes`, `void` | Boolean, UTF-8 text, binary data, no return value |
| `int`, `float64` | Signed 64-bit integer and IEEE binary64, the literal defaults |
| `int32`, `uint8`, `uint32`, `float32` | Explicit storage widths for compute and interop |
| `Entry[]`, `Map<string, int>` | Ordered sequence and key-value map |
| `string?` | A string or `null` |
| `(string?)[]`, `string[]?` | Nullable elements versus a nullable array |
| `(item: Entry) => bool` | Function type |
| `type Page<T> = { items: T[], next: string? = null }` | Generic named record with a field default |
| `type Mode = "fast" \| "exact"` | Finite set of string literals |

Integer overflow traps in both execution modes. There is no implicit conversion of a variable from int to float64. A literal can take a compatible contextual type. An empty list needs context, for example `let files: Entry[] = []`. Array indexing checks bounds. Use `items.get(index)` for a nullable lookup. Map lookup also returns a nullable value.

Parameter types are required on named functions. Callbacks infer them from context. Exports and recursive functions specify a return type. Tasks infer a single result type across all paths and the union of propagated errors. Conflicting result types are errors. Use a named variant to unify alternatives. Task inspection always exposes the full inferred contract. Tasks cannot recursively invoke themselves. A private function may omit it if all paths agree. Generic parameters are inferred from arguments where possible. The compiler reports ambiguity instead of falling back to a dynamic type.

### Records and external data

Record field labels can match keywords in incoming JSON. For example, `type Job = { task: string, type: string }` preserves both keys. Read them with `job.task` and `job.type`. Use explicit values when constructing such fields. Keywords remain reserved for bindings.

```jialat
permissions { repo.read }

type Request = { id: int, name: string, limit: int = 10 }

task readRequest() needs input: ReadDir {
  let file = try input.read("request.json")
  return try json.decode<Request>(file.text)
}
```

Use `Request { id: 7, name: "Ada" }` to construct a record. Field shorthand allows `Request { id, name }` when local names match. Distinct record declarations are distinct types even if fields coincide. A record literal such as `{ id, name }` can omit the type name when the expected type is unique. There is no implicit conversion between named records.

Bind toolkit results with an inferred local, as in `let files = repo.files("**/*.log")`.
The checker already knows each item is a `FileInfo`. A returned projection such
as `{ path: file.path, bytes: file.bytes }` also infers its field types. Declare
a record when you need a named contract, for example to validate JSON read
from a file.

The same declaration drives construction, runtime decoding and tool schema generation. Missing fields require a default. Explicit null requires a nullable type. Unknown fields are rejected by default. A decoder option `unknownFields: "ignore"` permits extensions at a chosen boundary. Type annotations never turn unchecked external data into a typed value. Dynamic JSON has type `Json` and requires decoding or pattern matching before typed use.

For example, `{"id":7,"name":"Ada"}` decodes with limit 10. A string id fails at `$.id`. A misspelled `limt` fails even though limit has a default. Hosts must preserve integer precision or reject inputs they cannot represent exactly.

### Alternatives and narrowing

```jialat
type Reply = Found(name: string) | Missing(id: int)

function describe(reply: Reply): string {
  return match reply {
    Found(name) => name
    Missing(id) => "Missing {id}"
  }
}
```

Variants have explicit tags. The wire form for the first case is `{"kind":"Found","name":"Ada"}`. The tag field is reserved in variant payloads. A match must cover every case. Adding a variant points the agent to each incomplete match. The bar joins tagged cases, literal choices or error alternatives. Arbitrary overlapping record unions are excluded.

```jialat
function title(name: string?): string {
  return name ?? "Untitled"
}
```

Use `?.` for optional access. Checking `name != null` narrows a stable binding inside that branch. There is no undefined value, truthiness, non-null assertion or unchecked `as` cast.

### Errors

`throws` declares a closed set of recoverable errors. In helpers and tasks with explicit `needs`, prefix a fallible call with `try` to propagate its error. Top-level scripts and tasks with inferred handles propagate failures automatically. Use `catch` for local recovery.

```jialat
function load(input: ReadDir): string throws IOError {
  let file = try input.read("notes.txt")
  return file.text
}

function preview(input: ReadDir): string {
  return load(input) catch error => "Unavailable {error.code}"
}
```

Use `throw` to raise an error. Functions declare escaping errors with `throws`. Tasks collect them automatically. Unhandled errors cross the task boundary as structured failures. Runtime traps such as invalid indexing terminate the invocation and are distinct from declared errors.

## Toolkit conventions

A [parallel block](runtime.md#parallel-reads) evaluates independent reads concurrently. For example, `let docs = parallel { a: repo.read("a"), b: repo.read("b") }` produces a record whose fields each have type `Document`. Use `docs.a.text` after the block joins. Inputs must already be available at the start of the block.

External tool modules use ordinary method calls and the same `needs` bindings as built-ins. See [the extension contract](modules.md) and run `python3 tools/demo.py` for a Python demonstration of local and MCP providers.

Use `items.count()` for array length, `items.take(n)` for up to `n` leading items and `items.skip(n)` for the remaining items. On integer and float64 arrays, `sum()` adds in order with a zero identity. Both `min()` and `max()` return null for empty input. Read typed JSON files with `try repo.json<T>(path)`. Typed JSON encoding uses `json.encode(value)` on serializable values and raises `EncodeError` for unrepresentable values such as nonfinite floats. The host can display a summary or table without changing the underlying return type. A rendered preview must never become the input to a later program operation.

Use `ids.parallelMap(4, id => issues.get(id))` for a variable number of independent lookups. The checker infers the item and result types and checks the callback's permissions. The [runtime](runtime.md#map-a-list-of-independent-reads) limits worker counts and group size.

For a direct MCP read in that callback, [`match attempt`](runtime.md#collect-confirmed-mcp-failures) requires both `Ok(value)` and `Err(error)`. The success binding has the declared return type and the failure binding has type `Error`. Both arms produce a common type. Use a named variant to keep the outcomes for later processing. Uncertain completion remains terminal.

## Agent contract

Run `jialat inspect examples/report.jlt --require-permissions` to check the script without opening its input or output directory. The following excerpt shows the task signature, local handles and required operations. Use `jialat schema examples/report.jlt` for the full JSON Schemas, including the fields of `Entry`.

```json
{
  "entry": "report",
  "kind": "task",
  "inputs": { "minBytes": "int" },
  "defaults": { "minBytes": 1000000 },
  "returns": "Entry[]",
  "throws": ["EncodeError", "IOError"],
  "needs": { "logs": "ReadDir", "reports": "WriteDir" },
  "uses": { "logs": ["files"], "reports": ["writeJson"] },
  "permissions": {
    "declared": ["out.writeJson", "repo.files"],
    "required": ["out.writeJson", "repo.files"],
    "unused": []
  }
}
```

- `uses` is inferred metadata. Do not ask the author to maintain it by hand. Include all branches, callbacks and transitive helper calls. Compute a conservative union for recursive calls and aliased handles. Reject unresolved calls in the restricted profile. A module method must resolve against the pinned contract. A dynamic string cannot select a new operation.
- Before the first effect, reject missing grants or incompatible signatures anywhere in that set. Report the method, call site and binding. Extra available methods remain inaccessible to the task. Check argument-dependent restrictions such as actual paths at each call. A method inventory cannot predict data-dependent values or the behavior of arbitrary external code.
- Only tasks declare `needs`. These bindings are local to the task body. Helpers receive handles as ordinary typed arguments. No hidden authority flows through imports or globals.
- The host must validate capabilities before running a task and mediate each operation. Directory handles must confine path resolution, including links. Process execution requires a separately granted tool handle with restricted arguments and child permissions. No implicit shell. Native extensions and unrestricted foreign calls are outside this execution profile.
- A declaration describes possible access. It cannot predict every path a program will touch. A preview host can record writes in an overlay and refuse unsupported operations. A preview is neither a guarantee of future behavior nor a transaction.
- Proposed check diagnostics include a stable code, source span, expected and actual types, and optional edits. An agent can request only errors. Formatting and automatic repairs must never add authority.
- JIT and ahead-of-time builds use identical checking, numeric behavior and authority rules. The build mode changes when code is compiled. It never changes which programs are valid.

## Deliberate limits

Keep a single declaration form for data. Defer interfaces, classes, inheritance, overload sets, conditional and mapped types, declaration merging, implicit promises and user-defined operators. Ordinary statements execute in sequence. Explicit parallel reads join before the next statement.
