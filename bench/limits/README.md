# Measure watchdog overshoot

Run from the repository root on macOS after a release build. The JIALAT driver uses the macOS implementation of `/usr/bin/time`. Other platforms need an independent timer that reports the child's peak resident memory in bytes.

```sh
target/release/jialat bench/limits/probe.jlt --allow tool.run --tool /usr/bin/time --tool-cwd . --tool-args '["-lp","target/release/jialat","bench/limits/memory.jlt","--max-memory-mib","32"]'
target/release/jialat bench/limits/probe.jlt --allow tool.run --tool /usr/bin/time --tool-cwd . --tool-args '["-lp","target/release/jialat","bench/limits/deadline.jlt","--max-steps","2000000000","--deadline-ms","100"]'
```

The driver checks for a controlled exit with no stdout on each of ten invocations. The memory case repeatedly appends 8 KiB strings. The deadline case runs a long integer loop. Compare peak RSS with 33,554,432 bytes and wall seconds with 0.10. Wall time includes process startup and shutdown. The timer rounds to 10 ms.

During concurrent release builds on macOS, the 32 MiB test reached 32.8–38.6 MiB. The 100 ms test took 120–140 ms end to end. These are observations, not worst-case bounds. The watchdog samples peak memory every 5 ms and checks before a granted operation. OS scheduling and allocation rate affect the overshoot. Use an external supervisor when a hard resource ceiling is required.
