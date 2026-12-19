---
type: specification
title: How `for` is compiled
description: How `for` expressions, element-wise operators, reductions, and `@` lower through the kernel form and its optimization passes.
---

# How `for` is compiled

Every [`for`](../language/for.md), element-wise operator, reduction, and `@` is lowered to the kernel form and leaves it as loops of the [scalar form](scalar-form.md). There is no other way from a `for` to code, so nothing built for arrays is replaced when a pass is added: a pass is one more step between the two.

## The kernel form

The kernel form holds a computation over arrays as nests. A nest has three parts.

- **An index space:** the indices of the nest, in order, each with its size, which is a constant, a size parameter, or the size of an array it reads.
- **A body:** code of the scalar form that gives the value at one point of the index space. It reads an element of an array by its indices, and may read the value another nest gives at a point.
- **What is done with the values:** kept as an array of the shape of the index space, or reduced along some of the indices by an operation with a starting value, as `sum` does with `+` and 0.

A reduction is a part of the nest and not a loop that happens to add, so a pass that regroups it, splits it between lanes, or shares it between cores reads what it is and does not have to find it. A read of another nest's value is a part of the body, so putting one nest into another is putting its body where it is read, with its indices for the reader's.

## What is built first

`for` is built first with no pass at all: each nest becomes one loop for each index, in the order written, each array a nest gives is kept in memory, and each reduction adds in order. That is correct and slow. Each pass after it is measured against the same loops written in C and built with `-O3`, with the time to build beside the time to run.

## The passes, in the order they are built

- **Fusion.** An array read once per element fuses into its consumer. An array read repeatedly, or by several consumers, gets a buffer.
- **Whole-function vectorization.** A scalar function called inside a `for` runs across SIMD lanes or GPU threads, with branches turned into masks.
- **Reductions.** Each core runs several SIMD accumulators, cores combine their partial results, and a GPU uses a tree. The grouping is fixed for a given compiler and target and never depends on thread count, so results are repeatable. A reduction that fills one element of an array runs in order along its index.
- **Contractions.** A `for` with a `sum` over a shared index, which is what every `@` expands to, is recognized and compiled as a tuned library would write it: loop order chosen, blocked for the cache, with a vector kernel inside.
- **Strategy by size.** Type parameters are always specialized. For size parameters, a shared version always exists that takes the sizes at run time and picks its strategy with a size check: a simple loop, or cache blocking and threads. A specialized copy is made only when the sizes are constants and the operation count at those sizes is under a fixed bound, as for a 4 by 4 matrix, which is then fully unrolled into SIMD registers. The rule uses no profile data, and `smith cost` reports which version a call uses.
- **Layout.** No address is observable, so the compiler is free to store an array of structs as one array per field.
- **Devices.** Inside `with device(gpu)`, each fused loop nest becomes a GPU kernel.

## What is built on CPU

- **Elementwise `f32` SIMD and parallel dispatch.** 1D and 2D pure elementwise `f32` `for` comprehensions (`a[i] + b[i]`, `a[i] * k`, `a[i, j] * b[i, j] + c[i, j]`, etc.) lower to flat stride-4 loops that `scalar::unroll` vectorizes to 4-wide 128-bit SIMD (`Type::Vector(Lane::Float(F32))`, SSE on x86-64 and NEON on arm64) with a scalar tail loop for non-multiples of 4. Large tensors (`total >= 131,072`, with at least `65,536` elements per worker) partition disjoint output slices across up to `min(cpus, total / 65,536, 64)` workers via `System::ParallelFor`. `<parallel_for>` short-circuits synchronously before touching the pool or querying CPU count when `max_threads < 2`; otherwise it lazily initializes a process-wide persistent worker thread pool (spawning up to `min(cpus - 1, 63)` detached daemon threads once via direct `clone`/`futex`/`sched_getaffinity` syscalls on Linux, or `sysctlbyname("hw.activecpu")` and `libSystem` `pthread_create`/`pthread_detach`/`__ulock_wait`/`__ulock_wake` on macOS arm64), dispatches disjoint chunks (aligning chunks of at least 32 items up to multiples of 16) via per-worker generation counters with hybrid spin and OS futex/ulock parking, guards re-entrant or nested calls with a non-blocking atomic CAS lock that falls back synchronously without deadlocking, and falls back synchronously on single-threaded targets, Wasm, freestanding, and the evaluator.
- **Reductions (`sum`, `mean`).** `sum`/`mean` `f32` reduction loops vectorize in `scalar::unroll` to 4-wide SIMD accumulator loops reduced deterministically with `Op::VectorSum` (`(l0 + l1) + (l2 + l3)`) followed by a scalar tail loop.
- **Cache-tiled SIMD FMA GEMM micro-kernels.** 2D and 3D batched `f32` and `f64` matrix contractions (`for i, j { sum(for k { a[i, k] * b[k, j] }) }` and `for b, i, j { sum(for k { ... }) }`, including transposed `a[k, i]` / `b[j, k]` and broadcast 2D operands) lower to shared cache-tiled `<gemm_f32_rows>` (`NC = 64`, `KC = 64`) and `<gemm_f64_rows>` (`NC = 64`, `KC = 32` natively) kernels with zero external libraries. On x86-64 (where `x86-64-v3` startup checks guarantee AVX2 and FMA), `target::x86_64::gemm` emits a 256-bit register-blocked AVX2+FMA micro-kernel (`6×16` `f32` via `vfmadd231ps` and `6×8` `f64` via `vfmadd231pd`, 12 `ymm` accumulators, `vzeroupper` on exit, with `6×1v`, `6×1s`, `1×2v`, `1×1v`, and `1×1s` edge tails). On arm64 (where NEON is mandatory across Linux, macOS, Windows, and freestanding `aarch64-none`), `target::arm64::gemm` emits a 128-bit NEON indexed-element FMA micro-kernel (`8×8` `f32` via `fmla v.4s, v.4s, v.s[0]` and `8×4` `f64` via `fmla v.2d, v.2d, v.d[0]`, 16 `v16..v31` accumulators, with `8×1v`, `8×1s`, `1×2v`, `1×1v`, and `1×1s` edge tails). On Linux arm64 and macOS arm64, `target::arm64::gemm` probes ARMv9 SME availability once per process (`AT_HWCAP2` `HWCAP2_SME` / `HWCAP2_SME_F64F64` via `/proc/self/auxv` syscalls on Linux, `sysctlbyname("hw.optional.arm.FEAT_SME")` and `FEAT_SME_F64F64` on macOS, cached in a static writable slot) and dispatches to `target::arm64::sme` (`smstart` / `rdsvl` / `zero {za}` / `whilelo` / `ld1w` / `ld1d` / 2×-unrolled 2×2-tile `fmopa za0..za3` / `st1w` / `st1d` / `smstop`, saving and restoring `d8..d15` around streaming mode and adapting dynamically to any architectural `SVL`), falling back to NEON when SME (or `FEAT_SME_F64F64` for `f64`) is absent. Both native backends transpose-pack `B` tiles into a 16 KB stack buffer when `b_trans` is set, and the SME kernel transpose-packs non-transposed `A` and transposed `B` panels via vectorized hardware ZA-tile transpose (`ld1w`/`ld1d` horizontal into `za0h`/`za1h`, `st1w`/`st1d` vertical from `za0v`/`za1v`), so transposed and non-transposed contractions run through the same inner loop; WebAssembly and the scalar evaluator execute the portable cache-tiled scalar kernels. Large 2D matrices (`m >= 64` and `m * n * k >= 4,194,304`) partition disjoint output row ranges across up to `min(cpus, (m * n * k) / 2,097,152, m / 32, 64)` worker threads via `System::ParallelFor`, and large 3D batched contractions (`batch > 1` and `batch * m * n * k >= 4,194,304`) parallelize across batch slices with up to `min(cpus, (batch * m * n * k) / 2,097,152, batch, 64)` workers, keeping smaller contractions (`64×64` and `128×128`) single-threaded and preserving deterministic `k`-order accumulation.
- **`with gpu.cpu()`.** Inside `with device(gpu)` and `std.gpu.run`, when `with gpu.cpu()` handles `<Gpu>` on the host CPU, every `for` comprehension, reduction, and GEMM contraction runs through the same SIMD and multithreaded CPU paths.

