# Build report comparison

Run `python3 bench/tasks/jobs/run.py target/release/jialat` from the repo root
on a POSIX host with tiktoken, sh, awk, cat and tail. All three saved scripts
run in a temporary directory with the same already-finished jobs. Each job has
10,000 lines and an exit code. The drivers check clean, early, late, multiple
and unrecognized failures. The last case deliberately has a nonzero status
without any matching line. No script may infer success from that empty set.

The requested answer is the original exit code and the first three matching
lines, or fewer if there are fewer available. Five rows are requested across
all jobs. The tail baseline returns the final 50 lines unfiltered. The awk
filter knows the exact fixture prefix. JIALAT uses its built-in heuristics
and returns a cursor for further matches. The scripts have different
output formats. Only JIALAT performs the runtime privacy and scope checks.

The table below sums o200k_base tokens for one invocation of each case.
Command counts include launch arguments and exclude saved source. Output
counts include newlines. The driver also prints per-case median latency from
11 fresh processes after one warm-up, rotating the launch order each round.
Timings cover the ready state. The timeout and backoff policies differ.

| Method | Command tokens | Output tokens | Requested lines missed |
| --- | ---: | ---: | ---: |
| JIALAT | 75 | 217 | 0 |
| Shell filter | 20 | 72 | 0 |
| Shell tail | 20 | 1,763 | 4 |

The follow-up cursor depends on the file identity. Its token count can vary
slightly between runs. These measurements apply to the fixtures only.
