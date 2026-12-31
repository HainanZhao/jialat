# JIALAT

**Just-In-Time Agent Language and Toolkit**

**Give an agent 100 MCP tools. Let it solve a task in one script.**

JIALAT is a statically typed scripting language for AI agents. An agent can look up the signatures it needs, compose calls across MCP providers, and send the script to JIALAT once. The runtime passes results between tools, runs the loops and filters, and returns just the answer to the model.

## One script across three MCP servers

“Who owns issue #12, and which builds for that component failed?”

An agent could fetch the issue, read its title, query the team directory, then pull the build history and sift through the results. With JIALAT, the agent submits [one script](examples/handoff.jlt). The issue lookup runs first. As soon as the component is known, the directory and CI lookups run together.

```jialat
permissions { release.issue, release.owner, release.builds }

task handoff(id: int) {
  let issue = release.issue(id)
  ensure issue.id == id
  let component = issue.title.words()[0]
  let info = parallel {
    team: release.owner(component),
    runs: release.builds(component)
  }
  ensure info.team.name != ""
  let failed = [run.id for run in info.runs if not run.passed]
  return { id, team: info.team.name, failed }
}
```

The demo tracker prefixes each title with its component. If the tracker returns the wrong issue, `ensure` stops the script before either downstream call. Otherwise JIALAT passes just `Parser` to the other two services and checks that the owner name is nonempty. The model gets one answer.

```json
{"failed":[82],"id":12,"team":"compiler"}
```

All three tool calls still happen. The issue details, build history and intermediate tool replies stay out of the conversation.

**Try it offline.** From a trusted checkout after building JIALAT, generate a binding for the included Python demo servers and run the script.

```sh
python3 -I -B tools/release_servers.py --binding > target/handoff.json
jialat examples/handoff.jlt --module modules/release.json --mcp target/handoff.json \
  --allow release.issue,release.owner,release.builds \
  --parallel-allow release.owner,release.builds --args '{"id":12}'
```

The demo binding declares the methods as reads. For your own providers, [classify their effects](runtime.md#effect-contracts) in the host binding. A missing or mutating classification on either concurrent call stops the whole script before the issue lookup. Add `--max-workers 1` to run the same three calls sequentially. The [integration tests](tests/cli/mcp.rs) check both modes and exercise selective discovery from a 100-method catalog.

When one tool returns a list, [`parallelMap`](runtime.md#map-a-list-of-independent-reads) can run a lookup for each item. For example, `ids.parallelMap(4, id => release.issue(id))` fetches up to four issues at a time and preserves their order.

**What if two lookups fail?** The [batch lookup script](examples/lookup.jlt) uses [`match attempt`](runtime.md#collect-confirmed-mcp-failures) to keep successful results and report only the count and failed IDs with their error codes. If a provider drops a reply, the runner stops and marks the call `unknown`. It never guesses that the issue was missing or retries the request.

- **Connect your tools.** The host selects the routes. [Import their schemas](runtime.md#import-an-mcp-contract) into one typed contract. Each call starts a fresh stdio process and checks its live schema.
- **Discover selectively.** `jialat tools --index --module modules/release.json` lists names. Request `release.builds` to see one signature and its record fields.
- **Check before calling.** `jialat inspect examples/handoff.jlt --module modules/release.json` reports the result type, permissions and concurrent operations offline. The runner checks every required grant before starting any provider.

Run `.jlt` files directly on Linux, macOS and Windows. The built-in JIT compiles eligible loops. For jobs that change state, the host can approve a plan and keep a receipt so another agent can recover the outcome after a disconnect.

> **0.2 is experimental.** Run trusted scripts only. Keep sensitive files outside granted folders. [Read-only OS isolation](runtime.md#isolate-a-read-only-task) is opt-in and platform dependent.

## The problems it solves

### 1. The agent lost the reply. Did the task run?

Your agent writes a list of failed tests for a worker to retry. The connection drops. The worker may already have picked up the file and removed it. A second agent sees an empty folder. If it runs the script again, the tests could run twice.

**The journal gives agents execution memory.** It keeps a record of the job independently of any chat history. The host gives the job a request ID and approves a plan that binds the script, arguments, grants and limits. JIALAT reserves that ID before execution and records the outcome before replying.

```sh
jialat receipt --request-id build-42 --journal ./journal
```

| Receipt | What the next agent should do |
| --- | --- |
| `paused` with `next: continue` | Use [`jialat workflow resume`](runtime.md#workflow-checkpoints) to start at the first untouched step. |
| `completed` with `next: resume` | Recover the saved answer with `jialat resume --request-id build-42 --journal ./journal`. No tool runs again. |
| `completed` with `next: done` | The task finished. The answer is unavailable. Check `answerState` for the reason. |
| `failed` or `unknown` | Check the worker or the affected system. An effect may already have happened. JIALAT blocks reuse of the request ID. |

**What does it remember?** Ordinary runs keep no recovery journal. With a journal, saved answers expire after eight hours by default. Use `--retain-seconds 0` to keep only the receipt and reservation. Expired answers are cleaned up on use or with `jialat prune --journal ./journal`. The request stays reserved even after the answer is gone.

For a job with several steps, the host can approve the whole sequence once and pause at a checkpoint. If step one queued the tests, a second agent can continue with step two to collect the results. JIALAT skips the completed write even if the worker has already removed the file. If the connection dropped during the write and completion is uncertain, JIALAT stops for reconciliation.

This is why JIALAT puts permissions, typed results and recovery in the same runtime. With shell scripts or Python, the host typically has to build those checks and keep the records itself. A faster loop helps a job finish sooner. **A verifiable outcome lets another agent safely take over.**

[Try the journaled workflow](runtime.md#approve-and-recover-a-task). Create a private directory with `jialat journal init DIR` on macOS, Linux or Windows. Windows journal support is experimental. The host must enforce this workflow and keep the journal private. A plan describes possible operations. It cannot guarantee exactly-once delivery to another system.

### 2. Your agent reads a file, and your password goes to the LLM

You ask an agent to look at a config file. It contains your database password, or the folder holds an SSH private key. Whatever the agent reads is sent to the model.

**JIALAT screens files before the agent sees them.** This is the result of reading a config file with a database password in it:

```json
{"category":"literalCredential","error":"sensitive data blocked","line":2,"path":"app.properties","phase":"privacy"}
```

**A password written in source code will reach the agent by default.** JIALAT skips password checks in recognized source files so agents can read code that handles passwords. Use `--strict-privacy` to scan source too. Configuration, shell scripts, logs, command output and provider replies still get the full scan.

Folders such as `.ssh` are off limits. JIALAT checks for private keys and known token formats in every file. Pattern matching can miss secrets, so keep sensitive files outside the folders you grant.

### 3. Your agent writes a 1,000-line shell script and asks you to approve it

You can't tell what it will really do, or what access it needs. So you approve it and hope.

**JIALAT derives permissions from the code.** An optional first line lets the author put a ceiling on what the script can do.

```jialat
permissions { repo.files }

return repo.files(minBytes: 10485760)
```

This script can list large files. It cannot read, change or delete them. `jialat explain` tells you so in plain words, using what the script can actually reach and not what its comments claim:

```text
If you allow it, this script can
  READ     file names and sizes in the workspace (repo.files)

It cannot change or create files, run your programs or tests or contact another system.
```

It also gives you the options that allow exactly this version of the script. If one character changes, the approval no longer applies.

**Which files could the agent change?** A [plan](runtime.md#review-destinations-and-pin-inputs) shows known destinations and flags paths that depend on live data. Approved runs check known destinations before the first tool call. Direct scripts can handle a conflict with `catch` when they reach the write. Add `--require-static-writes` to refuse unresolved destinations. With `--pin-reads`, a changed input invalidates approval and the runner uses the same screened bytes it verified.

### 4. Your agent fills its context with long scripts and longer logs

It writes long shell scripts, then reads thousands of lines of output to find one error. That uses up tokens and leaves less room for the real work.

**JIALAT does the filtering inside the script and returns only the answer.** In one test, a command printed 1,501 lines (18 KB) with a single error. A two-line script returned this:

```json
{"code":1,"errors":["error: missing semicolon at a.c:7"]}
```

The agent can also start small. `jialat tools --index` lists built-in method names in **117 tokens**. `jialat tools repo.read` adds **29** for its signature and return fields. The full built-in catalog costs **953**. These are [discovery output counts using o200k_base](bench/competition/README.md). [Connect Codex or Claude Code](integrations/README.md) to expose only the repository methods the host allows.

### Also built in

- **Static types.** A misspelled field or a missing value is caught before the script runs.
- **The same script on every platform.** File search, reads and JSON work on Linux, macOS and Windows without a shell, ripgrep or jq.

## Example

An agent needs to pick which failed tests to retry. This script reads the test results, writes a retry list and returns two counts.

```jialat
permissions { repo.read, out.writeJson }

type Test = { name: string, status: string, quarantined: bool, attempts: int }

let tests = repo.json<Test[]>("tests.json")
let names = [t.name for t in tests if t.status == "failed" and not t.quarantined and t.attempts < 3]
out.writeJson("rerun.json", names)
return { tests: tests.count(), rerun: names.count() }
```

Inspect it first, then run it with exactly the access it needs. Both folders must already exist.

```sh
jialat inspect retry.jlt
jialat retry.jlt --root ./results --write-root ./out --allow repo.read,out.writeJson
```

```json
{"rerun":1,"tests":2}
```

Mistakes stop the script before it touches anything:

| Mistake | Error |
| --- | --- |
| Misspelling `t.status` as `t.sttaus` | `unknown field Test.sttaus` |
| Reading a file when the header allows only `out.writeJson` | `undeclared permission 'repo.read'` |

The host grants access through resource flags such as `--root` and can restrict it to specific methods with `--allow`. To run only the exact source you reviewed, [pin its hash](runtime.md#permissions).

## Install

Until the first release, build JIALAT from source. The planned installers will provide both `jialat` and the shorter `jlt` and keep earlier versions for rollback.

### Build from source

You need stable Rust and a 64-bit machine. On Windows, the program is `target\release\jialat.exe`.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
```

## Quick start

Run these from a copy of this repository:

```sh
jialat eval 'repo.search("return", inFiles: "**/*.jlt").count()' --root examples
jialat examples/latency.jlt --root examples --allow repo.read --args '{"path":"latency.json","limitMs":100}'
```

The last command returns `55.0`, the total milliseconds over the limit. On Windows, see the [PowerShell examples](runtime.md#run-a-program).

| Command | What it does |
| --- | --- |
| `jialat FILE.jlt` | Run a script |
| `jialat explain FILE` | Say in plain words what a script can do, without running it |
| `jialat inspect FILE` | Check a script and list the permissions it needs, without running it |
| `jialat plan FILE --allow LIST …` | Bind review to a specific invocation and show its possible effects |
| `jialat workflow plan A.jlt B.jlt …` | Check an ordered sequence for host approval before any step runs |
| `jialat workflow resume A.jlt B.jlt …` | Continue an approved workflow from the last completed step |
| `jialat receipt ID --journal DIR` | Check a journaled outcome and call counts |
| `jialat journal init DIR` | Create a new private journal without changing any existing directory |
| `jialat resume ID --journal DIR` | Retrieve the saved answer without running the task |
| `jialat eval EXPR` | Run one expression |
| `jialat ask FILE` | Run a script that may only answer `true` or `false` |
| `jialat wait PATH` | Wait for a file to be ready, with no output |
| `jialat tools --index` | List the available methods by group |

## What agents can do with it

| Task | Example | Guide |
| --- | --- | --- |
| List large files without permission to read or delete them | [cleanup.jlt](examples/cleanup.jlt) | [Permissions](runtime.md#permissions) |
| Wait for a build, then return the first errors | [build.jlt](examples/build.jlt) | [Failure evidence](runtime.md#get-failure-evidence) |
| Run only the test files that changed | [changed.jlt](examples/changed.jlt) | [Changed files](runtime.md#test-changed-files) |
| Propose a Git edit without touching your branch, index or files | [propose.jlt](examples/propose.jlt) | [Git edits](runtime.md#propose-a-git-edit) |
| Test that proposal in a temporary copy | [verify.jlt](examples/verify.jlt) | [Verify a proposal](runtime.md#test-a-proposed-commit) |
| Promote an approved draft to a new local branch and undo it | `git.apply()` | [Guarded branches](runtime.md#promote-or-undo-a-proposal) |
| Read more of a build log without running the build again | `output.read(51, 20)` | [Retained output](runtime.md#read-saved-command-output) |
| Call an approved MCP tool and keep only the fields you need | [issues.jlt](examples/issues.jlt) | [MCP tools](runtime.md#call-an-mcp-tool) |
| Feed one MCP result into another tool | [related.jlt](examples/related.jlt) | [Provider bindings](runtime.md#call-an-mcp-tool) |
| Combine an issue tracker, team directory and CI | [handoff.jlt](examples/handoff.jlt) | [Parallel reads](runtime.md#parallel-reads) |
| Summarize GitHub Actions runs from a pipe | [recent-ci.jlt](tools/recent-ci.jlt) | [Typed input](runtime.md#piped-input) |

See all [examples](examples).

The branch and retained-output workflows are experimental. Agents can use [structured diagnostics](runtime.md#diagnostics-for-agents) to locate a type error and see a suggested repair before any tool runs.

## Safety

- **Partial results are not passed off as complete.** Counting an incomplete search fails, and so does reading command output that was cut off.
- **Uncertain MCP calls stop the script.** If a call fails after dispatch, the script stops, even inside a `catch`. Check the provider before retrying.
- **Privacy checks depend on the input.** Source files skip password checks by default. See the [privacy guide](runtime.md#privacy) for supported extensions and strict mode.
- **The host stays in control.** An agent with its own shell access can still act outside JIALAT, and programs you grant run with your OS permissions. The experimental [read-only sandbox](runtime.md#isolate-a-read-only-task) applies after validation and requires a supported OS backend. Keep untrusted workloads outside this release's scope.

## Benchmarks

These compare prepared scripts. They do not show how often an agent writes a correct script on the first try. That [comparison with Python](bench/agents/README.md) has not been run yet.

### Output tokens

Across [five 10,000-line build logs](bench/tasks/jobs/README.md), JIALAT returned the exit codes and first failures in **215 output tokens** with `o200k_base`. RTK log used 414 and a shell filter written for the exact error prefix used 72. JIALAT and the shell filter preserved the requested order in all 55 measured runs.

Tokens needed to return 20 compiler errors with every field intact, counted with `o200k_base`.

| Format | Repeated errors | Varied errors |
| --- | ---: | ---: |
| Plain JSON objects | 883 | 883 |
| JSON with column names once | 680 | 675 |
| JIALAT `--compact` | **264** | **648** |

JIALAT groups repeated values for you with `--compact`. Python and TypeScript can produce the same output, but you have to write the grouping code yourself. [Reproduce this](bench/output).

### Execution time

Median of 11 fresh launches, including startup and file access, with JIALAT 0.2.0, CPython 3.9.6 and Node 22.18.0. Source counts use `o200k_base`.

| Workflow | JIALAT ms | Python ms | TypeScript ms | Source tokens (JIALAT / Py / TS) |
| --- | ---: | ---: | ---: | ---: |
| Audit this project's Rust source against 8 rules | Refused | 100.87 | 161.04 | 92 / 104 / 147 |
| Check 1,200 JS bundles and write a size report | **59.45** | 125.76 | 188.69 | **102** / 142 / 163 |
| Select retries from 2,000 test results | **47.97** | 92.21 | 150.79 | **88** / 106 / 132 |
| Select retries from 100,000 test results | **214.91** | 280.07 | 235.08 | **88** / 106 / 132 |
| Check 20 services against latency budgets | **68.34** | 206.80 | 221.63 | **137** / 139 / 167 |

The checkout audit requires a complete count. JIALAT skipped two files containing protected test fixtures and masked two addresses, so it refused to return an exact total. The [visible audit](examples/audit.jlt) reports screened counts and flags exclusions. [Reproduce these timings](bench/tasks/README.md).

<details>
<summary>More measurements</summary>

| Task | JIALAT ms | Python ms | TypeScript ms | Source tokens (JIALAT / Py / TS) |
| --- | ---: | ---: | ---: | ---: |
| Check for over 1 GiB available | **12.86** | 34.25 | 104.73 | **12** / 18 / 37 |
| Count files ≥ 4 KiB | **17.39** | 42.37 | 117.33 | **16** / 29 / 42 |
| Count literal matches in 512 files | **41.99** | 65.22 | 140.14 | **15** / 28 / 61 |
| Sum squares of 1M JSON numbers | **70.68** | 189.55 | 233.97 | **18** / 29 / 54 |
| Count values over 100 in the same file | **72.04** | 203.68 | 236.62 | **23** / 30 / 57 |

The five attempts include four distinct scripts, commands, output and the audit refusal. The totals cover different completion rates.

| Token cost | JIALAT | Python | TypeScript |
| --- | ---: | ---: | ---: |
| Write the scripts once | 419 | 491 | 609 |
| Commands, output and diagnostics | 188 | 100 | 95 |
| Total tokens | 607 | 591 | 704 |
| Workflows completed | 4/5 | 5/5 | 5/5 |

With a [shared audit fixture](bench/tasks/README.md) containing 24 fully readable
Rust files, all three implementations completed 5/5 workflows. The totals were
**554** tokens for JIALAT, **591** for Python and **704** for TypeScript. The four
other workflows use the same fixtures as the checkout comparison.

</details>

## When to use something else

| Choose | When |
| --- | --- |
| Shell, ripgrep and jq | The tools are installed and a short pipeline answers the question. |
| Python or TypeScript | You need domain libraries, or the project already has a runtime and helpers. |
| An MCP server | A remote service owns the data or the action. |

## Documentation

- [Architecture decisions and trade-offs](docs/architecture.md)
- [Runtime guide](runtime.md): what works today
- [Language](language.md), [toolkit](toolkit.md) and [modules](modules.md): the design, including planned features
- [Roadmap](ROADMAP.md): the plan and the [production checklist](ROADMAP.md#production-checklist)
- [Agent instructions](AGENTS.md): goals and rules for contributors

[CI](https://github.com/HainanZhao/jialat/actions/workflows/check.yml) tests every change on Linux, Windows and macOS.

## License

[MIT](LICENSE)
