# Source privacy checks

Run from the repository root after a release build.

```sh
python3 -B bench/privacy/planted.py target/release/jialat
python3 -B bench/privacy/public.py target/release/jialat
```

Use the executable with the `.exe` suffix on Windows. The public check downloads the archives in [sources.json](sources.json), verifies their SHA-256 digests and caches them under `target/privacy-lab`. It reads selected regular files as data. It never executes downloaded source. Supply `--cache DIR` for a prepared cache and `--verbose` for the names and categories of affected files.

## Planted inputs

The [labelled fixtures](planted.py) include seven assignments that must remain usable after masking and 42 cases that must be denied. Check `repo.read` and `repo.search` independently so that a later refusal cannot hide disclosure at the first read. Each goes through the actual CLI with a reviewed script, a fresh report directory and an isolated local MCP peer. The peer records a verdict on the received argument. Screen stdout, stderr, the saved JSON and the argument for the planted marker. Require usable surrounding text on success and no report or call on denial.

**0 of 49 disclosed the marker. All 49 met the expected behavior.** Cases include properties files, dotted log labels, typed declarations, inline and nested comments, raw strings, Python f-strings and TypeScript templates. The Git test also caught a key body outside the header's normal diff context. These fixtures measure known cases and cannot guarantee detection of every secret.

The suite includes separated fields in JSON Lines, XML elements in either order, CDATA, configuration comments, quoted CSV cells and multiword `ENV` values. CLI regressions also check that separate entries, empty fields and references to variables stay readable.

The [CLI regressions](../../tests/cli/privacy.rs) exercise search, read windows, strict mode, log pages and compiler output. The four files in `diagnostics/` contain JSON-escaped output from rustc, Python's py_compile, TypeScript 5.8.3 and Go 1.24.4. The fixture references an undefined lexer or an incomplete expression. Rust, Python and TypeScript quote the source. Go emits just the location and diagnostic. Tests replay those bytes through a child process.

## Public source

The CLI copies each file through `repo.read` and `out.copy` into a fresh directory. Each original basename is preserved. The sample uses the exact source paths and extensions in the manifest, excluding Go test files and testdata directories. It includes 1,164 files from eight Rust crates, CPython, Go and Effect.

A **refused** file cannot be read at all. A **masked** file is readable, with an address or a labelled literal replaced by `[redacted]`.

| Language | Files | Refused | Masked |
| --- | ---: | ---: | ---: |
| Rust | 294 | 4 (1.36%) | 2 |
| Python | 227 | 5 (2.20%) | 66 |
| TypeScript | 357 | 7 (1.96%) | 2 |
| Go | 286 | 3 (1.05%) | 12 |
| Total | 1,164 | **19 (1.63%)** | 82 |

Separating comments and strings from code raised refusals from 13 to 19 files. The check also fails if an email address reaches a copied file.

**The public-source check currently exits 1.** The target is below 0.5% refused per language, and all four miss it. The remaining refusals are ambiguous labels, protected file names such as `secret.ts` and numbers shaped like phone or card numbers. The sample informed development, so it is not an independent holdout. Do not relax credential or protected-path rules to improve this number.
