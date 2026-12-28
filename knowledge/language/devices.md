---
type: specification
title: Devices
description: Running the same source on a GPU with with device(gpu), persistent gpu.Buffer[T] handles, what the scope may hold, and where the data lives.
status: partial
built:
  - "`Gpu` in a signature, required by `with device(gpu)` and `std.gpu` operations and propagated to callers up to `main`"
  - "`with device(gpu)` and inline `device(gpu) { ... }` blocks, which check at compile time that the scoped block and what it calls carry no effects, use only fixed-size data (no `List`, `Slice`, `str`, or recursive types), and have no recursion other than a tail call"
  - "SPIR-V 1.3 compute shader emission (`smith::emit_gpu_kernels` / `bootstrap/src/target/spirv.rs`) for elementwise, reduction (`sum`, `mean`), and matmul / dot-product contraction (`sum(for k { ... })`) `for` comprehensions over fixed-size arrays and matrices inside `with device(gpu)` and `std.gpu.run`, executed natively via Vulkan (`libvulkan.so.1` on Linux, `vulkan-1.dll` on Windows)"
  - "Metal Shading Language (MSL) compute kernel emission (`smith::emit_gpu_msl_kernels` / `bootstrap/src/target/msl.rs`) for elementwise, `threadgroup` tree-reduction (`sum`, `mean`), and matmul / dot-product contraction (`sum(for k { ... })`) `for` comprehensions inside `with device(gpu)` and `std.gpu.run`, executed natively via Metal (`Metal.framework` and `libobjc.A.dylib` on macOS) with `MTLResourceStorageModeShared` zero-copy unified memory"
  - "Standalone `smith build` native GPU compute dispatch (`bootstrap/src/scalar/gpu.rs`, `bootstrap/src/target/elf.rs`, `macho.rs`, `pe.rs`) embedding SPIR-V/MSL kernels directly into executables and dispatching natively in-process to Metal (macOS) and Vulkan (Linux/Windows) without `smith run`, keeping `std.gpu.Buffer[T]` resident in device memory across host loop iterations (`gpu.upload`, `gpu.run`, `gpu.download`), and failing loudly with a clear stderr error and non-zero exit when an unhandled `<Gpu>` binary runs with no GPU device"
  - "Explicit `with gpu.cpu()` handler discharging `<Gpu>` to execute device scopes and `std.gpu` buffers on the host CPU (in `smith build`, `smith run`, and `smith test`), and `gpu.available() -> bool` capability query reporting whether a hardware GPU device is present"
  - "`std.gpu` persistent device buffers: `gpu.Buffer[T]` (`without Copy`), `gpu.upload`, `gpu.run`, and `gpu.download`"
  - "Full device-legal GPU lowering across `with device(gpu)`, `device(gpu) { ... }`, `std.gpu.run`, and `std.gpu.run_f16` — propagating through called functions, structs, `loop`s, `if`/`match`, reductions, tiled contractions, local arrays, transcendental math (`exp`, `ln`, `sin`, `cos`), and `HalfBuffer` (`f16`) — to both SPIR-V 1.3 and MSL, with any non-lowerable GPU construct rejected as a compile error rather than silently emitting CPU-only code"
  - "Runtime-valued dependent array dimensions inside `with device(gpu)` (such as `[h, w, 3]f32` for runtime `h: Pos, w: Pos`), compiling elementwise `for`, `map`, arithmetic operators, and `sum`/`mean` reductions to parameterized MSL and SPIR-V kernels that take runtime extents and dispatch the exact grid size at runtime while keeping static-extent optimizations (including tiled GEMM) for compile-time constant shapes"
---

# Devices

The same source runs on a CPU or a GPU. `with device(gpu)` compiles the rest of the block to GPU kernels, and a function that opens a device carries the [`Gpu` effect](provided-effects.md).

```
fn doubled[n: Nat](xs: [n]f32) -> [n]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.0 }
}
```

The `for` is the rest of the block, so it is compiled to a kernel. A function with no `with device(gpu)` runs on the CPU, with the same source.

`train` of [Training](training.md) runs on the GPU in the same way, with no change to its source:

```
fn train_on_gpu[n: Nat](
  data: Dataset[n, 784, 10],
  steps: Nat,
  key: take Key,
) -> Mlp[784, 256, 10] <Gpu>
  requires n >= 64
{
  with device(gpu)
  train(data, steps, key)
}
```

Arrays whose dimensions are known only at run time (see [A size known only when the program runs](arrays.md#a-size-known-only-when-the-program-runs)) run inside `with device(gpu)` in the same way. The compiler emits a parameterized kernel that takes the runtime extents and dispatches the exact grid size at run time, while compile-time constant shapes keep their static-extent optimizations.

```
fn brighten(h: Pos, w: Pos, img: [h, w, 3]f32, gain: f32) -> [h, w, 3]f32 <Gpu> {
  with device(gpu)
  for i, j, c { img[i, j, c] * gain }
}
```

## Inline device blocks

Because [`with`](with.md) passes the rest of the block as a trailing lambda, `device(gpu) { ... }` scopes a single expression or block to the GPU and yields its value directly, without a wrapper function.

```
use std.console (Console, print)

fn log_and_double[n: Nat](xs: [n]f32) -> [n]f32 <Gpu, Console> {
  print("starting")
  ys = device(gpu) { for i { xs[i] * 2.0 } }
  print("done")
  ys
}
```

Outer fixed-size bindings like `xs` are captured into the block directly, while host-only code such as `print` stays outside it. `device(gpu) { ... }` and `with device(gpu)` work inside `if` and `match` branches, loops, nested blocks, and `with gpu.cpu()` handlers, and enforce the same rules on what the scope may hold.

## What the scope may hold

Code inside the scope must have no `Alloc` or I/O effects, no recursion other than a [tail call](recursion.md), and no dynamically grown collections (`List`, `Slice`, `str`) or recursive types. Arrays with runtime dimensions such as `[h, w, 3]f32` are allowed when their element type is fixed-size. Anything else — and any expression or called function inside `with device(gpu)`, `gpu.run`, or `gpu.run_f16` that cannot be compiled to GPU code (MSL and SPIR-V) — is always a compile error that names the reason, never silently emitting CPU-only code.

- An `Alloc` or I/O effect is refused: "`with device(gpu)` allows no effects, and `print` needs the `Console` effect". `print` carries `Console`, which is I/O.

  ```
  fn noisy(xs: [3]f32) -> [3]f32 <Gpu, Console> {
    with device(gpu)
    print("running")
    for i { xs[i] * 2.0 }
  }
  ```
- Recursion that is not a tail call is refused: "`with device(gpu)` allows only tail recursion, and `power_slow` has a non-tail recursive call". `power` of [Recursion](recursion.md) may run in the scope, and `power_slow` may not. `power_slow` also carries `Alloc`.

  ```
  fn cubed(x: f32) -> f32 <Gpu, Alloc> {
    with device(gpu)
    power_slow(x, 3)
  }
  ```
- Dynamically grown collections and recursive types are refused: "`with device(gpu)` allows only fixed-size data, and `List[f32]` is not fixed-size (`List` has a dynamic size)". A `List` is such data.

  ```
  fn collected(xs: [3]f32) -> List[f32] <Gpu, Alloc> {
    with device(gpu)
    mut made: List[f32] = []
    push(mut made, xs[0])
    made
  }
  ```

## Where the data lives

On Apple silicon the CPU and the GPU share memory, so entering the scope copies nothing. Elsewhere, values are moved to the device on entry and the results are moved back on exit. For `doubled`, `xs` is moved on entry and the array it gives on exit, except on Apple silicon, where nothing is copied.

## Persistent device buffers

On a discrete GPU, entering and leaving `with device(gpu)` on every step of a host loop would copy large arrays back and forth across PCIe. When data such as model weights must stay in VRAM across host-side logging or checkpointing, [`std.gpu`](../library/gpu.md) holds it in a `gpu.Buffer[T]`.

`gpu.Buffer[T]` is declared `without Copy`, so a device allocation is never duplicated implicitly. `gpu.upload` places a fixed-size value in GPU memory, `gpu.run` executes a device computation directly over buffers in VRAM without copying them back to the host, and `gpu.download` reads a buffer back to CPU memory when the host needs it.

```
use std.console (Console, print)
use std.gpu

fn train_logged[n: Nat](
  init: [n]f32,
  steps: Nat,
) -> [n]f32 <Gpu, Console, Alloc> {
  mut weights: gpu.Buffer[[n]f32] = gpu.upload(init)
  loop step in 0..steps {
    loss = gpu.run(mut weights) { w ->
      // runs on the GPU; weights stays in VRAM
      next = for i { w[i] * 0.99 }
      (next, sum(for i { next[i] * next[i] }))
    }
    if step % 100 == 0 {
      print("step {step}: loss {loss}")
    }
  }
  gpu.download(take weights)
}
```

Here `weights` stays in VRAM across every iteration while `print` runs on the CPU with only the scalar `loss` returned to the host. On Apple silicon, `gpu.upload` and `gpu.download` share unified memory without copying.

Duplicating a `gpu.Buffer[T]` is refused because `Buffer[T]` has [`without Copy`](without.md).

```
use std.gpu

fn duplicate(xs: [4]f32) -> (gpu.Buffer[[4]f32], gpu.Buffer[[4]f32]) <Gpu> {
  buf = gpu.upload(xs)
  (buf, buf)
}
```

## Running without a GPU

Standalone executables built with `smith build` dispatch `with device(gpu)` and `std.gpu` compute kernels natively in-process to Metal on macOS and Vulkan on Linux and Windows.

When a program with an unhandled `<Gpu>` effect runs on a machine with no Metal or Vulkan device, it fails loudly at run time with a clear message on standard error and a non-zero exit status rather than silently falling back to the CPU.

To run `<Gpu>` code on the host CPU explicitly — in tests, headless CI, or user programs — install the [`gpu.cpu()`](../library/gpu.md) [handler](handlers.md). Because `gpu.cpu()` handles `Gpu`, the enclosing function does not carry `<Gpu>` in its signature. To branch at run time on whether a hardware GPU device is present, call `gpu.available() -> bool`.

```
use std.gpu

fn run_portable(xs: [4]f32) -> [4]f32 <Gpu> {
  if gpu.available() {
    doubled(xs)
  } else {
    with gpu.cpu()
    doubled(xs)
  }
}

fn run_on_cpu(xs: [4]f32) -> [4]f32 {
  with gpu.cpu()
  doubled(xs)
}
```

## The forms

| Written | Is |
| --- | --- |
| `with device(gpu)` | The rest of the block runs on the GPU |
| `device(gpu) { ... }` | The block runs on the GPU and yields its value inline |
| `<Gpu>` | The signature of a function that opens a device or uses GPU buffers |
| `with gpu.cpu()` | Handles `Gpu` explicitly on the host CPU, removing `<Gpu>` from the caller |
| `gpu.available()` | Reports whether a hardware Metal or Vulkan GPU device is present |
| `gpu.Buffer[T]` | A `without Copy` handle to fixed-size data residing in GPU memory |
| `gpu.upload(x)` | Places a fixed-size value in a `gpu.Buffer[T]` |
| `gpu.run(...) { ... }` | Runs a GPU kernel over persistent buffers without copying them to the host |
| `gpu.download(take buf)` | Reads a `gpu.Buffer[T]` back to host memory |

Next: [Tasks](tasks.md)
