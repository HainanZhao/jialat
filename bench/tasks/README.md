# Run the CLI benchmarks

Use stable Rust, Python 3.11 and Node 22.18.0. The driver uses tiktoken to count tokens. The child programs use standard libraries only.

```sh
cargo build --release --locked
python3 -m venv .venv
.venv/bin/python -m pip install tiktoken==0.14.0
.venv/bin/python bench/tasks/workflows.py target/release/jialat --python python3 --node node
.venv/bin/python bench/tasks/run.py target/release/jialat --python python3 --node node
```

[Workflows](workflows) cover a literal audit of the current Rust source, a bundle budget, CI retry selection at two scales and latency budgets for 20 services. The driver generates deterministic fixtures for all cases except the source audit. It checks every summary and saved report. The short calls cover disk space, file enumeration, search and two numeric reductions.

Each driver shuffles fresh child processes in one warm-up round and 11 measured rounds. Timing includes startup, input, computation, output and exit. Node runs the TypeScript source directly and also runs a copy with types stripped before timing. Neither invocation performs a static TypeScript check.

The drivers write local JSON samples. Use `--output PATH` to change the destination. Token counts include final newlines. Commands use normalized executable names. An inline expression is counted once in its command. Saved reports stay on disk. See the [benchmark tables](../../README.md#benchmarks) for final numbers.

## Waiting and reading

On a POSIX host with Python and tiktoken, run
`python3 bench/tasks/poll.py target/release/jialat`. The script counts full
command strings and stdout separately with o200k_base. Each case runs through
the same shell, alternating order for 11 measured rounds after one warm-up.
A clean three-line fixture is already ready. The timing measures startup and
the first check. Both polling loops allow about five seconds, with different
poll intervals. The baseline assumes a readable file and standard Unix tools.
The plain reads compare equivalent text after decoding JIALAT's JSON.
No agent transcripts or private workspace files are used.
