# Typed loop comparison

Run from the project root with the release toolchain and Python 3.9 or newer.

```sh
python3 -B bench/loops/run.py --check
```

The command runs one ignored Rust test in isolation, then equivalent Python functions. It fails on a result mismatch, missing cases or a JIALAT median greater than or equal to Python's at any of 1,000, 100,000 and 1,000,000 items. The middle size exercises the integer, boolean and record slot interpreter below the 131,072-row JIT threshold. Omit `--check` to collect timings during development. Use `--json` for nanoseconds and allocation counts.

Each program iterates in input order. The data repeats the integers from −50 through 49. Integer sums include positive items, boolean counts include true items, record sums include the value when keep is true and float sums square each item. The line case counts strings containing `ERROR`, with one match per five lines. Grouping adds integer values by team and compares the entire ten-key map. Its key count stays fixed to distinguish storage for new keys from per-row allocations. The three `push` cases build new arrays. One sums retained positive integers. The other two report the number of retained records or lines after selecting by a boolean field or the literal `ERROR`. Separate tests check the actual retained values, order and aliasing. The string and `push` cases use built-in Rust loops. The benchmark reports Cranelift execution separately in the JSON `native` field. The zero-length control measures fixed overhead and is excluded from the speed gate.

Additional programs exercise two substring checks, two counters, a captured word, a filtered count, per-key frequencies, a conditional sum, negation with short-circuit alternatives, mixed record fields and a projected count. Grouped updates compare every output key.

The last three cases sum string lengths, sum an integer array by index in a `while` loop and compare the first field of a space-separated line. First fields alternate between `worker` and `client` in a repeating block of 100 records with 34 matches. Across 21 programs the benchmark checks 63 nonempty comparisons. Every comparison must pass.

For a compact report, capture the benchmark's standard output and run the [summary script](summary.jlt) against it.

```sh
python3 -B bench/loops/run.py --check >target/loops.log
jialat bench/loops/summary.jlt --root target --allow repo.read --args '{"path":"loops.log"}'
```

The report shows the five smallest Python-to-JIALAT time ratios and preserves the benchmark's miss count from unrounded timings. It rejects a missing verdict or inconsistent row count. Use the independent benchmark exit status to decide whether the check passed.

The reported time is the median of five samples per prepared call, after warm-up. The test parses and checks actual JIALAT source once. It decodes primitive task arguments through the runtime and flat records through the same decoder used by typed file reads. Python builds ordinary lists and dictionaries before timing. All paths include a fresh host frame and output checks. The first call includes engine construction and compilation when applicable. Only generated code is cached across calls. Parsing and input preparation are outside the timed region. The separate decode figure is one observation. These numbers do not predict CLI startup or end-to-end speed.

The allocation probe counts allocator requests, including reallocations, during one additional untimed call. The test fails if either larger size makes more allocations than a thousand items. This compares allocation counts. Total allocated bytes can grow with the number of matches or input items. Run the test alone because the counter is process-wide. To reuse its output, save the following command's stdout and pass the file to `run.py --from-log FILE`.

```sh
cargo test --release --locked --bin jialat loop_bench::prepared -- --exact --ignored --nocapture
```

Run `cargo test --release --locked --bin jialat loop_parity` to compare generated integer, boolean and record tasks on the reference evaluator, slot interpreter and native paths. String checks compare the specialized loops with the reference evaluator, including Unicode, overflow, map aliases and early budget exhaustion. The tests force compilation even for small arrays. They compare checked errors, control flow and budget ordering, and verify that the cache reads new inputs. Separate tests cover float errors, out-of-bounds accesses and fallback.

To isolate one end-to-end workload, run `python3 -B bench/loops/cli.py target/release/jialat --case frequency`. This includes decoding, screening, execution and output. The full prepared comparison still checks all 63 cases. Avoid running compilers or unrelated benchmarks at the same time.

For a cold process comparison, use `python3 -B bench/loops/cli.py target/release/jialat`. It pipes the same JSON bytes to each command, including process start, input decoding, checking, execution and output. Python uses its standard JSON loader without the JIALAT host's type or privacy checks. The record, line, grouping, record selection and line selection fixtures use 200,000 items to fit the argument size limit. The other cases use a million items. This is a separate measurement and does not count toward the prepared loop gate.
