---
type: specification
title: Predictive coding and local learning
description: std.nn.pc, with Hebbian/Oja local synaptic rules and predictive coding (continuous iPC tick and settle-then-update infer/updates) over fixed-size models on CPU or GPU.
status: built
built:
  - "Hebbian and Oja local rules (`hebbian`, `oja`, `hebbian_step`, `oja_step`) over `std.nn.linear.Linear[i, o]`"
  - "Local error and energy primitives (`error`, `energy`, `local_grad`, `propagate_error`) for custom multi-layer predictive coding networks"
  - "Fixed-size `PcNet[i, h, o]` and `PcState[h, o]` with `init`, `forward`, `Call`, `init_state`, and `total_energy`"
  - "Continuous Incremental Predictive Coding (`tick`) updating latent activities and weights simultaneously in one local pass"
  - "Settle-then-update predictive coding (`infer`, `updates`) returning `PcNet[i, h, o]` energy gradients compatible with `std.optim`"
  - "Adaptive-compute settling (`Settled[h, o]`, `settle_until`) stopping early once `total_energy <= tol` or `max_steps` is reached"
---

# Predictive coding and local learning

The module `std.nn.pc` holds fixed-size, effect-free local learning rules: Hebbian and Oja synaptic updates, and predictive coding in both continuous pause-free form (Incremental Predictive Coding, iPC) and settle-then-update form. Because every type has a fixed size and carries no `Alloc` or device tags, the same code runs on the CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md) with no global backward tape.

## Hebbian and Oja rules

`hebbian(x, y)` computes the outer-product synaptic potentiation `dW[r, c] = y[r] * x[c]` with zero bias delta as a [`Linear[i, o]`](nn.md). `oja(layer, x, y)` adds the stabilizing decay term `dW[r, c] = y[r] * x[c] - y[r] * y[r] * layer.weight[r, c]`, which keeps weight rows normalized and converges to the principal eigenvector direction without weight blowup. `hebbian_step` and `oja_step` apply one ascent step `W <- W + lr * dW` (default `lr = 0.01`).

```
use std.nn.linear (Linear)
use std.nn.pc (oja_step)

mut w: Linear[2, 1] = Linear(weight: [[0.5, 0.5]], bias: [0.0])
y = w(x)
w = oja_step(w, x, y, lr: 0.05)
```

## Local energy primitives

`error(pred, target)` returns `target - pred` and `energy(pred, target)` returns `0.5 * sum((target - pred)^2)`. `local_grad(pre, err)` returns the local energy gradient `dE/d(layer)` (`weight[r, c] = -(err[r] * pre[c])`, `bias[r] = -(err[r])`), and `propagate_error(layer, err)` projects a layer's error back to its pre-synaptic neighbor (`W^T @ err`). These compose into arbitrary-depth predictive coding networks.

## Continuous predictive coding (`tick`)

`PcNet[i, h, o]` holds fixed-size weights and biases (`w1: [h, i]f32`, `b1: [h]f32`, `w2: [o, h]f32`, `b2: [o]f32`) for a two-layer network with `tanh` hidden activations, initialized deterministically by `pc.init(take key)` and callable directly as `model(input)` via `Call`. `PcState[h, o]` holds persistent latent activities `hidden: [h]f32` and the latest output prediction `pred: [o]f32`, initialized at the forward equilibrium by `pc.init_state(model, input)`.

`tick(mut state, mut model, input, target, x_lr, w_lr)` performs one continuous iPC step: it updates latent activities `state.hidden` at fast rate `x_lr` (default `0.1`) and both layers of `model` at slow rate `w_lr` (default `0.01`) in a single local pass, returning `total_energy` before the step. Passing `w_lr: 0.0` runs pure inference without modifying weights.

```
use std.nn.pc
use std.random (seeded)

mut model: pc.PcNet[2, 4, 1] = pc.init(seeded(7))
mut state = pc.init_state(model, x)
_ = pc.tick(mut state, mut model, x, y, x_lr: 0.25, w_lr: 0.03)
```

## Settle-then-update (`infer`, `settle_until`, and `updates`)

For classic predictive coding or hybrid training with [`std.optim`](optim.md), `infer(model, input, target, steps, x_lr)` holds `model` fixed and relaxes `state` for `steps` iterations (default `20`) to minimize `total_energy`. `settle_until(model, state, input, target; state_lr, tol, max_steps)` performs adaptive-compute settling, stopping early as soon as `total_energy <= tol` or `max_steps` is reached and returning `Settled[h, o]` with `state`, `steps`, and `energy`. `updates(model, state, input, target)` returns local per-layer energy gradients as `PcNet[i, h, o]`, which plugs directly into `optim.sgd`, `sgd.step`, `adam.step`, or `muon.step`.

```
use std.nn.pc
use std.optim.adam
use std.random (seeded)

mut model: pc.PcNet[2, 4, 1] = pc.init(seeded(7))
mut opt = adam.init(model, lr: 0.05)
s0 = pc.init_state(model, x)
settled = pc.settle_until(model, s0, x, y, state_lr: 0.25, tol: 0.001, max_steps: 20)
grads = pc.updates(model, settled.state, x, y)
(next_opt, next_model) = adam.step(opt, model, grads)
```

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `hebbian` | `fn hebbian[i: Nat, o: Nat](x: [i]f32, y: [o]f32) -> Linear[i, o]` | Local Hebbian potentiation `y[r] * x[c]` |
| `oja` | `fn oja[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32, y: [o]f32) -> Linear[i, o]` | Stabilized Oja update `y[r] * x[c] - y[r]^2 * W[r, c]` |
| `hebbian_step` | `fn hebbian_step[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32, y: [o]f32, lr: f32 = 0.01) -> Linear[i, o]` | One Hebbian ascent step `W + lr * hebbian(x, y)` |
| `oja_step` | `fn oja_step[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32, y: [o]f32, lr: f32 = 0.01) -> Linear[i, o]` | One Oja ascent step `W + lr * oja(layer, x, y)` |
| `error` | `fn error[n: Nat](pred: [n]f32, target: [n]f32) -> [n]f32` | Local prediction error `target - pred` |
| `energy` | `fn energy[n: Nat](pred: [n]f32, target: [n]f32) -> f32` | Local prediction error energy `0.5 * sum((target - pred)^2)` |
| `local_grad` | `fn local_grad[i: Nat, o: Nat](pre: [i]f32, err: [o]f32) -> Linear[i, o]` | Local energy gradient `dE/d(layer)` compatible with `std.optim` |
| `propagate_error` | `fn propagate_error[i: Nat, o: Nat](layer: Linear[i, o], err: [o]f32) -> [i]f32` | Pre-synaptic error projection `W^T @ err` |
| `PcNet` | `struct PcNet[i: Nat, h: Nat, o: Nat] { pub w1: [h, i]f32, pub b1: [h]f32, pub w2: [o, h]f32, pub b2: [o]f32 }` | Two-layer predictive coding network with `Call[PcNet[i, h, o], [i]f32, [o]f32]` |
| `PcState` | `struct PcState[h: Nat, o: Nat] { pub hidden: [h]f32, pub pred: [o]f32 }` | Persistent latent activities and output prediction |
| `Settled` | `struct Settled[h: Nat, o: Nat] { pub state: PcState[h, o], pub steps: Nat, pub energy: f32 }` | Adaptive-compute settling result with state, step count, and final energy |
| `init` | `fn init[i: Pos, h: Pos, o: Nat](key: take Key) -> PcNet[i, h, o]` | Deterministic Kaiming normal initialization of `PcNet` |
| `forward` | `fn forward[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], input: [i]f32) -> [o]f32` | Forward pass `l2(tanh(l1(input)))` |
| `init_state` | `fn init_state[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], input: [i]f32) -> PcState[h, o]` | Forward-equilibrium latent state for `input` |
| `total_energy` | `fn total_energy[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], state: PcState[h, o], input: [i]f32, target: [o]f32) -> f32` | Total local variational free energy across layers |
| `tick` | `fn tick[i: Nat, h: Nat, o: Nat](state: mut PcState[h, o], model: mut PcNet[i, h, o], input: [i]f32, target: [o]f32, x_lr: f32 = 0.1, w_lr: f32 = 0.01) -> f32` | Continuous iPC step updating `state` and `model` simultaneously |
| `infer` | `fn infer[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], input: [i]f32, target: [o]f32, steps: Nat = 20, x_lr: f32 = 0.1) -> PcState[h, o]` | Iterative latent relaxation holding weights fixed |
| `settle_until` | `fn settle_until[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], state: PcState[h, o], input: [i]f32, target: [o]f32; state_lr: f32 = 0.1, tol: f32 = 0.001, max_steps: Nat = 100) -> Settled[h, o]` | Adaptive-compute latent relaxation stopping when `total_energy <= tol` or `max_steps` is reached |
| `updates` | `fn updates[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], state: PcState[h, o], input: [i]f32, target: [o]f32) -> PcNet[i, h, o]` | Local per-layer energy gradients compatible with `std.optim` |
