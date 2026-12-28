# JIALAT

**Just-In-Time Agent Language and Toolkit**

JIALAT is a language for AI agents that work with code, files and numerical data. One executable provides typed scripts, workspace search, system checks and a Cranelift JIT for numeric loops. The host grants access to each directory and external tool.

## Quick start

Build from source with stable Rust on a 64-bit host.

```sh
cargo build --release --locked
./target/release/jialat eval 'repo.search("return", inFiles: "**/*.jia").count()' --root examples
./target/release/jialat inspect examples/latency.jia
./target/release/jialat run examples/latency.jia --root examples --args '{"path":"latency.json","limitMs":100}'
```

The last command returns `55.0`, the total milliseconds over budget. On Windows use `target\release\jialat.exe`. See the [runtime guide](runtime.md) for PowerShell examples and platform limits.

## Example

This script writes a retry list for failed tests and returns a summary. The caller grants separate input and output directories.

```jia
type Test = { name: string, status: string, quarantined: bool, attempts: int }

let tests = repo.json<Test[]>("tests.json")
let names = [t.name for t in tests if t.status == "failed" and not t.quarantined and t.attempts < 3]
out.writeJson("rerun.json", names)
return { tests: tests.count(), rerun: names.count() }
```

## Benchmarks

Median milliseconds across 11 fresh launches after warm-up on an Intel Mac, including startup and I/O. CPython 3.11.18 and Node 22.18.0. Source tokens use `o200k_base`. [Reproduce the benchmarks](bench/tasks/README.md).

| Workflow | JIALAT ms | Python ms | TypeScript ms | Pre-stripped TS ms | Source tokens (JIA / Py / TS) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Audit this project's Rust source against 8 rules | **24.79** | 58.54 | 167.75 | 99.09 | **92** / 104 / 147 |
| Check 1,200 JS bundles and write a size report | **27.71** | 80.72 | 198.59 | 132.82 | **102** / 142 / 163 |
| Select retries from 2,000 test results | **11.93** | 54.50 | 158.52 | 94.01 | **88** / 106 / 132 |
| Select retries from 100,000 test results | **91.21** | 190.96 | 251.87 | 182.03 | **88** / 106 / 132 |
| Check 20 services against latency budgets | **40.87** | 158.41 | 225.63 | 156.89 | **137** / 139 / 167 |

| Token cost | JIALAT | Python | TypeScript |
| --- | ---: | ---: | ---: |
| Write the four distinct scripts once | 419 | 491 | 609 |
| Run all five cases with saved scripts, including commands and output | 140 | 100 | 95 |
| Total | **559** | 591 | 704 |

<details>
<summary>Short calls and numerical reductions</summary>

| Task | JIALAT ms | Python ms | TypeScript ms | Pre-stripped TS ms | Source tokens (JIA / Py / TS) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Check for over 1 GiB available | **9.58** | 47.08 | 136.13 | 82.04 | **12** / 18 / 37 |
| Count files ≥ 4 KiB | **15.64** | 59.58 | 161.85 | 102.28 | **16** / 29 / 42 |
| Count literal matches in 512 files | **62.26** | 96.04 | 192.75 | 132.77 | **15** / 28 / 61 |
| Sum squares of 1M JSON numbers | **60.19** | 254.61 | 311.13 | 260.39 | **18** / 29 / 54 |
| Count values over 100 in the same file | **64.45** | 275.55 | 319.90 | 266.06 | **23** / 30 / 57 |

</details>

## Documentation

- [Runtime and CLI](runtime.md) · [Examples](examples) · [Implementation roadmap](ROADMAP.md)
- [Language proposal](language.md) · [Toolkit catalog](toolkit.md) · [Module and MCP design](modules.md)

JIALAT 0.2 is experimental. Run trusted scripts only. The runtime has been tested on Intel macOS. Linux and Windows x64 builds have been cross-compiled, with native execution still to verify.
