---
type: specification
title: State space models
description: std.ssm, with zero-order hold discretization, O(1) recurrent ssm_step, differentiable sequence scan, and Mamba-style SelectiveSsm blocks on CPU or GPU.
status: built
built:
  - "Numerically stable `softplus` activation with custom `Differentiable[softplus]` backward rule"
  - "`discretize_zoh` for diagonal zero-order hold discretization (`a_bar = exp(dt * a)`, `b_bar = dt * b`)"
  - "`ssm_step` for O(1) online recurrent updates returning `(y, h_next)` and parallel `for`/`sum` `scan` over `[t, d]f32` sequences"
  - "Fixed-size Mamba-style `SelectiveSsm[d, n]` with `init_state`, `init_selective_ssm`, `apply_step`, and differentiable `apply_sequence`"
---

# State space models

The module `std.ssm` holds fixed-size, effect-free state space primitives for O(1)-per-step long-horizon sequence memory and world-model dynamics. Because every type has a fixed size and carries no `Alloc` or device tags, the same code runs on the CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md), and differentiates cleanly under [`std.autodiff`](autodiff.md).

## Discretization and recurrence

`discretize_zoh(a, b, dt)` discretizes diagonal continuous dynamics `(a, b, dt)` with zero-order hold: `a_bar[j] = exp(dt * a[j])` and `b_bar[j] = dt * b[j]`. Using the simplified Mamba ZOH form keeps `b_bar` smooth and differentiable at `a = 0` without division by zero.

`ssm_step(h, x, a_bar, b_bar, c_vec, d_skip)` advances a fixed-size hidden state `h: [d, n]f32` by one O(1) step:

- `h_next[c, j] = a_bar[c, j] * h[c, j] + b_bar[c, j] * x[c]`
- `y[c] = sum_j(c_vec[j] * h_next[c, j]) + d_skip[c] * x[c]`

`scan(h0, xs, a_bar, b_bar, c_vec, d_skip)` applies the discrete state-space recurrence across a sequence `xs: [t, d]f32` and returns `(ys, h_final)` of type `([t, d]f32, [d, n]f32)`. It is written purely with fixed-size `for` comprehensions and `sum` reductions, so it differentiates directly under `std.autodiff` and runs on CPU or GPU with no allocation.

## Selective state space (`SelectiveSsm`)

`SelectiveSsm[d, n]` is a Mamba-style input-dependent selective state space block holding `a_log: [d, n]f32`, `dt_proj: Linear[d, d]`, `b_proj: Linear[d, n]`, `c_proj: Linear[d, n]`, and `d_skip: [d]f32`. Parameterizing continuous decay in log-space (`a = -exp(a_log) < 0`) with strictly positive step sizes `dt = softplus(linear(dt_proj, x))` guarantees `0 < a_bar < 1` for all parameter values.

`init_selective_ssm(take key)` initializes `a_log[c, j] = ln(j + 1)` (S4D-Real multi-scale decay), small positive initial step sizes (`dt_proj.bias = -2.0`), Xavier-scaled input/output projections, and unit skip weights `d_skip = 1.0`. `init_state()` returns a zero `[d, n]f32` hidden state.

`apply_step(m, h, x)` runs one O(1) online recurrent step, and `apply_sequence(m, h0, xs)` runs over a `[t, d]f32` sequence via the exact log-space associative factorization of diagonal ZOH dynamics, returning `(ys, h_final)` and differentiating directly through `value_and_grad` for training with [`std.optim`](optim.md).

```
use std.autodiff (value_and_grad)
use std.nn (Linear)
use std.optim (adam_update, init_adam)
use std.random (seeded)
use std.ssm (SelectiveSsm, apply_sequence, init_selective_ssm, init_state)

mut model: SelectiveSsm[1, 2] = init_selective_ssm(seeded(11))
mut opt = init_adam(model, 0.1, 0.9, 0.999, 0.00000001, 0.0)
h0: [1, 2]f32 = init_state()
(_, g) = value_and_grad(model) { m ->
  (ys, _) = apply_sequence(m, h0, xs)
  (ys[3, 0] - target) ^ 2
}
(opt, model) = adam_update(opt, model, g)
```

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `softplus` | `fn softplus(x: f32) -> f32` | Numerically stable `ln(1 + exp(x))` with custom `Differentiable` rule |
| `discretize_zoh` | `fn discretize_zoh[n: Nat](a: [n]f32, b: [n]f32, dt: f32) -> ([n]f32, [n]f32)` | Zero-order hold discretization `(exp(dt * a), dt * b)` |
| `ssm_step` | `fn ssm_step[d: Nat, n: Nat](h: [d, n]f32, x: [d]f32, a_bar: [d, n]f32, b_bar: [d, n]f32, c_vec: [n]f32, d_skip: [d]f32) -> ([d]f32, [d, n]f32)` | Single O(1) recurrent step returning `(y, h_next)` |
| `scan` | `fn scan[t: Pos, d: Nat, n: Nat](h0: [d, n]f32, xs: [t, d]f32, a_bar: [d, n]f32, b_bar: [d, n]f32, c_vec: [n]f32, d_skip: [d]f32) -> ([t, d]f32, [d, n]f32)` | Differentiable sequence scan returning `(ys, h_final)` |
| `SelectiveSsm` | `struct SelectiveSsm[d: Nat, n: Nat] { pub a_log: [d, n]f32, pub dt_proj: Linear[d, d], pub b_proj: Linear[d, n], pub c_proj: Linear[d, n], pub d_skip: [d]f32 }` | Mamba-style input-dependent selective state space block |
| `init_state` | `fn init_state[d: Nat, n: Nat]() -> [d, n]f32` | Zero-initialized hidden state `[d, n]f32` |
| `init_selective_ssm` | `fn init_selective_ssm[d: Pos, n: Pos](key: take Key) -> SelectiveSsm[d, n]` | Deterministic initialization of `SelectiveSsm[d, n]` |
| `apply_step` | `fn apply_step[d: Nat, n: Nat](m: SelectiveSsm[d, n], h: [d, n]f32, x: [d]f32) -> ([d]f32, [d, n]f32)` | Single O(1) online selective SSM step returning `(y, h_next)` |
| `apply_sequence` | `fn apply_sequence[t: Pos, d: Nat, n: Nat](m: SelectiveSsm[d, n], h0: [d, n]f32, xs: [t, d]f32) -> ([t, d]f32, [d, n]f32)` | Differentiable sequence pass returning `(ys, h_final)` |
