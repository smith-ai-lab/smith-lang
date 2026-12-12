---
type: specification
title: Optimizers
description: std.optim, with generic fixed-size SGD (stateless and stateful with momentum/weight decay), Adam/AdamW, and Muon (Newton-Schulz orthogonalized momentum with AdamW fallback) optimizers over arbitrary model structs.
status: built
built:
  - "`zeros_like[M]` and stateless `sgd_step[M]` over arbitrary fixed-size structs, tuples, and 1D/2D `f32` arrays via `Code[T]`"
  - "Stateful `Sgd[M]` with `init_sgd` and `sgd_update` supporting momentum and optional weight decay"
  - "Stateful `Adam[M]` with `init_adam` and `adam_update` supporting bias-corrected first/second moments and decoupled weight decay (AdamW)"
  - "Quintic `newton_schulz` orthogonalization and stateful `Muon[M]` with `muon_init` and `muon_step` (orthogonalized momentum with RMS scaling for 2D matrices, AdamW fallback for 1D/scalar/non-matrix parameters)"
---

# Optimizers

The module `std.optim` holds generic, fixed-size, effect-free optimizers that operate over any model type `M` composed of `f32` scalars, fixed-size 1D/2D arrays, tuples, and nested structs (including [`std.nn`](nn.md) layers). Updates are expanded at compile time via [`Code[T]`](../language/code.md) into plain fixed-size arithmetic, so the same training step runs identically on CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md).

## Stateless SGD

`sgd_step(model, grad, lr)` returns `model - lr * grad` element-wise across all float leaves of `model`.

```
use std.autodiff (value_and_grad)
use std.optim (sgd_step)

(_, g) = value_and_grad(model) { m -> loss(m) }
model = sgd_step(model, g, 0.01)
```

## Stateful SGD

`Sgd[M]` holds `lr`, `momentum` (default `0.0`), `weight_decay` (default `0.0`), and a fixed-size `velocity: M`. `init_sgd(model, lr, momentum, weight_decay)` initializes `velocity` to zeros matching `model`, and `sgd_update(opt, model, grad)` returns `(updated_opt, updated_model)`:

- `eff_g = g + weight_decay * p`
- `v' = momentum * v + eff_g`
- `p' = p - lr * v'`

## Adam and AdamW

`Adam[M]` holds hyperparameters (`lr`, `beta1`, `beta2`, `eps`, `weight_decay`), `step: Nat`, cached bias-correction powers (`beta1_pow`, `beta2_pow`), and fixed-size first and second moments `m: M` and `v: M`. `init_adam(model, lr, beta1, beta2, eps, weight_decay)` initializes moments to zeros and `step` to `0`, and `adam_update(opt, model, grad)` returns `(updated_opt, updated_model)` using bias-corrected moments and decoupled weight decay (`AdamW` when `weight_decay > 0.0`, standard `Adam` when `weight_decay == 0.0`).

```
use std.autodiff (value_and_grad)
use std.optim (adam_update, init_adam)

mut opt = init_adam(model, 0.01, 0.9, 0.999, 0.00000001, 0.0)
loop _ in 0..100 {
  (_, g) = value_and_grad(model) { m -> loss(m) }
  (next_opt, next_model) = adam_update(opt, model, g)
  opt = next_opt
  model = next_model
}
```

## Muon

`newton_schulz(g, steps)` maps a non-empty 2D `[m, n]f32` matrix `g` to an approximately semi-orthogonal matrix (`U @ U^T ≈ I` when `m <= n`, `U^T @ U ≈ I` when `m > n`) via `steps` (default `5`) iterations of the quintic Newton-Schulz polynomial (`a = 3.4445`, `b = -4.7750`, `c = 2.0315`) after Frobenius normalization `X = G / (||G||_F + 1e-7)`. When `m > n`, it transposes internally so the inner matrix product is always `min(m, n) x min(m, n)`, and zero matrices remain finite.

`Muon[M]` holds 2D-matrix hyperparameters (`lr = 0.02`, `momentum = 0.95`, `nesterov = true`, `ns_steps = 5`, `weight_decay = 0.0`), AdamW fallback hyperparameters (`adam_lr = 0.001`, `beta1 = 0.9`, `beta2 = 0.999`, `eps = 1e-8`), `step: Nat`, cached bias-correction powers (`beta1_pow`, `beta2_pow`), and fixed-size moment buffers `m: M` and `v: M`. `muon_init` initializes moments to zeros and `step` to `0`, and `muon_step(opt, model, grad)` returns `(updated_opt, updated_model)`:

- For non-empty 2D `[M, N]f32` fields: updates momentum `m' = momentum * m + g`, forms `u = g + momentum * m'` when `nesterov` is `true` (otherwise `u = m'`), orthogonalizes `orth = newton_schulz(u, ns_steps)`, scales by `sqrt(max(1.0, M / N))`, and applies decoupled weight decay `p' = p - lr * scale * orth - lr * weight_decay * p`.
- For 1D arrays, scalars, and other non-2D float fields: applies bias-corrected AdamW using `adam_lr`, `beta1`, `beta2`, `eps`, and `weight_decay`.

```
use std.autodiff (value_and_grad)
use std.optim

mut opt = optim.muon_init(model, 0.02, 0.95, 0.01, adam_lr: 0.01)
loop _ in 0..100 {
  (_, g) = value_and_grad(model) { m -> loss(m) }
  (next_opt, next_model) = optim.muon_step(opt, model, g)
  opt = next_opt
  model = next_model
}
```

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `zeros_like` | `fn zeros_like[M](model: Code[M]) -> Code[M]` | A zero-initialized value of type `M` |
| `sgd_step` | `fn sgd_step[M](model: Code[M], grad: Code[M], lr: Code[f32]) -> Code[M]` | Stateless gradient descent update `model - lr * grad` |
| `Sgd` | `struct Sgd[M]` | Stateful SGD optimizer with `lr`, `momentum`, `weight_decay`, and `velocity: M` |
| `init_sgd` | `fn init_sgd[M](model: Code[M], lr: Code[f32], momentum: Code[f32], weight_decay: Code[f32]) -> Code[Sgd[M]]` | Initializes `Sgd[M]` with zero velocity |
| `sgd_update` | `fn sgd_update[M](opt: Code[Sgd[M]], model: Code[M], grad: Code[M]) -> Code[(Sgd[M], M)]` | One stateful SGD step returning `(opt', model')` |
| `Adam` | `struct Adam[M]` | Stateful Adam/AdamW optimizer holding `step`, `m: M`, and `v: M` |
| `init_adam` | `fn init_adam[M](model: Code[M], lr: Code[f32], beta1: Code[f32], beta2: Code[f32], eps: Code[f32], weight_decay: Code[f32]) -> Code[Adam[M]]` | Initializes `Adam[M]` with zero moments and step `0` |
| `adam_update` | `fn adam_update[M](opt: Code[Adam[M]], model: Code[M], grad: Code[M]) -> Code[(Adam[M], M)]` | One stateful Adam/AdamW step returning `(opt', model')` |
| `newton_schulz` | `fn newton_schulz[m: Pos, n: Pos](g: [m, n]f32, steps: Nat = 5) -> [m, n]f32` | Quintic Newton-Schulz approximate semi-orthogonalization of a 2D matrix |
| `Muon` | `struct Muon[M]` | Stateful Muon optimizer holding 2D orthogonalized-momentum and AdamW fallback state |
| `muon_init` | `fn muon_init[M](model: Code[M], lr: f32 = 0.02, momentum: f32 = 0.95, weight_decay: f32 = 0.0; nesterov: bool = true, ns_steps: Nat = 5, adam_lr: f32 = 0.001, beta1: f32 = 0.9, beta2: f32 = 0.999, eps: f32 = 0.00000001) -> Code[Muon[M]]` | Initializes `Muon[M]` with zero moments and step `0` |
| `muon_step` | `fn muon_step[M](opt: Code[Muon[M]], model: Code[M], grad: Code[M]) -> Code[(Muon[M], M)]` | One stateful Muon step (Newton-Schulz on 2D matrices, AdamW fallback on 1D/scalar fields) returning `(opt', model')` |
