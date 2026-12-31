# JIALAT architecture

JIALAT 0.2 is a statically typed scripting language with an embedded toolkit. An agent writes the dependencies between operations once. The compiler derives the required access, the host supplies resources, and the runtime carries intermediate values from one operation to the next. The model receives the script's final result or a diagnostic.

This document records the choices behind the current implementation. The [runtime guide](../runtime.md) covers commands and limits. The [roadmap](../ROADMAP.md) tracks proposed features and release gates.

## One invocation across three providers

The [handoff script](../examples/handoff.jlt) answers “Who owns issue 12, and which builds for that component failed?” Its three methods share the [Release contract](../modules/release.json). The host routes them to three local Model Context Protocol (MCP) services.

```text
Agent supplies handoff.jlt and id = 12
                  |
       Parse and check against Release
                  |
       Authorize all three methods  <---- Host grants and provider bindings
                  |
           release.issue(12)
                  |
       Extract component "Parser"
             /           \
      release.owner    release.builds
             \           /
           Join named results
                  |
       Select failed build IDs
                  |
       {"failed":[82],"id":12,"team":"compiler"}
```

The issue lookup must finish before either downstream request can start. The two downstream services each receive only the component name. The script keeps the full records out of the conversation. One submission still incurs three tool calls, plus provider startup and discovery. This is why we measure [whole tasks](../bench/agents/README.md), including discovery, diagnostics and retries.

To see the boundary without starting any provider, run this from a checkout.

```sh
jialat inspect examples/handoff.jlt --module modules/release.json --require-permissions
```

The report names all three methods under `permissions.required`, only `release.builds` and `release.owner` under `parallel`, and a result with `failed: int[]`, `id: int` and `team: string`. The [offline demo](../README.md#one-script-across-three-mcp-servers) runs the same source.

## Language and execution

### One checker serves every entry point

Saved scripts, named tasks and inline expressions share the [parser](../src/syntax.rs) and [checker](../src/check.rs). Imports expand types and functions from a host-selected directory. The checker resolves local names to frame slots and builds a contract containing types, propagated errors, reachable operations, possible destinations and execution choices for loops.

Named parameters carry explicit types. Local bindings and results use inference. A task can use conventional handles directly or use `needs` to bind specific names. The checker follows helpers, callbacks, error paths and untaken branches. A misspelled field or denied method in a later branch can therefore stop an earlier write. The cost is conservative authorization even when a particular input would skip that branch.

| Entry point | What the caller learns or does |
| --- | --- |
| `tools` | Discover names, then request individual signatures and record fields. |
| `inspect`, `explain`, `schema` | Examine the checked program, its possible effects or its JSON interface offline. |
| `plan` | Bind a checked program to arguments, runtime, resources, policies and limits. Optional pinned reads take screened snapshots. |
| `jialat file.jlt` | Check, authorize and run directly. Hosts can require a matching approval and a journal. |

The [built-in catalog](../src/catalog.rs) supplies signatures, defaults, effect categories and output path positions. The [permission checker](../src/permissions.rs) maps local handles back to canonical methods. A `permissions` header restricts the program. Resource flags such as `--root` and host policy such as `--allow` determine actual access.

### Rust runtime with selective Cranelift compilation

Rust builds a standalone executable for each platform. Ownership keeps the backing buffers alive while native code borrows them, and the runtime can call platform APIs directly. The embedded filesystem, search and JSON implementations give core scripts consistent behavior with an empty `PATH`. Git, SSH, test programs and external providers still need host-supplied executables.

The [interpreter](../src/runtime.rs) runs control flow and dispatches tools. It can execute specialized loops over contiguous numeric buffers and [record columns](../src/rows.rs). Eligible floating-point functions and reductions use [Cranelift](../src/jit.rs) on demand. Native kernels receive scalar or read-only buffer slots and a writable step counter. Tool access stays in the runtime.

We chose Cranelift to keep first-use compilation practical in short-lived CLI processes. Linking it into the executable increases distribution size and removes the need for a compiler installation on the target machine. A simple file lookup skips compilation entirely. A prepared program can reuse compiled code. Each invocation receives fresh inputs, grants and budgets.

Maintaining several execution paths means testing equivalent bounds, overflow, finite results, iteration budgets and floating-point order. Inspect [latency.jlt](../examples/latency.jlt) to see the compiled `excessDelay` function. The [loop benchmarks](../bench/loops/README.md) measure how computation and data layout affect the result.

## Integrations and trust

### MCP in two directions

| Role | Boundary and trade-off |
| --- | --- |
| JIALAT calls providers | A host selects routes and [imports schemas](../src/mcp/import.rs) using discovery only. One reviewed typed contract can span multiple providers. The [client](../src/mcp.rs) starts a fresh stdio process per call, checks the live schema, dispatches once and validates the structured reply. Fresh processes cost startup time and keep provider state out of the next call. |
| An agent calls JIALAT | The [stdio server](../src/server.rs) owns the workspace, allow list and limits. It retains pending plans per connection and launches a fresh isolated child for execution. An optional [publication host](../src/control/publication.rs) can write one complete, screened JSON result to a fixed destination and expose its receipt. |

The built-in server exposes a restricted read profile. Use the host-controlled CLI for a script that calls external MCP providers. The provider contract describes data shapes. The host records [effect contracts](../runtime.md#effect-contracts) in the approval-bound configuration. Only host-classified reads qualify for concurrent MCP dispatch. Provider discovery cannot grant that authority. [Client setup and request flow](../integrations/README.md)

### Explicit concurrency

Statements run in order. A `parallel` block joins independent reads into a named record. `parallelMap` applies one checked read per input and preserves input order. The [runtime prepares the group](../src/runtime/concurrent.rs) before launching bounded [worker threads](../src/parallel.rs). It checks call and process allowances, shares the deadline and memory policy, and requires a separate `--parallel-allow` grant for concurrent MCP methods.

On failure the queue stops admitting work. Calls already dispatched may finish. The runner joins workers and withholds partial answers. A missing reply after dispatch is `unknown`, so another agent must reconcile it before considering a retry. Receipts carry the latest group's per-call states in source or input order. The current design supports scoped reads with a join point. It has no general-purpose async executor or detached tasks.

### Data crossing the boundary

- **Input.** Typed arguments and [piped input](../src/interop.rs) let other programs feed the runner directly. Piped text, JSON, JSON Lines and CSV use a bounded UTF-8 snapshot. The HTTP client reads host-named routes with bounded responses. Typed decoding checks external data before the script uses its fields.
- **Privacy.** The [privacy layer](../src/privacy.rs) screens inputs and tracks [value origins](../src/privacy/source.rs) through transformations. Recognized source allows password literals by default. Strict mode extends password screening to source. Private keys and known token formats remain protected across file types. Pattern checks can miss sensitive data, so workspace selection still matters.
- **Completeness.** A search preview reports exclusions. Exact counts and iteration reject incomplete searches. A script can explicitly use a screened summary when visible matches are sufficient. This prevents a skipped file from quietly turning into a zero-match result.
- **Output.** The runtime computes on typed values before rendering the answer. The [schema generator](../src/schema.rs) describes ordinary previews, compact tables or exact JSON. `--exact` fails when the complete answer exceeds the byte budget. [Retained command output](../src/retained.rs) is a separate opt-in store for revisiting screened streams.

### Isolation and budgets

Direct execution targets reviewed scripts on trusted workspaces. Host-selected programs and providers run with the account's OS permissions. A method grant limits what JIALAT can request. The host supplies containment for external executables.

The experimental [read-only isolation profile](../src/isolate.rs) uses a macOS sandbox, Linux Landlock and seccomp, or a Windows AppContainer worker with [brokered repository access](../src/isolate/broker.rs). It fails if the required backend is unavailable. It excludes provider calls, HTTP, journals and parallel groups. Source processing and grant setup occur before isolated evaluation.

The [watchdog](../src/limits.rs) enforces configured deadlines and samples peak memory. Sampling can overshoot. Ordinary child processes have separate memory usage. The [process supervisor](../src/process.rs) manages process trees with Unix process groups and Windows Job Objects. See [run limits](../runtime.md#bound-a-run) for exact scope.

## Approval, state and recovery

Direct scripts can handle live conflicts with `catch`. Approved runs also preflight known output names and check the plan fingerprint. Computed destinations and changing inputs limit what a static plan can predict. Hosts can require static writes or pin supported reads. A plan ID identifies an invocation. The host makes the approval decision.

For example, a competing writer can create a destination after preflight. The [filesystem toolkit](../src/toolkit.rs) stages and syncs the complete file, then links it into place with exclusive creation. That protects an existing file even in a race. It requires hard-link support and gives each file its own commit point. A later failure can leave earlier writes in place.

| State | Lifetime and recovery rule |
| --- | --- |
| Program values and compiled functions | Local to the runner. Ordinary CLI runs leave no task journal. |
| Pending MCP plans | Connection-local. Execution consumes the plan. Disconnect discards the cache. |
| [Journal reservations and receipts](../src/control.rs) | The host reserves a request before effects and records the outcome before replying. Reservations persist until the host retires the journal. An interrupted reservation requires reconciliation. |
| [Saved answers](../src/control/answers.rs) | Optional screened answers expire independently, after eight hours by default. Expiry, quota exhaustion or an oversized answer can leave a completed receipt with no recoverable answer. |
| [Workflow checkpoints](../src/control/workflow.rs) | A successful intermediate step returns `true` and commits remaining step, call and launch budgets. Resume rechecks pending steps and skips completed ones. Deadline and memory limits apply per runner invocation. |

The journal prevents duplicate starts under the same reservation in an intact store. A provider may commit a change before its reply is lost. The host must protect the journal and reconcile uncertain effects with the external system. Plain `resume` retrieves a saved answer. `workflow resume` continues a paused sequence. [Recovery and cleanup](../runtime.md#approve-and-recover-a-task)
