# JIALAT 0.2 runtime

This is the executable subset of the [language proposal](language.md). It runs trusted local programs. The checker and scoped filesystem access do not provide an OS sandbox for untrusted native code.

## Run a program

A single executable contains the parser, checker, task interpreter, file search, JSON decoder and Cranelift JIT. There are no runtime package installs. Run `cargo build --release --locked` at the project root first. The following examples use the release build.

```sh
J=./target/release/jialat
"$J" inspect examples/latency.jia
"$J" run examples/latency.jia --root examples --args '{"path":"latency.json","limitMs":100}'
"$J" run examples/compute.jia --args '{"values":[2,3,4]}'
"$J" eval 'repo.search("return", inFiles: "**/*.jia").count()' --root examples
```

The latency task returns 55.0. It reads [four measurements](examples/latency.json), decodes a typed array, then compiles and runs [excessDelay](examples/latency.jia). Only two values exceed 100. Their excesses are 20 and 35. The standalone [sumSquares function](examples/compute.jia) returns 29.0.

PowerShell can pass JSON and source over stdin to avoid escaping embedded quotation marks in native command arguments.

```powershell
$j = ".\target\release\jialat.exe"
& $j inspect examples/latency.jia
'{"path":"latency.json","limitMs":100}' | & $j run examples/latency.jia --root examples --args -
'{"values":[2,3,4]}' | & $j run examples/compute.jia --args -
'repo.search("return", inFiles: "**/*.jia").count()' | & $j eval - --root examples
```

## Command contract

- `inspect FILE` checks all declarations without opening a workspace or initializing Cranelift. It reports the entry point, inputs, inferred result and errors, named handles, method requirements and numeric functions called.
- `run FILE --args JSON` executes a top-level script, one named task or one standalone numeric function. Named argument keys must match. Omit `--args` when there are no parameters.
- `eval EXPR` evaluates one task expression with the conventional handles `repo` and `os`. Fallible calls propagate implicitly in eval. Top-level scripts also propagate failures. In named tasks use `try`.
- `--root DIR` grants `read,search,files` under that directory. Use `--allow search` or a comma-separated subset to narrow it. The source file itself is a separate CLI input. The runtime authorizes all reachable methods, including those in untaken branches, before executing any task statement.
- `--write-root DIR` binds a separate output directory. Writes create one new `.json` filename at a time. A write fails if the name already exists. An I/O interruption can leave a partial file. Earlier effects persist if another statement fails.
- A single `-` can supply either the source or arguments via stdin. Input uses UTF-8. Source is limited to 256 KiB and stdin arguments to 16 MiB.
- Successful execution emits one JSON value on stdout. Errors return exit code 1 and JSON on stderr with `phase` and `error`. Read and search failures include available context. A search count can also report binary exclusions on stderr.

## Implemented language

| Context | Supported |
| --- | --- |
| Files | Top-level script, one task with zero or more numeric functions, or a single numeric function. Line comments use `//`. One statement per line and a final return |
| Task body | Scalar argument defaults, `needs` with one handle per kind, `let`, typed reassignment, `if` and `else`, `while`, `for x in binding`, `break`, `continue`, `try` and a final return |
| Task values | Strings, checked signed 64-bit integers, float64, booleans with short-circuit `and` and `or`, named records with scalar defaults, arrays, checked indexing, filtered comprehensions and field access |
| Toolkit | File reads, listing, literal search, typed JSON decode, encoding and new JSON files. Local system telemetry, cron planning and installation, SSH system info |
| Numeric body | Float64 scalars and arrays, numeric locals, arithmetic, comparisons, assignments, `if` and `else`, non-nested `for x in array`, final float64 return |

Local declarations cannot shadow visible names. Parameters and loop variables are read-only. Task loops and comprehensions share a limit of 1,000,000 iterations per run. Integer division truncates toward zero. Task arithmetic requires matching operand types. Use `100.0` to compare with a float. Integer overflow, out-of-bounds indices and nonfinite task results fail execution.

A typed file read such as `try repo.json<float64[]>("data.json")` expands to a read and a typed decode. It requires the `read` grant. Use `try json.decode<Row[]>(text)` with text in memory. Record decoding rejects unknown or missing required fields and applies defaults. Use `.count()` on arrays and search results. Only a count or a bounded preview is available for search results.

Cranelift compiles numeric functions on first use. The checker also recognizes float64 comprehensions immediately consumed by `.sum()` or `.count()`. A projection using a float variable, constant, negation, addition, subtraction or multiplication can feed a sum. A count can project the loop variable. Either can use a simple comparison of float variables or constants as a filter. These cases compile to a single loop. Other comprehensions materialize before reduction, preserving errors and effects. A sum takes float64[] and returns 0.0 for empty input. The JIT cache lasts one invocation. Changing captured scalars are passed with each call.

Numeric functions cannot call other functions or tools. Git, guarded edits, general helper functions, error recovery and MCP remain on the [roadmap](ROADMAP.md). The task interpreter handles orchestration.

## Saved scripts

A script can start with record declarations and use top-level statements. End with `return`. A return value such as `return { hits, over }` infers the field names and types. `inspect` shows the result type and which of the conventional handles `repo`, `out` and `os` the script uses. Each requires an explicit CLI grant. For named inputs, a custom handle name or SSH and cron access, use a named task.

The [CI example](bench/tasks/workflows/triage.jia) reads a typed array, filters out quarantined or exhausted tests and creates a JSON file. Flat records share their field names in memory. Simple comparisons can filter rows before constructing projected values. Unsupported predicates use the normal evaluator.

## Reports

```sh
J=./target/release/jialat
"$J" inspect examples/report.jia
out=$(mktemp -d)
"$J" run examples/report.jia --root . --write-root "$out" --args '{"minBytes":1024}'
```

[The report](examples/report.jia) lists regular files with the same glob and ignore rules as search. `FileInfo` exposes `path` and `bytes`. The data written to `large.json` contains every matching row in path order. `writeJson` returns the filename and accepts any complete serializable value. A large top-level array on stdout becomes a preview of at most 20 items with `total` and `truncated`.

## System toolkit

```sh
J=./target/release/jialat
"$J" eval 'os.disk().availableBytes' --os
"$J" run examples/health.jia --os --os-root .
"$J" eval 'os.cpuTemperature()' --os
"$J" run examples/cron.jia --cron-program /opt/jobs/health
"$J" inspect examples/remote.jia
```

- `OS` requires `--os`. `info()` reports platform, architecture and available parallelism. The fixed `jialat info` subcommand emits the same record. `disk()` reports total, free and user-available bytes for the filesystem holding `--os-root`, defaulting to the working directory. The Windows backend currently reports the same free and available counts.
- `cpuTemperature()` reads recognized Linux hwmon CPU devices. If none are readable, including on stock macOS and Windows, the result is `{"available":false,"celsius":[],"source":"unavailable"}`. On any platform `--temperature-file PATH` selects a host-supplied integer millidegree Celsius reading. A malformed or unreadable explicit file raises an error. The runtime never elevates privileges.
- `Cron.plan(schedule)` renders a preview for the host's `--cron-program`. Supply a simple absolute Unix executable path without arguments. Schedules use five fields separated by single spaces. Each field accepts a number, `*` or `*/n`. No client runs during planning. The installed and changed flags are false for a plan.
- `Cron.install(schedule)` also requires Unix, an executable job, `--crontab ABSOLUTE_CLIENT` and `--install-cron '0 3 * * *'` matching the requested schedule exactly. It reads the existing user table via `-l`, skips exact duplicates and checks the table a second time before replacing it with the appended entry via stdin. A failed read stops installation, including on clients reporting a missing initial table as an error. This update is **not atomic** against simultaneous writers. Use a single writer and verify the table after an interrupted call. The installed flag means the client accepted the entry or the exact line already existed. It does not establish that the daemon ran the job.
- `SSH.info()` requires `--ssh-client ABSOLUTE_CLIENT --ssh-host ALIAS` and JIALAT available on the remote PATH. It requests only `jialat info` and validates the returned SystemInfo. The host owns SSH config, client, alias, credentials and known hosts. The adapter requests batch mode and strict host key checking, disables agent and other forwarding, and caps stdout at 4 KiB. It exposes no arbitrary remote command interface.
- External clients have a 15-second limit per invocation. Timeout cleanup targets the direct process only. Cron and SSH use trusted external programs. Their integration tests run against local fixtures.

## Search behavior

Search matches case-sensitive, non-overlapping literals within individual lines. The glob matches the full relative path. `**/*.log` includes files at the root and below. The implementation includes hidden files, reads local `.gitignore` and `.ignore` rules, and skips VCS metadata, links and special files. It excludes files containing NUL and reports the number excluded. Invalid UTF-8 and scan failures return an error. Use forward slashes. Explicit reads reject absolute paths, parent components, links and VCS metadata paths. Ignore files are search filters, never authorization rules.

A search preview includes the total, up to 20 hits with one-based line and Unicode character column, and a truncation flag. Snippets have a 180-character window. Counts scan every matching file without allocating snippets. Search streams lines up to 8 MiB. Explicit reads are capped at 128 MiB, ignore files at 1 MiB, traversal depth at 128. The serialized answer is capped at 4,096 bytes. Oversized scalar and document results fail. This CLI has no retained result store.

## Build and verify

A native build requires Rust and the target platform's build tools. Use a current stable toolchain with the locked dependencies. This build used Rust 1.101.0 and Cranelift 0.139.1.

```sh
cargo build --release --locked
cargo test --release --locked
cargo clippy --release --all-targets --locked -- -D warnings
python3 tools/acceptance.py target/release/jialat
```

On Windows the native Cargo build produces `target\release\jialat.exe`. The optional [acceptance driver](tools/acceptance.py) uses Python's standard library to run the child with an empty PATH and check its answers. The [Rust integration tests](tests/cli.rs) also clear PATH, including checks for malformed data, rejected access, links on Unix, previews, ignore rules, input over stdin and a generated function called twice with different arguments.

The prototype has no global execution deadline or memory budget. Use trusted scripts and inputs.
