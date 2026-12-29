# First-attempt outcomes

Read the [open prompts and pass rules](development.md) and [evaluation protocol](protocol.md) before collecting observations.

Use `python3 -B tools/first_attempts.py < first-attempts.jsonl` to score observations from the evaluation harness. This tool does not run submissions or decide whether to release. The [release criteria](../../ROADMAP.md#stable-03-release-criteria) also require token measurements across all attempts.

Give both languages the same fixtures and equivalent typed helpers. Check JIALAT with `jialat inspect` and Python with its built-in `compile` before running the code. Record the exact commands and compiler versions. Python annotations alone do not enforce types. Report any comparison with an optional Python type checker separately.

## Input

Supply one JSON object per first submission. Keep records in the harness, separate from program output. The following pair illustrates the format with synthetic data.

```jsonl
{"task":"D08","trial":1,"attempt":1,"language":"jialat","check":"type","runs":[],"retries":[{"check":"accepted","runs":[{"correct":true,"exitCode":0},{"correct":true,"exitCode":0}]}]}
{"task":"D08","trial":1,"attempt":1,"language":"python","check":"accepted","runs":[{"correct":true,"exitCode":0},{"correct":false,"exitCode":0}],"retries":[]}
```

Pair trials 1–3 for each of D01–D15 and H01–H05. Exclude infrastructure failures and rerun both sides of the affected pair. An incomplete set of pairs cannot qualify a release. Report development and held-out results separately.

## Scoring

| Outcome | Evidence |
| --- | --- |
| `beforeRun` | Preflight rejected the script. Record `syntax`, `type` or `other` (including authorization) with no runs. |
| `runtime` | A fixture failed after launch with a nonzero status, including a harness-terminated timeout recorded as −1. |
| `wrongZero` | A fixture failed the oracle despite a process exit of zero. This takes precedence over a runtime failure on the other fixture. |
| `passed` | Both fixtures satisfied their oracles. A required refusal can pass with a nonzero exit. |

For an accepted submission, record both fixtures in visible then hidden order. The trusted oracle checks exit status, exact values and types, effects, and privacy. Do not infer correctness from stdout or exit status alone. Keep evidence for each fixture and report every incorrect first attempt, even if a retry succeeds. A larger number of preflight rejections alone does not establish better typing. Inspect the reason and compare first-try successes and wrong answers as well.

## Attempts and eventual outcomes

After an unsuccessful first submission, supply `retries` in execution order. Each entry contains just `check` and `runs` with the same oracle rules. Use `[]` to record a terminal failure with no further attempts. A trial stops at the first success or after three submissions. Earlier abandonment stays in the denominator. Missing retry history after a failed first attempt increments `unreportedTrials`, prevents a complete score and is rejected in token mode.

`passed` counts first-try passes. `attemptsToSuccess` counts successes on submissions 1, 2 and 3. `successfulTrials` and `failedTrials` count eventual outcomes. Each first failure retains its task, trial, first outcome, observed attempts and final outcome. A null attempts-to-success value means no observed success. `wrongZeroAttempts` includes retries.

In token mode, `successfulTokens` includes the full cost of getting to success, even after failed attempts. `failedTokens` covers all messages from unsolved trials. Their sum is `tokens`. The first record carries the whole transcript. Do not repeat messages in retry entries.

Before enabling retained output, record `retentionNeeded` on each trial. Set it to true if the task needed an omitted part of a previous result that could have been read safely. Verify the need against the oracle and process log. Report `retentionNeeded` over `retentionObserved`. An absent observation supplies neither a positive nor a negative result.

## Four-way comparison and whole-task tokens

Run `python3 -B tools/first_attempts.py --four-way --tokens < trials.jsonl` with `tiktoken==0.14.0`. The first use may download tokenizer data. Use only trusted harness records. Keep transcripts private and supply only screened, disposable fixture data.

- For each task and trial include `jialat`, `python`, `shell` and `rtk`. The latter two use the same pinned shell, installed utilities, environment, sandbox and grants. Use plain shell for one and a separately installed, version-pinned RTK CLI with that shell for the other. Record which commands RTK handles, including passthroughs. Never substitute plain shell for a missing RTK installation or label a simulated filter as RTK.
- Use the same task, visible and hidden fixtures, evidence requirements and limits. Assign a fresh agent to each run and rotate the order. Shell syntax checking alone does not validate the results. Always inspect the original child status, stderr, underlying invocation count, effects and omitted evidence. Include setup crashes, errors only on stderr, and a match beyond a display cap. A second launch to recover omitted output counts toward both cost and effects.
- In each first-attempt record include `messages`, an ordered array of all model-visible strings for the **whole trial**. Include instructions, help, source, commands, both streams as seen, follow-up reads, errors, retries and the final answer. Include each repeat. Exclude hidden oracle data. Preserve whitespace and message boundaries. The `check` and `runs` fields still describe only the first submission. The harness must verify transcript completeness before scoring.
- The scorer sums `o200k_base` tokens per message and reports totals by implementation and split. Do not use a byte approximation or a tool's savings estimate. Keep provider billing separate. In four-way mode, `pairs` counts matched groups of four. A missing implementation invalidates the group. Report missing infrastructure explicitly. The stable 0.3 comparison remains JIALAT versus Python with equivalent helpers.

This scorer reads observations. It does not install RTK, invoke commands, capture messages or run agents.
