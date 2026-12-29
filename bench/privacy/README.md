# Source privacy checks

Run from the repository root after a release build.

```sh
python3 -B bench/privacy/planted.py target/release/jialat
python3 -B bench/privacy/public.py target/release/jialat
python3 -B bench/privacy/public.py target/release/jialat --sample extended
```

Use the executable with the `.exe` suffix on Windows. The public check downloads the archives in [sources.json](sources.json) or [extended.json](extended.json), verifies their SHA-256 digests and caches them under `target/privacy-lab`. It never executes downloaded source. Supply `--cache DIR` for a prepared cache and `--verbose` for public fixture names, available line numbers and categories.

## Planted inputs

**A password written in source code will reach the agent by default.** The [49 fixtures](planted.py) test both sides of that decision. The 27 source cases with plain labelled values must pass unchanged and must be refused with `--strict-privacy`. The 22 protected cases include private keys and known tokens in source, protected paths, configuration and logs.

The suite checks `repo.read` and `repo.search` independently, then runs a reviewed script with a fresh report directory and an isolated local MCP peer. Visible markers must reach the answer, saved JSON and peer. Protected markers must stay out of stdout, stderr, reports and calls. The Git regression also checks for a key body outside the header's normal diff context.

The suite includes separated fields in JSON Lines, XML elements in either order, CDATA, configuration comments, quoted CSV cells and multiword `ENV` values. CLI regressions also check that separate entries, empty fields and references to variables stay readable.

The [CLI regressions](../../tests/cli/privacy.rs) exercise search, read windows, strict mode, log pages and compiler output. The four files in `diagnostics/` contain JSON-escaped output from rustc, Python's py_compile, TypeScript 5.8.3 and Go 1.24.4. The fixture references an undefined lexer or an incomplete expression. Rust, Python and TypeScript quote the source. Go emits just the location and diagnostic. Tests replay those bytes through a child process.

## Public source

The CLI copies each file through `repo.read` and `out.copy` into a fresh directory. Each original basename is preserved. The sample uses the exact source paths and extensions in the manifest, excluding Go test files and testdata directories. It includes 1,164 files from eight Rust crates, CPython, Go and Effect.

A **refused** file cannot be read at all. A **masked** file is readable with email addresses replaced by `[redacted]`. The extended sample adds Tokio, windows-sys, Django, Go tools and RxJS. Both samples retain protected basenames and fail if an email reaches the copy.

| Language | Original refused | Masked | Extended refused | Masked |
| --- | ---: | ---: | ---: | ---: |
| Rust | 1/294 (0.34%) | 0 | 0/595 | 0 |
| Python | 0/227 | 67 | 1/883 (0.11%) | 3 |
| TypeScript | 2/357 (0.56%) | 3 | 0/251 | 0 |
| Go | 0/286 | 12 | 0/223 | 0 |
| Total | **3/1,164** | 82 | **1/1,952** | 3 |

**The original check exits 1** because TypeScript exceeds the per-language target of fewer than 0.5% refused. Both `secret.ts` and `Secret.ts` are protected paths. A numeric Rust fixture triggers the personal data check. The extended sample passes in every language, with only the protected path `password_validation.py` refused. Both samples have been used during development.
