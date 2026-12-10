---
type: specification
title: Timings
description: How compilation stage timings and run times are recorded and checked.
---

# Timings

The time each step takes is measured from the first program, so a slowdown is seen in the change that causes it.

- `smith --timings build`, and `smith --timings run` and `smith --timings` of a task before the program runs, print to standard error one line for each stage in the order they run, then a line for the total. The stages are `read` (reading the entry source and project folder), `lex`, `prepare` (whole-number type-parameter expansion and `Function`/`Describe` preprocessing), `parse`, `check`, `inline`, `trim`, `thread`, `fold`, `common`, `hoist`, `remove`, `emit`, and `write`, which saves the executable. A build that fails lists the stages that ran, after its errors. The executable is the same with the flag and without it. `smith --timings check` prints the same, after what the check reports, and as nothing is built its stages end at `check`.
- A test run ends with the tests that took the most steps, as [Testing](testing.md) says.
- Continuous integration prints both on every run.
- After every merge to `main`, the `timings` workflow adds one line to `history.csv` on the `timings` branch and changes no earlier line. Pull requests record nothing. The job is the only one that can write to the repository, and it writes only to that branch. `.github/record-timings.sh` makes the line, and `--header` prints the first line.
- The first line names the fields: `commit`, `date`, `compiler_build_ms`, `compiler_bytes` (the optimized executable), `test_ms`, `job_ms`, and `programs`. `programs` holds space-separated `<case>/<target>/<field>=<value>` entries, for each file in `bootstrap/tests/cases` that builds and each target the job's machine can build for. The fields are each stage and `total` as `<stage>_ms`, and `bytes`, and `run_ms` only for the target the machine can run. The entries grow with the cases and targets, so the first line stays the same.
- `measure/hyper/run.sh` holds `listen` against `hyper` on `tokio` on Linux, with a client of the standard library for both: requests a second from 64 connections that each ask one after another, the resident memory for each of 1,000 connections held open and answered, the time to build, and the size of the executable. It is a crate of its own with its own `Cargo.lock`, and CI does not build it. When it was written, on the machine that wrote it, `listen` gave about 52,000 requests a second and 20 KB for a connection in an executable of 110 KB built in 0.15 s, and `hyper` gave about 141,000 and 11 KB in an executable of 1.4 MB built with its dependencies in 13 s.
- To trace a change for the worse, read `history.csv` on the `timings` branch, find the first line where a field jumped, and take its `commit`.
