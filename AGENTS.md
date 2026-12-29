# Instructions for agents working on JIALAT

JIALAT is a statically typed scripting language and toolkit for AI agents. A
script is inspected before it runs and uses only the tools the host grants.

## Why JIALAT exists

The project owner set these four goals. Judge every design choice against them.

1. **Static typing.** Mistakes are caught before a script runs. Python's untyped
   default is what we are avoiding.
2. **Security and permissions in the language.** A script declares what it may
   do, the checker verifies it and the host decides what to grant.
3. **The same script on every platform.** Agent tasks behave the same on Linux,
   macOS and Windows without depending on a shell or installed tools.
4. **Token efficiency.** A whole task costs the agent few tokens, counting
   source, output, errors and retries.

When goals conflict, do not trade away typing or security to save tokens. Raise
the conflict with the owner.

## Fixed decisions

The project owner made these decisions. Do not reopen or work around them.

- **JIALAT is a language.** Do not reduce it to a toolkit or a Python library.
- **The license is MIT.**
- Source code is not scanned for passwords. Private keys and known token formats are still refused in every file.

Breaking changes to syntax and design are acceptable before the first stable
release.

## Typing rules

- Never add an `any` type, unchecked casts, a non-null assertion, truthiness or
  implicit conversions.
- Never loosen a type rule to make scripts easier to write. Improve inference,
  the error message or the guide instead.
- Parameters of named functions always have explicit types. Types inside a body
  can be inferred.
- `Json` stays opaque until it is decoded into a declared type.
- Give a value with a fixed set of options a closed type. A misspelled option
  must fail the check.
- Syntax may move closer to TypeScript in spelling. Its escape hatches stay out.
- Report type errors before the script has any effect. Name the expected type,
  the actual type and the nearest valid form.

## Security and permission rules

- Find every operation a script can reach and check it against the host's
  grants before the first effect. Never widen permissions silently.
- Never return a partial result as if it were complete. Fail, or return a value
  that says what was skipped.
- Never repeat an external call that may already have completed. A script must
  not be able to do this through `catch` or a loop.
- Never include blocked content in output, errors or logs. A password in
  source reaches the agent by default. Use `--strict-privacy` to scan it.

## Cross-platform rules

- Core toolkit methods give the same results, ordering, path format and errors
  on Linux, macOS and Windows. Use `/` in paths that scripts see.
- Core methods work with an empty `PATH`. Do not call a shell or assume that
  tools such as ripgrep or jq are installed.
- When a platform cannot support an operation, fail with a clear error. Never
  return a different result silently. Document the limitation.
- Test new behavior on all three platforms. Explain any test that is limited to
  one.

## Token rules

[RTK](https://github.com/rtk-ai/rtk) exists because agents read too much command
output. It compresses the text after a command runs. JIALAT builds that into the
language: a tool returns a typed result, the script selects from it, and only
the answer reaches the agent.

- Every tool result needs a compact default view. Show failures with their
  evidence, reduce passes to a count and group repeated items.
- Keep the full output for the session and return a reference to it. An agent
  must never have to run a command again just to see what was left out.
- Always keep the real exit status. Unrecognized output is reported as
  unrecognized, never as zero failures.
- A compact view must never be larger than the original.
- Measure the whole task, including failed attempts. Short source that agents
  get wrong is not efficient.
- Do the work inside the script and return only the evidence the agent needs.
- Keep errors short and specific enough to fix the script in one attempt.
- Never save tokens by hiding skipped data, truncation or uncertainty.
- Back token claims with a reproducible benchmark. Name the tokenizer and the
  alternative it was compared with.

## Performance rules

- Every loop over typed data must beat the equivalent Python loop, including
  loops over integers, booleans and records. Being slower is a bug.
- Do not allocate memory per iteration on the hot path. Resolve names to slots
  before the loop runs.
- Store typed arrays and record columns contiguously, so that a loop reads only
  the fields it uses.
- Use SIMD where a benchmark shows a gain. Results must be identical on every
  platform and at every vector width. An explicit loop keeps its written order
  of floating-point operations.
- Speed never removes a check. Overflow, bounds, non-finite values and budgets
  behave the same in compiled and interpreted code.
- Cranelift is the compiler backend. Replace it, or add hand-written native
  kernels, where measurements show that it is the bottleneck.
- Profile the whole run before optimizing. Startup and decoding often cost more
  than the loop.

## Use JIALAT ourselves

- Use JIALAT for scripting, including one-off analysis, log processing and
  repository automation. When a task exposes a missing feature, implement
  and test it, then use it in the script. Record remaining gaps in
  [ROADMAP.md](ROADMAP.md). Invoke existing build and test tools directly.
- Checks that judge JIALAT itself stay independent of it: leak tests, reference
  answers and the Python side of comparisons. A bug must not hide itself.

## Checks

Run these before committing. They match
[CI](.github/workflows/check.yml).

```sh
cargo fmt --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
python3 -B -m unittest discover -s tools
python3 -B tools/package.py
```

- A local pass covers one platform. Work is done when CI is green on Linux,
  Windows and macOS for that exact commit. Let a run finish before pushing
  again, because a new push cancels it.
- For a bug fix, write the failing test first.
- State what you ran and what you did not. Report failures as they are.

## Documentation

- [language.md](language.md) and [toolkit.md](toolkit.md) include planned
  features. [runtime.md](runtime.md) describes what works today. Keep that
  distinction clear and update the documents with the code.
- [ROADMAP.md](ROADMAP.md) holds the plan and the release checklist.
- This repository is public. Keep private data and local paths out of it.
