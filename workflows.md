# Coding agent workflows

The priority order below is a hypothesis based on a coding loop. We have no usage telemetry yet. The last column links each job to the [proposed toolkit](toolkit.md). The [first runtime](runtime.md) implements literal search, explicit reads and typed numeric computation.

## Where agents spend effort

| Job | Typical failure or cost | Proposed toolkit behavior | Toolkit method |
| --- | --- | --- | --- |
| Locate the workspace | Wrong working directory or nested repository | Bind a root handle once and resolve paths relative to it | `repo.info` |
| Read project instructions | Miss a nested instruction file | List applicable files from root to target with scope | `repo.instructions` |
| Identify project commands | Guess npm, pnpm, cargo or a monorepo target | Show detected manifests and declared scripts with provenance, ask the caller to choose if ambiguous | `repo.projects` |
| Inspect existing changes | Confuse staged, unstaged and untracked files | Return all three states per path, including rename origins | `git.status` |
| Find relevant files | Different glob expansion, hidden files, ignored directories | One glob engine and explicit inclusion rules | `repo.files` |
| Search code | Shell escaping, regex metacharacters, too many hits | Literal search by default, optional regex, bounded match records | `repo.search` |
| Read surrounding code | Translate line numbers into sed or PowerShell offsets | One-based inclusive ranges, context windows and file version | `repo.lines` |
| Locate a definition | Same name in comments and unrelated scopes | Optional language server adapter with an explicit unavailable result | `code.definition` |
| Inspect config | jq unavailable, keys with dots, malformed JSON | JSON path segments and precise decode errors | `repo.json` |
| Edit one occurrence | sed differences, multiple matches, stale file | Require a unique match and a version check before applying | `file.replaceOnce` |
| Rename across files | Text replacement touches strings or generated code | Language server rename with a reviewable edit set | `code.rename` |
| Create or copy files | mkdir flags, overwrites and path traversal | Explicit parent creation and conflict policy, default fail if present | `writer.create / writer.copy` |
| Run a tool | Quoting, environment leakage and exit codes | Executable handle, argument array, working directory, timeout, separate output streams | `tool.run` |
| Run targeted tests | Runner-specific flags and massive logs | Adapter returns failures, counts, command and retained output reference | `project.test` |
| Start a dev server | Fixed sleeps, port races, orphan processes | Scoped process handle, readiness probe and cleanup | `tool.start` |
| Format changed files | Spaces in paths, deleted files and empty lists | Pass a typed path list to a formatter, empty means no work | `project.format` |
| Review the patch | Existing edits mixed with new edits | Diff against a task-start snapshot as well as the Git index | `repo.diffSinceStart` |
| Recover after a failed edit | Blanket restore discards user changes | Revert only recorded edits whose post-edit versions still match | `writer.undo` |

## First vertical slice

Start with search, read, edit, run and review. Support a host session which binds the approved handles once. Each submission is an implicit task. The host propagates an unhandled tool error as a structured failure. Saved programs make the parameters, needs and error propagation explicit. This session mode is a proposed addition. Standalone scripts still have no ambient access.

### 1. Find and inspect

```jialat
repo.search("parse(", inFiles: "src/**/*.ts", context: 2)
repo.lines("src/main.ts", 80, 130)
```

Return path, version, line, column and snippet. Use workspace-relative paths, forward slashes, UTF-8 byte offsets for edits and one-based display coordinates. Treat backslashes in native filenames without silently changing them. Honor repository ignores by default, exclude VCS internals and skip symlink traversal. Report skipped files. Cap rendered results and provide a cursor. Counts and transformations operate on the full query or fail explicitly if incomplete.

### 2. Propose a guarded edit

```jialat
let file = repo.read("src/main.ts")
let edit = file.replaceOnce("timeout = 500", "timeout = 1000")
edit.diff()
```

`writer.apply(edit)` requires a separate write grant. Zero or multiple matches fail. A stale version requires a fresh read. Preserve line endings and unrelated bytes. An editor adapter needs a conditional write primitive to guarantee conflict detection. A read followed by an unconditional rename has a race. Report unsupported guarantees. This is a text edit, so inspect the diff for accidental changes to comments or strings.

### 3. Verify and review

```jialat
project.test()
repo.diffSinceStart()
```

An adapter must expose the selected command. Missing or ambiguous runners return candidates. Running project code requires an execution grant even when reading the manifest was allowed. A failing test is a result with a nonzero status. Failure to launch is a tool error. Preserve raw output for inspection. Unrecognized formats fall back to bounded stdout and stderr with the exit status. Never infer success from an empty list of parsed failures.

### 4. Compose without shell quoting

```jialat
let paths = git.changed("**/*.ts", since: "HEAD")
project.format(paths)
```

Here changed means tracked, present files differing from HEAD in the working tree, including staged content still present. Untracked files require explicit inclusion. Preserve each path as a single argument, handle leading dashes according to the formatter, and skip empty batches. The formatter may touch pre-existing changes, so use the task edit set instead when the user asks to format only this task's edits.
