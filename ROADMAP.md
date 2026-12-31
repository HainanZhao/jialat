# JIALAT implementation plan

The target is the [language proposal](language.md) and [toolkit catalog](toolkit.md). This is a dependency order. Version numbers mark milestones. A capability is shipped only when its source form, inspection, execution, error cases and documentation agree.

## Production checklist

The first supported release targets reviewed scripts on trusted workspaces.
A host must control source approval, CLI grants, arguments and external
programs. Keep untrusted scripts and multi-tenant execution out of scope
until there is separate OS isolation. Treat cron installation and remote
SSH as experimental until their integration tests pass on disposable hosts.

### Agent execution and recovery

See the [agent language plan](plan.md) for feature order and acceptance tests. The release gates below still apply.

- [x] Discover methods by group, then load a signature or type on demand. Ship a [short agent guide](integrations/agent.md).
- [x] Bind host approval to an invocation and conservatively report reachable operations. Record attempt counts and recover completed answers by request ID on Linux, macOS and Windows.
- [x] Check ordered workflows before execution. Preserve remaining budgets across checkpoints, skip completed steps and block uncertain or failed attempts.
- [x] Add an opt-in, read-only OS isolation mode and a [stdio server](integrations/README.md) for Codex, Claude Code and other MCP clients.
- [x] Pin the registered MCP workspace, bind typed arguments over stdio, support legacy and per-request discovery, and let the host lower isolation budgets.
- [x] Preview concrete output, Git and cron destinations, mark dynamic and external targets, validate pending output names and optionally pin bounded repository reads.
- [x] Check possible destinations in approved runs and pending workflow steps. Let direct scripts handle live destination conflicts with normal error handling.
- [x] Recheck pending source and pinned reads on resume. Recover completed steps from receipts after their inputs are consumed.
- [x] Describe preview and compact results in the CLI schema. Offer exact JSON within a byte budget and record completed effects when the answer exceeds it.
- [x] Let an MCP host authorize a single fixed JSON publication and recover its receipt by request ID.
- [x] Expire saved answers independently, cap their total size and preserve reservations. Support metadata-only journals and explicit cleanup.
- [x] Create owner-only journals with a single CLI command and document rotation that preserves outstanding requests.
- [x] Test protected Windows journal creation, recovery, concurrent starts and process interruption on native runners.
- [x] Exercise journal quota, disk exhaustion before and after a reservation, replay refusal and remount on a [disposable macOS volume](bench/journal/check.py).
- [ ] Extend storage fault tests to Linux and Windows volumes and exercise abrupt power loss.
- [x] Implement an experimental Windows AppContainer worker with host-mediated repository reads, bounded pipes and explicit token checks.
- [ ] Verify containment across Windows editions and a wider Linux kernel matrix before offering isolation on all hosts.
- [ ] Support isolated execution of explicitly configured external programs with operating-system capability boundaries.
- [ ] Complete the [prepared CLI comparison](bench/competition/README.md) when a verified Husk release and task programs are available. Measure discovery and recovery in independent whole-agent trials.

### Completed safeguards

- [x] Reject duplicate JSON keys before projection. Check intermediate floating-point results and charge native loops against the same iteration budget as tasks.
- [x] Manage tool, Git, SSH, cron and test process trees with Unix process groups and Windows Job Objects.
- [x] Restrict child environments, withhold partial captures and limit text expansion and serialized diagnostics.
- [x] Publish complete files without overwriting concurrent writers. Exercise failed writes and competing processes.
- [x] Separate metadata and text waits. Test timeout, late creation, protected files and denied grants.
- [x] Test extracted unsigned candidates and audit locked dependencies in [CI](.github/workflows/check.yml).
- [x] Produce unsigned build records with checked source and artifact hashes. Reject mismatched release tags and dirty tagged builds.
- [x] Apply a host deadline and optional peak resident memory checks on macOS, Linux and Windows. Exercise nested allocations and prevent later writes after a budget failure.
- [x] Bound expanded type sizes across statements. Report machine-readable checker errors with locations, mismatched types and targeted suggestions.
- [x] Identify the experimental CPU temperature, SSH and cron methods in the CLI, discovery output and runtime guide.

### Release plan for stable 0.3

Every gate must pass on the same commit. Record the command and the result for each one. A missed gate blocks the release. Never lower a gate to pass it.

| Work | Gate |
| --- | --- |
| **1. First attempts.** Fix the causes found in the pilot: early returns, reserved type names and growing an array in a loop. | At least 95% of open-task trials pass on the first attempt. No wrong answer exits with status 0. |
| **2. Comparison with Python.** Run paired trials on the open tasks, then the five held-back tasks. | The [0.3 criteria](#stable-03-release-criteria): at least equal first-attempt success and strictly fewer total tokens. |
| **3. Loop speed.** Resolve local slots, use record columns and optimize numeric loops, line filtering and grouped totals. | Each typed loop beats the same loop inside a Python function at 1,000, 100,000 and 1,000,000 items. Results and errors match the interpreter on generated inputs. |
| **4. Secret screening.** Cut refusals of ordinary source. | Keep planted passwords visible in source by default and blocked in strict mode. Block all other protected fixtures. Refuse fewer than 0.5% of files per language on pinned and unseen samples. |
| **5. Run limits and robustness.** Monitor memory on Windows. Measure deadline and memory overshoot under load. Generate malformed source, deep records and rotated files. | Every failure is a controlled error, never a crash, a hang or a partial answer. Limits work on all three platforms, with overshoot documented. |
| **6. Scope.** Mark cron, SSH and CPU temperature as experimental in the CLI, `jialat tools` and the guide. | No stability promise covers them. Their operations stay ungranted by default. |
| **7. Packaging.** Install with one shell command from [install.sh](install.sh) on macOS and Linux, and [install.ps1](install.ps1) on Windows. Both provide `jialat` and the short name `jlt`. Build the archives from a tag, with checksums, build provenance and dependency notices. | Install, upgrade and rollback pass on clean runners, including an older Linux distribution. The archive matches its checksum and provenance. |
| **8. Release candidate.** Freeze the commit and refresh every published measurement. | All CI jobs pass for the exact commit. The project owner approves the release. |

Items 1, 3, 4, 5, 6 and 7 can proceed in parallel. Run the held-back tasks once, on the release candidate. If they lead to a change, replace them before the next attempt.

One proposal can now cover several files. The open task D09 needs it, so gate 1 could not pass without it.

Not required for 0.3: retained output, imports, authenticated MCP servers, new scheduling backends and OS code-signing certificates.

### Agent workflow progress

- [x] Resume paged logs across calls. Reject stale cursors and protect unfinished lines.
- [x] Wait for a published exit code, report selected failure evidence and retain the actual outcome on unfamiliar logs. Compare [saved scripts](bench/tasks/jobs) with a shell filter and a log tail.
- [x] Bound repeated reads, waits and child launches across the run. Keep cancellation distinct from a failed build.
- [ ] Measure repeated follow-ups on growing logs. Reduce the cost of rescanning a large snapshot while preserving privacy and rotation checks.
- [x] Report benchmark refusals, diagnostic tokens and incomplete workflow comparisons. Use structured tokenizer metadata that JIALAT can read under the default privacy policy.

## 0.1 · Native core — delivered

- [x] Standalone CLI, source parser, check before execution, method grants and bounded output.
- [x] Cranelift float64 kernels over contiguous buffers and native literal search.
- [x] Run compute, find and latency examples with an empty PATH.
- [x] Run native acceptance tests on Linux, Windows and macOS in the [CI workflow](.github/workflows/check.yml).

## 0.2 · Task language and reports — implemented

Build a complete path from typed data through local computation to an explicitly granted output. Keep numeric kernels on Cranelift and control flow that orchestrates tools in the task interpreter.

- [x] Checked int arithmetic, booleans, comparisons, short-circuit logic, typed reassignment and defaults.
- [x] Branches, loops and local scope. Reject shadowing and inspect every branch before opening any directory.
- [x] Typed arrays, indexing, projections and filtered comprehensions. Preserve contiguous float64 buffers when calling the JIT.
- [x] Named records with defaults, field access and strict JSON decoding with error paths.
- [x] File listing, JSON encoding, distinct ReadDir and WriteDir bindings and exclusive JSON creation.
- [x] Run the unmodified report example. Prove an existing output survives, a missing grant prevents reads and a filtered report uses all files.

- [x] Compile eligible float64 comprehension sums and counts to a single loop. Check results against materialized arrays and compare real CLI calls with Python and TypeScript.

## System toolkit track

- [x] 0.2 provides local system info, volume capacity and CPU temperature with explicit availability. The host selects the volume and optional sensor file.
- [x] 0.2 separates cron previews from installation. Require a host-approved program and schedule, refuse unreadable existing tables and test idempotence on a fake crontab.
- [x] 0.2 supports SSH system, disk, memory, uptime and temperature queries via a host-provided client and alias. Validate response types and exercise all five operations against an isolated OpenSSH server, including disconnect and unknown-host errors.
- [ ] Test Linux sensors and disk capacity on hardware. Add native Windows providers where available. Measure compatibility with quotas, removable volumes and missing sensors.
- [ ] Add scheduling backends for launchd and Windows Task Scheduler. Design owned job IDs, conditional updates and removal. Exercise first-use, conflicting changes, timezone changes and failures on disposable hosts.
- [ ] Add scoped SSH file transfers after independent host testing. Keep credential selection, network policy and host verification in the host.

## 0.3 · Reusable typed code

- [x] Checked helpers, named arguments, private result inference, early returns and transitive handle checks.
- [x] Tagged alternatives, exhaustive match, interpolation, nullable types, parameter narrowing, optional access and coalescing.
- [x] Built-in error categories with propagation, catch and explicit throw in guards. Exercise input.jlt and the error-recovery example.
- [x] Generate machine-readable input and result schemas including nested records, defaults and tagged cases.
- [x] Import acyclic libraries of functions and types from a host-selected directory. Reject conflicting declarations.
- [ ] Add selective exports and user-defined error categories.

### Type checking for 0.3

- [x] Check named string choices, including `Tests.status`, during inspection and JSON decoding. Reject impossible comparisons and require exhaustive matches.
- [x] Narrow a checked local until a reachable reassignment invalidates the check. Cover branch joins and loop iterations.
- [x] Add typed maps with string or integer keys and nullable lookup for missing keys.
- [x] Infer callback parameter types from the collection and check every callback body for `map`, `filter` and `sortBy`. Apply the same element type rules to comprehensions and callbacks. Defer user-defined generics until the evaluation demonstrates a need.

Keep named parameters explicitly typed and require decoding before typed use of `Json`. Fix inference, diagnostics or documentation when an agent struggles. Preserve strict type checks.

### Stable 0.3 release criteria

- [ ] Compare JIALAT with Python using equivalent helpers, permissions and output limits. Freeze the prompts and pass rules before testing. Use 15 development tasks to improve the language, diagnostics and guide.
- [ ] [Classify failed first attempts](bench/agents/README.md) in both languages. Distinguish rejection before execution, runtime failure and incorrect results with exit code zero. Track type errors separately from syntax and permission errors.
- [ ] Compare plain shell and RTK on the same tasks as secondary baselines. Count complete transcripts, including repeated commands and failed attempts, with the [four-way scorer](bench/agents/README.md#four-way-comparison-and-whole-task-tokens).
- [ ] Reserve five tasks for release evaluation. Run three paired trials per task with fresh sessions of the same model. Check answers and effects independently of exit status. Replace any held-out tasks used to guide revisions.
- [ ] Across all 15 held-out trials per language, **match or exceed Python’s first-try success rate and use strictly fewer total tokens**. Count all visible messages with `o200k_base`, including instructions, tool help, source, commands, output, errors and retries. Include failed trials. A token tie or an incomplete comparison blocks stable 0.3.

## 0.4 · Data and numeric coverage

Nested arrays, bounds checks and nullable lookup are implemented. Extend type checking to bytes and fixed-width numbers. Lower checked integers and indexing to Cranelift with defined traps. Add function calls, loop cancellation and explicit fallback diagnostics. Compare results against a reference evaluator on boundary values, NaNs, overflows, empty arrays and mixed workloads. Benchmark cold and repeated execution before adding persistent caching or AOT builds.

## 0.5 · Portable toolkit

- [x] Workspace discovery, instructions, ranged text, JSON key lookup, regex, read-only Git operations, fixed program execution and grouped JSON output.
- [x] Enforce method restrictions and source review pins. Block protected credential paths and detected sensitive data before projection or output.
- [x] Run changed.jlt with a restricted project runner. Skip empty targets and handle spaces, Unicode and leading dashes. Stop timed-out tool process groups on Unix.
- [x] Capture complete screened command output in an opt-in private store and page it without replay. Use the journal's owner-only ACL checks on Windows.
- [ ] Add cancellation and project formatting. Keep external programs explicit.

## 0.6 · Editing and recovery

- [x] Plan an exact replacement against HEAD, publish it as an isolated Git proposal and withdraw it conditionally. Test concurrent proposals, stale receipts and dirty worktrees.
- [x] Run a fixed test suite against the proposed commit in a private temporary directory. Check receipts before and after tests, cover withdrawal during execution and exercise timeout cleanup.
- [x] Promote an approved proposal to a fresh branch without changing the checkout. Guard undo with a separate receipt and refuse active or changed branches.
- [x] Support explicit test inputs for focused proposal checks. Reject missing inputs, protected files and selections that omit a changed path. Report the exported file count and whether the host narrowed the suite.
- [ ] Implement versioned documents, patch planning, checked apply, receipts, undo, snapshots and optional language services. Require conditional update support for guarded writes. Test a stale edit, overlap, denied paths and a failed test after writing. Run the full edit and recovery flow in proposals/verify.jlt against a disposable checkout. New-file creation in 0.2 does not imply support for overwrites or transactions.

## 0.7 · Extension host and MCP

- [x] Load one typed [module contract](modules.md) in the Rust CLI. Check permissions, host routes and the pinned contract before execution.
- [x] Verify live local stdio calls with two independent providers. Cover paginated discovery, stale schemas, denied calls, malformed and oversized responses, sensitive inputs and results, timeout and lost replies.
- [x] Route one typed contract across several stdio providers. Check a 100-method catalog and compose dependent calls in one script.
- [x] Import selected MCP schemas from trusted stdio providers and run the [three-service handoff](examples/handoff.jlt) serially or concurrently.
- [x] Decode typed JSON and JSON Lines from a pipe, read CSV and text, and fetch host-bound HTTP routes with ordered parallel batches.
- [x] Run independent file, web and host-approved MCP reads in typed parallel blocks with shared budgets, cancellation and per-call outcomes.
- [ ] Test interoperability with external SDK servers. Add multi-module loading, persistent sessions and host-managed authentication. Keep credential values outside programs and output.
- [x] Add ordered `parallelMap` for direct workspace, web and approved MCP reads over typed lists.
- [ ] Extend bounded concurrency to multi-statement callbacks. Add binary streams, incremental decoding and additional HTTP methods.

## 0.8 · Agent UX and release gates

- [ ] Review [retained output](results.md#proposed-retained-command-output) after the privacy design. Preserve completed process status and failure evidence, then verify scoped reads without replay before enabling compact defaults.

Add source spans, stable diagnostic codes, machine-readable fixes, a formatter, editor support, retained result references, grouped previews and a session worker. Verify expiry and isolation across sessions. Add OS isolation and resource budgets before accepting untrusted code. Package and test signed releases on clean hosts. Track first-pass correctness, full workflow tokens, time to first result, resident memory and binary size against equivalent Python and native baselines.

## Checks for every milestone

Run Rust formatting, warning-free Clippy, release integration tests with an empty PATH, the Python design tests and the packaged acceptance driver. Record which architectures were executed separately from which were built. Preserve the single declaration keyword, inspectability before effects, deterministic semantics and refusal to silently widen permissions.

## Found by using JIALAT ourselves

[tools/prepush.jlt](tools/prepush.jlt) checks documents and scripts for local paths and broken links. Writing it showed these gaps.

- [x] Visit every search match in a loop. Before, a search could only be counted or returned.
- [x] Name the skipped files when a search is incomplete.
- [x] Return a search preview alongside other fields with the same totals and exclusions.
- [x] Skip invalid UTF-8 in previews and reject incomplete counts and iteration.
- [x] List skipped paths, categories and available line numbers as typed data. Count protected paths without naming them.
- [x] Keep narrow searches complete when unrelated protected files are present.
- [x] Preserve source origin when agents join lines and format search hits. Avoid hashing each line and allocating a trimmed copy inside eligible loops.
- [x] Read files that pin `tiktoken` or compare and pass variables with secret-like names.
- [ ] Accept inline code in Markdown that assigns a secret-like name from a call.
- [x] Look up a type by name with `jialat tools Hit`.
- [x] Honor repository-local Git exclusions when scanning the working checkout.
- [x] Page through open items with `jialat tools/roadmap.jlt --root . --args '{"offset":5,"limit":5}'`. Use [skip and take](runtime.md#array-operations) together.
- [x] Resolve relative Markdown links inside the root in the pre-push script and report links that escape it.
