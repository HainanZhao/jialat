# JIALAT toolkit proposal

The first target is a coding agent working in a directory on macOS, Linux or Windows. The host binds a small set of typed handles to that directory. There is no global current directory, implicit shell or requirement that the directory be a Git checkout.

**For the current runtime**, run `jialat tools` or `jialat tools repo`. The [runtime guide](runtime.md#agent-toolkit) lists working operations, CLI grants and output formats. See the runnable [workspace](examples/workspace.jlt), [Git review](examples/review.jlt) and [diagnostic](examples/diagnostics.jlt) scripts.

The rest of this document describes the proposed API, including future capabilities such as guarded edits, project adapters and persistent sessions. The [catalog tool](tools/api.py) queries these design signatures.

## A complete change

In an interactive session each submission is an implicit task. A top-level fallible expression propagates its error to the host. Bindings survive successful submissions. Calls inside saved functions and tasks use explicit `try` or `catch`. There is only one set of toolkit methods.

Inspect the workspace and locate the change.

```jialat
repo.instructions("src/main.ts")
git.status()
repo.search("timeout = 500", inFiles: "src/**/*.ts", context: 2)
```

Prepare a replacement against the exact bytes read. Inspect its diff before granting permission to write.

```jialat
let file = repo.read("src/main.ts")
let patch = file.replaceOnce("timeout = 500", "timeout = 1000")
patch.diff()
```

Apply, verify and review. Each line below can be a separate submission. Stop on error. The test outcome is a value, so a failing test still permits review.

```jialat
let receipt = writer.apply(patch)
let check = project.test()
check
repo.diffSinceStart()
```

If the change should be undone, `writer.undo(receipt)` checks the affected versions first. It cannot discard unrelated changes by resetting the workspace. It does not undo commands, network requests or other effects.

A [saved task](proposals/verify.jlt) combines the steps for an already authorized change. It applies immediately and leaves the edit in place even if verification fails. The host must record write receipts as they occur, including on task errors, and expose them in failure metadata. Use the interactive sequence for review before writing. A read-only [search task](examples/find.jlt) returns just a count. See [result views](results.md) for what reaches the model.

## What to bind

| Conventional name | Type | Authority |
| --- | --- | --- |
| `repo` | ReadDir | Inspect files, prepare changes and discover project metadata |
| `writer` | WriteDir | Create files or apply versioned changes under a granted root |
| `git` | Git | Inspect local repository state and history needed for diffs |
| `code` | CodeIndex | Query an approved language service, plan semantic renames |
| `project` | Project | Run selected project actions via an explicitly approved adapter |
| `tool` | Tool | Invoke a specific authorized executable with validated arguments |
| `output` | Output | Retrieve retained output owned by this session |

Names are local choices. A host can supply `src: ReadDir` and `build: WriteDir` for different directories. Handles cannot be constructed from strings or serialized as ordinary task inputs. Adapters must enforce grants even when a path or tool argument comes from untrusted project data. If a host cannot enforce a requested restriction, it must refuse that binding.

## Extensions

Additional handles follow the [module contract](modules.md). For example, `issues: Issues` can expose an approved issue search through either a local implementation or an MCP adapter. Source modules imported for reusable code remain separate from the host authority supplied by `needs`.

## Catalog conventions

For a saved task, derive the permitted method set from the [agent contract](language.md#agent-contract). Check it against host policy before starting. For example, a test-only task never receives formatter authority even when the project adapter implements both operations.

The signatures below describe methods on existing types. Defaults mark optional named arguments. `[]` means an array in a type or an empty array in a default. Type fields shown in the catalog are public. Handles and versioned records can also carry private identity. A caller cannot manufacture a valid edit, receipt, process or version by decoding JSON.

`IOError` covers host operations, including policy, workspace and adapter failures. It carries a stable code and operation, optional path, retry guidance and details. `DecodeError` supplies a data path and expected type. `EditError` covers invalid local edit construction. Each method lists the error families it can raise. Unknown options are type errors.

### Read and discover

```api
ReadDir.info(): Workspace throws IOError
ReadDir.instructions(target: string): FileInfo[] throws IOError
ReadDir.projects(under: string = "."): Manifest[] throws IOError
ReadDir.files(pattern: string = "**/*", minBytes: int = 0, ignored: bool = false): FileInfo[] throws IOError
ReadDir.search(text: string, inFiles: string = "**/*", regex: bool = false, context: int = 0, ignored: bool = false): Hit[] throws IOError
ReadDir.read(path: string): Document throws IOError
ReadDir.failures(path: string, after: string = "", limit: int = 3, finished: bool = false): LogPage throws IOError
ReadDir.log(path: string, after: string = "", limit: int = 20, finished: bool = false): LogPage throws IOError
ReadDir.lines(path: string, first: int, last: int): Excerpt throws IOError
ReadDir.waitFile(path: string, minBytes: int = 0): bool throws IOError
ReadDir.waitText(path: string, text: string): bool throws IOError
ReadDir.tail(path: string, count: int): Excerpt throws IOError
ReadDir.json(path: string): Json throws IOError | DecodeError
ReadDir.diffSinceStart(): Diff throws IOError
Json.at(keys: string[]): Json throws DecodeError
```

```types
type Workspace = { name: string, caseSensitive: bool, snapshot: string? }
type FileInfo = { path: string, bytes: int, version: string }
type Manifest = { path: string, adapter: string, actions: string[] }
type Hit = { path: string, line: int, column: int, snippet: string, version: string }
type Document = { path: string, text: string, version: string }
type LogLine = { line: int, text: string }
type LogPage = { lines: LogLine[], next: string, more: bool, pending: bool }
type Excerpt = { path: string, first: int, text: string, version: string }
type Diff = { paths: string[], text: string }
```

- All paths are relative to the granted root. Use `/` between components. Reject absolute paths, parent escapes, NUL and unrepresentable native names. Preserve case, spaces, leading dashes and Unicode. Never reinterpret a native backslash as a separator on Unix. Refuse symlink or reparse-point traversal, including during writes. Report unsupported names or collisions rather than silently rewriting them.
- A file glob matches the entire relative path. `*` and `?` stay within one component. A component `**` spans zero or more components. Include dotfiles. Honor repository ignore rules unless `ignored: true` is allowed. Never descend into VCS metadata. Use case-sensitive matching independent of the storage system. Return regular files ordered by UTF-8 path bytes. Minimum size is inclusive.
- Search defaults to nonempty, case-sensitive literal text within a line. Regex mode uses a portable regular subset without backreferences or lookaround. Reject patterns admitting empty matches. Count non-overlapping occurrences in path and position order. A single-use search consumed only by `count()` may stream matches without allocating snippets. It must finish the scan and preserve errors and exclusions. Never substitute the rendered preview size. Context adds adjacent lines to the snippet. Coordinates are one-based Unicode scalar columns and lines. Edits use original UTF-8 byte spans. Invalid UTF-8 in an explicit text read fails. Search excludes binary files and reports exclusions in host metadata. Unreadable in-scope files fail the scan.
- The [implemented search summary](runtime.md#discover-and-read) pairs a visible count with completeness and exclusion counts. Scripts can use that result when the task allows partial evidence. An exact count still requires a complete search.
- `lines` uses inclusive bounds and clips at EOF. Invalid or reversed bounds fail. Beyond EOF returns empty text. `tail` counts logical lines, with no extra empty line for a final newline. Preserve line endings. A read returns a snapshot. Use the same document to plan the edit.
- `instructions` returns existing AGENTS.md paths from root through the target's parent without interpreting the text. `projects` reads manifests without executing scripts. A manifest is evidence for choosing an adapter, never permission to run it.
- `json` parses dynamic data. `at(["scripts", "test"])` traverses object keys literally. A missing key fails and a present JSON null is a value. For typed data use `json.decode<Request>(file.text)`.
- `diffSinceStart` compares the current workspace with the host snapshot at session or saved-task start. It includes concurrent changes, so never attribute the entire diff to the agent. Without a snapshot return `SnapshotUnavailable`. Use a patch diff for precise intent.

### Plan and apply changes

```api
Document.replaceOnce(old: string, replacement: string): Patch throws EditError
Document.replaceLines(first: int, last: int, text: string): Patch throws EditError
Patch.diff(): Diff
WriteDir.apply(patch: Patch): Receipt throws IOError
WriteDir.undo(receipt: Receipt): void throws IOError
WriteDir.create(path: string, text: string, parents: bool = false): Receipt throws IOError
WriteDir.copy(source: Document, path: string, parents: bool = false): Receipt throws IOError
WriteDir.writeJson(path: string, value: Json, parents: bool = false): Receipt throws IOError
```

```types
type EditPlan = { id: string, base: string, path: string, line: int, column: int, old: string, replacement: string }
type Proposal = { commit: string, receipt: string }
type Receipt = { id: string, paths: string[] }
```

- Planning is pure. Reject empty search text, zero matches and multiple matches, including overlaps. Match exact text. Line replacement requires existing inclusive bounds. Preserve untouched bytes and the replaced range's final line terminator. Reject ambiguous line ending conversions. Replacements never expand shell variables, regex captures or templates.
- A patch binds a workspace identity, original versions, byte ranges and replacement bytes. Reject overlapping edits. `apply` checks write scope and every expected version at commit. Require conditional writes and all-or-nothing application across paths. Return `UnsupportedAtomicity` before changing anything if the host lacks that guarantee. A plain check followed by rename is insufficient. Multi-file operations may need an editor or transactional workspace.
- Creation, copy and JSON output are exclusive by default and fail if the destination exists. `copy` writes the captured document, not a fresh read. `parents: true` allows creation of missing directories within scope. `writeJson` takes a JSON value built with `json.encode(value)` for typed records. Receipts cover the file and any created parents. Undo removes created parents only if still empty and unchanged.
- A receipt identifies a host-retained inverse change, restricted to the same workspace, session and authorized paths. Undo requires matching post-write versions. An expired receipt or stale file fails without writes. No recursive delete operation in the first version.

### Review and navigate

```api
Git.plan(path: string, old: string, replacement: string): EditPlan throws IOError
Git.propose(path: string, old: string, replacement: string): Proposal throws IOError
Git.withdraw(): string throws IOError
Git.status(): Change[] throws IOError
Git.diff(path: string = ".", staged: bool = false): Diff throws IOError
Git.changed(pattern: string = "**/*", since: string = "HEAD", untracked: bool = false): string[] throws IOError
CodeIndex.definition(path: string, line: int, column: int): Location[] throws IOError
CodeIndex.rename(path: string, line: int, column: int, name: string): Patch throws IOError
```

```types
type Change = { path: string, index: string?, worktree: string?, untracked: bool, original: string? }
type Location = { path: string, line: int, column: int, version: string }
```

- Status distinguishes index and worktree changes, including conflicts and rename origins. Diff compares worktree to index by default. Staged diff compares index to HEAD. Handle an unborn HEAD as an empty tree. `changed` compares the current worktree to the named local revision, returning sorted present tracked file paths including rename destinations. Include untracked paths only on request. Never interpret a revision as command options.
- An adapter converts positions to its own coordinate system and verifies document versions. Definitions may be empty or ambiguous. A semantic rename only prepares a patch. Reject stale, incomplete or out-of-scope edits. No fallback to text replacement. A missing service returns `Unavailable`.

### Execute and verify

```api
Tool.run(args: string[], cwd: string = ".", timeoutMs: int = 30000): Run throws IOError
Tool.start(args: string[], cwd: string = "."): Process throws IOError
Process.waitForPort(port: int, timeoutMs: int = 30000): void throws IOError
Process.stop(): Run throws IOError
Project.verify(timeoutMs: int = 120000): Verification throws IOError
Project.test(targets: string[]? = null, timeoutMs: int = 120000): Tests throws IOError
Project.format(paths: string[], timeoutMs: int = 30000): Run throws IOError
Output.read(id: string, first: int = 1, count: int = 50): string throws IOError
```

```types
type Outcome = "passed" | "failed" | "timeout" | "unknown" | "skipped"
type Run = { command: string[], exitCode: int?, timedOut: bool, stdout: string, stderr: string, complete: bool }
type Verification = { commit: string, scoped: bool, files: int, tests: Tests }
type Tests = { status: Outcome, passed: int?, failed: int?, failures: Failure[], run: Run? }
type Failure = { name: string, path: string?, line: int?, message: string }
```

- Pass arguments as a vector. The tool handle pins the executable, argument policy, environment and child permissions. Working directories obey the same root rules. Host limits cap time and output. Avoid ambient credentials. An adapter that needs a shell for a project script must declare that requirement and obtain the corresponding execution grant.
- A successful launch returns a run even for nonzero status. `exitCode` is null if no exit code exists. A timeout ends the process tree and marks the result. Launch failure raises `IOError`. The stdout and stderr fields are separate opaque output IDs. `complete` describes capture, independent of presentation limits. Retrieve retained lines with `output.read(run.stderr)`. Expired or foreign IDs fail.
- Started processes belong to the invocation or interactive session. Stop remaining children on close, cancellation and failure. Readiness checks require an allowed loopback port associated with the child. Fail on early exit or if ownership cannot be established. A timeout does not imply readiness.
- Bind one approved project and adapter after discovery. Ambiguity returns candidates. The selected command is inspectable before execution through the host grant and recorded on the run. Calling `project.test()` requests the configured suite. Its default `targets: null` means all configured targets. Passing `project.test(targets: [])` launches nothing and returns `skipped`, zero counts, no failures and a null run. Never treat skipped as passed. Keep failed target discovery as an error instead of coalescing it to null. Unsupported targets fail without broadening the run. A timeout wins over test counts. A nonzero exit or reported failure means failed. Require affirmative evidence for passed. Missing counts are null. Unknown output yields unknown for a zero exit without other evidence.
- Formatting requires explicit write scope. Empty paths mean no invocation and a successful empty run with empty command and streams. Unsupported path restriction fails. Use the same path policy for spaces and leading dashes. A formatter may change existing work and has no implicit undo receipt.

## Toolkit roadmap after the numeric JIT experiment

1. Implement the read, search, versioned document and preview methods with a deterministic fixture. Exercise space-containing paths, Unicode, ignored directories and CRLF.
2. Add conditional writes, receipts and snapshot review against an isolated workspace. Test concurrent edits and unsupported atomicity before enabling writes in a live checkout.
3. Add local Git and one test adapter. Measure full task tokens, repair attempts and changed bytes. Add further language services, process management and project adapters on demonstrated demand.

The toolkit uses ordinary arrays, records, callbacks, handles and error propagation. No new keywords for shell commands, pipelines, Git or test runners. Keep numeric kernels in typed functions and pass their values directly. Network access, package installation, remote Git operations and a general shell are outside this initial coding toolkit.

## System monitoring, scheduling and SSH

The host selects the filesystem, sensor provider, executable and SSH destination. A task can request a method by declaring a handle. The CLI checks all requested methods before running the task. See the [runtime guide](runtime.md#system-toolkit) for the grants and backend limits.

```api
OS.info(): SystemInfo throws IOError
OS.disk(): Disk throws IOError
OS.memory(): Memory throws IOError
OS.uptime(): int throws IOError
OS.cpuTemperature(): Temperature throws IOError
Cron.plan(schedule: string): Schedule throws IOError
Cron.install(schedule: string): Schedule throws IOError
SSH.info(): SystemInfo throws IOError
SSH.disk(): Disk throws IOError
SSH.memory(): Memory throws IOError
SSH.uptime(): int throws IOError
SSH.cpuTemperature(): Temperature throws IOError
```

```types
type SystemInfo = { platform: string, architecture: string, parallelism: int }
type Memory = { totalBytes: int, availableBytes: int, usedBytes: int }
type Disk = { totalBytes: int, freeBytes: int, availableBytes: int }
type Temperature = { available: bool, celsius: float64[], source: string }
type Schedule = { entry: string, installed: bool, changed: bool }
```

Use `availableBytes` when deciding whether a task has room to proceed. An empty temperature array means that the provider could not supply a reading. A plan only renders and validates a candidate entry. Only installation can report that the entry is present.
