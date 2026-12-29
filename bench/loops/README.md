# Typed loop comparison

Run from the project root with the release toolchain and Python 3.9 or newer.

```sh
python3 -B bench/loops/run.py --check
```

The command runs one ignored Rust test in isolation, then equivalent Python functions. It fails on a result mismatch, missing cases or a JIALAT median greater than or equal to Python's at either required size. Omit `--check` to collect timings during development. Use `--json` for nanoseconds and allocation counts.

Each program iterates in input order. The data repeats the integers from −50 through 49. Integer sums include positive items, boolean counts include true items, record sums include the value when keep is true and float sums square each item. Both sizes have exact integer and floating-point answers. The zero-length control measures fixed overhead and is excluded from the speed gate.

The reported time is the median of five samples per prepared call, after warm-up. The test parses and checks actual JIALAT source once. It decodes primitive task arguments through the runtime and flat records through the same decoder used by typed file reads. Python builds ordinary lists and dictionaries before timing. The task path includes the host frame and scalar output checks. The native float control calls the cached engine directly. First-call timings include compilation of a new kernel when applicable. Engine construction, parsing and input preparation are outside the timed region. The separate decode figure is one observation. These numbers do not predict CLI startup or end-to-end speed.

The allocation probe counts allocator requests, including reallocations, during one additional untimed call. The test fails if a million items require more allocations than a thousand. Run the test alone because the counter is process-wide. To reuse its output, save the following command's stdout and pass the file to `run.py --from-log FILE`.

```sh
cargo test --release --locked --bin jialat loop_bench::prepared -- --exact --ignored --nocapture
```
