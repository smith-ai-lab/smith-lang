---
type: specification
title: Neural networks
description: std.nn, with fixed-size Linear and Norm layers, deterministic initialization, activations, and losses that differentiate under std.autodiff and run on CPU or GPU.
status: built
built:
  - "`Linear[i: Nat, o: Nat]`, `linear`, `apply`, `init_linear` (Kaiming normal), and `init_linear_xavier` (Xavier/Glorot normal) using `std.random.Key`"
  - "`Norm[d: Nat]`, `init_norm`, `layer_norm`, `RMSNorm[d: Nat]`, `rms_norm_init`, and N-D `rms_norm`"
  - "`SwiGLU[i: Nat, h: Nat]`, `swiglu_init`, and N-D `swiglu`"
  - "Activations `relu`, `sigmoid`, `silu`, `tanh`, `gelu`, `softmax`, and `log_softmax`"
  - "Losses `mse`, `cross_entropy`, `one_hot`, `variance_loss`, `covariance_loss`, and `vicreg_loss`"
  - "Whole-struct exponential moving average `ema_update[M]` via `Code[T]` for JEPA/V-JEPA target encoders"
  - "Generalized N-dimensional `Conv[W, B]`, `conv_init`, `conv` (with `stride` and `pad`), `patchify`, and `unpatchify` for 1D audio, 2D images, 3D video tubelets, or any N-D"
---

# Neural networks

The module `std.nn` holds fixed-size, effect-free neural network layers, initialization functions, activations, and losses. Because every type has a fixed size and carries no `Alloc` or device tags, the same model code runs on the CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md), and differentiates cleanly under [`std.autodiff`](autodiff.md). Specialized neural-network submodules live alongside it under `std.nn`: [`std.nn.attention`](attention.md), [`std.nn.memory`](nn-memory.md), [`std.nn.pc`](pc.md), [`std.nn.ssm`](ssm.md), and [`std.nn.evo`](evo.md).

## Linear layers

`Linear[i: Nat, o: Nat]` holds a weight matrix `weight: [o, i]f32` and bias vector `bias: [o]f32`. `linear` (and its alias `apply`) computes `weight @ x + bias`. `init_linear` initializes weights deterministically from a [`std.random.Key`](random.md) with Kaiming normal scaling (`sqrt(2 / i)`) and zero biases; `init_linear_xavier` uses Xavier/Glorot normal scaling (`sqrt(2 / (i + o))`).

```
use std.nn (Linear, apply, init_linear, relu)
use std.random (seeded, split)

struct Mlp[i: Nat, h: Nat, o: Nat] {
  l1: Linear[i, h]
  l2: Linear[h, o]
}

fn forward[i: Nat, h: Nat, o: Nat](m: Mlp[i, h, o], x: [i]f32) -> [o]f32 {
  h0 = apply(m.l1, x)
  h1 = for k { relu(h0[k]) }
  apply(m.l2, h1)
}
```

## Normalization and feed-forward blocks

`Norm[d: Nat]` holds learnable `gain: [d]f32` and `bias: [d]f32` vectors, initialized to ones and zeros by `init_norm()`. `layer_norm` normalizes a `[d]f32` vector by its mean and variance (`eps = 1e-5`).

`RMSNorm[d: Nat]` holds a learnable `weight: [d]f32` vector initialized to all `1.0` by `rms_norm_init()`. `rms_norm(norm, x; eps)` normalizes over the last dimension of any 1D, 2D, 3D, or N-D `f32` array (`x * weight / sqrt(mean(x^2) + eps)`, defaulting to `eps = 1e-5`).

`SwiGLU[i: Nat, h: Nat]` holds three `Linear` projections (`gate: Linear[i, h]`, `up: Linear[i, h]`, and `down: Linear[h, i]`), initialized deterministically by `swiglu_init(take key)`. `swiglu(block, x)` applies `down(silu(gate(x)) * up(x))` over the last dimension of any 1D, 2D, 3D, or N-D `f32` array. Both `RMSNorm` and `SwiGLU` are pure, differentiable under [`std.autodiff`](autodiff.md), executable inside [`with device(gpu)`](../language/devices.md), and checkpointable through [`std.safetensors`](safetensors.md).

## Activations and losses

Scalar activations (`relu`, `sigmoid`, `silu`, `tanh`, `gelu`) apply to `f32` values and compose over arrays with `for i { ... }`. `softmax` and `log_softmax` operate over non-empty `[n]f32` vectors (`n: Pos`).

`mse` computes mean squared error between `[n]f32` predictions and targets. `cross_entropy` computes cross-entropy loss between unnormalized `[n]f32` logits and a target probability distribution (such as a vector from `one_hot`).

## Non-collapsing continuous representations

`ema_update(target, online, decay)` returns `decay * target + (1.0 - decay) * online` element-wise across any fixed-size model struct, tuple, or 1D/2D `f32` array via [`Code[T]`](../language/code.md), for JEPA / V-JEPA target encoders paired with [`std.autodiff.stop_grad`](autodiff.md).

`variance_loss(z; gamma, eps)` penalizes collapsed feature dimensions via the mean hinge `relu(gamma - sqrt(var(z[:, j]) + eps))`. `covariance_loss(z)` penalizes correlated feature dimensions via the sum of squared off-diagonal covariance entries divided by `d`. `vicreg_loss(z_pred, z_target; inv, var, cov)` combines invariance MSE with variance and covariance regularization.

## N-dimensional convolution and patchification

`Conv[W, B]` holds a weight tensor `weight: W` of shape `[out_c, in_c, k_0, ..., k_{d-1}]f32` and a bias vector `bias: B` of shape `[out_c]f32`, serving 1D audio (`[T, in_c]f32`), 2D images (`[H, W, in_c]f32`), 3D video (`[T, H, W, in_c]f32`), or any higher spatial rank with a single API. `conv_init(take key)` initializes `Conv[W, B]` deterministically with Kaiming He normal scaling (`sqrt(2 / (in_c * prod(k_m)))`) and zero biases. `conv(layer, input; stride, pad)` validates all shapes at compile time via [`Code[T]`](../language/code.md) and emits a pure, differentiable, GPU-safe `for` expression producing `[o_0, ..., o_{d-1}, out_c]f32` where `o_m = (s_m + 2 * pad - k_m) / stride + 1`.

`patchify(x, patch)` reshapes any `[s_0, ..., s_{d-1}, C]f32` tensor (with every `s_m` divisible by `patch`) into `[prod(s_m / patch), patch^d * C]f32` patches (1D audio chunks, 2D image patches, 3D video tubelets). `unpatchify(patches, patch)` is its exact inverse, reconstructing `[s_0, ..., s_{d-1}, C]f32` from the expected target type.

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `Linear` | `struct Linear[i: Nat, o: Nat] { pub weight: [o, i]f32, pub bias: [o]f32 }` | A fixed-size linear layer |
| `linear` | `fn linear[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32) -> [o]f32` | `weight @ x + bias` |
| `apply` | `fn apply[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32) -> [o]f32` | Alias of `linear` |
| `init_linear` | `fn init_linear[i: Pos, o: Nat](key: take Key) -> Linear[i, o]` | Deterministic Kaiming normal init with zero bias |
| `init_linear_xavier` | `fn init_linear_xavier[i: Pos, o: Pos](key: take Key) -> Linear[i, o]` | Deterministic Xavier/Glorot normal init with zero bias |
| `Norm` | `struct Norm[d: Nat] { pub gain: [d]f32, pub bias: [d]f32 }` | Learnable normalization parameters |
| `init_norm` | `fn init_norm[d: Nat]() -> Norm[d]` | Unit gains and zero biases |
| `layer_norm` | `fn layer_norm[d: Pos](n: Norm[d], x: [d]f32) -> [d]f32` | Layer normalization (`eps = 1e-5`) |
| `RMSNorm` | `struct RMSNorm[d: Nat] { pub weight: [d]f32 }` | Learnable root-mean-square normalization scale |
| `rms_norm_init` | `fn rms_norm_init[d: Nat]() -> RMSNorm[d]` | Unit `RMSNorm[d]` weights (`1.0`) |
| `rms_norm` | `fn rms_norm[N, X](norm: Code[N], x: Code[X]; eps: f32 = 0.00001) -> Code[X]` | Root-mean-square normalization over the last axis of 1D/2D/3D/N-D `f32` arrays |
| `SwiGLU` | `struct SwiGLU[i: Nat, h: Nat] { pub gate: Linear[i, h], pub up: Linear[i, h], pub down: Linear[h, i] }` | SwiGLU feed-forward block |
| `swiglu_init` | `fn swiglu_init[i: Pos, h: Pos](key: take Key) -> SwiGLU[i, h]` | Deterministic Kaiming normal init for `SwiGLU[i, h]` |
| `swiglu` | `fn swiglu[B, X](block: Code[B], x: Code[X]) -> Code[X]` | `down(silu(gate(x)) * up(x))` over the last axis of 1D/2D/3D/N-D `f32` arrays |
| `relu` | `fn relu(x: f32) -> f32` | `max(x, 0.0)` |
| `sigmoid` | `fn sigmoid(x: f32) -> f32` | `1.0 / (1.0 + exp(-x))` |
| `silu` | `fn silu(x: f32) -> f32` | `x * sigmoid(x)` |
| `tanh` | `fn tanh(x: f32) -> f32` | Hyperbolic tangent |
| `gelu` | `fn gelu(x: f32) -> f32` | Gaussian error linear unit (tanh approximation) |
| `softmax` | `fn softmax[n: Pos](x: [n]f32) -> [n]f32` | Max-shifted softmax probabilities |
| `log_softmax` | `fn log_softmax[n: Pos](x: [n]f32) -> [n]f32` | Max-shifted log-softmax |
| `mse` | `fn mse[n: Pos](pred: [n]f32, target: [n]f32) -> f32` | Mean squared error |
| `cross_entropy` | `fn cross_entropy[n: Pos](logits: [n]f32, target: [n]f32) -> f32` | Cross-entropy loss over logits and target probabilities |
| `one_hot` | `fn one_hot[n: Pos](index: 0..n) -> [n]f32` | One-hot vector with `1.0` at `index` |
| `ema_update` | `fn ema_update[M](target: Code[M], online: Code[M], decay: Code[f32]) -> Code[M]` | Whole-struct EMA `decay * target + (1.0 - decay) * online` |
| `variance_loss` | `fn variance_loss[b: Pos, d: Pos](z: [b, d]f32; gamma: f32 = 1.0, eps: f32 = 0.0001) -> f32` | VICReg variance hinge loss across feature dimensions |
| `covariance_loss` | `fn covariance_loss[b: Pos, d: Pos](z: [b, d]f32) -> f32` | VICReg off-diagonal covariance penalty divided by `d` |
| `vicreg_loss` | `fn vicreg_loss[b: Pos, d: Pos](z_pred: [b, d]f32, z_target: [b, d]f32; inv: f32 = 25.0, var: f32 = 25.0, cov: f32 = 1.0) -> f32` | Full VICReg invariance, variance, and covariance loss |
| `Conv` | `struct Conv[W, B] { pub weight: W, pub bias: B }` | Generalized N-dimensional convolution layer |
| `conv_init` | `fn conv_init[W, B](key: take Code[Key]) -> Code[Conv[W, B]]` | Deterministic Kaiming He init for N-D `Conv[W, B]` with zero bias |
| `conv` | `fn conv[W, B, X, Out](layer: Code[Conv[W, B]], input: Code[X]; stride: Pos = 1, pad: Nat = 0) -> Code[Out]` | Generalized N-dimensional convolution with compile-time shape checking |
| `patchify` | `fn patchify[X, Out](x: Code[X], patch: Pos) -> Code[Out]` | Generalized N-D tensor to `[N, P]f32` patch sequence |
| `unpatchify` | `fn unpatchify[P, Out](patches: Code[P], patch: Pos) -> Code[Out]` | Exact inverse of `patchify` into target `[s_0, ..., s_{d-1}, C]f32` shape |
