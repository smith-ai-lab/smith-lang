---
type: specification
title: Predictive coding and local learning
description: std.pc, with Hebbian/Oja local synaptic rules and predictive coding (continuous iPC tick and settle-then-update infer/updates) over fixed-size models on CPU or GPU.
status: built
built:
  - "Hebbian and Oja local rules (`hebbian`, `oja`, `hebbian_step`, `oja_step`) over `std.nn.Linear[i, o]`"
  - "Local error and energy primitives (`error`, `energy`, `local_grad`, `propagate_error`) for custom multi-layer predictive coding networks"
  - "Fixed-size `PcNet[i, h, o]` and `PcState[h, o]` with `init_pc_net`, `forward`, `init_state`, and `total_energy`"
  - "Continuous Incremental Predictive Coding (`tick`) updating latent activities and weights simultaneously in one local pass"
  - "Settle-then-update predictive coding (`infer`, `updates`) returning `PcNet[i, h, o]` energy gradients compatible with `std.optim`"
---

# Predictive coding and local learning

The module `std.pc` holds fixed-size, effect-free local learning rules: Hebbian and Oja synaptic updates, and predictive coding in both continuous pause-free form (Incremental Predictive Coding, iPC) and settle-then-update form. Because every type has a fixed size and carries no `Alloc` or device tags, the same code runs on the CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md) with no global backward tape.

## Hebbian and Oja rules

`hebbian(x, y)` computes the outer-product synaptic potentiation `dW[r, c] = y[r] * x[c]` with zero bias delta as a [`Linear[i, o]`](nn.md). `oja(layer, x, y)` adds the stabilizing decay term `dW[r, c] = y[r] * x[c] - y[r] * y[r] * layer.weight[r, c]`, which keeps weight rows normalized and converges to the principal eigenvector direction without weight blowup. `hebbian_step` and `oja_step` apply one ascent step `W <- W + lr * dW`.

```
use std.nn (Linear, linear)
use std.pc (oja_step)

mut w: Linear[2, 1] = Linear(weight: [[0.5, 0.5]], bias: [0.0])
y = linear(w, x)
w = oja_step(w, x, y, 0.05)
```

## Local energy primitives

`error(pred, target)` returns `target - pred` and `energy(pred, target)` returns `0.5 * sum((target - pred)^2)`. `local_grad(pre, err)` returns the local energy gradient `dE/d(layer)` (`weight[r, c] = -(err[r] * pre[c])`, `bias[r] = -(err[r])`), and `propagate_error(layer, err)` projects a layer's error back to its pre-synaptic neighbor (`W^T @ err`). These compose into arbitrary-depth predictive coding networks.

## Continuous predictive coding (`tick`)

`PcNet[i, h, o]` holds fixed-size weights and biases (`w1: [h, i]f32`, `b1: [h]f32`, `w2: [o, h]f32`, `b2: [o]f32`) for a two-layer network with `tanh` hidden activations, initialized deterministically by `init_pc_net(take key)`. `PcState[h, o]` holds persistent latent activities `hidden: [h]f32` and the latest output prediction `pred: [o]f32`, initialized at the forward equilibrium by `init_state(model, input)`.

`tick(mut state, mut model, input, target, x_lr, w_lr)` performs one continuous iPC step: it updates latent activities `state.hidden` at fast rate `x_lr` and both layers of `model` at slow rate `w_lr` in a single local pass, returning `total_energy` before the step. Passing `w_lr: 0.0` runs pure inference without modifying weights.

```
use std.pc (PcNet, init_pc_net, init_state, tick)
use std.random (seeded)

mut model: PcNet[2, 4, 1] = init_pc_net(seeded(7))
mut state = init_state(model, x)
_ = tick(mut state, mut model, x, y, 0.25, 0.03)
```

## Settle-then-update (`infer` and `updates`)

For classic predictive coding or hybrid training with [`std.optim`](optim.md), `infer(model, input, target, steps, x_lr)` holds `model` fixed and relaxes `state` for `steps` iterations to minimize `total_energy`. `updates(model, state, input, target)` returns local per-layer energy gradients as `PcNet[i, h, o]`, which plugs directly into `sgd_step`, `sgd_update`, or `adam_update`.

```
use std.optim (adam_update, init_adam)
use std.pc (PcNet, infer, init_pc_net, updates)
use std.random (seeded)

mut model: PcNet[2, 4, 1] = init_pc_net(seeded(7))
mut opt = init_adam(model, 0.05, 0.9, 0.999, 0.00000001, 0.0)
settled = infer(model, x, y, 8, 0.25)
grads = updates(model, settled, x, y)
(next_opt, next_model) = adam_update(opt, model, grads)
```

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `hebbian` | `fn hebbian[i: Nat, o: Nat](x: [i]f32, y: [o]f32) -> Linear[i, o]` | Local Hebbian potentiation `y[r] * x[c]` |
| `oja` | `fn oja[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32, y: [o]f32) -> Linear[i, o]` | Stabilized Oja update `y[r] * x[c] - y[r]^2 * W[r, c]` |
| `hebbian_step` | `fn hebbian_step[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32, y: [o]f32, lr: f32) -> Linear[i, o]` | One Hebbian ascent step `W + lr * hebbian(x, y)` |
| `oja_step` | `fn oja_step[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32, y: [o]f32, lr: f32) -> Linear[i, o]` | One Oja ascent step `W + lr * oja(layer, x, y)` |
| `error` | `fn error[n: Nat](pred: [n]f32, target: [n]f32) -> [n]f32` | Local prediction error `target - pred` |
| `energy` | `fn energy[n: Nat](pred: [n]f32, target: [n]f32) -> f32` | Local prediction error energy `0.5 * sum((target - pred)^2)` |
| `local_grad` | `fn local_grad[i: Nat, o: Nat](pre: [i]f32, err: [o]f32) -> Linear[i, o]` | Local energy gradient `dE/d(layer)` compatible with `std.optim` |
| `propagate_error` | `fn propagate_error[i: Nat, o: Nat](layer: Linear[i, o], err: [o]f32) -> [i]f32` | Pre-synaptic error projection `W^T @ err` |
| `PcNet` | `struct PcNet[i: Nat, h: Nat, o: Nat] { pub w1: [h, i]f32, pub b1: [h]f32, pub w2: [o, h]f32, pub b2: [o]f32 }` | Two-layer predictive coding network |
| `PcState` | `struct PcState[h: Nat, o: Nat] { pub hidden: [h]f32, pub pred: [o]f32 }` | Persistent latent activities and output prediction |
| `init_pc_net` | `fn init_pc_net[i: Pos, h: Pos, o: Nat](key: take Key) -> PcNet[i, h, o]` | Deterministic Kaiming normal initialization of `PcNet` |
| `forward` | `fn forward[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], input: [i]f32) -> [o]f32` | Forward pass `l2(tanh(l1(input)))` |
| `init_state` | `fn init_state[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], input: [i]f32) -> PcState[h, o]` | Forward-equilibrium latent state for `input` |
| `total_energy` | `fn total_energy[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], state: PcState[h, o], input: [i]f32, target: [o]f32) -> f32` | Total local variational free energy across layers |
| `tick` | `fn tick[i: Nat, h: Nat, o: Nat](state: mut PcState[h, o], model: mut PcNet[i, h, o], input: [i]f32, target: [o]f32, x_lr: f32, w_lr: f32) -> f32` | Continuous iPC step updating `state` and `model` simultaneously |
| `infer` | `fn infer[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], input: [i]f32, target: [o]f32, steps: Nat, x_lr: f32) -> PcState[h, o]` | Iterative latent relaxation holding weights fixed |
| `updates` | `fn updates[i: Nat, h: Nat, o: Nat](model: PcNet[i, h, o], state: PcState[h, o], input: [i]f32, target: [o]f32) -> PcNet[i, h, o]` | Local per-layer energy gradients compatible with `std.optim` |
