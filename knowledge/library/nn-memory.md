---
type: specification
title: Fast-weight online memory
description: std.nn.memory, with surprise-driven nonlinear Titans MLP memory and error-correcting Gated DeltaNet matrix memory over fixed-size arrays on CPU or GPU.
status: built
built:
  - "`Titans[k: Nat, v: Nat]` with `titans`, `titans_query`, and `titans_step` (surprise-driven 2-layer MLP memory with momentum and adaptive weight decay)"
  - "`Delta[k: Nat, v: Nat]` with `delta`, `delta_query`, and `delta_step` (error-correcting delta-rule matrix memory with decay)"
---

# Fast-weight online memory

The module `std.nn.memory` holds fixed-size, effect-free online fast-weight associative memories that update in O(1) per step with no `Alloc` and run identically on CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md). Importing `use std.nn.memory` binds the default local qualifier `memory`.

## Titans nonlinear memory

`Titans[k: Nat, v: Nat]` is a two-layer `tanh` MLP (`k -> k -> v`) with matching momentum buffers (`s_w1`, `s_b1`, `s_w2`, `s_b2`), initialized deterministically by `titans(take key)`. `titans_query(mem, query)` evaluates the memory without updating weights. `titans_step(mem, key, value, query; lr, momentum, decay)` computes the surprise gradient of `0.5 * sum((M(key) - value)^2)`, updates momentum `S' = momentum * S - lr * grad` and weights `W' = (1 - decay) * W + S'`, and returns `(updated_mem, titans_query(updated_mem, query))`.

```
use std.nn.memory
use std.random (seeded)

mut mem: memory.Titans[4, 2] = memory.titans(seeded(7))
(mem, recalled) = memory.titans_step(mem, k, v, q, lr: 0.05, momentum: 0.9, decay: 0.01)
```

## Delta error-correcting matrix memory

`Delta[k: Nat, v: Nat]` holds a `[v, k]f32` associative state matrix initialized to zeros by `delta()`. `delta_query(mem, query)` recalls `state @ query`. `delta_step(mem, key, value, query; beta, decay)` computes `old = state @ key`, `err = value - old`, updates `state' = (1 - decay) * state + beta * outer(err, key)` to erase stale associations before writing new ones, and returns `(updated_mem, delta_query(updated_mem, query))`.

```
use std.nn.memory

mut mem: memory.Delta[4, 2] = memory.delta()
(mem, recalled) = memory.delta_step(mem, k, v, q, beta: 0.2, decay: 0.01)
```

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `Titans` | `struct Titans[k: Nat, v: Nat]` | Two-layer MLP fast-weight memory with momentum buffers |
| `titans` | `fn titans[k: Pos, v: Pos](key: take Key) -> Titans[k, v]` | Deterministic Xavier initialization with zero momentum |
| `titans_query` | `fn titans_query[k: Nat, v: Nat](mem: Titans[k, v], query: [k]f32) -> [v]f32` | Pure forward recall `M(query)` |
| `titans_step` | `fn titans_step[k: Nat, v: Nat](mem: Titans[k, v], key: [k]f32, value: [v]f32, query: [k]f32; lr: f32 = 0.05, momentum: f32 = 0.9, decay: f32 = 0.01) -> (Titans[k, v], [v]f32)` | Online surprise-driven update with momentum and weight decay |
| `Delta` | `struct Delta[k: Nat, v: Nat] { pub state: [v, k]f32 }` | Error-correcting delta-rule matrix memory |
| `delta` | `fn delta[k: Nat, v: Nat]() -> Delta[k, v]` | Zero-initialized `Delta[k, v]` matrix memory |
| `delta_query` | `fn delta_query[k: Nat, v: Nat](mem: Delta[k, v], query: [k]f32) -> [v]f32` | Matrix-vector recall `state @ query` |
| `delta_step` | `fn delta_step[k: Nat, v: Nat](mem: Delta[k, v], key: [k]f32, value: [v]f32, query: [k]f32; beta: f32 = 0.2, decay: f32 = 0.01) -> (Delta[k, v], [v]f32)` | Online decay and error-correcting rank-1 delta update |
