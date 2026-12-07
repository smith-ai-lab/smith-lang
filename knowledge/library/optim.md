---
type: specification
title: Optimizers
description: std.optim, with generic fixed-size SGD (stateless and stateful with momentum/weight decay) and Adam/AdamW optimizers over arbitrary model structs.
status: built
built:
  - "`zeros_like[M]` and stateless `sgd_step[M]` over arbitrary fixed-size structs, tuples, and 1D/2D `f32` arrays via `Code[T]`"
  - "Stateful `Sgd[M]` with `init_sgd` and `sgd_update` supporting momentum and optional weight decay"
  - "Stateful `Adam[M]` with `init_adam` and `adam_update` supporting bias-corrected first/second moments and decoupled weight decay (AdamW)"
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
