# Measure watchdog overshoot

Run the independent process probe from the repository root with a release build and Python 3.9 or newer. It checks the exit status, absence of stdout and exact limit error for every invocation. It reads peak RSS with `wait4` on Linux and macOS or peak working set from the Windows process handle. Add `.exe` to the runner path on Windows.

```sh
python3 -B bench/limits/check.py target/release/jialat
```

The default is ten fresh processes per limit. Use `--max-overshoot-mib 2` to check a 2 MiB tolerance for this particular growing-array fixture. Run the same executable again during a release build to measure scheduling effects.

On macOS the JIALAT driver provides a second check with `/usr/bin/time`.

```sh
target/release/jialat bench/limits/probe.jlt --allow tool.run --tool /usr/bin/time --tool-cwd . --tool-args '["-lp","target/release/jialat","bench/limits/memory.jlt","--max-memory-mib","32"]'
target/release/jialat bench/limits/probe.jlt --allow tool.run --tool /usr/bin/time --tool-cwd . --tool-args '["-lp","target/release/jialat","bench/limits/deadline.jlt","--max-steps","2000000000","--deadline-ms","100"]'
```

The driver checks for a controlled exit with no stdout on each of ten invocations. The memory case repeatedly appends 8 KiB strings. The deadline case runs a long integer loop. Compare peak RSS with 33,554,432 bytes and wall seconds with 0.10. Wall time includes process startup and shutdown. The timer rounds to 10 ms.

The watchdog checks peak memory on a one-millisecond timer. The interpreter also samples every 64 ticks, before granted operations and before completing the answer. In ten local macOS trials the 32 MiB test peaked at 32.55 MiB and the 100 ms deadline took at most 133 ms including startup and shutdown. Peaks depend on scheduling, allocation size and allocation rate. A single large allocation can still cross the threshold. Use an external supervisor when a hard resource ceiling is required.
