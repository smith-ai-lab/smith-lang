---
type: specification
title: Optimizers
description: std.optim (stateless sgd, zeros_like) and stateful optimizer submodules std.optim.sgd, std.optim.adam, and std.optim.muon over arbitrary fixed-size model structs.
status: built
built:
  - "`std.optim`: `zeros_like[M]` and stateless `sgd[M]` with keyword default `lr` supporting runtime `f32` values"
  - "`std.optim.sgd`: stateful `Sgd[M]` with `init` (keyword defaults with runtime `f32`) and `step` supporting momentum and weight decay"
  - "`std.optim.adam`: stateful `Adam[M]` with `init` (keyword defaults with runtime `f32`) and `step` supporting bias-corrected moments and decoupled weight decay (AdamW)"
  - "`std.optim.muon`: quintic `newton_schulz` orthogonalization and stateful `Muon[M]` with `init` (keyword defaults with runtime `f32`) and `step` (orthogonalized momentum with RMS scaling for 2D matrices, AdamW fallback for 1D/scalar/non-matrix parameters)"
---

# Optimizers

The module `std.optim` and its submodules (`std.optim.sgd`, `std.optim.adam`, `std.optim.muon`) hold generic, fixed-size, effect-free optimizers that operate over any model type `M` composed of `f32` scalars, fixed-size 1D/2D/N-D arrays, tuples, and nested structs (including [`std.nn`](nn.md) layers). Updates are expanded at compile time via [`Code[T]`](../language/code.md) into plain fixed-size arithmetic, so the same training step runs identically on CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md). All constructors and stateless `optim.sgd` support keyword defaults and accept runtime `f32` hyperparameters.

## Stateless SGD (`std.optim`)

`optim.sgd(model, grad, lr)` returns `model - lr * grad` element-wise across all float leaves of `model` (`lr` defaults to `0.01`).

```
use std.autodiff (value_and_grad)
use std.optim

(_, g) = value_and_grad(model) { m -> loss(m) }
model = optim.sgd(model, g, lr: 0.01)
```

## Stateful SGD (`std.optim.sgd`)

`Sgd[M]` holds `lr`, `momentum` (default `0.0`), `weight_decay` (default `0.0`), and a fixed-size `velocity: M`. `sgd.init(model, lr, momentum, weight_decay)` initializes `velocity` to zeros matching `model`, and `sgd.step(opt, model, grad)` returns `(updated_opt, updated_model)`:

- `eff_g = g + weight_decay * p`
- `v' = momentum * v + eff_g`
- `p' = p - lr * v'`

## Adam and AdamW (`std.optim.adam`)

`Adam[M]` holds hyperparameters (`lr = 0.001`, `beta1 = 0.9`, `beta2 = 0.999`, `eps = 1e-8`, `weight_decay = 0.0`), `step: Nat`, cached bias-correction powers (`beta1_pow`, `beta2_pow`), and fixed-size first and second moments `m: M` and `v: M`. `adam.init(model, lr, beta1, beta2, eps, weight_decay)` initializes moments to zeros and `step` to `0`, and `adam.step(opt, model, grad)` returns `(updated_opt, updated_model)` using bias-corrected moments and decoupled weight decay (`AdamW` when `weight_decay > 0.0`, standard `Adam` when `weight_decay == 0.0`).

```
use std.autodiff (value_and_grad)
use std.optim.adam

mut opt = adam.init(model, lr: 0.01)
loop _ in 0..100 {
  (_, g) = value_and_grad(model) { m -> loss(m) }
  (next_opt, next_model) = adam.step(opt, model, g)
  opt = next_opt
  model = next_model
}
```

## Muon (`std.optim.muon`)

`muon.newton_schulz(g, steps)` maps a non-empty 2D `[m, n]f32` matrix `g` to an approximately semi-orthogonal matrix (`U @ U^T ≈ I` when `m <= n`, `U^T @ U ≈ I` when `m > n`) via `steps` (default `5`) iterations of the quintic Newton-Schulz polynomial (`a = 3.4445`, `b = -4.7750`, `c = 2.0315`) after Frobenius normalization `X = G / (||G||_F + 1e-7)`. When `m > n`, it transposes internally so the inner matrix product is always `min(m, n) x min(m, n)`, and zero matrices remain finite.

`Muon[M]` holds 2D-matrix hyperparameters (`lr = 0.02`, `momentum = 0.95`, `nesterov = true`, `ns_steps = 5`, `weight_decay = 0.0`), AdamW fallback hyperparameters (`adam_lr = 0.001`, `beta1 = 0.9`, `beta2 = 0.999`, `eps = 1e-8`), `step: Nat`, cached bias-correction powers (`beta1_pow`, `beta2_pow`), and fixed-size moment buffers `m: M` and `v: M`. `muon.init` initializes moments to zeros and `step` to `0`, and `muon.step(opt, model, grad)` returns `(updated_opt, updated_model)`:

- For non-empty 2D `[M, N]f32` fields: updates momentum `m' = momentum * m + g`, forms `u = g + momentum * m'` when `nesterov` is `true` (otherwise `u = m'`), orthogonalizes `orth = newton_schulz(u, ns_steps)`, scales by `sqrt(max(1.0, M / N))`, and applies decoupled weight decay `p' = p - lr * scale * orth - lr * weight_decay * p`.
- For 1D arrays, scalars, and other non-2D float fields: applies bias-corrected AdamW using `adam_lr`, `beta1`, `beta2`, `eps`, and `weight_decay`.

```
use std.autodiff (value_and_grad)
use std.optim.muon

mut opt = muon.init(model, lr: 0.02, weight_decay: 0.01, adam_lr: 0.01)
loop _ in 0..100 {
  (_, g) = value_and_grad(model) { m -> loss(m) }
  (next_opt, next_model) = muon.step(opt, model, g)
  opt = next_opt
  model = next_model
}
```

## What they hold

| Module | Name | Signature | Gives |
| --- | --- | --- | --- |
| `std.optim` | `zeros_like` | `fn zeros_like[M](model: Code[M]) -> Code[M]` | A zero-initialized value of type `M` |
| `std.optim` | `sgd` | `fn sgd[M](model: Code[M], grad: Code[M], lr: Code[f32] = code { 0.01 }) -> Code[M]` | Stateless gradient descent update `model - lr * grad` |
| `std.optim.sgd` | `Sgd` | `struct Sgd[M]` | Stateful SGD optimizer with `lr`, `momentum`, `weight_decay`, and `velocity: M` |
| `std.optim.sgd` | `init` | `fn init[M](model: Code[M], lr: Code[f32] = code { 0.01 }, momentum: Code[f32] = code { 0.0 }, weight_decay: Code[f32] = code { 0.0 }) -> Code[Sgd[M]]` | Initializes `Sgd[M]` with zero velocity |
| `std.optim.sgd` | `step` | `fn step[M](opt: Code[Sgd[M]], model: Code[M], grad: Code[M]) -> Code[(Sgd[M], M)]` | One stateful SGD step returning `(opt', model')` |
| `std.optim.adam` | `Adam` | `struct Adam[M]` | Stateful Adam/AdamW optimizer holding `step`, `m: M`, and `v: M` |
| `std.optim.adam` | `init` | `fn init[M](model: Code[M], lr: Code[f32] = code { 0.001 }, beta1: Code[f32] = code { 0.9 }, beta2: Code[f32] = code { 0.999 }, eps: Code[f32] = code { 0.00000001 }, weight_decay: Code[f32] = code { 0.0 }) -> Code[Adam[M]]` | Initializes `Adam[M]` with zero moments and step `0` |
| `std.optim.adam` | `step` | `fn step[M](opt: Code[Adam[M]], model: Code[M], grad: Code[M]) -> Code[(Adam[M], M)]` | One stateful Adam/AdamW step returning `(opt', model')` |
| `std.optim.muon` | `newton_schulz` | `fn newton_schulz[m: Pos, n: Pos](g: [m, n]f32, steps: Nat = 5) -> [m, n]f32` | Quintic Newton-Schulz approximate semi-orthogonalization of a 2D matrix |
| `std.optim.muon` | `Muon` | `struct Muon[M]` | Stateful Muon optimizer holding 2D orthogonalized-momentum and AdamW fallback state |
| `std.optim.muon` | `init` | `fn init[M](model: Code[M], lr: Code[f32] = code { 0.02 }, momentum: Code[f32] = code { 0.95 }, weight_decay: Code[f32] = code { 0.0 }; nesterov: Code[bool] = code { true }, ns_steps: Code[Nat] = code { 5 }, adam_lr: Code[f32] = code { 0.001 }, beta1: Code[f32] = code { 0.9 }, beta2: Code[f32] = code { 0.999 }, eps: Code[f32] = code { 0.00000001 }) -> Code[Muon[M]]` | Initializes `Muon[M]` with zero moments and step `0` |
| `std.optim.muon` | `step` | `fn step[M](opt: Code[Muon[M]], model: Code[M], grad: Code[M]) -> Code[(Muon[M], M)]` | One stateful Muon step (Newton-Schulz on 2D matrices, AdamW fallback on 1D/scalar fields) returning `(opt', model')` |
