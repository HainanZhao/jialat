# Prepared command comparison

Build with `cargo build --release --locked`. Use a Python environment with `tiktoken==0.14.0` and the `o200k_base` encoding cached. Point the independent judge at a trusted [Monty CLI](https://pydantic.dev/docs/monty/reference/cli/) executable. The local comparison used Monty runtime 1.7.0.

```sh
python3 -B bench/competition/run.py --monty /path/to/monty --rounds 7
```

The first line reports versions and the encoded length of the exact stdout from `jialat tools`, `jialat tools --index` and `jialat tools repo.read`, plus the [short agent guide](../../integrations/agent.md). These measurements cover discovery only.

Keep that line with the results. Its `inputsSha256` covers the judge, guide, executable and program bytes, generated fixture contents, tokenizer package version and round count. Use `--expect-inputs DIGEST` to require a match before timed runs. Verify the executables independently before running the judge. The fingerprint cannot authenticate downloads or capture every shared library and host setting.

The rest compares fresh processes running hand-written programs. The judge rotates engine order, checks empty inputs first, then generates 2,048 log lines, 2,048 integer measurements and a 64-entry file manifest. Each program prints one decimal integer. The judge requires exit zero and the exact answer on every run. Each row includes source tokens, median elapsed milliseconds and separate median stdout and stderr token counts, including newlines and runtime banners. Startup prints 42. The three tasks count lines beginning with `ERROR `, sum delay above 100 ms and count missing manifest entries.

Only a single optional line ending after the answer is accepted. The judge checks fixture names and contents after every process outside the timed interval. It also rechecks the executable and source fingerprints at the end. Discard the report if either check fails.

JIALAT runs with an explicit method list. Monty mounts the fixture read-only. Python and Bash run trusted code directly. All get an empty `PATH`. These are different execution policies. No timing here includes a separate review, approval or journal. Use the [agent evaluation](../agents/README.md) for full transcripts, including instructions, tool calls and retries.

Missing engines or programs produce explicit unavailable rows. Use `--require-all` to fail on any missing cell. The [Husk distribution](https://husk.sh/install) could not be verified locally. Only a startup probe is included. To test a verified distribution, pass `--husk /path/to/husk`. Supply a reviewed directory containing `startup.husk`, `errors.husk`, `delay.husk` and `missing.husk` via `--husk-dir DIR` for the full matrix. The judge invokes `husk run FILE` in the fixture directory. No Husk result is claimed.
