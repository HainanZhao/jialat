# JIALAT

**Just-In-Time Agent Language and Toolkit**

JIALAT is a scripting language for AI agents. Inspect a script before it runs and grant only the tools it needs. One executable includes a workspace toolkit, typed data and JIT-compiled numerical loops.

## What problem are we solving?

Your disk is full. You ask an agent, “What can I safely delete from the last build?”

It comes back with an `rm -rf` command. You pause. If the build directory variable is empty, a wildcard meant for that directory could match files at the filesystem root.

**Why give an agent permission to delete anything when you only asked for a list?**

Here’s the entire [cleanup report](examples/cleanup.jlt). The first line declares the only operation the script may use. The second lists files at least 10 MiB in size.

```jialat
permissions { repo.files }

return repo.files(minBytes: 10485760)
```

You choose the directory and the access the agent gets.

```sh
jialat inspect examples/cleanup.jlt
jialat examples/cleanup.jlt --root ./build --allow repo.files
```

The script can list paths and sizes in `./build`. It can’t open a file with `repo.read`, launch a shell or delete files. You get a list to review.

### What if the agent changes the script?

| Change | What stops it |
| --- | --- |
| Adds a read inside a helper | The checker catches the undeclared `repo.read` before any statement runs. |
| Adds `repo.read` to the header too | The host still allows only `repo.files`. |
| Changes the logic but keeps the same permissions | Pass the `sourceHash` from your review to `--reviewed` to reject any change to the source. |

`inspect` reports declared, required and unused permissions without running the script. For automation, [require an exact header and pin the reviewed source](runtime.md#permissions).

The host must control the launch command. An agent with independent shell access can still run commands outside JIALAT. External programs start with a cleared environment and retain the host’s OS permissions. The host can [pass selected variables](runtime.md#run-a-host-selected-program) to tools and tests. Use OS isolation for untrusted code.

### What if I already have unfinished changes?

An agent can [propose a Git edit](runtime.md#propose-a-git-edit) while you
keep working. Review an exact replacement against HEAD and approve its ID.
JIALAT saves the proposal as a separate local commit without touching your
branch, staging area or files. If HEAD moves before publication, the edit
fails. A receipt lets you withdraw that specific draft.

A passing test in your checkout could miss a bug in the proposal.
[Verify the draft](runtime.md#test-a-proposed-commit) with its receipt and an
approved test command. JIALAT runs the suite in a temporary copy of the
committed files and reports which commit it tested. If someone withdraws the
proposal during the run, the verifier withholds the result. You can limit the
files copied for a focused test. JIALAT refuses a selection that leaves out
the proposed change.

### Can a search leak a password?

You ask an agent to find a failed login. One matching line in a log also contains a customer’s email address and a bearer token. Returning that line would copy both into the model’s context.

**Screen before searching.** JIALAT blocks files with private keys, recognized credentials or personal data. It excludes common credential paths such as `.env` and `.ssh/`. A compiler diagnostic quoting `let token = lexer.next();` can still be useful. In supported source files, JIALAT can hide a simple quoted credential while keeping the surrounding code readable.

Return `repo.search("TODO")` directly to see visible hits and any redactions or skipped entries. A partial search cannot give an exact `.count()`. The script fails with empty stdout. Use `--strict-privacy` to refuse files with sensitive labels even in declarations.

```json
{"category":"privateKey","error":"sensitive data blocked","path":"src/settings.rs","phase":"privacy"}
```

[Privacy checks](runtime.md#privacy) also cover captured tool output, JSON reports and diagnostics. Pattern matching can miss unfamiliar secrets and flag harmless text. Keep sensitive directories outside the granted workspace whenever possible.

### When one bit is enough

“Does this build contain a file over budget?” An agent can answer that without seeing a single filename.

```sh
jialat ask examples/oversized.jlt --root ./build --allow repo.files
```

`ask` checks the script’s return type before it runs. A successful call returns only `true` or `false`. The command refuses writes and external programs, and errors carry no workspace text. Pin the [reviewed question](runtime.md#boolean-answers) when the agent should only be able to ask that specific question.

### Wait for a result without returning a log

An agent waiting for a build can check a fresh completion file. The build writes
the file only after it succeeds.

```sh
jialat wait build/ready --root . --min-bytes 1 --wait-ms 30000
```

The agent gets an exit status. Ready is 0, timeout is 2, and an error is 1.
This check only looks at file metadata. [Waiting for text](runtime.md#wait-for-a-build)
requires a separate permission in a script.

### Find the first failure in a long build

A failing compiler may print thousands of cleanup lines after the useful error.
[The build example](examples/build.jlt) waits for a job to publish its exit code,
then returns the code, up to three matching diagnostics with line numbers and
a continuation cursor when more matches exist. [Read more lines](runtime.md#read-new-log-lines)
without sending the entire log to the agent.

In [five synthetic jobs](bench/tasks/jobs), the summaries used **217 output
tokens**. Returning the exit code and the last 50 lines took **1,763** and
missed four of the five requested diagnostic lines. A shell filter tailored
to the fixture’s exact error prefix used **72**. JIALAT also checks for
sensitive data and recognizes several common diagnostic formats. The exit
code remains authoritative when no pattern matches.

### Can the agent use an MCP tool without seeing every result?

The [Issues example](examples/issues.jlt) asks for matching issues and
returns only the titles of open ones.

```jialat
permissions { issues.search }

task openTitles(query: string) needs issues: Issues {
  return [issue.title for issue in try issues.search(query) if issue.open]
}
```

The host approves a provider and maps `search` to one tool. JIALAT checks
the provider's schema, screens its structured response and filters locally.
The model sees two titles in the [local demo](runtime.md#call-an-mcp-tool).
The provider still sends its full result to JIALAT.

If a tool files an issue and the connection drops, retrying can create a
duplicate. A failure after dispatch stops the script, even in a `catch`
loop. The [diagnostic](runtime.md#call-an-mcp-tool) tells the host whether
a complete reply arrived or the outcome is unknown.

### What goes back to the model?

When a build fails, an agent needs file names, line numbers and error messages. In our [diagnostics example](bench/output/diagnose.jlt), 20 errors took **883 output tokens** as JSON objects. JIALAT returned all six fields of every error in **264 tokens** with `--compact`.

## Why build it this way?

- **Discover what works.** `jialat tools repo` lists the installed file operations. Search, regex, file reads and JSON processing run without a shell or ripgrep.
- **Keep intermediate data local.** A script can filter 100,000 test results, write a retry list and return two counts. When the agent needs every row, `--compact` groups repeated fields automatically.
- **Check permissions before execution.** `jialat inspect` shows the methods a script can call. The host selects the directories, programs and remote destinations.
- **Compile numeric work on demand.** Cranelift compiles eligible float64 loops over typed data. The task interpreter handles orchestration.

## What are the alternatives?

| Choose | When it fits |
| --- | --- |
| Shell, ripgrep and jq | The tools are installed and a short pipeline answers the question. |
| Python or TypeScript | The project already has a runtime, domain libraries or a reusable reporting helper. Both can emit the same grouped JSON as JIALAT. |
| An MCP server | A remote service owns the data or action and the agent needs a shared interface. |
| JIALAT | An agent needs to inspect files, compute a result and return compact evidence across workspaces with different tool installations. |

## Quick start

Run a saved script with `jialat file.jlt`. To build from source, use stable Rust on a 64-bit host.

```sh
cargo build --release --locked
./target/release/jialat eval 'repo.search("return", inFiles: "**/*.jlt").count()' --root examples
./target/release/jialat inspect examples/latency.jlt --require-permissions
./target/release/jialat examples/latency.jlt --root examples --allow repo.read --args '{"path":"latency.json","limitMs":100}'
```

The last command returns `55.0`, the total milliseconds over budget. On Windows use `target\release\jialat.exe`. See the [runtime guide](runtime.md) for PowerShell examples and platform limits. You can also [check the installed CLI locally](runtime.md#test-the-installed-cli-locally).

## Select failed tests for retry

This script writes a retry list for failed tests and returns a summary. The caller grants separate input and output directories.

```jialat
permissions { repo.read, out.writeJson }

type Test = { name: string, status: string, quarantined: bool, attempts: int }

let tests = repo.json<Test[]>("tests.json")
let names = [t.name for t in tests if t.status == "failed" and not t.quarantined and t.attempts < 3]
out.writeJson("rerun.json", names)
return { tests: tests.count(), rerun: names.count() }
```

## Benchmarks

### Output tokens

Two sets of 20 diagnostics, with every field checked after decoding. Counts use `o200k_base`.

| Output format | Repeated errors | Varied errors |
| --- | ---: | ---: |
| Minified JSON objects in all three languages | 883 | 883 |
| JSON with column names once | 680 | 675 |
| JIALAT `--compact` | **264** | **648** |
| Python or TypeScript with a custom grouping helper | **264** | **648** |

For repeated errors, the full task including source, command and grouped output cost **332 tokens in JIALAT**, 464 in Python and 509 in TypeScript. The custom helpers count toward source once. Reusing them removes that cost. [Run the output comparison](bench/output).

### Execution time and source tokens

Median milliseconds across 11 fresh launches after warm-up, including startup and I/O. JIALAT privacy checks are enabled. CPython 3.11.18 and Node 22.18.0. Source tokens use `o200k_base`. [Reproduce the benchmarks](bench/tasks/README.md).

| Workflow | JIALAT ms | Python ms | TypeScript ms | Source tokens (JIALAT / Py / TS) |
| --- | ---: | ---: | ---: | ---: |
| Audit this project's Rust source against 8 rules | **30.47** | 41.77 | 119.03 | **92** / 104 / 147 |
| Check 1,200 JS bundles and write a size report | **25.47** | 57.98 | 139.98 | **102** / 142 / 163 |
| Select retries from 2,000 test results | **15.69** | 37.37 | 117.17 | **88** / 106 / 132 |
| Select retries from 100,000 test results | **112.71** | 133.58 | 176.92 | **88** / 106 / 132 |
| Check 20 services against latency budgets | **42.98** | 103.81 | 160.99 | **137** / 139 / 167 |

| Token cost | JIALAT | Python | TypeScript |
| --- | ---: | ---: | ---: |
| Write the four distinct scripts once | 419 | 491 | 609 |
| Run all five cases with saved scripts, including commands and output | 135 | 100 | 95 |
| Total | **554** | 591 | 704 |

<details>
<summary>Short calls and numerical reductions</summary>

| Task | JIALAT ms | Python ms | TypeScript ms | Source tokens (JIALAT / Py / TS) |
| --- | ---: | ---: | ---: | ---: |
| Check for over 1 GiB available | **12.35** | 36.61 | 109.42 | **12** / 18 / 37 |
| Count files ≥ 4 KiB | **16.34** | 44.59 | 122.92 | **16** / 29 / 42 |
| Count literal matches in 512 files | **42.11** | 67.72 | 146.22 | **15** / 28 / 61 |
| Sum squares of 1M JSON numbers | **70.56** | 195.57 | 246.38 | **18** / 29 / 54 |
| Count values over 100 in the same file | **72.94** | 208.75 | 251.61 | **23** / 30 / 57 |

</details>

## Documentation

- [Toolkit in use](runtime.md#agent-toolkit) · [Runtime and CLI](runtime.md) · [Examples](examples) · [Implementation roadmap](ROADMAP.md)
- [Language proposal](language.md) · [Toolkit catalog](toolkit.md) · [Modules and MCP](modules.md)

JIALAT 0.2 is experimental. Run trusted scripts only. See the [production checklist](ROADMAP.md#production-checklist). [Native checks](https://github.com/HainanZhao/jialat/actions/workflows/check.yml) run on Linux, Windows and macOS.

## License

JIALAT is available under the [MIT License](LICENSE).
