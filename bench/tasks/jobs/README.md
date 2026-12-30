# Build report comparison

Run `python3 bench/tasks/jobs/run.py target/release/jialat` from the repo root
on a POSIX host with tiktoken, sh, awk, cat and tail. Add `--rtk /path/to/rtk`
for the fourth comparison. The table uses [RTK OSS 1.4.0](https://github.com/rtk-ai/rtk/releases/tag/v1.4.0).
The driver copies the selected executable into a disposable directory, sets
a temporary home, and runs `cat job/job.exit && rtk log job/job.log`. All methods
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
counts include newlines. The driver reports median output tokens and latency from
11 fresh processes after one warm-up, rotating the launch order each round.
Timings cover the ready state. The timeout and backoff policies differ.

| Method | Command tokens | Output tokens | Requested lines missed | Runs with the first errors in order |
| --- | ---: | ---: | ---: | ---: |
| JIALAT | 75 | 215 | 0 | 55/55 |
| Shell filter | 20 | 72 | 0 | 55/55 |
| Shell tail | 20 | 1,763 | 4 | 33/55 |
| RTK log | 55 | 414 | 0 | 45/55 |

Missing lines count the worst observed omissions per case. An ordered run
must show the first three errors in input order, or all errors when fewer
exist. The judge ignores RTK's display indentation. The multi-error fixture
had all requested lines in the RTK summary. The first three matched the
requested order in one of its eleven runs.
JIALAT and the filter also have to preserve line numbers and report whether
more errors exist. This fixture comparison does not measure an agent session.

The follow-up cursor depends on the file identity. Its token count can vary
slightly between runs. These measurements apply to the fixtures only.
