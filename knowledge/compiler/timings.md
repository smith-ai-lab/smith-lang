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
- `measure/ml/run.sh` compares Smith (CPU and `with device(gpu)`) against a baseline C (`-O3 -march=native`) implementation — plus PyTorch and MLX automatically when installed — on `f32` GEMM across four orders of magnitude of FLOPs (`64×64`, `256×256`, `1024×1024`, and `2048×2048`), `f16` GEMM (`[128, 128] @ [128, 128]`), a Transformer (`RMSNorm` + causal RoPE `Attention` + `SwiGLU`) + `Titans` training step with `autodiff.grad` and `muon.step`, and a Predictive Coding `pc.settle_until` + local weight update step, reporting `ms/step`, `GFLOP/s` (for GEMM), peak RSS, and executable size.
- To trace a change for the worse, read `history.csv` on the `timings` branch, find the first line where a field jumped, and take its `commit`.

## Profile of `listen` against `hyper`

Measured on 2026-12-10 on Linux 6.18.57 (`x86_64`), 2 vCPUs (`Intel(R) Xeon(R) CPU @ 2.30GHz`), 7.8 GiB RAM, with `measure/hyper/run.sh` (64 keep-alive connections asking `GET /users/7` for 3 s, then 1,000 open connections answered and held; `hyper` built with `CARGO_BUILD_JOBS=1`).

| Server | Requests / s | Resident memory / connection (1,000 held) | Executable size | Build time |
| --- | ---: | ---: | ---: | ---: |
| `listen` | 31,000 (30,760 / 31,328) | 20.7 KB (19,800 / 21,524 B; 446 KB `VmSize`) | 178,199 B | 1.23 s |
| `hyper` on `tokio` | 48,200 (48,552 / 47,820) | 11.0 KB (10,649 / 11,378 B) | 1,364,816 B | 41.41 s |

### Instructions a request (`callgrind`)

Both servers were run under `valgrind --tool=callgrind` on the same fixed load: 64 keep-alive connections sending `GET /users/7`, taking the steady-state difference between 110 and 10 requests a connection (6,400 requests). `listen` was built with `smith build --map` and mapped with `--dump-instr=yes`, as [Speed](speed.md) describes for `json`.

- **`listen`: 27,447 instructions / request** (175,663,614 Ir / 6,400 requests) — 3.12× `hyper`.
- **`hyper`: 8,801 instructions / request** (56,325,473 Ir / 6,400 requests, across all worker threads).

`listen` by category:

| Category | Ir / req | Share |
| --- | ---: | ---: |
| `std.task` (scheduler & task list) | 12,307 | 44.8% |
| Runtime memory & list ops (`<copy>`, `<stack_take>`, `<grow>`, `<append>`, `<push>`, `<reserve>`, `<stack_release>`, `<pool_take>`, `<stack_free_all>`, `<pool_give>`) | 6,697 | 24.4% |
| `std.http` & `std.message` (routing, copying, response formatting) | 3,037 | 11.1% |
| `std.http1` (HTTP/1.1 request-head parsing) | 2,061 | 7.5% |
| UTF-8 validation & `std.text` (`<valid>`, `from_utf8`) | 916 | 3.3% |
| `std.net` (socket read/write) | 693 | 2.5% |
| JSON & serialization (`<deserialize[user.Args]>`, `std.json.*`) | 680 | 2.5% |
| Other (`<outside>`, `<equal>`, `<digits>`, `<join>`, etc.) | 1,056 | 3.8% |

`listen` largest functions and hot lines:

| Function | Ir / req | Share | Hot source line(s) / callers |
| --- | ---: | ---: | --- |
| `std.task.state` | 3,072 | 11.2% | `std/task.smith:192` |
| `std.task.bits` | 2,171 | 7.9% | `std/task.smith:200` |
| `<copy>` | 1,811 | 6.6% | 44.9 calls/req (`<grow>` 19.9, `<reserve>` 9.0, `<append>` 8.0, `<join>` 8.0) |
| `std.task.after` | 1,515 | 5.5% | `std/task.smith:190` |
| `<stack_take>` | 1,340 | 4.9% | 39.9 calls/req (`<grow>` 20.9, `<reserve>` 10.0, `<join>` 3.0) |
| `std.task.count_runnable` | 1,247 | 4.5% | `std/task.smith:331` (606), `:329` (363), `:327` (254) |
| `std.task.nth_runnable` | 1,151 | 4.2% | `std/task.smith:341` (424), `:345` (424), `:343` (303) |
| `<grow>` | 929 | 3.4% | 19.9 calls/req (`std.task.le32` 4.9, `<push>` 4.0, `std.http.segments` 4.0, `std.json.field` 3.0, `std.http.ended` 2.0) |
| `std.task.runnable` | 741 | 2.7% | `std/task.smith:319–324` |
| `std.http1.fault` | 664 | 2.4% | `std/http1.smith:208–223` (`:218` 252) |
| `<append>` | 560 | 2.0% | 12.0 calls/req (`response_bytes` 4.0, `copy_response` 2.0, `json.field` 2.0, `fill` 1.0, `respond` 1.0, `head_bytes` 1.0, `json.body` 1.0) |
| `<valid>` | 557 | 2.0% | plus `std.text.from_utf8` 308 Ir/req (1.1%) |
| `<push>` | 518 | 1.9% | 4.0 calls/req (`std.http.copy_of` 2.0, `route_match` 1.0, `request_head` 1.0) |
| `std.task.reap` | 491 | 1.8% | `std/task.smith:250` |
| `<reserve>` | 458 | 1.7% | 9.0 calls/req (from `<append>`) |

`hyper` largest functions (total 8,801 Ir/req): `Server::parse` (531, 6.0%), `Server::encode` (473, 5.4%), `Buffered::poll_flush` (455, 5.2%), `libc` `memcpy` (443, 5.0%), `libc` `malloc`/`free` combined (1,151, 13.1%), `Dispatcher::poll_write` (306, 3.5%), `Response::builder().header` (276, 3.1%), `httparse` header/request parsing (356, 4.0%), and `tokio` I/O readiness (`poll_ready`/`poll_readiness`/`poll_read`, 499, 5.7%).

### System calls (`strace -f -c`)

Measured on 64 keep-alive connections × 200 requests = 12,800 requests:

| Syscall | `listen` calls (errors) | `hyper` calls (errors) |
| --- | ---: | ---: |
| `sendto` / `writev` | 12,800 (0) | 12,800 (0) |
| `recvfrom` | 13,082 (218 `EAGAIN`) | 12,903 (39 `EAGAIN`) |
| `epoll_ctl` | 516 (233 `EEXIST`) | 130 (0) |
| `epoll_pwait` / `epoll_wait` | 324 (1) | 427 (0) |
| `futex` | 0 | 347 (69) |
| `accept` / `accept4` | 64 (0) | 65 (1) |
| `mmap` | 62 (0) | 23 (0) |
| `close` | 64 (0) | 72 (0) |
| Total | 26,919 (452) | 27,128 (111) |

### Three largest causes

1. **O(N) scheduler scans and one-shot `epoll` re-arming (`std/task.smith`, 12,307 Ir/req, 44.8%)**: On every turn of `std.task.group` (`std/task.smith:895–994`), the scheduler walks the full task chain six times (`reap`, `has_timers`, `count_runnable`, `wake`, `count_runnable`, `nth_runnable`) through non-inlined header accessors (`state`, `bits`, `after`, `has_ended`, `on`). It waits for one event at a time (`ready_descriptor` passes `maxevents = 1`, `std/task.smith:831`) and re-arms `EPOLLONESHOT` via `EPOLL_CTL_ADD` falling back on `-EEXIST` to `EPOLL_CTL_MOD` (`register`, `std/task.smith:698–708`, building a 16-byte `List[Byte]` with `le32` on each wait). At 64 connections, the scheduler alone costs more instructions than `hyper`'s entire request.
2. **Per-request list allocations/copies (6,697 Ir/req, 24.4%) and 64 KB read buffers pinned across idle connections (20.7 KB/conn RSS, 446 KB/conn `VmSize`)**: Every request runs 44.9 `<copy>`, 39.9 `<stack_take>`, 19.9 `<grow>`, 12.0 `<append>`, 9.0 `<reserve>`, and 7.0 `<pool_take>` calls across `std.task.le32`, `std.http.segments`, `std.http.response_bytes`/`head_bytes`/`ended`, `std.http.copy_of`/`copy_response`, `std.http.fill`, and `std.json`. For resident memory, `std.http.fill` passes `most_read() = 65536` (`std/http.smith:1025`) to `std.net.system_read` (`std/net.smith:897`), which calls `__reserve(65536)` before `recvfrom`; when `recvfrom` returns `EAGAIN`, the task suspends at `wait_to_read` still holding a 128 KB pool piece on its task stack for every idle connection.
3. **Multi-pass HTTP/1.1 parsing, repeated UTF-8 validation, and per-request route splitting (`std/http1.smith`, `std/http.smith`, `std/text.smith`, ~5,500 Ir/req, 20.0%)**: `std.http1.scan` scans the entire head byte-by-byte in `std.http1.fault` (664 Ir/req, `std/http1.smith:208–223`) before scanning again with `crlf_at`, `token_end`, `is_lower`, and `from_utf8` (2,061 Ir/req in `std.http1` and 916 Ir/req in `<valid>`/`from_utf8`); `std.http.route_match` then splits both the static pattern and the request path (`segments`/`piece`, re-validating UTF-8 per segment) and runs `Describe` (`std.http.kind`) on every request.

### After Cause #1: O(1) scheduler and batched `epoll`/`kqueue` (`std/task.smith`)

Measured on 2026-12-11 on the same machine (Linux 6.18.57 `x86_64`, 2 vCPUs `Intel(R) Xeon(R) CPU @ 2.30GHz`, 7.8 GiB RAM) with `sh measure/hyper/run.sh`:

| Server | Requests / s | Resident memory / connection (1,000 held) | Executable size |
| --- | ---: | ---: | ---: |
| `listen` (before) | 31,341 | 20.2 KB (20,209 B) | 178,199 B |
| `listen` (after) | 45,236 (43,747 / 46,725; +44.3%) | 21.8 KB (21,823 / 21,766 B) | 185,986 B |
| `hyper` on `tokio` (same runs) | 43,471 (45,348 / 41,593) | 10.9 KB (11,153 / 10,551 B) | 1,368,056 B |

### After Cause #2: 1 KB head read chunk and zero-copy response encoding (`std/http.smith`)

Measured on 2026-12-11 on the same machine (Linux 6.18.57 `x86_64`, 2 vCPUs `Intel(R) Xeon(R) CPU @ 2.30GHz`, 7.8 GiB RAM) with `sh measure/hyper/run.sh`:

| Server | Requests / s | Resident memory / connection (1,000 held) | Executable size |
| --- | ---: | ---: | ---: |
| `listen` (before) | 42,119 (40,752 / 43,485) | 21.5 KB (21,925 / 22,196 B) | 185,641 B |
| `listen` (after) | 48,941 (49,518 / 48,364; +16.2%) | 9.4 KB (9,662 / 9,662 B; -56.2%) | 185,681 B |
| `hyper` on `tokio` (same runs) | 43,940 (43,771 / 44,109) | 10.8 KB (10,850 / 11,231 B) | 1,368,056 B |

## Baseline of ML benchmarks (`measure/ml/`)

Measured on 2026-12-12 on Linux 6.18.57 (`x86_64`), 2 vCPUs (`Intel(R) Xeon(R) CPU @ 2.30GHz`), 7.8 GiB RAM, with `sh measure/ml/run.sh` (`gcc 13.3.0 -O3 -march=native`; PyTorch and MLX skipped as not installed).

Workloads:
- `gemm_f32`: `[128, 128] @ [128, 128]` `f32` matrix multiplication (`4,194,304` FLOPs/step).
- `gemm_f16`: `[128, 128] @ [128, 128]` with IEEE 754 `f16` storage (`std.gpu.HalfBuffer`) and `f32` accumulation (`4,194,304` FLOPs/step).
- `transformer_titans`: `T=2, D=2, H=1 (dh=2), FFN=2` (`RMSNorm` + causal RoPE `Attention` + `SwiGLU`) + `Titans[2, 2]` + `autodiff.grad` + `muon.step` (`ns_steps=3`). Larger `SwiGLU` / `Attention` dimensions (`D >= 4`) currently exceed the `std.autodiff.grad` compile-time evaluation step limit.
- `pc_settle`: `PcNet[64, 64, 32]` `pc.settle_until` (`max_steps=20, tol=0.0001`) + local `pc.updates` + `optim.sgd` over deterministic per-step `(input, target)` samples (20.00 settle iterations/step across all backends).

| Benchmark | Backend | ms / step | GFLOP / s | Peak RSS | Executable size |
| --- | --- | ---: | ---: | ---: | ---: |
| `gemm_f32` | `smith_cpu` | 6.200 | 0.68 | 4.12 MB (4,224 KB) | 3,414,686 B |
| `gemm_f32` | `smith_gpu` | 10.700 | 0.39 | 156.36 MB (160,116 KB) | 3,423,223 B |
| `gemm_f32` | `c_o3` | 0.164 | 25.65 | 768 KB | 16,184 B |
| `gemm_f16` | `smith_gpu` | 158.850 | 0.03 | 305.97 MB (313,316 KB) | 10,669,574 B |
| `gemm_f16` | `c_o3` | 0.390 | 10.75 | 768 KB | 16,328 B |
| `transformer_titans` | `smith_cpu` | 1.100 | - | < 1 MB (0 KB) | 119,005 B |
| `transformer_titans` | `smith_gpu` | 2.720 | - | 100.78 MB (103,196 KB) | 137,532 B |
| `transformer_titans` | `c_o3` | 0.002 | - | 640 KB | 37,424 B |
| `pc_settle` | `smith_cpu` | 23.820 | - | 1.88 MB (1,920 KB) | 1,696,536 B |
| `pc_settle` | `smith_gpu` | 24.360 | - | 72.39 MB (74,128 KB) | 1,696,536 B |
| `pc_settle` | `c_o3` | 0.139 | - | 768 KB | 20,520 B |

Notes:
- On hosts where a GPU runtime library (`libvulkan.so.1` on Linux or Metal on macOS) is detected, `smith_gpu` executes via `smith run` so the GPU runtime attaches on `GPU_FD`; its Peak RSS therefore includes the `smith` compiler and runtime host process, whereas `smith_cpu` and `c_o3` run standalone binaries. On this headless Linux VM without a hardware GPU, `smith_gpu` runs via the host's software/CPU fallback path.

### After CPU tensor loops, boxed large arrays, and 2×4-wide SIMD SAXPY (`to_scalar`, `scalar/unroll.rs`)

Measured on 2026-12-13 on the same machine (Linux 6.18.57 `x86_64`, 2 vCPUs `Intel(R) Xeon(R) CPU @ 2.30GHz`, 7.8 GiB RAM) with `sh measure/ml/run.sh` (`gcc 13.3.0 -O3 -march=native`):

| Benchmark | Backend | ms / step (before → after) | GFLOP / s (before → after) | Peak RSS | Executable size (before → after) |
| --- | --- | ---: | ---: | ---: | ---: |
| `gemm_f32` | `smith_cpu` | 6.450 → 0.550 (11.7× faster) | 0.65 → 7.63 | 1.38 MB (1,408 KB) | 3,414,686 B → 21,498 B (-99.4%) |
| `gemm_f32` | `smith_gpu` | 8.400 → 20.800 | 0.50 → 0.20 | 68.27 MB (69,908 KB) | 3,423,223 B → 29,991 B (-99.1%) |
| `gemm_f32` | `c_o3` | 0.160 | 26.25 | 768 KB | 16,184 B |
| `gemm_f16` | `smith_gpu` | 155.450 → 1.150 (135× faster) | 0.03 → 3.65 | 14.05 MB (14,384 KB) | 10,669,574 B → 23,346 B (-99.8%) |
| `gemm_f16` | `c_o3` | 0.387 | 10.83 | 768 KB | 16,328 B |
| `transformer_titans` | `smith_cpu` | 1.075 → 1.055 | - | < 1 MB (0 KB) | 119,005 B → 121,634 B |
| `transformer_titans` | `smith_gpu` | 3.750 → 3.950 | - | 107.77 MB (110,356 KB) | 137,532 B → 139,951 B |
| `transformer_titans` | `c_o3` | 0.001 | - | 640 KB | 37,424 B |
| `pc_settle` | `smith_cpu` | 22.940 → 0.560 (41.0× faster) | - | 1.25 MB (1,280 KB) | 1,696,536 B → 80,507 B (-95.3%) |
| `pc_settle` | `smith_gpu` | 23.480 → 0.540 (43.5× faster) | - | 26.90 MB (27,544 KB) | 1,696,536 B → 80,507 B (-95.3%) |
| `pc_settle` | `c_o3` | 0.130 | - | 768 KB | 20,520 B |

### After 4×8 cache-tiled SIMD GEMM, elementwise/reduction SIMD, and multithreaded `ParallelFor`

Measured on 2026-12-14 on the same machine (Linux 6.18.57 `x86_64`, 2 vCPUs `Intel(R) Xeon(R) CPU @ 2.30GHz`, 7.8 GiB RAM) with `sh measure/ml/run.sh` (`gcc 13.3.0 -O3 -march=native`):

| Benchmark | Backend | ms / step | GFLOP / s | Peak RSS | Executable size |
| --- | --- | ---: | ---: | ---: | ---: |
| `gemm_f32` | `smith_cpu` | 0.300 (21.5× vs pre-#1667; 1.83× vs #1667) | 13.98 | 1.38 MB (1,408 KB) | 25,208 B |
| `gemm_f32` | `smith_gpu_cpu` (`with gpu.cpu()`) | 0.250 | 16.78 | 1.38 MB (1,408 KB) | 69,840 B |
| `gemm_f32` | `c_o3` | 0.164 | 25.65 | 768 KB | 16,184 B |
| `gemm_f16` | `c_o3` | 0.393 | 10.68 | 768 KB | 16,328 B |
| `pc_settle` | `smith_cpu` | 0.560 | - | 1.25 MB (1,280 KB) | 80,686 B |
| `pc_settle` | `c_o3` | 0.132 | - | 768 KB | 20,520 B |

## Profile of multi-module `Code[T]` checking (`examples/continual_world`)

Measured on 2026-12-16 on Linux 6.18.57 (`x86_64`), 2 vCPUs (`Intel(R) Xeon(R) CPU @ 2.30GHz`), 7.8 GiB RAM, with `smith --timings check` and `valgrind --tool=callgrind` on `examples/continual_world`.

### Stage timings (`smith --timings check`)

| Stage | Before | After | Change |
| --- | ---: | ---: | ---: |
| `read` | 0.17 ms | 0.15 ms | - |
| `lex` | 0.47 ms | 0.54 ms | - |
| `prepare` | 56.11 ms | 56.04 ms | - |
| `parse` | 6.59 ms | 6.65 ms | - |
| `check` | 5,716.83 ms | 2,634.88 ms | 2.17× faster |
| `total` | 5,783.38 ms | 2,701.59 ms | 2.14× faster |

Cold-cache (`SMITH_NO_CACHE=1`) total moved from 5,766.55 ms to 2,816.39 ms (2.05× faster).

### Instruction breakdown (`callgrind`)

| Category / Function | Before (Ir) | Before Share | After (Ir) | After Share |
| --- | ---: | ---: | ---: | ---: |
| **Total (`smith check`)** | **24,658,550,459** | **100.0%** | **9,262,661,172** | **100.0%** (2.66× fewer) |
| `values::run` → `check_reading` (6 rounds) | 23,777,080,445 | 96.4% | 8,378,124,595 | 90.5% |
| `Checker::body` (3,197 calls) | 19,867,601,071 | 80.6% | 4,642,416,723 | 50.1% |
| └ `arith::proves` (via `would_fit`) | 13,784,872,660 | 55.9% | 1,480,413,398 | 16.0% |
| &nbsp;&nbsp;└ `arith::feasible_with_arena` | 13,455,253,465 | 54.6% | 860,054,885 | 9.3% |
| └ `ownership::check` (`holds_handle` + walk) | 3,237,179,508 | 13.1% | 399,277,310 | 4.3% |
| `reach` (42 calls) | 698,016,378 | 2.8% | 696,308,510 | 7.5% |
| `finish_check_file` (1 call) | 709,160,153 | 2.9% | 693,167,118 | 7.5% |
| `code::evaluate_calls` (3 splice rounds) | 294,207,241 | 1.2% | 294,293,889 | 3.2% |
| `build_defs` (10 calls) | 268,537,671 | 1.1% | 267,630,601 | 2.9% |

### Three largest causes

1. **Redundant `arith::proves` / `feasible_with_arena` work in `would_fit` (13.78B Ir, 55.9%)**: 1,589 calls to `would_fit` → `arith::proves` ran 4.85M `BTreeMap<Vec<(usize, i128)>, Con>::insert` calls, 5.79M `__umodti3` GCD calls, and 4.73M heap allocations because `feasible_prove` solved all unrelated background constraints together and rebuilt a `BTreeMap` with freshly allocated `Vec` keys and opposites on every elimination iteration. Decomposing `feasible_prove` by connected components (checking the negated goal's component first), replacing `BTreeMap` with `crate::hash::Map` + reused key/opposite buffers, and short-circuiting unit GCDs cut `feasible_with_arena` by 15.6× (and `arith::proves` by 9.3×).
2. **Repeated full checks across 6 `values::run` template-expansion rounds (23.78B Ir, 96.4% total; ~5/6 discarded)**: `values::run` ran `check_reading` 6 times to resolve omitted `[n: Nat]` / `[n: Pos]` arguments across modules, running full ownership and proof verification on all ~530 reached bodies even after `values::say` had already marked the round as needing a retry. Exposing `values::grew()` lets `Defs::skip_proofs` and `Checker::body` skip discarded proof and ownership work once a round has already grown.
3. **Uncached `ownership::holds_handle` walks (3.24B Ir, 13.1%) and `code::is_code_type_name` struct scans (160M Ir)**: `holds_handle` recursively substituted and cloned every field of deeply nested structs even when a program imported zero handle/file types (`defs.handles.is_empty() && defs.files.is_empty()`), and `is_code_type_name` rebuilt a `HashSet` over all `file.structs` on every type check before checking `t.args.len() == 1`. Fast-pathing `holds_handle` and caching `code_type_names` in `Defs` eliminated both hotspots.


