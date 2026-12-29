# First-attempt outcomes

Use `python3 -B tools/first_attempts.py < first-attempts.jsonl` to score observations from the evaluation harness. This tool does not run submissions or decide whether to release. The [release criteria](../../ROADMAP.md#stable-03-release-criteria) also require token measurements across all attempts.

Give both languages the same fixtures and equivalent typed helpers. Check JIALAT with `jialat inspect` and Python with its built-in `compile` before running the code. Record the exact commands and compiler versions. Python annotations alone do not enforce types. Report any comparison with an optional Python type checker separately.

## Input

Supply one JSON object per first submission. Keep records in the harness, separate from program output. The following pair illustrates the format with synthetic data.

```jsonl
{"task":"D08","trial":1,"attempt":1,"language":"jialat","check":"type","runs":[]}
{"task":"D08","trial":1,"attempt":1,"language":"python","check":"accepted","runs":[{"correct":true,"exitCode":0},{"correct":false,"exitCode":0}]}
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
