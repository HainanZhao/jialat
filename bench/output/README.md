# Diagnostic output benchmark

Run the [driver](run.py) with the [benchmark environment](../tasks/README.md).

```sh
.venv/bin/python bench/output/run.py target/release/jialat --python python3 --node node
```

Two synthetic inputs each contain 24 diagnostics. Each program selects the 20 errors, omitting warnings. One input repeats paths, codes and messages. The other varies them by row. Every format must decode to the original ordered errors with all six fields intact.

The driver counts source, command and stdout separately with `o200k_base`. It compares minified JSON objects, a JSON array with column names once, and grouped JSON. The grouped Python and TypeScript examples replace the final print statement with the respective helper. JIALAT uses `--compact`. Reusing a formatter avoids paying for the same source again.

[Final results](../../README.md#output-tokens)
