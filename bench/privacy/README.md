# Source privacy checks

Run from the repository root after a release build.

```sh
python3 -B bench/privacy/planted.py target/release/jialat
python3 -B bench/privacy/public.py target/release/jialat
```

Use the executable with the `.exe` suffix on Windows. The public check downloads the archives in [sources.json](sources.json), verifies their SHA-256 digests and caches them under `target/privacy-lab`. It reads selected regular files as data. It never executes downloaded source. Supply `--cache DIR` for a prepared cache and `--verbose` for the names and categories of affected files.

## Planted inputs

The [labelled fixtures](planted.py) include four simple assignments that must remain usable after masking and fourteen cases that must be denied. Each goes through the actual CLI with a reviewed script, a fresh report directory and an isolated local MCP peer. The peer records a verdict on the received argument. Screen stdout, stderr, the saved JSON and the argument for the planted marker. Require usable surrounding text on success and no report or call on denial.

**0 of 18 disclosed the marker. All 18 met the expected behavior.** The previous CLI blocked all four usable files. An early development build missed an unlabelled duplicate and a quoted fragment concatenated to a call. Both now fail closed. The Git test also caught a key body outside the header's normal diff context. These fixtures measure known cases and cannot guarantee detection of every secret.

The [CLI regressions](../../tests/cli/privacy.rs) exercise search, read windows, strict mode, log pages and compiler output. The four files in `diagnostics/` contain JSON-escaped output from rustc, Python's py_compile, TypeScript 5.8.3 and Go 1.24.4. The fixture references an undefined lexer or an incomplete expression. Rust, Python and TypeScript quote the source. Go emits just the location and diagnostic. Tests replay those bytes through a child process.

## Public source

The CLI copies each file through `repo.read` and `out.copy` into a fresh directory. Each original basename is preserved. The sample uses the exact source paths and extensions in the manifest, excluding Go test files and testdata directories. It includes 1,164 files from eight Rust crates, CPython, Go and Effect.

A **refused** file cannot be read at all. A **masked** file is readable, with an address or a labelled literal replaced by `[redacted]`. The first two columns count files that were refused or masked, because earlier versions did not report them separately.

| Language | Refused or masked at `63558b8` | At `75fbc32` | Refused now | Masked now |
| --- | ---: | ---: | ---: | ---: |
| Rust | 18/294 | 9/294 | 3 (1.02%) | 2 |
| Python | 73/227 | 68/227 | 2 (0.88%) | 66 |
| TypeScript | 19/357 | 11/357 | 6 (1.68%) | 3 |
| Go | 24/286 | 15/286 | 2 (0.70%) | 12 |
| Total | 134/1,164 | 103/1,164 | **13 (1.12%)** | 83 |

Most of the gain comes from masking email addresses in source instead of refusing the file, and from requiring an issuer prefix and a valid check digit before treating 16 digits as a card number. The check also fails if any address reaches a copied file.

**The public-source check currently exits 1.** The target is below 0.5% refused per language, and all four miss it. The remaining refusals are ambiguous labels, protected file names such as `secret.ts` and numbers shaped like phone or card numbers. The sample informed development, so it is not an independent holdout. Do not relax credential or protected-path rules to improve this number.
