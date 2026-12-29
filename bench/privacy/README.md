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

The CLI copies each file through `repo.read` and `out.copy` into a fresh directory. A refusal or any byte difference counts as an alteration. Each original basename is preserved. The sample uses the exact source paths and extensions in the manifest, excluding Go test files and testdata directories. It includes 1,164 files from eight Rust crates, CPython, Go and Effect. The baseline is commit `63558b8`.

| Language | All files before | All files now | Address-free before | Address-free now | Current rate |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust | 18/294 | 9/294 | 18/294 | 9/294 | 3.06% |
| Python | 73/227 | 68/227 | 6/160 | 1/160 | 0.63% |
| TypeScript | 19/357 | 11/357 | 16/354 | 8/354 | 2.26% |
| Go | 24/286 | 15/286 | 12/274 | 3/274 | 1.09% |
| Total | 134/1,164 | 103/1,164 | 52/1,082 | 21/1,082 | 1.94% |

The address-free subset excludes 82 files with email-shaped strings, including attribution comments. Both versions refused all 82. This subset is a proxy for clean files. It still includes credential examples, protected basenames and mathematical constants that resemble payment card numbers. The sample informed development. It is not an independent holdout.

**The public-source check currently exits 1.** The target is below 0.5% per language. All four miss it. Do not relax address, credential or protected-path rules to improve this number.
