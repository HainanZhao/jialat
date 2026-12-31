# Agent language plan

An agent should be able to discover a few tools, compose a task, verify the outcome and recover after interruption without guessing which calls ran. Use the [three-service handoff](examples/handoff.jlt) as the small example and a paginated batch of issues as the next workload.

[Runtime behavior](runtime.md) documents current support. The [roadmap](ROADMAP.md) owns platform checks and release gates. A checked item here means the language feature has an implementation and local tests.

## P0 · Make one script dependable

- [x] **Success conditions.** Check `ensure` operands before execution. Expose possible lines in inspection and plans. Stop on false even through a caller's catch. Record counts and the failing line without recording inputs. Exercise skipped branches, loops and writes on both sides of a check.
- [x] **Effect contracts.** Report [host-reviewed effects](runtime.md#effect-contracts) through helpers and modules. Treat unknown provider behavior conservatively. Reject concurrent MCP calls without a read declaration and both grants before dispatch. A repeatability declaration alone never authorizes replay.
- [ ] **First-class results.** Add a checked result type and an explicit way to collect recoverable failures in `parallelMap`. Require exhaustive handling. Preserve input order and distinguish success, known failure, cancellation and unknown completion. Keep unknown completion terminal with receipt evidence. Never turn permission, privacy, verification or budget failures into ordinary values.
- [ ] **Bounded streams and pagination.** Process logs incrementally and follow typed API cursors under byte, item, page, call and time limits. Detect repeated cursors. Return explicit incomplete status and safe continuation information or fail. Compare peak memory and ordered results against a reference scan.
- [ ] **Discovery by intent.** Extend catalog and signature lookup to rank allowed tools by task description. Return a small set of signatures, effects and required grants. Test ambiguous names and denied methods in a 100-tool catalog and measure tokens through the first correct run.

### Next fixture for first-class results

Use the local issue provider and run a batch with one worker first, then with multiple workers. Keep ordinary `parallelMap` fail-fast. Make collection explicit.

| Case | Expected behavior |
| --- | --- |
| Existing, missing, existing issue | Keep three ordered results. Expose a typed failure for the missing issue only after a valid error reply and clean provider exit. Withhold provider text. |
| Provider drops a reply after dispatch | Stop, mark that call unknown and report any cancelled siblings. No catch, loop or resume can issue the call again. |
| Malformed reply, trailing output or blocked content | Stop without exposing the payload or converting it to a recoverable missing issue. |
| Unhandled failed element | Reject the script before dispatch. Check the provider log for zero calls. |

Compare the provider log with the receipt for every case. Each dispatched input should appear exactly once.

## P1 · Reuse and verify tasks

- [ ] **Typed workflow handoff.** Validate one step's output against the next step's input before dispatch. Bind saved results to schema and source versions. Test restart, expiration and incompatible edits without repeating a completed step.
- [ ] **Data-flow permissions.** Extend privacy tracking to derived values, branches and outbound tool arguments. Test forbidden transfers through transformations and control flow alongside permitted local computation.
- [ ] **Repairable diagnostics.** Extend existing type suggestions with machine-applicable edits for unambiguous errors. Recheck offline and require fresh approval for changed plans. Measure first-repair success and total tokens. Never auto-execute a repair.
- [ ] **Reusable task packages.** Bundle typed entry points, pinned dependencies and permission manifests. Verify offline resolution, detect drift and reject implicit grants.
- [ ] **Testing and mocks.** Bind typed fixtures to tool contracts without live access. Simulate timeouts, partial pages and ambiguous completion. Assert dispatch counts, ordering and receipts against local providers.

## P2 · Embed and reuse the runtime

- [ ] **Embedding.** Expose check, plan, execute and receipt lookup through a versioned host API. Run the same fixtures through the CLI and embedded host with equivalent grants and budgets.
- [ ] **Persistent sessions.** Cache validated code and schemas with explicit invalidation and eviction. Isolate grants, values, budgets and journals between requests. Test stale schemas, cancellation and cross-session leakage before enabling reuse.
