# Blood CLI workload comparison

Run `cargo build --release --locked`, then `python3 -B bench/blood/run.py`.
The comparison needs Python 3.9+, ripgrep and jq. They are benchmark dependencies only.
To include Blood on a supported host, pass `--bgrep PATH --bjq PATH` for the
compiled tools. Use `--rg PATH` and `--jq PATH` to select specific baselines.

The runner recreates two inputs from [Blood’s deterministic generator](https://github.com/anomalyco/blood/blob/v0.0.19/apps/bdev/bench/cli/corpus.blood) in a temporary directory. It verifies both SHA-256 digests against
[the published CLI results](https://github.com/anomalyco/blood-benchmarks/blob/0e90979cd3e180ba52350dc0aea21c9154237f90/results/v0.0.17/cli-suite.json).
The generator attribution is in [BLOOD-LICENSE](BLOOD-LICENSE).

| Job | Input | Full output |
| --- | --- | --- |
| [Regex search](lines.jlt) | 500,000 log lines | 28,166 whole lines in order, 2,835,982 bytes |
| [Server errors](ids.jlt) | 100,000 JSON events | 9,867 IDs in order, 58,069 bytes |

Each case uses three warmups followed by ten timed runs per command in alternating order.
The runner verifies every output after timing and prints the median and median absolute deviation.
Times include startup and output. JIALAT reads under a scoped grant, screens the data
and creates a new file under a separate write grant. The other tools write stdout to
a file. Blood’s published regex measurement used a pipe. The local runner measures
complete file exports. Compare results within a run on the same host. A run without
the Blood executables can only compare JIALAT with the baseline tools.

## What the agent sees

If the agent needs a count and examples, [triage.jlt](triage.jlt) asks only for
`repo.read`. The runner verifies this separate task outside the timed comparison.

```json
{"failures":9867,"requests":100000,"sample":[1,3,8]}
```
