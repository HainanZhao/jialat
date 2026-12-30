# First-attempt outcomes

Read the [open prompts and pass rules](development.md) and [evaluation protocol](protocol.md) before collecting observations.

Use `python3 -B tools/first_attempts.py < first-attempts.jsonl` to score observations from the evaluation harness. This tool does not run submissions or decide whether to release. The [release criteria](../../ROADMAP.md#stable-03-release-criteria) also require token measurements across all attempts.

Give both languages the same fixtures and equivalent typed helpers. Check JIALAT with `jialat inspect` and Python with its built-in `compile` before running the code. Record the exact commands and compiler versions. Python annotations alone do not enforce types. Report any comparison with an optional Python type checker separately.

## Check the development fixtures locally

Use Python 3.9 or newer, Git and a release build from the checkout. Run these commands at the repository root.

```sh
cargo build --release --locked
python3 -B -m bench.agents.harness target/release/jialat
python3 -B -m bench.agents.harness target/release/jialat --manifest
```

The [harness](harness/) runs reviewed, handwritten references on fresh copies of both development variants for each language. It starts no agents and emits no scored trials. The manifest prints one SHA-256 digest per variant covering fixture data, grants, arguments, expected answers and effects. Pin the checkout and executable separately. Keep the hidden variant, oracle, host code and reference programs outside trial sessions.

The [host](harness/host.py) creates a disposable work tree and a separate output directory. Local peers record build launches, test targets and MCP requests outside both directories. D11 supplies an integer `after` line number. Each implementation obtains opaque page cursors from `repo.log`. The [oracle](harness/oracle.py) checks exact JSON types, stream limits, refusals, final files and recorded calls. Git cases also check HEAD, staged entries and refs. D09 requires a real proposal receipt and one commit changing both files. The frozen references issue separate plans and fail that case. The paired trial helpers support a single approved proposal with both edits. An ambiguous match must still be refused. Use `--require-all` to exit unsuccessfully on any unsupported case. Unexpected mismatches always fail.

The [Python client](harness/client.py) exposes typed operations and strict decoding for integers, booleans, strings, arrays and required-field `TypedDict` records. A [host bridge](harness/bridge.py) sends arguments as data to fixed JIALAT programs under the same grants. A lost MCP reply prevents another dispatch. Each helper starts a new process and crosses the CLI output limit, so these checks cannot establish relative speed or token cost.

**Only run trusted references here.** The Python reference runs in the host process. A fresh directory and cleared environment do not isolate arbitrary submissions. Use the separate trial runner below to exercise isolated Python submissions. Keep the independent five-task evaluation separate.

## Replay the two development builds

Use the harness checkout containing [the input lock](replay-v1.json). Build the release CLI from each revision in a separate directory with `cargo build --release --locked`. Pass the binary from `621b1ca` first and the binary from `8cbaef7` second. Use only the disposable, synthetic inputs with the old build. It predates privacy fixes.

```sh
python3 -B -m bench.agents.harness.replay /path/to/before/jialat /path/to/after/jialat > replay.json
```

Install `tiktoken==0.14.0` in the Python environment used for this command. The replay verifies the prompts, two 215-word guides, scripts, host, helpers, oracle and all 30 fixture digests before execution. It records binary hashes and rejects identical executables. Verify the binary revisions separately. A changed input requires a new comparison with its own lock.

A task passes only when both variants match. The same 15 current scripts passed 10 tasks on the earlier build and 14 on the later one. With [older equivalents](harness/legacy.py) for D05, D07 and D10, the earlier build passed 13. We had no older reference for D06 that guaranteed alphabetical ties. D09 remained unsolved in both languages. Its plan IDs depend on the disposable repository path, so the failed preview can vary in token count between runs. The handwritten Python checks passed 14 tasks against both builds.

For the 13 tasks solved in both versions, `o200k_base` counted **762 → 608 source tokens** and **719 → 719 output tokens**. Count each script once and the CLI stdout and stderr from both variants, including required refusals. D07 accounted for 142 of the 154 source tokens saved. These are measurements of the chosen scripts. They exclude agent interactions, help, inspection and retries. The guides were frozen for future trials and were not consumed during replay.

## Local development trial runner

### Session prompts

Give the agent the task statement and its [public contract](trials/contracts.json). The final column of [development.md](development.md) is evaluator-only because it describes the fixtures. Both languages get identical input and output requirements, effects, refusal rules and visible arguments. Never construct a prompt from a hidden fixture. Supply the language guide, granted signatures and relevant record fields separately. Older binaries lacking fields in `tools` can expose them through `schema` without running a script.

The runner records a SHA-256 digest of the shared task contract and another of the complete language-specific prompt. The scorer rejects mismatched contracts within a pair and checks each recorded prompt against its transcript when available. The [494-word Python draft](guides/python-pilot-draft.md) was written with task knowledge. It is excluded from trials. The 215-word guides belong to the frozen replay. Before requesting a submission, the runner checks that both trial guides have the same positive word count, up to 500 words each. Any comparison that changes guides or public contracts requires fresh sessions on both sides.

### Running a trial

The [runner](trials/) takes one open task and one language. It starts no model. A trusted driver supplies a fresh session and the pinned model settings. For a controlled check, pass a complete source string as a JSON object on one line of stdin for each requested attempt. The CLI requires the executable from the selected side of the saved replay.

```sh
python3 -B -m bench.agents.trials /path/to/after/jialat \
  --replay replay.json --build after --language python --task D01 --trial 1 \
  --model synthetic-probe --sampling '{"temperature":0}' --record target/probe.jsonl
```

Read one JSON line with a `message` field. Send that string to the session. Reply with `{"source":"..."}` and a newline. Repeat until the process exits. Only the session messages and submitted source count toward the transcript. Never share the record, environment, fixtures or repository with the session. Use a new private path outside the work tree for real records. Never score a synthetic probe as a model trial.

For on-demand discovery, add `--progressive` to **both** languages in a fresh comparison. The first message carries the public contract, granted names, limits and request syntax. A reply such as `{"source":"?repo.read"}` requests a signature and relevant result types. Python uses its own displayed names, for example `?client.read`. Send `?guide` or `?tools` for the same language guide or full catalog as the default mode. Up to four exact help requests are available across the trial, including retries. Every other reply counts as a program. A lookup uses no execution attempt and grants no authority. The scorer counts each request and reply, including repeats, and rejects missing or altered help responses and mixed modes.

Measure the 15 public opening prompts without starting a session or worker. Use Python with `tiktoken==0.14.0`.

```sh
python3 -B -m bench.agents.trials.measure target/release/jialat
```

| Total prompt tokens, o200k_base | JIALAT | Python |
| --- | ---: | ---: |
| Full guide and catalog up front | 19,572 | 17,782 |
| Progressive opening only | 2,966 | 3,007 |
| Opening plus a full catalog request | 6,707 | 4,448 |
| Opening plus both full requests | 20,192 | 18,443 |

These counts use the current paired guides and the public tasks with Python 3.9.6. The last two rows charge both sides of each help exchange. Reading both pages costs more than sending everything initially. Source, execution feedback and retries still require separate trial measurements.

- Each attempt gets a preflight check and, if accepted, fresh visible and hidden workspaces. The runner stops on success or after three attempts. Visible diagnostics are bounded. A failed hidden case gets a fixed message. The private record contains first and retry outcomes, fixture hashes, process statuses, elapsed milliseconds and counts of recorded peer calls. It includes all visible messages unless a privacy refusal requires withholding the transcript. Token scoring rejects missing transcripts.
- The CLI creates the record exclusively with mode 0600. An empty file after interruption reserves that trial. Exclude infrastructure failures from scoring and investigate before retrying an effect. Supply one build at a time to the [paired scorer](#scoring).
- On macOS the [Python worker](trials/worker.py) starts with isolated imports, no site packages, an empty environment and closed inherited descriptors except standard streams. It loads the fixed client and common standard library modules before applying a deny-by-default macOS sandbox. It checks that directory listing fails before the host sends source. Compilation and each execution use fresh workers. Imports requiring new file access can fail. Unsupported systems or failed sandbox startup abort the trial. No in-process fallback executes submissions.
- Only bounded JSON requests cross the pipes. The host selects the executable, method templates, fixture, grants, typed JSON validation and effect checks. The worker receives no direct fixture handle. Python has a CPU limit and a host-monitored 256 MiB resident memory budget sampled every 20 ms. Sampling can overshoot. When macOS stops reporting memory during worker shutdown, the monitor continues polling for up to one second within the existing deadline. A recovered sample is checked immediately. If a live process remains unobservable, the runner stops it and marks the trial unavailable. Missing memory telemetry from either runtime aborts the pair without scoring or requesting another submission. A measured budget violation still counts as an execution failure. Both languages have 30 seconds per fixture, a 4096-byte answer limit and a 10,000-call budget. D04, D14 and D15 allow one call each. Python helpers launch a separate process per call. Elapsed time is recorded for diagnostics only and excluded from language comparisons.
- JIALAT uses the pinned CLI with explicit fixture grants and budgets. It has no additional OS sandbox in this runner. Use only disposable synthetic data and a trusted host. The runner is experimental and has not been independently security reviewed. It checks output, final state and instrumented peer calls. It cannot establish that every read was necessary or that a submission avoided hard-coded answers. Review those separately. No shell, RTK, billing capture or private holdout execution is included.

### Trial guides and helpers

D12 accepts a typed decoder's rejection of `$.retries` or evidence of an explicit refusal. JIALAT reports a completed `throw` in the runtime diagnostic. The Python worker checks the final instruction and rejects bare reraises and invalid raise operands. These checks distinguish common crashes from explicit refusals. Review the submission to verify that its refusal tests the right condition. Use a matching runner and executable for each new pair. The frozen replay keeps its original scoring.

The paired trials use the two 498-word guides in [trials/guides](trials/guides). The frozen reference replay keeps its own shorter guides and harness. [surface.py](trials/surface.py) adds the options that a JIALAT script already has: regular expressions, every search match, untracked files, a test timeout, and schemas with `float`, `Any`, `Dict`, `Literal` and optional keys. A caught `HelperError` carries the same message that a script sees.

### Python helper behavior in isolated trials

The [trial helpers](trials/helpers.py) use fixed JIALAT programs for granted operations. Each worker request, including the encoded arguments to `client.write_json`, can occupy up to 512 KiB including framing. `client.matches`, `client.read`, `client.json`, `client.files`, `client.changed`, `client.run` and `client.search_issues` can process replies larger than the final 4096-byte answer. File and changed-path results stay lists. A search preview still carries the toolkit's own limits and exclusion counts. Command capture limits and privacy screening still apply. An incomplete capture has no readable streams.

For these bulk calls the host grants a fixed exporter one additional `out.writeJson` call into a private temporary directory outside the input and output trees. The worker cannot choose that path or invoke the exporter independently. The approved issues template is pinned by its source hash. The host reads the screened reply and removes the directory before responding to the worker. A host crash could leave a temporary file, so use only synthetic fixtures. The frozen reference replay keeps its original transport and measurements.

- Catch `HelperError` and inspect `error.code` for recoverable failures. The host retains the diagnostic for an uncaught refusal. Protected data, denied grants, exhausted budgets and uncertain dispatch cannot be recovered by a Python exception handler.
- `typing.Optional[T]` accepts a null value for a declared field. The field must still be present, unless its TypedDict uses `total=False`. Nested arrays and records retain type checks and duplicate JSON keys are rejected.
- Standard output and error from the submission go to the null device. Only the returned value goes into the answer. The worker protocol uses a separate descriptor.

## Input

Supply one JSON object per first submission. Keep records in the harness, separate from program output. The following pair illustrates the format with synthetic data.

```jsonl
{"task":"D08","trial":1,"attempt":1,"language":"jialat","check":"type","runs":[],"retries":[{"check":"accepted","runs":[{"correct":true,"exitCode":0},{"correct":true,"exitCode":0}]}]}
{"task":"D08","trial":1,"attempt":1,"language":"python","check":"accepted","runs":[{"correct":true,"exitCode":0},{"correct":false,"exitCode":0}],"retries":[]}
```

Pair trials 1–3 for each of D01–D15 and H01–H05. Exclude infrastructure failures and rerun both sides of the affected pair. An incomplete set of pairs cannot qualify a release. Report development and held-out results separately.

## Scoring

### Check the paired release thresholds

Use the exact tested executable and the trusted evaluator's JSON Lines export for one split. The commands require `tiktoken==0.14.0`. The independent evaluator runs the second command on the held-out data.

```sh
python3 -B tools/first_attempts.py --gate development --candidate target/release/jialat < development.jsonl
python3 -B tools/first_attempts.py --gate holdout --candidate target/release/jialat < holdout.jsonl
```

Each record needs the candidate's SHA-256 in `binary`, a common `settings` object with the pinned model and numeric sampling options, stable `contractHash` and `promptHash` values, a `retries` array and all visible `messages`. The gate checks that each attempt has at least a prompt and response and that the initial message matches its recorded hash. It cannot certify transcript completeness, independent evaluation or the oracle's integrity. Those remain evaluator responsibilities.

Incomplete or mixed evidence exits unsuccessfully. Complete evidence produces a report with `issues`. Any issue gives exit status 1. Development requires at least 43 of 45 first attempts correct. Holdout requires at least as many first-attempt successes as Python and strictly fewer total visible tokens across all 15 pairs. Both reject any incorrect JIALAT result with exit zero, including on retries. Evaluate shell and RTK separately with `--four-way --tokens`. These numeric checks cover only part of the [release checklist](../../ROADMAP.md#release-plan-for-stable-03).

| Outcome | Evidence |
| --- | --- |
| `beforeRun` | Preflight rejected the script. Record `syntax`, `type`, `privacy` or `other` (including authorization) with no runs. |
| `runtime` | A fixture failed after launch with a nonzero status, including a harness-terminated timeout recorded as −1. |
| `wrongZero` | A fixture failed the oracle despite a process exit of zero. This takes precedence over a runtime failure on the other fixture. |
| `passed` | Both fixtures satisfied their oracles. A required refusal can pass with a nonzero exit. |

For an accepted submission, record both fixtures in visible then hidden order. The trusted oracle checks exit status, exact values and types, effects, and privacy. Do not infer correctness from stdout or exit status alone. Keep evidence for each fixture and report every incorrect first attempt, even if a retry succeeds. A larger number of preflight rejections alone does not establish better typing. Inspect the reason and compare first-try successes and wrong answers as well.

## Attempts and eventual outcomes

After an unsuccessful first submission, supply `retries` in execution order. Each entry contains just `check` and `runs` with the same oracle rules. Use `[]` to record a terminal failure with no further attempts. A trial stops at the first success or after three submissions. Earlier abandonment stays in the denominator. Missing retry history after a failed first attempt increments `unreportedTrials`, prevents a complete score and is rejected in token mode.

`passed` counts first-try passes. `attemptsToSuccess` counts successes on submissions 1, 2 and 3. `successfulTrials` and `failedTrials` count eventual outcomes. Each first failure retains its task, trial, first outcome, observed attempts and final outcome. A null attempts-to-success value means no observed success. `wrongZeroAttempts` includes retries.

In token mode, `successfulTokens` includes the full cost of getting to success, even after failed attempts. `failedTokens` covers all messages from unsolved trials. Their sum is `tokens`. The first record carries the whole transcript. Do not repeat messages in retry entries.

Before enabling retained output, record `retentionNeeded` on each trial. Set it to true if the task needed an omitted part of a previous result that could have been read safely. Verify the need against the oracle and process log. Report `retentionNeeded` over `retentionObserved`. An absent observation supplies neither a positive nor a negative result.

## Privacy refusals

Record `privacyRefused` on each fixture run, including retries. Set it to true only when the trusted host reports a privacy refusal with exit code 1. A type error, a failed child process, an excluded file or a successful response with withheld evidence is a different outcome. For a refusal during inspection, use `check: "privacy"` and an empty `runs` array.

The scorer reports `privacyRefusals` out of `privacyObserved` completed runs. Older runs missing the flag contribute to `privacyUnobserved`. The `privacyEvents` list gives only the task, trial, attempt and stage (preflight, visible or hidden). Preflight events are separate from the run denominator. Keep the oracle verdict independent. Never include matched values or raw diagnostics in event metadata.

To collect the same metadata for the [reference replay](#replay-the-two-development-builds), use the original binaries and saved replay file.

```sh
python3 -B -m bench.agents.observe replay.json /path/to/before/jialat /path/to/after/jialat > privacy.json
```

This executes fresh copies of the synthetic fixtures, including older script alternatives. It checks the frozen inputs and binary hashes and refuses to report if an outcome changes. Each row represents one reference and fixture. These observations do not establish how often agents encounter privacy refusals in practice.

## Four-way comparison and whole-task tokens

Run `python3 -B tools/first_attempts.py --four-way --tokens < trials.jsonl` with `tiktoken==0.14.0`. The first use may download tokenizer data. Use only trusted harness records. Keep transcripts private and supply only screened, disposable fixture data.

- For each task and trial include `jialat`, `python`, `shell` and `rtk`. The latter two use the same pinned shell, installed utilities, environment, sandbox and grants. Use plain shell for one and a separately installed, version-pinned RTK CLI with that shell for the other. Record which commands RTK handles, including passthroughs. Never substitute plain shell for a missing RTK installation or label a simulated filter as RTK.
- Use the same task, visible and hidden fixtures, evidence requirements and limits. Assign a fresh agent to each run and rotate the order. Shell syntax checking alone does not validate the results. Always inspect the original child status, stderr, underlying invocation count, effects and omitted evidence. Include setup crashes, errors only on stderr, and a match beyond a display cap. A second launch to recover omitted output counts toward both cost and effects.
- In each first-attempt record include `messages`, an ordered array of all model-visible strings for the **whole trial**. Include instructions, help, source, commands, both streams as seen, follow-up reads, errors, retries and the final answer. Include each repeat. Exclude hidden oracle data. Preserve whitespace and message boundaries. The `check` and `runs` fields still describe only the first submission. The harness must verify transcript completeness before scoring.
- The scorer sums `o200k_base` tokens per message and reports totals by implementation and split. Do not use a byte approximation or a tool's savings estimate. Keep provider billing separate. In four-way mode, `pairs` counts matched groups of four. A missing implementation invalidates the group. Report missing infrastructure explicitly. The stable 0.3 comparison remains JIALAT versus Python with equivalent helpers.

This scorer reads observations. It does not install RTK, invoke commands, capture messages or run agents.
