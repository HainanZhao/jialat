# JIALAT 0.2 runtime

This is the executable subset of the [language proposal](https://github.com/HainanZhao/jialat/blob/main/language.md). It runs trusted local programs. The checker and scoped filesystem access do not provide an OS sandbox for untrusted native code.

Every script in [examples](examples) runs on this version and has an exact permission header. The [Issues task](examples/issues.jlt) requires a [module contract](#call-an-mcp-tool). The separate [editing proposal](https://github.com/HainanZhao/jialat/tree/main/proposals) describes future operations.

## Run a program

A single executable contains the parser, checker, task interpreter, file search, JSON decoder and Cranelift JIT. There are no runtime package installs. In an extracted package, set `J=./jialat` and skip the first assignment below. In a source checkout, run `cargo build --release --locked` at the project root first.

```sh
J=./target/release/jialat
"$J" inspect examples/latency.jlt
"$J" examples/latency.jlt --root examples --args '{"path":"latency.json","limitMs":100}'
"$J" examples/compute.jlt --args '{"values":[2,3,4]}'
"$J" eval 'repo.search("return", inFiles: "**/*.jlt").count()' --root examples
```

The latency task returns 55.0. It reads [four measurements](examples/latency.json), decodes a typed array, then compiles and runs [excessDelay](examples/latency.jlt). Only two values exceed 100. Their excesses are 20 and 35. The standalone [sumSquares function](examples/compute.jlt) returns 29.0.

PowerShell can pass JSON and source over stdin to avoid escaping embedded quotation marks in native command arguments.

```powershell
$j = ".\target\release\jialat.exe"
& $j inspect examples/latency.jlt
'{"path":"latency.json","limitMs":100}' | & $j examples/latency.jlt --root examples --args -
'{"values":[2,3,4]}' | & $j examples/compute.jlt --args -
'repo.search("return", inFiles: "**/*.jlt").count()' | & $j eval - --root examples
```

## Command contract

- `schema FILE` emits JSON Schema 2020-12 documents for the input object and the CLI result. It includes defaults, required fields, variant tags, nested arrays, the source hash and required permissions. Handles stay outside the input schema. Pass the same rendering flag to `schema` and execution to describe previews, compact tables or exact JSON. Use `--require-permissions` and `--allow` for policy checks without execution.
- `inspect FILE` checks all declarations without opening a workspace or initializing Cranelift. It reports the entry point, inputs, inferred result and errors, named handles, method requirements and numeric functions called.
- `jialat file.jlt` executes a top-level script, a named task or a standalone function. Use `--args JSON` for named parameters. The explicit form `jialat run FILE` accepts the same options, any filename and `-` for stdin.
- `eval EXPR` evaluates one task expression with the conventional handles listed by `jialat tools`. Fallible calls propagate implicitly in eval, top-level scripts and tasks that omit `needs`. Helpers and tasks with explicit `needs` use `try` to propagate errors.
- `--root DIR` grants read-only workspace methods under that directory. Use `--allow repo.search` or a comma-separated list to limit operations across all handles. The source file itself is a separate CLI input. The runtime authorizes all reachable methods, including those in untaken branches, before executing any task statement.
- `--write-root DIR` binds a separate output directory. It permits new JSON files. Add `--allow-create` for text creation and copying. Use a trusted output directory on a filesystem supporting hard links. JIALAT syncs the complete file before linking it to the requested name. Existing names are never replaced. A competing writer or unsupported filesystem causes an error. A crash or cleanup failure can leave a hidden `.jialat-stage-*` file. Publication does not guarantee directory durability after power loss. Earlier effects persist if another statement fails.
- A single `-` can supply either the source or arguments via stdin. Input uses UTF-8. Source is limited to 256 KiB and stdin arguments to 16 MiB.
- Successful execution emits one JSON value on stdout. Errors return exit code 1 and JSON on stderr with `phase` and `error`. Read and search failures include available context.

### Diagnostics for agents

Parse and check errors include a stable `code` and a one-based `line` when known. Prefer these fields over parsing the human-readable message. An assignment of a nullable integer to an integer produces a diagnostic like this one.

```json
{"phase":"check","code":"TYPE_MISMATCH","line":2,"expected":"int","actual":"int?","error":"line 2: expected int, got int?","suggestion":"Check for null or use ?? with a fallback of the expected type."}
```

`UNKNOWN_BINDING` suggests a nearby in-scope name only if there is a single safe candidate. `SYNTAX_ERROR` covers invalid syntax. `TYPE_LIMIT` rejects an expanded type with more than 64 levels or 4,096 nodes, including types built across many short statements. Named record references count as a single node. Other checker errors use `CHECK_FAILED`. The diagnostic size limit and privacy rules take precedence. `ask` and `wait` keep their fixed error forms.

## Permissions

A file may start with a permission header. It is an upper bound on the operations reachable from the entry point, including helper calls, error paths and untaken branches. It grants no access by itself.

```jialat
permissions { repo.files, out.writeJson }

let large = repo.files(minBytes: 10485760)
return out.writeJson("large.json", large)
```

1. **Explain** the script to the person who approves it with `jialat explain report.jlt`. It lists what the script can read, change, run and contact, and the options that approve exactly these source bytes. It never quotes the script. It does not show which paths or values the script uses.
1. **Review** with `jialat inspect report.jlt --require-permissions --allow repo.files,out.writeJson`. This checks the policy without opening either directory. The result includes the required methods, declared permissions, unused permissions and a SHA-256 fingerprint of the exact source bytes. Read and approve those bytes before storing the fingerprint.
2. **Run** with `jialat report.jlt --require-permissions --reviewed "$APPROVED_HASH" --allow repo.files,out.writeJson --root ./build --write-root ./reports`. Both directories must already exist. The runner checks the source hash and executes from the same buffer. It rejects changes even if they leave the permission list intact.
3. **Keep the host in control.** Set the approved hash, executable, arguments, directories and policy outside the agent’s writable workspace. A hash covers source only. It does not pin input files, arguments, external executables or the runtime. Never automatically approve a new hash from a modified file.

Use the canonical names from [the toolkit](#agent-toolkit), even when a task renames a handle. For instance, `logs: ReadDir` uses `repo.read`. The shorthand `repo.json<T>` requires `repo.read`. In-memory text, JSON and arithmetic need no permissions. Use `permissions {}` and `--allow none` for computation alone.

- Without a header the checker infers requirements. With a header, undeclared calls always fail. `--require-permissions` also rejects missing headers and unused declarations.
- `--allow` limits all resource methods, including tools, Git, writes, scheduling and SSH. The older spelling `--allow files` means `--allow repo.files`. The list rejects wildcards, duplicate and unknown operations. Without this flag the resource grants determine the available methods, except that Git edits, `project.verify` and external module calls always require an explicit allowlist.
- A method name never supplies a resource. For example, `--allow out.create` still requires both `--write-root` and `--allow-create`. Search can reveal matching content, paths may be sensitive and external tools can act with the host’s privileges. Use a separate OS boundary for untrusted workloads.

## Approve and recover a task

Use this workflow when another agent may take over, or when losing a reply could cause a duplicate action. The host owns the runner, directories, grants and request ID. The agent must have no way to invoke a less restricted command or modify the journal.

For a local example, create fresh sibling directories for reports and the journal. Use `journal init` under a trusted local parent directory. It refuses an existing path and never changes another directory's permissions. The separate output directory requires hard links.

```sh
mkdir reports
jialat journal init journal
jialat plan examples/report.jlt --root examples --write-root reports --allow repo.files,out.writeJson --journal journal --request-id build-42
```

Review the source, arguments, host options and plan. It should list `repo.files` as `read` and `out.writeJson` as `change`. Set `PLAN_ID` to the approved `planId`. Use the same flags and working directory.

```sh
jialat examples/report.jlt --root examples --write-root reports --allow repo.files,out.writeJson --journal journal --request-id build-42 --approve-plan "$PLAN_ID"
jialat receipt --request-id build-42 --journal journal
jialat resume --request-id build-42 --journal journal
```

The first command creates `reports/large.json`. The second returns metadata and charged call counts. A count includes a call that failed and can be zero for a branch the script skipped. The last command retrieves the same screened JSON answer without executing any code from the task. Either lookup also accepts the plan ID in place of `--request-id NAME`.

| Field | How the host should use it |
| --- | --- |
| `status: completed`, `next: resume` | Read the answer. The runner checks its digest and screens it again. |
| `status: completed`, `next: done` | The script finished. Check `answerState` to learn why the answer is unavailable. |
| `status: failed`, `next: reconcile` | Check the phase, call counts and provider completion if present. Earlier effects can persist. |
| `status: unknown`, `next: reconcile` | The job may still be running, interrupted or awaiting confirmation. Check the affected system. A missing or unreadable receipt also gives no proof of completion. |

A script can finish successfully and produce an answer larger than the output budget. The CLI reports an output error and the receipt records `status: completed` with `answerState: outputLimit`. Its effects may already have been committed.

**What approval covers.** `plan` checks the same program, argument types, required grants and budgets as `run`. It reads host configuration and fingerprints the runtime, script, argument bytes, host options, directory paths, selected environment and configured programs. Unix directory identities participate in approval. The effects map covers reachable methods, including helper calls, branches, Git and cron changes, external programs and provider calls. Planning never executes a task statement or calls the provider. Operation-specific approvals such as `--approve-edit` still apply.

This is a static plan. By default, file contents and external state can change. Dynamic paths, loop counts and the behavior of external programs are outside that prediction. Protect the runner, executable paths, bindings, environment, directories and their parents against replacement. An ID checks for a mismatch. The host makes the authorization decision. A host that only wants to pin an invocation can omit the journal and supply `--approve-plan` on its own. Such invocations can be repeated. Ordinary direct execution remains available.

**Recovery boundary.** A journaled run requires explicit `--allow` and `--approve-plan`. The host can supply a stable, non-secret `--request-id` of 1 to 256 bytes. Its reservation also blocks a revised plan under the same key. Without it the plan ID is the only key. JIALAT publishes a reservation before execution and completion before stdout. It never automatically replays a failed step. This prevents duplicate starts in one intact journal. A script can still deliberately perform multiple operations within that run.

### Review destinations and pin inputs

The plan's `targets` map lists possible destinations by method. It follows literal strings, immutable parameters and defaults through helper calls. It includes untaken branches. A computed name, including a mutable local, sets `dynamic` to true even if other names are known. A list describes possible paths and does not predict how many times a method will execute.

Authorization checks known destination names and required grants. In a direct script, a live destination conflict occurs when the script reaches the write and can be handled with `catch`. Approved runs and workflows also check that known destinations are absent before executing. A preflight conflict reports `OUTPUT_EXISTS` and `beforeStep: true`. Two pending workflow steps cannot claim the same name after Unicode lowercasing, even on a case-sensitive filesystem. On resume, a conflict in a pending step leaves earlier receipts intact.

The host still chooses when to require a separate approval. Direct invocation permits computed names within the granted output directory. Use `plan` and `--approve-plan` to bind a review to an invocation, then add `--require-static-writes` on both commands to rule out destinations the checker cannot resolve.

For example, save this as `copy.jlt` and start with an empty `reports` directory.

```jialat
permissions { repo.read, out.copy }
return out.copy(repo.read("latency.json"), "reviewed.json")
```

```sh
jialat plan copy.jlt --root examples --write-root reports --allow-create --allow repo.read,out.copy --pin-reads --require-static-writes
```

The plan names `latency.json` and `reviewed.json`. After reviewing the source, options and destinations, set `PLAN_ID` to the approved ID and run the same invocation.

```sh
jialat copy.jlt --root examples --write-root reports --allow-create --allow repo.read,out.copy --pin-reads --require-static-writes --approve-plan "$PLAN_ID"
```

- `--pin-reads` authorizes the planner to read and screen every possible `repo.read` input, including typed `repo.json<T>` reads. It binds their contents to the plan without printing the contents. The runner takes a fresh snapshot, checks approval and serves reads from those verified bytes in memory. Per step, at most 32 distinct files, the tool call allowance and 16 MiB total apply. Dynamic names, redacted results and other repository methods are refused. This option is incompatible with `--isolated`, since snapshot collection precedes OS isolation. A pending step needs its approved inputs until it finishes.
- `--require-static-writes` rejects unresolved destinations and external programs or providers whose effects JIALAT cannot predict. The runtime checks each requested filename against the approved set. Filesystem-specific aliases, repeated writes within one step and competing writers can still cause a conflict. The runtime uses exclusive creation and earlier effects persist.
- Git previews include proposal paths, reference changes and commit preconditions where known. Applying a proposal generates a fresh branch name, so strict static mode refuses it. Cron previews validate the host-approved schedule. Git state and the live crontab are checked only during execution. Their separate grants and approvals still apply.

Plans are limited to 128 distinct target expressions per function and the normal 4,096-byte response limit. Split an oversized plan instead of relying on a partial list.

### Workflow checkpoints

Use `jialat workflow` when a job should survive a handoff. Each step is a saved JIALAT task with an exact permission header. The host supplies 2 to 16 files in order, a private journal, a request ID and an allow list. Planning checks **all** steps and their arguments before the first tool call. Review the files, step effects and host grants before approving the top-level `planId`.

This example waits for a marker in the sample data, pauses, then writes a report listing large logs. Start with fresh sibling directories.

```sh
jialat journal init journal
mkdir reports
jialat workflow plan examples/ready.jlt examples/report.jlt --journal journal --request-id collect-42 --root examples --write-root reports --allow repo.waitText,repo.files,out.writeJson --args '[{"path":"latency.json","marker":"120.0"},{}]'
```

Set `PLAN_ID` to the reviewed workflow ID. Add `--one` to stop after the next step. Omit it to continue through every remaining step.

```sh
jialat workflow run examples/ready.jlt examples/report.jlt --journal journal --request-id collect-42 --root examples --write-root reports --allow repo.waitText,repo.files,out.writeJson --args '[{"path":"latency.json","marker":"120.0"},{}]' --approve-plan "$PLAN_ID" --one
jialat receipt --request-id collect-42 --journal journal
```

The receipt now reports `paused`, one completed step and `nextStep` 2. Another process can finish the report with the same runner, workspace and approved options.

```sh
jialat workflow resume examples/ready.jlt examples/report.jlt --journal journal --request-id collect-42 --root examples --write-root reports --allow repo.waitText,repo.files,out.writeJson --args '[{"path":"latency.json","marker":"120.0"},{}]' --approve-plan "$PLAN_ID"
jialat resume --request-id collect-42 --journal journal
```

`workflow resume` runs untouched steps. Supply the same ordered arguments and file slots. It uses receipts for completed slots and rechecks the source and any pinned inputs for pending ones. A completed slot's source or inputs can be consumed before you resume. Plain `resume` retrieves the final saved answer without executing a task. The sample returns `[]` and creates `reports/large.json` once. Check a specific step's call counts with `jialat receipt STEP_PLAN_ID --journal journal`, using that step's ID from the plan.

- **Step contract.** Each intermediate task must return a boolean. Return `true` only after checking its effects, including tool exit codes and completeness. A false result or error stops the workflow. The last task can return any supported result. Only that result is eligible for answer storage. Progress survives expiry and `--retain-seconds 0`.
- **Inputs.** Omit `--args` for empty objects or supply one JSON object per step in an array. Each task checks its own object. Steps share host options. There is no implicit transfer of results or local variables. Use explicitly granted files for handoff and validate their contents in the consuming task.
- **Limits.** Tool calls, computation steps and child launches share one budget across the sequence and all resumptions. A pause reports the remaining counts. The deadline and peak memory limit apply to each runner invocation. The encoded task answer limit must allow at least four bytes for `true`.
- **Recovery.** Use `workflow run` once. After a disconnect check `receipt` first. Only a `paused` workflow can continue. If only the request reservation survived, lookup by request ID reports `unknown` and `reconcile` without a step count. A reserved step without confirmed completion also reports `unknown`. A failed or unknown step requires reconciliation, even if earlier steps succeeded. There is no automatic rollback or replay. A checkpoint confirms what happened then. It cannot prove that a file or external system is unchanged now.

### Journal cleanup

The host chooses the private directory. Ordinary runs create no journal. For journaled tasks set `--retain-seconds N` on both plan and run. The default and maximum are 28,800 seconds (eight hours). Zero keeps only the reservation and receipt, without the answer or its digest. The plan reports this policy as `retainSeconds`.

New answers live in separate files. Each holds a screened result of at most 4,096 encoded bytes plus metadata. The journal limits these files to 64 MiB in total. When full it preserves completion and returns the normal answer on stdout, with `answerState` set to `quota` in the receipt. Other states include `saved`, `disabled`, `withheld`, `storageError`, `expired`, `missing` and `invalid`. The receipt gives `answerExpiresAt` in Unix seconds for a saved answer. Losing a cached answer never permits another attempt.

Expiry prevents recovery immediately by the host clock. Saving a new answer sweeps expired answers. Metadata-only runs and intermediate workflow steps skip the cache and its lock. Looking up an expired answer removes it too. There is no background service. To clean an idle journal, run `jialat prune --journal journal`. It reports the number of files removed and remaining answer bytes. This command preserves reservations and receipts. Older experimental journals with inline answers have no expiry and remain readable. Keep those directories private and retire them after the retry window.

Keep the journal outside all granted roots and restrict access by account. Receipt and reservation metadata has no automatic deletion or quota. Budget disk space for it and preserve it for the entire retry window. Deleting or rolling back a journal loses replay protection. Records are unsigned. A process with the same account's access can alter them.

On macOS and Linux the host must own the directory and deny group and other access. Use a local filesystem with atomic rename without replacement and directory sync. On Windows the experimental journal uses a protected, owner-only access control list on the directory and each new file. It requires a local drive with access controls. It rejects ordinary inherited permissions, reparse points and multiply linked receipt files. The runner flushes the staged record and requests a write-through move without replacement. Power loss and storage failures can still require reconciliation. The separate command output store uses the same ownership checks.

**Rotation.** Use a trusted host mapping from a job to its journal directory. To rotate, assign only new jobs to the new directory. Route every retry, receipt lookup and continuation to its original directory and keep the corresponding runner binary available. Close the old journal to new jobs, reconcile every outstanding claim, and wait until all retries are impossible before retiring its metadata. Never reopen an old request against an empty directory.

**Disk-full drill.** On macOS, run `python3 -B bench/journal/check.py target/release/jialat`. The independent check uses `hdiutil` to create a disposable 96 MiB HFS+ image. It exercises the answer quota, fills the volume before reservation and again after a step starts, then checks replay refusal and remounts to verify the records. The second failure leaves a real output with an unknown receipt. Restore free space and reconcile that effect before deciding how to proceed. This drill covers a clean remount. It does not simulate sudden power loss.

## Isolate a read-only task

```sh
jialat examples/latency.jlt --isolated --root examples --allow repo.read --args '{"path":"latency.json","limitMs":100}'
```

`--isolated` accepts pure computation or repository methods with an explicit allow list. It excludes modules, journals and program grants. After validation and before task execution, macOS applies a deny-by-default sandbox profile. Linux on x86-64 and AArch64 requires Landlock filesystem ABI 3 and a seccomp filter on the execution thread. An unavailable backend fails execution. Planning alone does not exercise the kernel backend.

**Experimental Windows backend.** The host requires [Less Privileged AppContainer](https://learn.microsoft.com/en-us/windows/win32/secauthz/implementing-an-appcontainer) support and a local temporary directory with access controls. It creates a fresh profile, stages the runner and an empty probe file, and launches one worker in a kill-on-close job. The host verifies the package identity and absence of capabilities. Before receiving source or arguments, the worker must read its own image and receive access denied on the probe granted to ordinary application packages. The worker has no network capabilities, workspace handle or program grants. The host retains the workspace, validates each requested method and its argument types, and enforces the call and wait budgets independently. No workspace permissions are changed.

The Windows launcher creates a private, noninteractive [window station](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-createwindowstationw) and [desktop](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-createdesktopw) for the worker. Only the caller and the new package receive access. Creation must succeed even on service hosts. The caller's desktop permissions remain unchanged.

Windows builds restrict library searches to the system directory at startup.
The MSVC build [loads the host's desktop and profile libraries on demand](https://learn.microsoft.com/en-us/cpp/build/reference/linker-support-for-delay-loaded-dlls?view=msvc-170)
so the worker can start without using the desktop APIs. The worker starts
[detached from the console](https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags)
with explicit standard handles. A missing
worker handshake stops the invocation before the host sends task data.

The Windows host opens a temporary IPv4 loopback listener and sends only
its port to the worker. Before receiving task data the worker must observe
Winsock access denied, or fail during Winsock startup with [system error
10107](https://learn.microsoft.com/en-us/windows/win32/winsock/windows-sockets-error-codes-2)
and independently confirm access denied to the Winsock protocol catalog.
The second case also requires that the host can open that same registry key.
It verifies a restriction before socket creation and cannot test a live
connection. A generic connection error never qualifies. The host checks
that its listener saw no connection. No application data travels over the
socket. The host must still enforce [network policy](https://learn.microsoft.com/en-us/windows/apps/develop/communication/interprocess-communication#loopback).
The launcher makes no firewall or exemption changes.

Windows uses private pipes. The launcher supplies only `SystemRoot` and the system-resolved `LOCALAPPDATA` folder for profile initialization. The task envelope is limited to 40 MiB, a request to 16 MiB and a repository reply to 128 MiB including JSON framing overhead. Larger transfers fail. The memory monitor adds the host and worker peak working sets, so a large input may exceed the budget earlier than on a single-process host. The internal worker requires no script launch grant. Temporary profile and executable cleanup is best effort. Abrupt termination can leave these behind.

Defaults in this mode are 30 seconds, 256 MiB peak resident memory, one million steps, 10,000 calls, zero child processes and a 4,096-byte encoded answer. Use `--deadline-ms`, `--max-memory-mib`, `--max-steps`, `--max-calls` and `--max-output-bytes` to configure budgets. The answer limit works on ordinary runs too, from 1 through 4,096 bytes. Oversize answers fail without truncation. Diagnostics have their own limit. Memory monitoring can overshoot between checks.

Treat this mode as experimental defense in depth. The host processes source and opens grants before entering isolation. On macOS and Linux the kernel grants access to the directory as a whole. Language checks still enforce individual methods and privacy. Keep secrets outside that directory. Use a separate restricted account or container for hostile workloads.

## Privacy

The CLI applies its privacy policy automatically. A method grant cannot disable it.

- Direct access to protected paths fails. Directory walks skip protected names, including common environment files, credential directories, SSH identities and private key formats. This applies before ignore rules.
- **A password written in source code will reach the agent by default.** This includes strings and comments. Password labels, separate name and value pairs, and Basic authentication text pass through in source. Private key blocks, known token formats, credential URLs and detected personal data still trigger checks. Use `--strict-privacy` to apply the full scan to source and refuse files that would require email masking.
- The final extension determines whether a file is source, ignoring case. The list is `rs py pyi pyw ts tsx js jsx mjs cjs mts cts go java kt kts scala c h cc cpp cxx hh hpp hxx cs rb php swift m mm dart lua ex exs hs jlt`. Renaming a file changes its treatment. Shell scripts, configuration, logs, command output and provider replies get the full scan.
- `repo.read`, `repo.lines`, `repo.tail`, log pages and search screen a complete file before selecting data. In source, detected email addresses become `[redacted]`. A document, excerpt or log page includes the file-wide `redactions` count. Display columns and cursors refer to that view.
- The runtime tracks the origin of values. Lines, trimmed strings, split fields and selected rows retain their origin. You can join source lines with literal separators or format a source hit as `"{h.path}:{h.line}: {h.text}"`. There is no limit on the number of distinct strings that can retain their origin. Normal size and execution limits still apply.
- Each input is screened independently. Reading a source file never authorizes identical text from a log, command, configuration file or protected path. Mixing external text into a source string restores the normal output check. This prevents a join from exposing credentials assembled from individually harmless inputs. Checks for known token formats, private keys and sensitive structured fields still apply.
- Outside source, screening checks secret names paired with separate values in common JSON, JSON Lines, YAML, TOML, Terraform and XML layouts. It also checks CSV and text tables and `ENV` lines. Quoted CSV fields may contain separators. XML fields can appear in either order. Empty values, `null` and plain references such as `${DB_PASSWORD}` can stay readable.
- In files other than source, an address written as `Name <address>` becomes `[redacted]` and the rest stays readable. Any other address withholds the file.
- Redacted spans separate searchable segments. Neither matching the placeholder nor bridging a hidden value can reveal it. A preview reports nonzero `redactions` and `sensitiveSkipped`, plus `binarySkipped`. Any exclusion or redaction makes `.count()` fail, including nested and boolean uses. Return the search itself for a partial preview. Truncating displayed hits alone leaves the count exact.
- Search counts a protected file only when its path matches `inFiles`. An unrelated `.env` leaves a search for `*.py` complete. For protected directories, search can inspect entry names and types to determine whether a matching descendant exists. It skips links and version control metadata, reads no file contents or ignore rules inside, and withholds all names. A matching directory counts once, as does one that cannot be checked reliably.
- Search and excerpts buffer files up to 128 MiB. Oversized files fail the scan. Log pages retain their 16 MiB limit. Git edit plans check both versions under the file's policy. Git diff checks a full-context patch and file identities before releasing the short patch. The full patch must fit the 4 MiB Git capture limit. A patch involving any non-source path gets the full scan.
- Privacy failures use phase `privacy` and a category such as `privateKey`, `protectedPath`, `personalData`, `credential` or `literalCredential`. A safe relative path supplied as a literal can appear with a one-based line number if the match has a known location. Diagnostics omit matched text. `ask` and `wait` retain their fixed diagnostics. Privacy errors bypass `catch`. Earlier completed effects remain in place.
- The [privacy corpus](bench/privacy/README.md) covers synthetic markers, captured compiler output and public source. The clean-file target remains open.

These are conservative filters. Sixteen digits count as a card number only with an issuer prefix and a valid check digit. The filters can still flag harmless labels or numbers, and miss unusual encodings, fragments, unlabeled passwords or names. External programs can independently access data or use the network. Keep secrets outside the workspace, restrict tool grants and use an isolated account or container for untrusted workloads.

## Boolean answers

`jialat ask examples/oversized.jlt --root ./build --allow repo.files` returns whether a visible file is over the example’s size budget. The command requires an exact permission header and an explicit host allowlist. Only workspace reads and pure operations are available. The checker rejects other return types before opening the workspace. On failure stdout stays empty, the exit code is 1 and stderr contains a fixed error. A search with binary or sensitive exclusions fails instead of returning a potentially misleading negative. File enumeration still considers only visible files.

This limits the response size and type. Repeated yes-or-no questions can still reveal data. Pin the reviewed script with `--reviewed`, control the arguments and limit the number of calls. Avoid granting a general shell alongside a restricted question.

## Implemented language

External records can use keyword field names. For example, decode a tool result into `type Job = { task: string, type: string }` and read `job.task` or `job?.type`. Write `{ task: name }` with an explicit value. Variable names and field shorthand still exclude keywords.

The runner can update a string-keyed integer total with one map lookup when the read and write use the same key. It combines adjacent text predicates with short-circuit evaluation and specializes simple conditional sums, counts and line selection. These paths keep checked arithmetic and charge the iteration budget in source order. The streaming argument decoder checks fixed record keys once, each value before conversion and whole records whenever the schema allows a sensitive name and value to be split across fields.

| Context | Supported |
| --- | --- |
| Files | A top-level script or one task with helper functions, or a single standalone function. Line comments use `//`. One statement per line and a final return |
| Task body | Scalar argument defaults, `needs` with one handle per kind, `let`, typed reassignment, `if` and `else`, `while`, `for x in EXPR`, `break`, `continue`, `try` and early returns in blocks before a final return |
| Task values | Strings, checked signed 64-bit integers, float64, booleans with short-circuit `and` and `or`, named records with scalar defaults, tagged variants, nullable values, nested arrays, typed maps, checked indexing, comprehensions, array callbacks and field access |
| Toolkit | Workspace discovery, search, excerpts, JSON, text, new files, Git inspection and draft commits, process results, local and remote telemetry and cron |
| Numeric body | Float64 scalars and arrays, numeric locals, arithmetic, comparisons, assignments, `if` and `else`, non-nested `for x in array`, final float64 return |

Local declarations cannot shadow visible names. Parameters and loop variables are read-only. Use `--max-steps N` to set a positive execution budget (default 1,000,000). Each interpreted loop iteration, comprehension element, array callback and interpreted helper call costs one step. Native loops and fused reductions charge their input length on the executed branch. A named native helper costs at least one step. This limits iteration counts. It does not bound elapsed time, memory or work inside toolkit calls. Integer division truncates toward zero. Task arithmetic requires matching operand types. Use `100.0` to compare with a float. Integer overflow, out-of-bounds indices and nonfinite floating-point intermediates or results in either execution engine fail execution.

A typed file read such as `try repo.json<float64[]>("data.json")` expands to a read and a typed decode. It requires the `read` grant. Use `try json.decode<Row[]>(text)` with text in memory. Record decoding rejects unknown or missing required fields and applies defaults. JSON objects must have unique keys, including nested objects and equivalent Unicode escape spellings. Duplicate task inputs fail before authorization. Malformed JSON test summaries cannot establish a passing test run. Use `.count()` on arrays and search results. Search results also support visiting every match or returning a bounded preview.

The checker assigns each local a numbered slot. Even an interpreted `for` loop reuses its binding and keeps its original input alive when the body reassigns the source. For simple loops over integers, booleans and decoded flat records, the interpreter also resolves scalar fields before iteration. The fast path supports scalar locals, assignments, integer arithmetic, comparisons and short-circuit branches. An early exit or unsupported expression selects the general evaluator before the first iteration. With at least 131,072 iterations available in the step budget and input, Cranelift can compile these slots for contiguous integer and boolean arrays or fields. Up to 32 input columns and 256 slots are supported per native loop. Smaller loops and unsupported layouts continue on the checked slot path. The [loop comparison](bench/loops/README.md) measures execution separately from decoding.

The slot interpreter borrows strings from the input array, record fields and captured variables. Tests with `contains`, `startsWith`, `endsWith`, `==` and `!=` compose with short-circuit conditions, multiple counters and `else` branches. A branch can append items to an initially empty list and update integer totals by string key, as in `totals[x.team] = (totals.get(x.team) ?? 0) + x.value`. Retained lines store their original positions until materialization. A later write preserves earlier copies of the list. These operations preserve input order, overflow diagnostics and iteration limits.

For a loop whose only action is `if condition { total += delta }`, the
interpreter can count matches on a boolean column or text predicate and
apply a fixed integer increment once. It first checks that the budget covers
every row and the total would fit even if every row matched. Otherwise it
keeps the original step-by-step checks. Two literal `contains` tests on
the same string can share one read while preserving short-circuit order.

Eligible `filter` and `map` expressions use the same checked operations. An immediate `count()` avoids constructing the output list. Projections still run, so a division by zero on an earlier row takes precedence over later budget exhaustion.

The slot interpreter counts Unicode scalar values with `length()`. It can borrow one field from `line.split(" ")[i]` when the index is a literal or variable. This preserves empty fields, the one-million-field limit and bounds checks without constructing an array of strings. A `while` loop with scalar assignments can read packed integer arrays by index. It evaluates the condition before charging a step for each body execution. Early exits, array mutations and tool calls use the ordinary evaluator.

Cranelift compiles numeric functions on first use. The checker also recognizes float64 comprehensions and their `.map()` or `.filter()` equivalents immediately consumed by `.sum()` or `.count()`. A projection using a float variable, constant, negation, addition, subtraction or multiplication can feed a sum. A count can project the loop variable. Either can use a simple comparison of float variables or constants as a filter. These cases compile to a single loop. Unsupported comprehensions materialize before reduction, preserving errors and effects. When the remaining budget is too low for a fused loop, the interpreter processes the same input in order so an earlier arithmetic error still surfaces. The JIT cache lasts one invocation. Changing captured scalars are passed with each call.

## Import helpers

Place `import "stats.jlt"` on its own line after the optional permission header and before the task. Supply `--imports DIR` to inspection, planning and execution. Every path is relative to the same trusted library directory. Libraries contain types, functions and further imports. All declarations share a namespace. Duplicate paths load once. Cycles and conflicting definitions fail. The checker and approval fingerprint cover the expanded source. Limits are 64 libraries, 16 levels and 256 KiB combined.

## Piped input

From a checkout with GitHub CLI access, run

```sh
gh run list --branch main --limit 10 --json databaseId,workflowName,status,conclusion | jialat tools/recent-ci.jlt --allow stdin.text
```

`stdin.json<T>()` decodes the whole input with the `stdin.text` grant. `stdin.text()` returns the text. `stdin.jsonl<T>()` decodes one value per line into a typed array. `stdin.csv()` returns rows of strings including the header. These last two operations use `stdin.jsonl` and `stdin.csv` respectively. JIALAT screens one UTF-8 snapshot of up to 16 MiB and reuses it on each call. JSON Lines allows 100,000 rows and CSV allows one million fields. A plan binds the input bytes, so pipe the same data to the approved run. Use a saved script or eval with separate arguments. For workflows use files or step arguments.

## HTTP reads

The host supplies a JSON file mapping route names to fixed URLs. For example, with `{"catalog":"https://example.org/catalog.json"}` in `routes.json`, run `jialat report.jlt --web routes.json --allow web.read`. The host chooses the URL, including its query. Keep credentials out of this file.

```jialat
type Product = { name: string, stock: int }
let products = web.json<Product[]>("catalog")
return [p.name for p in products if p.stock == 0]
```

`web.read(name)` returns UTF-8 text. `web.json<T>(name)` uses the same grant and validates the decoded value. Use `web.fetchAll<Product>(["first","second"], workers: 2)` with the separate `web.fetchAll` grant to fetch one JSON value per route concurrently. The host validates all route names and charges the call budget before starting the batch. Batches accept up to 16 routes and 1–8 workers, with four by default. Results follow input order. A failed batch returns an error and earlier requests may have completed.

The experimental client sends GET requests to HTTPS or loopback HTTP URLs, disables redirects and proxies, and accepts status 200 only. Each response is limited to 1 MiB with a default 30-second timeout per request. Use `--timeout-ms` and `--deadline-ms` for tighter limits. Use trusted routes. The isolated read-only profile excludes HTTP and standard input.

## Effect contracts

`inspect` lists reachable operations under `effectContracts`, including calls through helpers. Offline inspection treats MCP methods as `unknown`. A host-bound `plan` resolves their classifications from the optional top-level `effects` object in the execution binding. The plan still reports MCP contact under `effects`. Changing the binding invalidates approval.

| Binding value | Host assessment | Eligible for concurrent MCP use |
| --- | --- | --- |
| `unknown` or omitted | No assurance about side effects | No |
| `change` | May mutate state | No |
| `read` | Reads state, no repeatability promise | Yes |
| `repeatableRead` | Repeating a read is safe, though data can change | Yes |

For example, add `"effects":{"get":"read","search":"read"}` alongside `providers` or `tools`. Use local route names. An unbound name or invalid classification fails authorization. The host reviews these properties independently of schema discovery. JIALAT checks the declaration and grants before any call, but cannot prove a provider obeys its declaration. No classification grants access, retries or replay after a lost reply.

Built-in reads are classified as `repeatableRead`, writes as `change`, and process execution and external contacts as `unknown`. Built-in concurrency is restricted separately to the supported operations below.

## Parallel reads

Use `parallel` for independent calls. Each field has its own checked result type. The script resumes with one record when every field succeeds. Try the [triage example](examples/triage.jlt) with `jialat examples/triage.jlt --root examples --allow repo.read`.

```jialat
let docs = parallel {
  guide: repo.read("README.md"),
  plan: repo.read("ROADMAP.md")
}
return { guideLines: docs.guide.text.lines().count(), planLines: docs.plan.text.lines().count() }
```

- Use 1 to 16 named calls to `repo.read`, `repo.json<T>`, `web.read`, `web.json<T>` or a host-approved module method. Pass literals, locals or their fields. Compute other arguments before the block. For tasks with explicit handles use `try parallel { ... }`. Scripts use implicit propagation.
- The direct runner joins up to four worker threads by default. `--max-workers N` sets the block limit from 1 to 8 and also caps `web.fetchAll`. The isolated runner currently rejects parallel blocks at authorization. Execution shares the process deadline, peak memory and call budgets. The runtime checks the whole block's call and child-process allowance before starting any worker.
- For MCP, declare each independent concurrent method as `read` or `repeatableRead` in the host binding and include it in both `--allow` and `--parallel-allow`. This applies even with one worker. Older bindings still work for serial statements. `inspect` and `plan` list concurrent operations in `parallel`.
- On failure the runner cancels queued work, blocks further dispatch after discovery and joins outstanding calls. In-flight reads may run until their timeout or the shared deadline. A failed block stops execution without returning partial values or automatically retrying. The diagnostic's `parallel` array and a journal receipt's `lastParallel` describe the most recent group in source order. For `web.fetchAll`, positions follow the input routes.
- `completed` means the call returned successfully. `failed` indicates a local failure, `cancelled` means the request did not start or dispatch, `unknown` indicates an unconfirmed request and `discarded` means a response arrived but failed validation or completion checks. A watchdog interruption can also report `pending`, `running` or `replied`. Reconcile uncertain effects with the provider. An abrupt process exit can leave just the original journal reservation.

### Map a list of independent reads

When the number of calls depends on a previous result, use `parallelMap`. For example, an issue tracker can supply IDs to a second provider for lookup.

```jialat
let open = issues.search("Parser").filter(i => i.open)
let details = open.parallelMap(2, i => issues.get(i.id))
return details.map(i => i.title)
```

Run this with the [Issues contract](modules/issues.json), its `--related-binding` demo binding, `--allow issues.search,issues.get` and `--parallel-allow issues.get`. The search finishes first. The two lookups run concurrently and results follow the input order. The first argument requests 1–8 workers, capped by the host's `--max-workers` setting (default four). Use one direct read per callback, with the same supported methods as a parallel block. Helpers and tasks with explicit handles use `i => try issues.get(i.id)`.

The checker validates the callback even for empty arrays. Each item consumes a step and a tool call. Each MCP item also consumes a process launch. The runner prepares the entire group before starting any worker. Empty arrays return an empty array. More than 64 items fail before dispatch. Use `skip` and `take` to page larger lists explicitly. The receipt's `lastParallel` positions correspond to the input items.

### Collect confirmed MCP failures

Ordinary `parallelMap` stops on an error. To keep independent successes, use `match attempt` directly in the callback. Both arms must appear exactly once and produce the same type. The checker verifies them before dispatch, even for an empty batch.

```jialat
type Lookup = Found(id: int, title: string) | Failed(id: int, code: ErrorCode)
let ids = [12, 999, 27]
return ids.parallelMap(4, id => match attempt issues.get(id) {
  Ok(issue) => Found(id, issue.title)
  Err(error) => Failed(id, error.code)
})
```

The two arms consume the call outcome immediately. Use an ordinary named variant such as `Lookup` to store, pass or return the results. After the workers join, the selected arms run in input order with access to the original item. The same host read classification, grants and budgets apply. Only a direct MCP read supports this syntax.

- `Ok` receives a validated result of the method's declared type.
- `Err` receives an `Error` with code `ModuleError` and fixed message `MCP tool failed`. This requires a matching complete reply with `isError: true`, nonempty text content, privacy screening, EOF and a clean process exit. JIALAT withholds the provider's message. The error alone does not establish why the lookup failed.
- A dropped reply, malformed data, privacy refusal, failed verification or exhausted budget stops execution. A terminal worker error prevents all handlers for that group from running. No calls are retried. In `lastParallel`, a collected rejection is `toolError`. A missing reply after dispatch remains `unknown`. Only the most recent group's states are retained.

The [paged example](examples/lookup.jlt) keeps the ordered variants locally, counts successes and returns failed IDs with their codes. With the included demo provider, run it from the repository root.

```sh
python3 -I -B tools/issues_server.py --related-binding > target/issues-binding.json
jialat examples/lookup.jlt --module modules/issues.json --mcp target/issues-binding.json \
  --allow issues.get --parallel-allow issues.get --args '{"ids":[12,999,27]}'
```

## Functions and errors

Use `ensure issue.id == id` before acting on a lookup or `ensure status.healthy` after a change. The checker requires a `bool` even in an untaken branch. Both `inspect` and `plan` list distinct possible source lines under `ensureLines`, including checks in called helpers.

Each time execution reaches `ensure`, the condition runs once under ordinary permissions and budgets. A true result adds nothing to the answer. False stops execution with `ENSURE_FAILED` and a line number. A caller's `catch` cannot suppress it. An error evaluating the condition keeps its original error semantics. Earlier writes remain in place.

When journaling, the receipt records `checks.passed` as a count of true evaluations and `checks.failedLine` on false. Skipped checks and expressions that raised errors do not count. If no condition produced a boolean, the receipt omits `checks`. Neither the failure diagnostic nor this summary includes the condition or its operand values. Reconcile earlier effects before considering another run.

Named tasks can use conventional handles directly. For example, `task size(path: string) { return repo.read(path).text.length() }` requires `repo.read` and propagates `IOError`. Run `inspect` to see the inferred handles, operations, result type and errors. A `permissions` header can constrain these operations, and hosts can require it with `--require-permissions`. Use `needs` to choose custom names or restrict the available handles. Inside that form, only the declared handles are available.

Helpers can declare a return type or infer it from a final return and matching early returns. Use positional arguments followed by named arguments. Arguments run in source order, even when labels reorder parameters. Recursive calls are rejected. The call depth limit is 32. Numeric functions with a supported float64 body use the JIT. Other functions run in the interpreter. Inspect lists both groups under `kernels` and `interpreted`. An interpreted function can still compile an individual loop at runtime based on its input length and storage.

For reachable explicit `for` and `while` statements, `inspect` adds a `loops` list with the function, source line and execution mode. This describes the plan before inputs are available.

| Mode | Execution |
| --- | --- |
| `jit` | Part of a compiled numeric function. |
| `adaptive` | Eligible for Cranelift when the input layout, size and remaining budget permit it. |
| `specialized` | The slot interpreter handles eligible `while` loops, text, map updates or appends when the data layout permits it. Simple selections can copy matching columns directly. |
| `interpreted` | Runs without JIT compilation. |

```jialat
function load(input: ReadDir): string throws IOError {
  let file = try input.read("notes.txt")
  return file.text
}
function preview(input: ReadDir): string {
  return load(input) catch error => "Unavailable {error.code}"
}
return preview(repo)
```

A helper can borrow a declared handle. The checker follows the handle back to the caller and authorizes all reachable methods before execution. A caught read error still requires permission to read. Use `throw DecodeError("reason")` inside a guard. The recoverable categories are `IOError`, `DecodeError` and `EncodeError`. A `catch` expression can read the error code and message. Arithmetic and indexing traps still terminate the invocation.

An uncaught explicit `throw` adds `"deliberate": true` to the execution diagnostic once the message evaluates successfully. A trap while evaluating the message carries no such flag. Privacy refusals and restricted answer modes still withhold these details.

[The input example](examples/input.jlt) defines tagged cases. Construct them with `Found("Ada")` or `Missing(7)`. Each `match` must cover every tag exactly once. JSON represents a variant with a `kind` field and the payload fields. Double braces produce literal braces in strings. A single pair interpolates a scalar expression.

Named string choices have a closed set of values. The checker validates constant arguments, assignments, defaults, comparisons and returns. Decoded JSON is checked at the input boundary. Arbitrary strings cannot be used as choices. JSON Schema lists the allowed values in `enum`.

```jialat
type Mode = "fast" | "exact"

function limit(mode: Mode): int {
  return match mode {
    "fast" => 20
    "exact" => 100
  }
}
```

Each case must appear exactly once. A choice is a plain JSON string. For example, `Tests.status` has type `Outcome`, which accepts `"passed"`, `"failed"`, `"skipped"`, `"timeout"` and `"unknown"`. Comparing it with `"pased"` fails inspection before a tool can run. Other closed fields are `Manifest.adapter` (`ProjectAdapter`), `Error.code` (`ErrorCode`), `Temperature.source` (`TemperatureSource`) and the index and worktree codes in `Change` (`GitStatus`).

`User?` accepts a user or `null`. Use `users.get(i)?.name ?? "unknown"` for a lazy fallback. `get` returns null outside the array while `users[i]` traps. A check such as `if name != null` narrows a parameter or local inside the branch. It also narrows the code after a guard that returns early on null. Short-circuit conditions, loop guards and comprehension filters carry the same guarantee to the code they guard.

```jialat
function next(xs: int[]): int {
  let v = xs.get(0)
  if v == null { return 0 }
  return v + 1
}
```

Assignments must respect the original type and invalidate prior narrowing. After a branch, only facts shared by every continuing path survive. A loop that can reassign a local must establish its non-null value on each iteration.

### Typed maps

Use `Map<string, V>` or `Map<int, V>` for keyed lookups. A nonempty literal such as `{"api": 2, "cli": 1}` infers its types. Empty maps require a type annotation. Keyed assignment inserts or replaces a value on a local map. Assigning the map to another binding preserves value semantics. Parameters stay read-only.

```jialat
task count(teams: string[]) {
  let totals: Map<string, int> = {}
  for team in teams {
    totals[team] = (totals.get(team) ?? 0) + 1
  }
  return totals
}
```

`get(key)` returns a nullable value. `count()` counts distinct keys. `keys()` returns sorted keys, using numeric order for integers. `values()` returns the values in the same order. JSON objects encode integer keys as canonical signed decimal strings. Decoding rejects duplicates, out-of-range keys and noncanonical spellings such as `"01"`.

Try `jialat examples/triage.jlt --root examples`. The [triage example](examples/triage.jlt) joins failed checks to owning teams. It rejects duplicate owner IDs and preserves failures with no known owner as `team: null`.

### Return types and type names

A task or helper without a declared return type infers one from all its return paths. If one path returns `null`, the result is nullable. Records with the same fields combine field by field. A string constant such as `"skipped"` can stand for a member of a closed set, and a misspelling fails the check. Paths with other differences are errors.

A script can declare its own type with the name of a toolkit record, such as `Hit` or `Failure`. The two types stay separate, and messages show the script's type as `MyHit`. `Json` and `Map` stay reserved.

## Array operations

Append to a local array with `rows.push(value)`. It is a statement and returns nothing. The value must match the array's type, and an empty array needs an annotation such as `let rows: string[] = []`. Arrays are values, so an earlier copy never changes, and a loop over an array does not see items pushed inside it. Parameters stay read-only.

A loop such as `for x in xs { if x > 0 { kept.push(x) } }` can filter directly into a typed buffer. This applies to simple comparisons against constants and boolean tests on packed arrays or flat records. The condition is evaluated once per input and selected items keep their original order. Other bodies use the general evaluator, including expressions that can fail or call a tool. Every append still requires a writable local array of the checked element type.

A callback takes one item. The checker infers its type from the array and checks its body and required permissions even when the input is empty. Callbacks run in source order. Use a comprehension to filter and project in one pass.

| Expression | Result |
| --- | --- |
| `rows.filter(r => r.ms > limit)` | Rows whose predicate returns true. A null check can narrow the item type. |
| `rows.map(r => { service: r.service, seconds: r.ms / 1000 })` | One result per row, with inferred field names and types. Bare field names such as `{ service }` use the binding of that name. Quoted keys create a map. |
| `rows.sortBy(r => r.ms, descending: true)` | Stable order by a number, string or named string choice. Keys run once per item. Equal keys keep their input order in either direction. Omit `descending` to sort ascending. |
| `rows.take(3)` | Up to three items from the start. Zero gives an empty array. A negative count fails at execution. |
| `rows.skip(3).take(2)` | Skip the first three items, then return up to two. Skipping past the end yields an empty array. Negative counts fail at execution. A search must be complete before slicing. |
| `values.sum()` | Checked left-to-right sum of an `int[]` or `float64[]`. Empty input gives `0` or `0.0` respectively. |
| `values.min()`, `values.max()` | Smallest or largest number of the same type, or `null` for empty input. |

Try `jialat examples/rank.jlt --root examples`. The [ranking example](examples/rank.jlt) groups request times by service and returns the three highest totals. Sorted map keys give alphabetical order when totals tie.

## Saved scripts

A script can start with record declarations and use top-level statements. End with `return`. A return value such as `return { hits, over }` infers the field names and types. `inspect` shows the result type and which conventional handles the script uses. Each requires an explicit CLI grant. Use a named task for typed inputs or custom handle names.

The [CI example](https://github.com/HainanZhao/jialat/blob/main/bench/tasks/workflows/triage.jlt) reads a typed array, filters out quarantined or exhausted tests and creates a JSON file. Typed input arrays of integers, booleans and floats use contiguous buffers. Flat record arrays in task arguments and typed file reads can decode directly into one column per field. Argument decoding checks the schema keys and each scalar for privacy. Unsupported shapes and invalid inputs use the general decoder for the original diagnostic. Only the fields a loop reads need to enter its slots. Nested and nullable record layouts keep the general representation. Simple comparisons can filter rows before constructing projected values. Unsupported predicates use the normal evaluator.

## Agent toolkit

Use `jialat tools --index --allow repo.read,repo.files` to see only the given methods and pure text and JSON operations. The same index backs `jialat_discover` on the read-only MCP server. Pass `--allow none` for pure operations. The index describes a policy and grants no access.

Start with `jialat tools --index` for names, `jialat tools repo.search` for a signature or `jialat tools Hit` for fields. Use `jialat tools --index --module modules/issues.json` to list a module's methods. Use `jialat tools` for all built-in signatures. Pass names as in `--allow`, such as `jialat tools git,repo.lines`, or a handle type such as `ReadDir`. Scripts, eval and tasks without `needs` use the aliases in the first column. With names, the `types` entry lists the fields of every record those signatures use. Pass optional arguments by position or by label, in signature order. Once one argument has a label, every later one needs it. No access is granted by discovery.

| Alias | Type | Available operations | Host flags |
| --- | --- | --- | --- |
| `repo` | ReadDir | exists, waitFile, waitText, log, failures, stat, list, files, projects, instructions, read, lines, tail, search, json | `--root DIR`, optionally `--allow` |
| `stdin` | Stdin | text, json, jsonl, csv | Piped UTF-8 input |
| `web` | Web | read, json, fetchAll | `--web FILE --allow LIST` |
| `out` | WriteDir | writeJson, create, copy | `--write-root DIR`, plus `--allow-create` for create and copy |
| `git` | Git | branch, status, changed, diff, log, [plan, propose, withdraw](#propose-a-git-edit) | `--git-client ABSOLUTE_PATH --git-root DIR` |
| `project` | Project | [verify](#test-a-proposed-commit) | `--allow project.verify --test-proposal RECEIPT --git-client ABSOLUTE_PATH --git-root DIR --test-program ABSOLUTE_PATH` |
| `project` | Project | test | `--test-program ABSOLUTE_PATH --project-root DIR`, optionally `--test-files GLOB` |
| `tool` | Tool | run | `--tool ABSOLUTE_PATH` |
| `os` | OS | info, disk, memory, uptime, cpuTemperature | `--os` |
| `remote` | SSH | info, disk, memory, uptime, cpuTemperature | `--ssh-client ABSOLUTE_PATH --ssh-host ALIAS` |
| `cron` | Cron | plan, install | See [scheduling grants](#system-toolkit) |
| `text` | Built-in | lines, words, matchLines, split, join, trim, length, replace, contains, startsWith, endsWith | None |
| `json` | Built-in | decode, encode, at, stringify | None |

Each `text` function is also a method on its first argument, so `line.split(",")` equals `text.split(line, ",")` and `names.join(", ")` equals `text.join(names, ", ")`. Methods chain, as in `line.trim().split(",")`. Method arguments are positional. The receiver must have the exact type, so call them on a nullable value only after a null check. `contains`, `split` and `replace` match literal text, never patterns.

Use `line.words()` to read whitespace-separated columns. It splits on runs of Unicode whitespace, including tabs and line breaks, and skips empty fields. Punctuation stays attached. For example, `"  task\t 42 ms ".words()` returns `["task","42","ms"]`. The result is limited to one million fields.

`log.matchLines("ERROR [45][0-9][0-9]")` returns a `string[]` with each matching line once, in input order, without line endings. It compiles one Rust regex per call. As with regex search, the pattern must consume at least one character. Double literal braces in strings, as in `"[0-9]{{3}}"`. The result is limited to one million lines. File screening runs before filtering. Use `.count()` or `.take(n)` to select evidence for the agent. The [CLI workload comparison](bench/blood/README.md) also shows how to export complete results under a separate write grant.

### Discover and read

```sh
J=./target/release/jialat
"$J" tools repo.search
"$J" examples/workspace.jlt --root .
"$J" eval 'repo.lines("src/main.rs", 1, 8)' --root .
"$J" eval 'repo.search("TODO|FIXME", inFiles: "src/**/*.rs", regex: true)' --root . --compact
"$J" eval 'json.at(repo.json("modules/issues.json"), ["name"])' --root .
```

- `for hit in repo.search(text)` visits every match, as do `map`, `filter`, `sortBy`, `take`, `get` and an index. Each `Hit` has `path`, `line`, `column` and the whole line as `text`. Visiting fails if any file was skipped or a value was hidden, and above 100,000 matches or 16 MiB. The error names up to three skipped files. Returning the search itself gives a preview of 20 matches with the skipped counts.
- A preview can share a record with other results, as in `return { files: repo.files().count(), scan: repo.search("TODO") }`. Invalid UTF-8 increments `invalidUtf8Skipped` and makes the search incomplete. Direct reads still fail.
- Use `repo.search("TODO").summary` to get a typed `SearchSummary` with `visibleMatches`, `complete`, `sensitiveSkipped`, `binarySkipped`, `invalidUtf8Skipped` and `redactions`. It never includes snippets or paths. The count covers every match in the screened text, including matches beyond the preview. Check `complete` before treating it as an exact count for the search scope. Use `.count()` when any exclusion should fail the task.
- For `let scan = repo.search("TODO")`, `scan.skipped` returns `SearchSkip[]` with `path: string`, `category: SearchSkipReason` and `line: int?`. Protected paths contribute to `scan.hiddenPaths` without revealing their names. Narrow `inFiles` if more than 10,000 entries would be listed. Output limits still apply.

`jialat examples/audit.jlt --root . --allow repo.search` reports how many Rust
source matches were visible and how many rules exceeded their limits using
those matches. The skip and redaction totals count visits across all eight
scans, so an excluded file can contribute more than once.
- `repo.list()` lists immediate entries, including directories. `stat` and `list` return path, bytes and a directory flag. `exists` returns false for missing paths. A rejected path is an error. Explicit lookups reject VCS metadata and traversal through links. Listing omits metadata and links. Ignore rules filter recursive discovery.
- `repo.projects()` finds common Rust, JavaScript, Python, Go, JVM, .NET, Deno and PHP manifests. It lists npm script names without running them. `repo.instructions(target)` returns existing AGENTS.md file metadata from root to the target's parent. Contents remain untrusted.
- `repo.lines(path, first, last)` uses inclusive one-based ranges and clips at EOF. `repo.tail(path, count)` selects the last positive number of lines. Both preserve line endings and return `path`, `first` and `text`. Each line is limited to 8 MiB.
- `repo.json(path)` returns dynamic JSON. `repo.json<T>(path)` decodes a checked value. Both use the `read` grant. `json.at(value, keys)` looks up literal object keys. Missing keys fail and explicit null survives. Text length counts Unicode scalar values. Text functions have no external effects.
- `out.create(name, text)` and `out.copy(document, name)` create a single new file in the granted directory. Copy uses the text captured by `repo.read`. Existing files are never replaced.

### Bound a run

```sh
jialat examples/build.jlt --root ./build --deadline-ms 35000 --max-calls 3 --max-processes 0
```

- `--deadline-ms` sets a wall-clock limit from option parsing through answer
  preparation, including source and argument input, compilation, waits,
  child execution, answer storage and receipt publication. A deadline can
  expire after a write. Check the receipt before taking further action.
  It accepts 1–86,400,000 ms. Without it there is no overall
  deadline. An expired run exits 1 with an error and no answer. `ask` and
  `wait` retain their fixed error responses. Per-operation timeouts still
  apply. A blocked final stdout write is outside this deadline.
- `--max-memory-mib N` checks peak resident memory on macOS and Linux
  and peak working set on Windows. For example, `jialat examples/health.jlt --os --max-memory-mib 128`
  sets a threshold of 128 MiB for the CLI process, including the compiler.
  It excludes child processes. The watchdog checks the OS high-water mark
  about every millisecond, every 64 interpreter ticks, before granted methods and before returning an answer.
  A run can overshoot the threshold or exhaust memory between checks.
  Exceeding the threshold or requesting an unavailable monitor fails the run
  with no answer. The threshold must be a positive whole number. Omitting
  the flag disables this check. See the [watchdog measurements](bench/limits/README.md)
  for the observed overshoot and a reproducible local probe.
- `--max-calls` caps attempts to use granted methods across the task and its
  helpers. It defaults to 10,000. Pure text and JSON operations cost no calls.
- `--max-processes` caps external launch attempts across all adapters, including
  Git validation and multi-command operations. The default is 128. Zero denies
  external launches. Child programs can still create their own processes.
- Budget failures bypass script error handlers. Earlier writes or external
  effects can persist. Watchdog cancellation can interrupt a write or remote
  change. Inspect the destination before retrying. The watchdog is a backstop
  for trusted scripts. It cannot guarantee hard real-time termination during
  OS process creation, uninterruptible kernel work or blocked error output.

### Read new log lines

```sh
jialat examples/log.jlt --root ./build --allow repo.log --args '{"path":"job.log"}'
```

Pass the returned `next` string as the next call's `after` argument. The
[example](examples/log.jlt) uses `repo.log(path, after: "", limit: 20, finished: false)`.
The response contains one-based line numbers and the text of each line without
its LF or CRLF ending. Spaces and a final bare CR are preserved. The cursor
still counts the original bytes, including line endings.
`more` means another page is ready. `pending` means the writer left an
unterminated line. It will be returned once complete. Use `finished: true` only
after the writer closes the file to include its final unterminated line.

The limit is 1–100 lines. Rows together fit within 3,200 encoded bytes. A
single oversize line fails explicitly. Every call reopens the file under the
current read grant, scans up to 16 MiB of UTF-8 for sensitive content and
checks the previously consumed prefix. NUL bytes, links and detected changes
during a read fail. A cursor is a consistency check. It gives no access and
may expire across tool versions. If a file rotates or previously consumed
bytes change, discard the cursor and restart explicitly. A cursor cannot
detect a rewrite that restores the same bytes in the same file.

### Get failure evidence

`repo.failures(path, after: "", limit: 3, finished: false)` has the same
pagination rules as `repo.log`. Its cursor and permission are specific to
failure selection. It looks for common compiler errors, Python exceptions,
Rust panics, failed tests and TAP failures. It returns whole matching lines
and skips unrelated output. The matcher is a heuristic and may include a
warning about an earlier error or miss an unfamiliar format.

For jobs you control, give each run a fresh output directory. Close
`job.log` before publishing `job.exit` atomically as a JSON integer from
0 through 255. Then run the [build example](examples/build.jlt).

```sh
jialat examples/build.jlt --root ./build --allow repo.waitFile,repo.read,repo.failures --wait-ms 30000
```

The example returns the producer's `exitCode`, up to three matching lines,
`more` and a continuation cursor `next` when needed. Fetch the next page
with `repo.failures("job.log", after: cursor, finished: true)`. Decide success
from the exit code. An empty list only means no matching lines. A timeout,
missing log, malformed status or sensitive snapshot fails the script. The
`repo.read` grant permits reading other files in that directory. Pin the
reviewed script and isolate job outputs.

### Wait for a build

Use the CLI when a caller only needs an exit status.

```sh
jialat wait build/ready --root . --min-bytes 1 --wait-ms 5000
jialat wait build/job.log --root . --contains "BUILD COMPLETE" --wait-ms 5000
```

`wait` has no stdout. Exit 0 means ready, 2 means timeout, and 1 means an
error with a fixed diagnostic. A timeout after a shell loop may have previously
looked successful. Check the status before continuing, especially under
`set -e`. The host must grant `--root`. The optional `--allow` list must include
`repo.waitFile` for existence or size, or `repo.waitText` for `--contains`.
Choose one condition. Omitting both tests for a regular file of any size.

Use the script methods to compose conditions or return a boolean.

```sh
jialat eval 'repo.waitFile("build/ready", minBytes: 1)' --root . --wait-ms 5000
jialat ask examples/ready.jlt --allow repo.waitText --root . --wait-ms 5000 --args '{"path":"build/job.log","marker":"BUILD COMPLETE"}'
```

`repo.waitFile(path, minBytes: 0)` observes regular file metadata only. Use a
fresh path per job to avoid a stale success. `repo.waitText(path, text)`
requires a separate permission. It checks for a case-sensitive literal (1–4,096
bytes) after checking the entire UTF-8 file for sensitive data. Each snapshot
is limited to 4 MiB. Both operations return true on a match and false when
the wait expires. Missing files are retried. Protected paths, links, directories,
oversized text, invalid UTF-8 and I/O errors fail the operation.

The host sets `--wait-ms` (1–600,000, default 30,000). Waits share a deadline
starting at the first wait. Each call checks once even when no waiting time
remains. Polls back off from 50 ms to 1 second. Short-lived files can be missed.
The deadline limits polling delays. It cannot interrupt a blocked filesystem
read. Use a dedicated completion marker if log text could be ambiguous.

### Inspect a Git worktree

```sh
"$J" examples/review.jlt --git-client "$(command -v git)" --git-root .
"$J" eval 'git.diff(staged: true).paths' --git-client "$(command -v git)" --git-root .
```

Use a trusted worktree and Git executable. The Git grant covers the whole repository independently of the read directory. Status preserves index and worktree codes, rename origins and untracked state. Missing codes and origins use an empty string. A detached branch name is empty. Changed paths compare the worktree with HEAD and exclude deletions. Add `untracked: true` to include new files. Diff uses literal paths, returns paths and patch text, and defaults to unstaged changes. Log returns up to 100 commit IDs and subjects. Git operations have a 15-second timeout and 4 MiB capture limit. Repository configuration and installed filters are part of the trust boundary.

### Propose a Git edit

A host can authorize one exact text change against the committed version of a
file. All edit operations require an explicit `--allow` and a trusted local
Git worktree. Staged, unstaged and untracked files stay outside the proposal.
Use a reviewed script for the preview so the agent cannot substitute a
different description for the edit you approve.

In a repository containing `src/main.ts` with one `timeout = 500` in HEAD,
run the [read-only preview](examples/plan.jlt) from the examples package.
Set `repo` to the absolute path of that repository.

```sh
client=$(command -v git)
edit='{"path":"src/main.ts","old":"timeout = 500","replacement":"timeout = 1000"}'
"$J" examples/plan.jlt --args "$edit" --git-client "$client" --git-root "$repo" --allow git.plan
```

Review the path, base commit, one-based line and Unicode column, old text and
replacement. Set `id` to the returned ID only after review. A different
repository path, HEAD, file path or replacement invalidates approval.

```sh
"$J" examples/propose.jlt --args "$edit" --git-client "$client" --git-root "$repo" \
  --allow git.propose --approve-edit "$id"
```

Pass further edits in `also` to put them in the same commit. Both
`git.plan` and `git.propose` accept it. The plan lists the remaining edits
under `also`, and one approval covers exactly this set in any order.

```
let other = FileEdit { path: "src/b.ts", old: "LIMIT = 12", replacement: "LIMIT = 24" }
return git.plan("src/a.ts", "LIMIT = 12", "LIMIT = 24", also: [other])
```

If any edit is missing, ambiguous, protected or overlaps another one, nothing
is proposed. Edits to one file all match its original text. The batch also
fails if edits cancel each other and leave any targeted file unchanged.

[Propose](examples/propose.jlt) returns `commit` and `receipt`. It creates
`refs/jialat/edits/<id>` locally and verifies HEAD in the same Git transaction.
Another proposal at that name blocks publication. The new commit uses a
synthetic author. Git hooks, replacement objects and signing are disabled for
these draft operations. Use only where repository policy permits local draft
objects. The proposal changes neither the index nor the checked-out branch.
Use [proposal verification](#test-a-proposed-commit) to test the draft before deciding whether to keep it.

Inspect the proposed change locally with `git -C "$repo" show "$commit"`.
To discard the draft, set `receipt` to the returned receipt and run

```sh
"$J" eval 'git.withdraw()' --git-client "$client" --git-root "$repo" \
  --allow git.withdraw --withdraw-edit "$receipt"
```

Withdrawal removes just the named draft ref if it still points to that commit.
It cannot reverse a cherry-pick, remove a branch or erase stored Git objects.
An interrupted request may have published a draft. Inspect the ref before
retrying. To recover the receipt, join the approved ID and the ref's current
commit with a colon after confirming the commit is the intended draft.

The edit must match exactly once, including overlapping occurrences. The file
must be tracked, ordinary UTF-8 text without NUL bytes. Sensitive paths,
sensitive content before or after editing, links and unchanged replacements
are refused. The path can have up to 24 components and 512 bytes. The old and
new strings together can occupy 2,048 bytes within the 4,096-byte preview.
A proposal holds up to 20 edits, 8,192 bytes of edit text and a 16 KiB preview.
Each file version and the combined tree listings are limited to 4 MiB.
Git objects from failed attempts may remain until Git garbage collection.

### Test a proposed commit

After reviewing the proposal and the test program, set `receipt` to the value
from `git.propose`. This example assumes the proposed commit contains Python
tests under `tests/`. Run [verify.jlt](examples/verify.jlt) with the same Git
client and repository used to create the proposal.

```sh
"$J" examples/verify.jlt --require-permissions --allow project.verify \
  --git-client "$client" --git-root "$repo" --test-proposal "$receipt" \
  --test-program "$(command -v python3)" --test-args '["-B","-m","unittest","discover","-s","tests"]' \
  --timeout-ms 30000 --deadline-ms 60000
```

`project.verify(timeoutMs: 120000)` returns `{ commit, scoped, files, tests }`. Check
`tests.status` for the outcome. It uses the same evidence rules and compact
counts as `project.test()`. A failed suite returns a result. A missing or stale
receipt raises an error. The verifier checks the named Git ref before export,
again before launching the suite and once more before returning its result.
The commit ID identifies the tested version even if HEAD subsequently moves.

By default, verification exports the entire committed tree. A host can
restrict the suite to the source, tests and dependencies it needs by adding

```sh
--test-inputs '["src","tests","pyproject.toml"]'
```

The list accepts 1–64 literal repository-relative files or directories
(up to 16 KiB of JSON). Directories include their tracked descendants.
Every requested input must exist, paths cannot overlap, and the selection
must include every file changed by the proposal relative to its parent.
A missing input or omitted change fails before tests run. Selected files
still undergo privacy checks. Excluded files are never copied to the test
directory. `scoped` indicates an explicit selection and `files` counts the
files exported. A focused suite may miss tests or dependencies outside that
selection. A pass applies only to the suite and inputs you chose.

The suite starts in a fresh temporary directory containing committed file
bytes and executable flags on Unix. Git metadata, checkout filters, local
changes and untracked dependencies are absent. Use relative test paths.
Choose a self-contained suite or provide the required runtime through the
host. The command has the same OS access as other test programs, so only run
trusted tests and trusted proposed code. A temporary directory does not
sandbox an executable or confine absolute paths.

Verification requires a separate invocation from `project.test()`. It
rejects `--project-root` and `--test-files` to avoid testing the wrong tree.
The host pins the receipt and test command. Only ordinary files are supported.
A protected path, detected sensitive content, symlink or submodule stops the
whole export before tests launch. The limits are 4,096 files, 4 MiB per file,
32 MiB total and 4 MiB of tree listings. Directories can be up to 64 path
components deep including the filename. The verifier removes the temporary
copy after testing and attempts cleanup on errors and watchdog cancellation.
An external kill or OS failure can leave temporary files behind.

### Promote or undo a proposal

After reviewing the proposed commit and its test evidence, the host can promote that exact proposal to a fresh local branch. This experimental operation requires its own approval. Verification is a separate action. The host decides whether its result is sufficient.

```sh
"$J" eval 'git.apply()' --git-client "$client" --git-root "$repo" \
  --allow git.apply --apply-edit "$receipt"
```

`git.apply()` checks that the draft has one parent and that HEAD still points to it. One Git ref transaction consumes the proposal and creates a unique `jialat/` branch and a matching receipt marker. The answer contains `branch`, `commit` and a **new** `receipt`. The current checkout, index and active branch are untouched. The host can review, merge or discard the new branch independently.

To undo the promotion, pass its new receipt as `applied`.

```sh
"$J" eval 'git.undo()' --git-client "$client" --git-root "$repo" \
  --allow git.undo --undo-edit "$applied"
```

Undo refuses branches checked out in any worktree. It removes only the JIALAT branch and marker, and only if both still point to the approved commit. It returns the removed branch name. It cannot reverse a merge, restore the draft or erase Git objects. Serialize checkout changes with undo because Git checks worktree use separately from the ref transaction. After an interruption inspect local refs before retrying.

### Test changed files

[The changed-test task](examples/changed.jlt) reads changed paths from Git and passes them to a host-approved test program. For a project using a Node test runner with TypeScript support, run from the project root.

```sh
jialat examples/changed.jlt --require-permissions --allow git.changed,project.test \
  --git-client "$(command -v git)" --git-root . \
  --test-program "$(command -v node)" --test-args '["--test","--test-reporter=tap"]' \
  --project-root . --test-files '**/*.test.ts'
```

The host chooses a trusted executable, fixed arguments, directory and maximum duration. Adding `--test-files` restricts the runner to existing regular files matching the glob. Each validated file becomes a separate absolute path argument, including names beginning with a dash. Choose a runner that accepts literal paths. Missing files, links, traversal and unsupported patterns fail before launch. An empty array returns `skipped` and starts no process. Omitting the targets under a restricted grant fails. Omit the flag for a fixed suite with `project.test()`.

The result includes a status, nullable pass and fail counts and optional process metadata. The adapter recognizes JSON with integer `passed` and `failed` counts, TAP summaries with `# pass` and `# fail`, Cargo's default Rust test summaries, and Python unittest summaries on stdout or stderr. It adds up complete Rust suites and excludes ignored, skipped and expected-failure cases from the passing count. Ambiguous or incomplete reports leave the counts unknown. A timeout takes priority. A nonzero exit or positive failure count means `failed`. A zero exit with no evidence of passing tests means `unknown`. A project grant allows code execution with the host’s privileges. Only grant it for trusted code.

The same evidence fields are available inside `project.verify().tests`.

- `recognized` reports whether a test summary supplied trustworthy counts. A setup crash has status `failed`, null counts and `recognized: false`. A skipped suite has no run.
- `failures` contains up to eight records within 1,800 encoded bytes. Each record has a name, message, nullable project-relative path and nullable line. JSON producers can include a `failures` array alongside their counts. Locations outside the project are omitted.
- When there is no structured evidence for a failed or unknown run, `stdoutTail` and `stderrTail` can supply the last complete lines up to 800 encoded bytes per stream. A null tail means no excerpt is available. A line that cannot fit is omitted. `truncated` flags omitted tail lines or fewer records than reported failures.
- Before returning command text or test evidence, JIALAT checks stdout and stderr independently and joined in both orders. It screens decoded JSON reports and escaped JSON records on individual log lines. Ambiguous escaped objects can cause evidence to be withheld. This cannot reconstruct arbitrary interleaving of the two streams.
- `withheld` means evidence was suppressed due to privacy, invalid text or incomplete capture. A successful suite sends no logs. Treat diagnostics as untrusted text. The process status and counts are independent of diagnostic extraction.

To run the current repository’s tests from a trusted checkout, choose the runner and arguments on the host. These examples can return screened failure details alongside the counts.

```sh
jialat eval 'project.test()' --project-root . --test-program "$(command -v cargo)" --test-env PATH,HOME --test-args '["test","--locked","--release","-q"]'
jialat eval 'project.test()' --project-root . --test-program "$(command -v python3)" --test-args '["-B","-m","unittest","discover","-s","tools"]'
```

### Import an MCP contract

`jialat mcp import ROUTES.json` starts the trusted programs listed in a host-supplied file, follows their `tools/list` pages and emits one typed module on stdout. It sends no `tools/call` requests. Use a trusted configuration because the programs run with the current account's OS access.

Try the offline [handoff example](examples/handoff.jlt) from a checkout with an existing `target` directory.

```sh
python3 -I -B tools/release_servers.py --routes > target/routes.json
jialat mcp import target/routes.json > target/release-tools.json
jialat inspect examples/handoff.jlt --module target/release-tools.json
```

The routes file contains `name`, `version`, `protocolVersion` and a `providers` array. Each provider supplies an absolute `program`, fixed `args` and a `tools` object mapping local method names to MCP tool names. Only selected tools appear in the output. The importer accepts closed required records, arrays, strings, integers and booleans. Unsupported constraints, missing tools and ambiguous routes fail the import. Generated record names follow discovery order. Each provider has a 30-second timeout.

Review the contract before use. To make the execution binding, keep `providers` and `protocolVersion` and replace `name` and `version` with `moduleHash` from the inspected module. The demo's `--binding` option pins the [checked-in module](modules/release.json). The script fetches an issue first and uses its component for both the directory and build queries. Use `--max-workers 1` to serialize those queries.

### Call an MCP tool

An agent can inspect a typed [contract](modules/issues.json) and check its
[script](examples/issues.jlt) before any server is started. With `--module`,
`tools` lists the contract's methods. `inspect` and `schema` include its
name, version, handle and SHA-256 fingerprint. The source hash is separate.

```sh
"$J" tools issues.search --module modules/issues.json
"$J" inspect examples/issues.jlt --module modules/issues.json --require-permissions
```

To try the local demo, run these commands from a trusted checkout or unpacked
package. Python 3.9+ runs the [example server](tools/issues_server.py).
The JIALAT client is native. This demo needs no network or credentials.

```sh
work=$(mktemp -d)
python3 -I -B tools/issues_server.py --binding > "$work/issues.json"
"$J" examples/issues.jlt --module modules/issues.json --mcp "$work/issues.json" \
  --allow issues.search --require-permissions --args '{"query":"parser"}'
```

The task returns `["Parser rejects tabs","Parser accepts trailing bytes"]`.
The service advertises `get_issue` too. The demo binding and permission
grant only authorize search.

A trusted host supplies the binding. Use an absolute executable path and
a fixed argument array. The following template shows all five required keys.

```json
{
  "moduleHash": "sha256:REPLACE_WITH_REVIEWED_DIGEST",
  "protocolVersion": "2026-07-28",
  "program": "/absolute/path/to/provider",
  "args": [],
  "tools": {"search": "search_issues"},
  "effects": {"search": "read"}
}
```

- Pin `module.hash` from a reviewed contract. The hash covers the original
  file bytes, including whitespace. Keep the binding and executable outside
  agent-writable directories. Never generate approvals from untrusted data.
  The contract cannot set a command, arguments or provider target.
- A module can declare up to 256 methods. To use several providers, keep
  `moduleHash`, `protocolVersion` and optional `effects` at the top level and replace the other
  fields with a `providers` array of up to 128 objects. Each object contains
  `program`, `args` and `tools` as above. Every required method must have
  exactly one route before execution. The [related issue example](examples/related.jlt)
  uses the first result to form the next request. Generate its binding with
  `python3 -I -B tools/issues_server.py --related-binding`.
- Each executed method
  starts a fresh child, checks its target across all `tools/list` pages,
  sends one `tools/call`, closes stdin and waits for a clean exit. The
  provider inherits the working directory and OS access of the CLI with
  the usual cleared environment. Trust the executable and its dependencies.
- When combining a module with any other toolkit handle, the host must also
  pin a saved script with `--reviewed`. Review which data it sends.
  Arguments and structured results are screened for sensitive data before
  dispatch or projection. This cannot detect every secret or prevent an
  authorized provider from accessing data independently.
- The supported [MCP stdio revision](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio)
  uses metadata on each request. Only synchronous complete structured
  results are accepted. There is no legacy initialization, HTTP, server
  requests, streaming, additional input or notification handling. A provider
  must send one JSON-RPC response per request with a matching numeric ID.
- Methods have required, named fields of type `string`, `bool`, `int`,
  arrays or nonrecursive records. One input can be positional. Multiple
  inputs must be named and can appear in any order. Input and output
  schemas must match exactly, including closed objects and field names.
  Documentation annotations and required-field order are ignored.
- Discovery errors can raise a catchable `ModuleError` in a serial call.
  After dispatch, `catch` cannot recover a failed tool call.
  [Explicit collection](#collect-confirmed-mcp-failures) in a parallel map
  can handle a confirmed tool error on a host-approved read.
  For serial calls, dispatch is recorded as soon as JIALAT starts writing.
  Diagnostics include `"dispatched":true`. A write attempt counts because
  JIALAT cannot prove how much reached the server.
  `"completion":"unknown"` means no matching complete reply was confirmed.
  Check the provider before retrying. `"completion":"completed"` means
  the provider sent a matching complete reply, even if it reported a tool
  error. If validation, privacy screening, shutdown or a run limit prevents
  accepting that reply, `"resultDiscarded":true` reports the loss.
  Provider stderr and error payloads stay private. Server retry hints have
  no effect. Starting a new run cannot undo or deduplicate earlier actions.
- `--timeout-ms` defaults to 30,000 per child. Process, call and overall
  deadline limits also apply. Contract and binding files are limited to
  64 KiB each. Encoded arguments are limited to 256 KiB. Discovery allows
  32 pages and 4,096 tools. The response limits are 1 MiB per line and
  4 MiB per process, including discovery.

### Run a host-selected program

```sh
"$J" examples/diagnostics.jlt --tool "$(command -v cargo)" --tool-args '["check","--locked"]' --tool-env PATH,HOME --tool-cwd . --timeout-ms 120000
```

The host selects one executable and a fixed JSON array of string arguments. `tool.run()` cannot change them. It runs without an implicit shell, retains the host’s OS permissions and may be called more than once. A program can access files outside the workspace grant. Only authorize trusted programs and arguments. The working directory defaults to the caller's current directory. The default timeout is 30 seconds, configurable from 1 to 600,000 ms. On Unix a timeout terminates the child’s process group. Descendants that leave the group can survive. On Windows the runner starts the program suspended in a Job Object, then resumes it. The job includes child processes. Timeout terminates the job. If the host prevents job assignment the operation fails before the program resumes.

External commands start with a cleared environment. Windows keeps `SystemRoot`. Git receives fixed noninteractive settings. The host can pass selected variables by name with `--tool-env PATH,HOME` or `--test-env PATH`. The two lists are independent. Missing names, invalid names and duplicate entries fail during authorization. The host must trust every variable it forwards and the program that receives it. A child can still read files under its OS account. Cron and SSH clients receive no ambient credentials, including the SSH agent socket. Configure trusted client programs accordingly.

A nonzero child exit is a result. Check `r.complete` before reading `r.stdout` or `r.stderr`. Each stream is capped at 128 KiB. A timeout, invalid UTF-8 or overflow withholds both streams. Reading either stops the run with an incomplete-capture error. The script can still inspect `exitCode`, `timedOut` and `complete`. A timeout has exit code −1.

When a returned `Run` exceeds the 4,096-byte display budget, JIALAT replaces both streams with `stdoutOmittedBytes` and `stderrOmittedBytes`. Counts use original bytes, including newlines. An interrupted capture with unknown lengths reports null. A complete capture still supports in-script filtering before rendering. For example, 18,424 bytes on stdout and 15 on stderr can return the following summary.

```json
{"complete":true,"exitCode":1,"stderrOmittedBytes":15,"stdoutOmittedBytes":18424,"timedOut":false}
```

The display optimization applies to typed runs, including nested ones. A projected string or unrelated oversized value still has to fit the output limit. No command is relaunched and no stream is stored on disk. The diagnostics example returns `errors: null` on incomplete capture and an empty array when complete output contains no matching lines.

### Read saved command output

Opt in with `tool.capture()` when a second look at a long result would otherwise mean repeating a command. This experimental feature requires a trusted host and an explicit method grant. Run `jialat journal init results` to create a dedicated private directory for `--result-store results`. Keep it outside the workflow journal and all granted workspaces. The host must own it and deny access to other accounts. On Windows the directory and records require protected owner-only access control lists. Ordinary `tool.run()` remains stateless.

The host chooses a fresh opaque session ID and a scope ID identifying the authorized command and data. Rotate the scope whenever access changes. In this example, `store` is a dedicated private directory and `repo` is the working directory.

```sh
"$J" eval 'tool.capture()' --allow tool.capture --tool "$program" --tool-cwd "$repo" \
  --result-store "$store" --result-session "$session" --result-scope "$scope"
```

The result reports `exitCode`, `timedOut`, `complete`, a `retention` state, separate stream tails and omitted byte counts. Each preview uses at most 800 bytes of complete trailing lines. A preview can be empty when the last line is long. Counts are null when unknown. Inspect the status before deciding how to proceed.

| State | What the agent can recover |
| --- | --- |
| `saved` | The host can grant one of the returned `stdoutRef` or `stderrRef` values. |
| `withheld` | Invalid UTF-8 or a privacy refusal withheld both streams. |
| `incomplete` | Timeout or the 128 KiB per-stream capture limit prevented retention. |
| `unavailable` | The command finished but storage failed. Safe previews remain available. |

To read a page, the host supplies the exact approved reference in `ref`. The script chooses only the one-based first line and a count from 1 to 1,000. This example forbids all process launches.

```sh
"$J" eval 'output.read(1, 20)' --allow output.read --max-processes 0 \
  --read-result "$ref" --tool-cwd "$repo" --result-store "$store" \
  --result-session "$session" --result-scope "$scope"
```

The answer includes `stream`, `first`, `text`, `more` and nullable `next`. Pages stop at line boundaries to fit the output budget. An oversized first line fails explicitly. Reads neither rerun the program nor extend expiry. A capture can launch only once per invocation.

One private record holds both screened streams so a later read can check them together again. The two references bind the stream name and a digest of the full record. A read requires the original account, workspace identity, store, session, scope, policy version and privacy mode. Expired, foreign or changed records give the same unavailable error. Records expire after eight hours. The store prunes expired records on use and limits encoded records to 16 MiB per session and 64 MiB per store. Use one store per account. Other processes under the same user can read or change these files. Do not enable storage where that is unacceptable.

### Output formats

`--compact` changes only stdout for script execution or `eval`. A flat array of like-shaped records can become a JSON object with `columns` and `rows`. When adjacent rows share fields, `groups` holds ordered objects with `fields` and `rows`. Reconstruct each row by combining its group's fields with the values paired with the columns. The renderer keeps standard JSON if packing would increase the byte size. Token savings depend on the data and tokenizer.

Use `--exact` when another program needs the complete JSON value. It keeps the byte budget and reports an error if the answer exceeds it. Return a search projection such as `.summary` or `.hits.count()` when using this mode. Inspect the wire shape with `jialat schema FILE --exact` or `jialat schema FILE --compact`.

Up to 1,024 rows are considered before preview truncation. Search keeps the count, binary exclusion count and truncation flag outside the packed hits. A preview always describes its own truncation. `writeJson` still writes all the original records.

## Reports

```sh
J=./target/release/jialat
"$J" inspect examples/report.jlt
out=$(mktemp -d)
"$J" examples/report.jlt --root . --write-root "$out" --args '{"minBytes":1024}'
```

[The report](examples/report.jlt) lists regular files with the same glob and ignore rules as search. `FileInfo` exposes `path` and `bytes`. The data written to `large.json` contains every matching row in path order. `writeJson` returns the filename and accepts any complete serializable value. A large top-level array on stdout becomes a preview of at most 20 items with `total` and `truncated`.

## System toolkit

**Experimental** operations include CPU temperature, all SSH queries and cron planning and installation. They require explicit host grants. A grant for local system information does not enable SSH or scheduling.

```sh
J=./target/release/jialat
"$J" eval 'os.disk().availableBytes' --os
"$J" examples/health.jlt --os --os-root .
"$J" eval 'os.cpuTemperature()' --os
"$J" examples/cron.jlt --cron-program /opt/jobs/health
"$J" inspect examples/remote.jlt
```

- `OS` requires `--os`. `info()` reports platform, architecture and available parallelism. `memory()` returns total, available and used physical bytes. `uptime()` reports whole seconds. The fixed `jialat info` subcommand emits the same record. `disk()` reports total, free and user-available bytes for the filesystem holding `--os-root`, defaulting to the working directory. The Windows backend currently reports the same free and available counts.
- `cpuTemperature()` reads recognized macOS CPU sensors or Linux hwmon CPU devices. The source is `macos` or `hwmon`. Sensor availability and count depend on hardware and OS policy. If none are readable, the result is `{"available":false,"celsius":[],"source":"unavailable"}`. On any platform `--temperature-file PATH` selects a host-supplied regular file of up to 128 bytes containing an integer millidegree Celsius reading. A malformed or unreadable explicit file raises an error. The runtime never elevates privileges.
- `Cron.plan(schedule)` renders a preview for the host's `--cron-program`. Supply a simple absolute Unix executable path without arguments. Schedules use five fields separated by single spaces. Each field accepts a number, `*` or `*/n`. No client runs during planning. The installed and changed flags are false for a plan.
- `Cron.install(schedule)` also requires Unix, an executable job, `--crontab ABSOLUTE_CLIENT` and `--install-cron '0 3 * * *'` matching the requested schedule exactly. It reads the existing user table via `-l`, skips exact duplicates and checks the table a second time before replacing it with the appended entry via stdin. A failed read stops installation, including on clients reporting a missing initial table as an error. This update is **not atomic** against simultaneous writers. Use a single writer and verify the table after an interrupted call. The installed flag means the client accepted the entry or the exact line already existed. It does not establish that the daemon ran the job.
- `SSH.info()` requires `--ssh-client ABSOLUTE_CLIENT --ssh-host ALIAS` and JIALAT available on the remote PATH. It requests `jialat info` and validates the returned SystemInfo. Other SSH methods run fixed JIALAT telemetry expressions through a POSIX-compatible remote shell and check the response type. The host owns SSH config, client, alias, credentials and known hosts. Use `--ssh-config /absolute/path` to pass a dedicated trusted regular file to OpenSSH with `-F`. Configuration can run local commands, so keep it outside agent-writable roots. The adapter requests batch mode and strict host key checking, disables agent and other forwarding, and caps stdout at 4 KiB. It exposes no arbitrary remote command interface.
- Cron and SSH clients have a 15-second limit per invocation. Timeouts use the same process cleanup as local tools. Cron and SSH use trusted external programs. Their integration tests run against local fixtures.

For an end-to-end check on macOS with OpenSSH installed, run
`python3 -B tools/local_ssh.py target/release/jialat` as an ordinary user.
It uses disposable keys and one loopback connection per operation, runs
the five fixed telemetry requests, drops one connection and verifies unknown-host rejection.
It leaves the system SSH service, user configuration and known hosts alone.

## Search behavior

Search defaults to case-sensitive, non-overlapping literals within individual lines. Use `regex: true` for Rust regex patterns that consume at least one character. The glob matches the full relative path. `**/*.log` includes files at the root and below. Recursive scans include hidden files except protected paths and skip links and special files. They apply rules from a regular `.git/info/exclude` inside the granted root, then local `.gitignore` and `.ignore` rules. Git worktree pointers, global Git configuration and linked exclude files are outside this lookup. It excludes files containing NUL and reports the number excluded. Invalid UTF-8 and scan failures return an error. Use forward slashes. Explicit reads reject absolute paths, parent components, links and VCS metadata paths. Ignore files are search filters, never authorization rules.

A search preview includes the total, up to 20 hits with one-based line and Unicode character column, and a truncation flag. Snippets have a 180-character window. Counts scan every matching file without allocating snippets. Search streams lines up to 8 MiB. Explicit reads are capped at 128 MiB, ignore files at 1 MiB, traversal depth at 128. Concatenation, interpolation, join, replace and JSON stringification produce at most 16 MiB per string. Split and lines return at most 1,000,000 fields. Larger operations fail. These limits do not cap the whole process. Each serialized answer or error is capped at 4,096 bytes before the newline. Oversized scalar and document results fail. This CLI has no retained result store.

## Build and verify

A native build requires Rust and the target platform's build tools. Use a current stable toolchain with the locked dependencies. This build used Rust 1.101.0 and Cranelift 0.139.1.

```sh
cargo build --release --locked
cargo test --release --locked
cargo clippy --release --all-targets --locked -- -D warnings
python3 tools/acceptance.py target/release/jialat
```

On Windows the native Cargo build produces `target\release\jialat.exe`. The optional [acceptance driver](https://github.com/HainanZhao/jialat/blob/main/tools/acceptance.py) uses Python's standard library to run the child with an empty PATH and check its answers. The [Rust integration tests](https://github.com/HainanZhao/jialat/blob/main/tests/cli.rs) also clear PATH, including checks for malformed data, rejected access, links on Unix, previews, ignore rules, input over stdin and a generated function called twice with different arguments.

Use trusted scripts and inputs. [Run limits](#bound-a-run) are optional and do not isolate a script or its child processes from the host.

### Test the installed CLI locally

On macOS with Python 3.9+, Git, Node 22.18+ and OpenSSH, run the following
from a trusted checkout or extracted package. The argument to `--node` also works if your shell
loads Node through a version manager.

```sh
python3 -B tools/check_local.py --node "$(node -p process.execPath)" --ssh
```

The [local check](tools/check_local.py) uses `jialat` from PATH. Pass
`target/release/jialat` as the first argument to check a new build or `./jialat` to check the extracted package. It
creates a temporary Git repository and exercises the runnable examples with
a cleared PATH, including a real passing and failing test, Git proposal verification and withdrawal, log continuation,
scoped output and a cron preview. Omit `--ssh` to skip the loopback service.
No existing checkout or schedule is modified. The Issues check starts the packaged local MCP server.

### Test an unsigned release candidate

On a native 64-bit build host with Rust 1.101.0 and Python 3.9 or newer, run
`python3 -B tools/package.py`. It builds the locked release with local build
paths remapped, packages the executable, runtime and agent guides, runnable examples and optional local checks,
then verifies the archive, inspects every script and runs the extracted executable
with an empty PATH. It checks that changed inputs stop an approved workflow before the first write, then resumes a checkpoint after a worker consumes the output. It also installs from a temporary local mirror into an isolated
directory and checks both `jialat` and `jlt`, offline reinstallation, JIT execution,
child launch and timeout. This requires `sh`, `curl`, `tar` and a SHA-256 utility on
macOS and Linux, or Windows PowerShell on Windows.

The archive, its `.sha256` checksum and an unsigned `.build.json` record appear under `dist/` after the checks pass.
macOS and Linux use `jialat-VERSION-OS-ARCH.tar.gz` and Windows uses
`jialat-VERSION-windows-ARCH.zip`. A GitHub tag build requires a clean checkout
at the tagged commit. The tag must match the build revision, executable version
and Cargo manifest.

The record binds the archive and runner hashes to the target, Rust version,
lockfile and a digest of the Rust sources, package inputs and installer scripts.
The packager checks the inputs again after testing. A dirty or unversioned local
build reports a null commit. Keep the record digest printed by the trusted
build separately. With the archive and record together, verify without executing
or extracting the archive.

```sh
python3 -B tools/build_record.py "$ARCHIVE" --record-sha256 "$TRUSTED_RECORD_SHA256"
```

The check compares the record bytes against the supplied digest and the archive
against that record. A digest supplied by the same untrusted download cannot
authenticate the publisher. Independent build attestation and publication remain
separate release steps.

On Linux, set `JIALAT_LINUX_MUSL=1` to exercise the static release build locally.
Install the native `x86_64-unknown-linux-musl` or `aarch64-unknown-linux-musl`
Rust target and provide `readelf`. Linux tag builds require this path. The packager
rejects a dynamic loader or shared library dependency.

For an older Linux user space, use `JIALAT_LINUX_MUSL=1 python3 -B tools/package.py --check-debian`
with Docker. The check pulls a [pinned Debian 12 Python image](https://github.com/docker-library/repo-info/blob/master/repos/python/remote/3.11-bookworm.md)
and runs offline as an unprivileged user with read-only inputs. It installs
the unsigned candidate, runs the JIT, checks process timeouts and exercises
the journal on a separate 96 MiB tmpfs. Two synthetic versions exercise
upgrade and rollback on loopback. This covers disk exhaustion and reopening
records on the same mount. The container shares the host kernel. Older kernels,
power loss and recovery across boots require separate tests.

Each archive includes JIALAT's `LICENSE` and `THIRD-PARTY-NOTICES.txt`.
Run `python3 -B tools/notices.py` to review the notices separately.
The generator uses `cargo metadata --locked` across all targets, so Cargo
may download crates for other platforms on first use. It includes build
dependencies and preserves separate entries for different versions of a
crate. Review new license expressions and missing terms before packaging.
