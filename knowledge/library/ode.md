---
type: specification
title: ODE solvers and flow matching
description: std.ode, with generic fixed-size Euler, Heun, and RK4 integrators, fixed-point iteration, and Flow Matching helpers that run on CPU or GPU and differentiate under std.autodiff.
status: built
built:
  - "Explicit ODE integrators `euler`, `heun`, and `rk4` over arbitrary fixed-size `f32` scalars, 1D/2D arrays, tuples, and structs via `Code[T]`"
  - "Fixed-point iteration `fixed_point` with Euclidean norm early stopping (`||z_next - z|| <= tol`) for DEQs and energy fixed points"
  - "Flow Matching helpers `flow_interpolate`, `flow_target`, and `flow_sample`"
---

# ODE solvers and flow matching

The module `std.ode` holds generic, fixed-size, effect-free numerical ODE integrators, fixed-point iteration, and Flow Matching helpers over any state type `S` composed of `f32` scalars, fixed-size 1D/2D arrays, tuples, and nested structs. State arithmetic and derivative invocations are expanded at compile time via [`Code[T]`](../language/code.md) with no `Alloc` and no runtime function values, so solvers run identically on CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md).

## ODE integrators

`euler`, `heun`, and `rk4` integrate `dy/dt = f(y, t)` from `t0` to `t1` in `steps: Pos` uniform steps (`dt = (t1 - t0) / float(steps)`):

- `euler`: 1st-order explicit Euler (`y + dt * f(y, t)`).
- `heun`: 2nd-order predictor-corrector (`y + 0.5 * dt * (k1 + k2)`).
- `rk4`: 4th-order classical Runge-Kutta (`y + (dt / 6.0) * (k1 + 2.0 * k2 + 2.0 * k3 + k4)`).

```
use std.ode (rk4)

fn harmonic(y0: [2]f32, t1: f32) -> [2]f32 {
  rk4(y0, 0.0, t1, 50) { y, _ -> [y[1], -y[0]] }
}
```

When `steps` is a small compile-time constant (`1..=16`), the integrator unrolls into immutable bindings with no `loop`, so [`std.autodiff`](autodiff.md) differentiates directly through fixed-step Neural ODE rollouts. For larger or dynamic `steps`, it emits a compact `loop`.

## Fixed-point iteration

`fixed_point(z0, max_steps, tol, f)` iterates `z = f(z)` up to `max_steps` times, stopping early when the Euclidean norm `||z_next - z|| <= tol`.

```
use std.ode (fixed_point)

fn solve_eq(z0: [2]f32) -> [2]f32 {
  fixed_point(z0, 100, 0.00001) { z -> [0.5 * z[0] + 1.0, 0.25 * z[1] - 0.75] }
}
```

## Flow Matching

`flow_interpolate(x0, x1, t)` computes the straight-line interpolation `(1.0 - t) * x0 + t * x1`, and `flow_target(x0, x1)` computes the target velocity `x1 - x0`. Both expand to fixed-size arithmetic that differentiates cleanly under [`std.autodiff`](autodiff.md). `flow_sample(x0, steps, velocity)` integrates `dx/dt = velocity(x, t)` from `t = 0.0` to `t = 1.0` with `rk4`.

```
use std.ode (flow_interpolate, flow_sample, flow_target)

xt = flow_interpolate(x0, x1, t)
u = flow_target(x0, x1)
x_gen = flow_sample(x0, 20) { x, s -> velocity(model, x, s) }
```

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `euler` | `fn euler[S: Discard](y0: Code[S], t0: Code[f32], t1: Code[f32], steps: Code[Pos], f: Code[fn(S, f32) -> S]) -> Code[S]` | 1st-order explicit Euler integration from `t0` to `t1` |
| `heun` | `fn heun[S: Discard](y0: Code[S], t0: Code[f32], t1: Code[f32], steps: Code[Pos], f: Code[fn(S, f32) -> S]) -> Code[S]` | 2nd-order Heun predictor-corrector integration from `t0` to `t1` |
| `rk4` | `fn rk4[S: Discard](y0: Code[S], t0: Code[f32], t1: Code[f32], steps: Code[Pos], f: Code[fn(S, f32) -> S]) -> Code[S]` | 4th-order Runge-Kutta integration from `t0` to `t1` |
| `fixed_point` | `fn fixed_point[S: Discard](z0: Code[S], max_steps: Code[Nat], tol: Code[f32], f: Code[fn(S) -> S]) -> Code[S]` | Fixed-point iteration `z = f(z)` stopping when `||z_next - z|| <= tol` |
| `flow_interpolate` | `fn flow_interpolate[S](x0: Code[S], x1: Code[S], t: Code[f32]) -> Code[S]` | Straight-line interpolation `(1.0 - t) * x0 + t * x1` |
| `flow_target` | `fn flow_target[S](x0: Code[S], x1: Code[S]) -> Code[S]` | Straight-line Flow Matching target velocity `x1 - x0` |
| `flow_sample` | `fn flow_sample[S: Discard](x0: Code[S], steps: Code[Pos], velocity: Code[fn(S, f32) -> S]) -> Code[S]` | Integrates `velocity(x, t)` from `t = 0.0` to `1.0` using `rk4` |
