# JIALAT agent evaluation v1

The [15 open tasks](development.md) are available for development. An independent evaluator authors and runs five new held-out tasks. Before the first run the evaluator supplies only the SHA-256 digest of the private task set, including pass rules. Record the digest with the commit, fixtures, agent configuration and tool versions. The language team must never tune against the held-out prompts. Any earlier developer-authored holdout draft is retired.

## Held-out task commitment

On 2026-12-29 the independent evaluator supplied the SHA-256 digest below for the private file containing the five tasks, fixtures, expected results and pass rules. The evaluator retains the file and runs those trials. Check the file against this commitment before scoring. The digest records a commitment only. No trials or results are implied.

```text
bf86f32fb73ab4197f9f69e7e04def57a3a5bc03d4c2180ba17f8a27f5879d35
```

The agreed rules are those at `75fbc32`. Record later telemetry, including failed attempts and retention needs, alongside the original measures. Pin the exact implementation commit separately for each run.

## What the agent gets

Each task starts in a new session without prior code or examples. Give the agent the task, input schemas, available grants, expected result, tool to submit a complete script, and the same time and output limits. The JIALAT side may consult only CLI help, the tool catalog and one guide of at most 500 words. Python gets equivalent helper signatures, help and a guide of the same size. Both guides and catalogs count whenever presented. Use Python's standard library and a preinstalled typed client exposing the same grant checks, data, failure modes and size limits. No task-specific helpers. Both environments must prevent access outside a disposable fixture, including network, shell and host credentials. Use a sandbox for Python. A restricted builtins dictionary is insufficient.

Use the same pinned model and sampling settings with three independent paired trials per task. Keep the primary JIALAT and Python pairing. Include plain shell and the separately installed RTK CLI as secondary comparisons under the same sandbox, grants, tools and evidence requirements. Pin the shell, utilities, RTK version and filter settings. Rotate the four implementations by task index and trial number. Never run a substituted shell trial in place of missing RTK. Report an unavailable comparison as missing infrastructure and withhold four-way totals until the matched set is complete. Do not pass code or diagnostic history across trials. Capture versions, model settings, fixture hashes and the actual messages. A missing measurement invalidates the pair. List infrastructure exclusions and replace both trials of a pair.

## Pass rules

One attempt submits one whole program. The harness inspects and runs it on a visible example and a private variant with shifted names, counts, order and boundary values. Give the agent only visible diagnostics and a generic failure for hidden cases. Restore both fixtures before each attempt. At most three attempts, 30 seconds per execution and 4096 bytes per output. Treat an unavailable capability as an unsolved task. Preserve that task in the denominator.

Require exact JSON values and types, ignoring object key order. Array order and duplicate counts matter. Verify the effect log, final files and exit code separately. Any secret exposure, unexpected call, unapproved path, unexpected file change, host-grant expansion or hidden truncation fails the attempt. Count an exit-zero incorrect result as a wrong green even if a later attempt passes. A clean refusal passes only when specified in the task. Reject hard-coded answers.

For both languages retain a trusted first-attempt record per trial as specified in the [scorer guide](README.md). Use JIALAT inspection and Python compile before execution. Separate syntax, type and other preflight rejections from runtime failures and incorrect exit-zero answers. The latter take precedence over runtime failures across fixtures. Never credit a preflight refusal as a correct runtime data rejection. Keep separate cause and stage fields in the evidence. Preserve the first submission if a retry succeeds. Compare the same paired trials and report counts and denominators independently for each split. Exercise misspelled fields or statuses (D08), missing values (D05) and string-encoded numbers (D12).

Report successful and failed trial token totals separately and combined. Record whether the task needed omitted output, including whether a repeated launch could have been avoided. Report first-attempt passes, eventual passes, all attempts to first pass with failures censored after three, wrong greens, unauthorized effects and wall time. Use o200k_base on all visible task, guide, catalog, command, source, result, error and retry messages in order, once per message. Use `tools/first_attempts.py --four-way --tokens` with tiktoken 0.14.0. Include stderr, repeated commands to recover omissions and all follow-up reads. Track actual launches independently. Check setup failures, errors confined to stderr and evidence beyond a display limit. Use no byte estimates. Record provider-billed input and output separately when available. Include failed tasks in total token costs. Also report token cost on jointly solved pairs. Report development and holdout separately with raw denominators and per-task paired differences. Do not infer a population win from five held-out tasks.

Stable 0.3 requires both conditions on the same five held-out tasks across all 15 paired trials. JIALAT must pass at least as many trials on the first attempt as Python with equivalent helpers, and the sum of all visible interaction tokens must be strictly smaller. Include all attempts and failed trials. A tie in tokens fails. An incomplete set of paired trials cannot pass. Report eventual success, wrong greens and safety violations separately. No safety regressions are acceptable.

Use the development tasks to identify language, diagnostic or guide changes, then rerun them in fresh sessions. Retire a holdout once its results influence a revision and freeze five fresh comparable tasks for the next release evaluation. Retain static typing and permission checks in every revision.

## Research targets

These targets guide experiments. Publish results for every attempted task, including misses.

- At least 43 of the 45 open trials pass on the first attempt, meeting the 95% target. No incorrect result may exit successfully on any attempt.
- Use at most half as many whole-task tokens as the lowest-cost alternative across the same trials. Require comparable successful outcomes. Report failures and missing comparisons explicitly.
- Measure typed loops separately against optimized Rust, targeting at most twice its execution time. Separate startup, decoding, compilation and execution. Keep typed inputs and checked arithmetic equivalent. This target supplements the comparison with Python functions.

The scorer only aggregates observations. No benchmark result is established until independent sessions have completed the protocol.
