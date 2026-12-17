---
type: specification
title: Fast-weight online memory
description: std.nn.titans and std.nn.delta, with surprise-driven nonlinear Titans MLP memory and error-correcting Delta matrix memory over fixed-size arrays on CPU or GPU.
status: built
built:
  - "`std.nn.titans`: `Titans[k: Nat, v: Nat]` with `init`, `query`, `Call`, `update` (without dummy query), and `step`"
  - "`std.nn.delta`: `Delta[k: Nat, v: Nat]` with `init`, `query`, `Call`, `update`, and `step`"
---

# Fast-weight online memory

The modules `std.nn.titans` and `std.nn.delta` hold fixed-size, effect-free online fast-weight associative memories that update in O(1) per step with no `Alloc` and run identically on CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md).

## Titans nonlinear memory (`std.nn.titans`)

`Titans[k: Nat, v: Nat]` is a two-layer `tanh` MLP (`k -> k -> v`) with matching momentum buffers (`s_w1`, `s_b1`, `s_w2`, `s_b2`), initialized deterministically by `titans.init(take key)`. `titans.query(mem, query)` (and `mem(query)` via `Call`) evaluates the memory without updating weights. `titans.update(mem, key, value; lr, momentum, decay)` computes the surprise gradient of `0.5 * sum((M(key) - value)^2)`, updates momentum `S' = momentum * S - lr * grad` and weights `W' = (1 - decay) * W + S'`, and returns the updated `Titans[k, v]` without requiring a query. `titans.step(mem, key, value, q; lr, momentum, decay)` updates the memory and returns `(updated_mem, titans.query(updated_mem, q))`.

```
use std.nn.titans
use std.random (seeded)

mut mem: titans.Titans[4, 2] = titans.init(seeded(7))
recalled = mem(q)
mem = titans.update(mem, k, v, lr: 0.05, momentum: 0.9, decay: 0.01)
```

## Delta error-correcting matrix memory (`std.nn.delta`)

`Delta[k: Nat, v: Nat]` holds a `[v, k]f32` associative state matrix initialized to zeros by `delta.init()`. `delta.query(mem, query)` (and `mem(query)` via `Call`) recalls `state @ query`. `delta.update(mem, key, value; beta, decay)` computes `old = state @ key`, `err = value - old`, updates `state' = (1 - decay) * state + beta * outer(err, key)` to erase stale associations before writing new ones, and returns the updated `Delta[k, v]`. `delta.step(mem, key, value, q; beta, decay)` updates the memory and returns `(updated_mem, delta.query(updated_mem, q))`.

```
use std.nn.delta

mut mem: delta.Delta[4, 2] = delta.init()
(mem, recalled) = delta.step(mem, k, v, q, beta: 0.2, decay: 0.01)
```

## What they hold

| Module | Name | Signature | Gives |
| --- | --- | --- | --- |
| `std.nn.titans` | `Titans` | `struct Titans[k: Nat, v: Nat]` | Two-layer MLP fast-weight memory with momentum buffers and `Call[Titans[k, v], [k]f32, [v]f32]` |
| `std.nn.titans` | `init` | `fn init[k: Pos, v: Pos](key: take Key) -> Titans[k, v]` | Deterministic Xavier initialization with zero momentum |
| `std.nn.titans` | `query` | `fn query[k: Nat, v: Nat](mem: Titans[k, v], query: [k]f32) -> [v]f32` | Pure forward recall `M(query)` |
| `std.nn.titans` | `update` | `fn update[k: Nat, v: Nat](mem: Titans[k, v], key: [k]f32, value: [v]f32; lr: f32 = 0.05, momentum: f32 = 0.9, decay: f32 = 0.01) -> Titans[k, v]` | Online surprise-driven update returning the updated `Titans[k, v]` without a query |
| `std.nn.titans` | `step` | `fn step[k: Nat, v: Nat](mem: Titans[k, v], key: [k]f32, value: [v]f32, q: [k]f32; lr: f32 = 0.05, momentum: f32 = 0.9, decay: f32 = 0.01) -> (Titans[k, v], [v]f32)` | Online surprise-driven update and recall `(updated_mem, query(updated_mem, q))` |
| `std.nn.delta` | `Delta` | `struct Delta[k: Nat, v: Nat] { pub state: [v, k]f32 }` | Error-correcting delta-rule matrix memory with `Call[Delta[k, v], [k]f32, [v]f32]` |
| `std.nn.delta` | `init` | `fn init[k: Nat, v: Nat]() -> Delta[k, v]` | Zero-initialized `Delta[k, v]` matrix memory |
| `std.nn.delta` | `query` | `fn query[k: Nat, v: Nat](mem: Delta[k, v], query: [k]f32) -> [v]f32` | Matrix-vector recall `state @ query` |
| `std.nn.delta` | `update` | `fn update[k: Nat, v: Nat](mem: Delta[k, v], key: [k]f32, value: [v]f32; beta: f32 = 0.2, decay: f32 = 0.01) -> Delta[k, v]` | Online decay and error-correcting rank-1 delta update without a query |
| `std.nn.delta` | `step` | `fn step[k: Nat, v: Nat](mem: Delta[k, v], key: [k]f32, value: [v]f32, q: [k]f32; beta: f32 = 0.2, decay: f32 = 0.01) -> (Delta[k, v], [v]f32)` | Online delta update and recall `(updated_mem, query(updated_mem, q))` |
