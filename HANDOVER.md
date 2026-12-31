# JIALAT development handover

Resume on `main`. The last implementation commit at this checkpoint is [632b2be](https://github.com/HainanZhao/jialat/commit/632b2be). It was pushed and the working tree was clean before this note. Use the latest main branch on the new machine. Keep any work added after this checkpoint.

**Next task — bounded streams and pagination.** Start with the growing-log benchmark below. Three of five P0 items in [plan.md](plan.md) were complete at handover. Intent-based tool discovery follows. P1 remains open.

## Start on the new machine

From a fresh checkout, read [AGENTS.md](AGENTS.md) for project rules, [docs/architecture.md](docs/architecture.md) for design choices and [runtime.md](runtime.md) for implemented behavior. [ROADMAP.md](ROADMAP.md) owns release gates.

Use Git, native build tools, Rust with rustfmt and Clippy, and Python 3.9+ for the local MCP fixtures. The checkpoint used Rust 1.101.0. These commands assume a POSIX shell and a trusted checkout.

```sh
git clone https://github.com/HainanZhao/jialat.git
cd jialat
git status -sb
git log -4 --oneline
cargo build --release --locked
./target/release/jialat inspect examples/lookup.jlt --module modules/issues.json --require-permissions
python3 -I -B tools/issues_server.py --related-binding > target/issues-binding.json
./target/release/jialat examples/lookup.jlt --module modules/issues.json --mcp target/issues-binding.json --allow issues.get --parallel-allow issues.get --args '{"ids":[12,999,27]}'
```

Expect two successes and one failure for ID 999 with code `ModuleError`. On Windows the binary is `target\release\jialat.exe`. See [build and verification](runtime.md#build-and-verify) for platform details and the optional local example suite, which also uses Node 22.18+.

Regenerate demo bindings locally because they contain absolute executable paths. Reconfigure host grants, private bindings and Git push access outside the repository. Build artifacts and private journals do not travel with a clone. If an earlier job may have changed external state, check its original receipt and reconcile with the provider before considering another run. A fresh journal cannot establish whether that call ran.

## What just shipped

| Commit | Behavior to preserve |
| --- | --- |
| `9f05877` | `ensure` requires a boolean. False stops execution even through a caller's catch. Earlier effects remain. Receipts summarize evaluated checks. |
| `c21e109` | Concurrent MCP methods require both grants and a host binding that classifies the method as `read` or `repeatableRead`. Discovery cannot grant authority. |
| `632b2be` | [Batch lookup](examples/lookup.jlt) uses exhaustive `match attempt` in a direct MCP `parallelMap` callback. Store outcomes as named variants. Ordinary maps still stop on error. |

The batch fixture exercised 100 lookups across two pages with repeated IDs. It reported 98 successes and two confirmed tool errors at the page boundary. A dropped reply remains terminal and unknown. The journal's `lastParallel` covers only the most recent group. See [MCP regression tests](tests/cli/mcp.rs).

## First work session

1. Read [src/logs.rs](src/logs.rs), [examples/log.jlt](examples/log.jlt) and the log tests in [tests/cli.rs](tests/cli.rs). Current log paging reopens and screens up to 16 MiB per call and checks the consumed prefix. Measure repeated reads of an appending log before changing this behavior.
2. Write a JIALAT workload that follows `next` through `after`. Compare ordered lines, peak memory and elapsed time with an independent reference. Cover CRLF, split lines, rotation, edited prefixes, oversized lines and blocked content beyond the first page. Preserve whole-snapshot privacy checks.
3. Extend the same bounded approach to typed API pages. Test cursor cycles and byte, item, page, call and time limits. Fail or report explicit incompleteness with a safe continuation. Existing MCP discovery pagination in [src/mcp.rs](src/mcp.rs) is separate from tool-result pagination.

## Working agreement and release status

Keep JIALAT a statically typed language for verifiable, controlled agent execution. Use JIALAT for scripting and repository automation. Keep independent reference answers, privacy tests and benchmark baselines independent. Preserve the source privacy policy in AGENTS.md. Keep private data and machine-specific details out of public commits.

Run the local checks in AGENTS.md before committing. Push tested units to `main` and continue development without waiting for remote CI. At this checkpoint the local macOS run passed 288 Rust tests and 135 Python tests, with one ignored benchmark and one skipped test. All 26 local examples, formatting, Clippy and unsigned packaging passed. The optional loopback SSH test was omitted.

**Release status remains unverified.** Linux and Windows were not verified locally. Check exact-commit CI and all stable 0.3 gates before claiming readiness. Keep held-back trials for the release candidate.
