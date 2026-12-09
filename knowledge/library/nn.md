---
type: specification
title: Neural networks
description: std.nn, with fixed-size Linear, Conv2d, and Norm layers, 2D patching primitives, deterministic initialization, activations, and losses that differentiate under std.autodiff and run on CPU or GPU.
status: built
built:
  - "`Linear[i: Nat, o: Nat]`, `linear`, `apply`, `init_linear` (Kaiming normal), and `init_linear_xavier` (Xavier/Glorot normal) using `std.random.Key`"
  - "`Norm[d: Nat]`, `init_norm`, `layer_norm`, and `rms_norm`"
  - "Activations `relu`, `sigmoid`, `silu`, `tanh`, `gelu`, `softmax`, and `log_softmax`"
  - "Losses `mse`, `cross_entropy`, `one_hot`, `variance_loss`, `covariance_loss`, and `vicreg_loss`"
  - "Whole-struct exponential moving average `ema_update[M]` via `Code[T]` for JEPA/V-JEPA target encoders"
  - "2D patching primitives `patchify` and `unpatchify` with compile-time shape checking"
  - "`Conv2d[in_c: Nat, out_c: Nat, kh: Nat, kw: Nat]`, `conv2d_init` (Kaiming normal), and `conv2d` with statically checked output spatial dimensions"
---

# Neural networks

The module `std.nn` holds fixed-size, effect-free neural network layers, 2D spatial primitives, initialization functions, activations, and losses. Because every type has a fixed size and carries no `Alloc` or device tags, the same model code runs on the CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md), and differentiates cleanly under [`std.autodiff`](autodiff.md).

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

## Patching

`patchify` splits a 2D multi-channel frame `[ph * p, pw * p, c]f32` into a row-major sequence of flattened patches `[ph * pw, p * p * c]f32`. `unpatchify` is its exact inverse, reconstructing `[ph * p, pw * p, c]f32` from `[ph * pw, p * p * c]f32` so `unpatchify(patchify(img))` recovers `img` bit-for-bit.

```
use std.nn (patchify, unpatchify)

fn round_trip(img: [4, 4, 3]f32) -> [4, 4, 3]f32 {
  patches = patchify[2, 2, 2, 3](img)
  unpatchify[2, 2, 2, 3](patches)
}
```

## 2D convolution

`Conv2d[in_c: Nat, out_c: Nat, kh: Nat, kw: Nat]` holds a 4D kernel `weight: [out_c, in_c, kh, kw]f32` and per-channel `bias: [out_c]f32`. `conv2d_init` initializes weights deterministically from a [`std.random.Key`](random.md) with Kaiming normal scaling (`sqrt(2 / (in_c * kh * kw))`) and zero biases.

`conv2d` applies a `Conv2d` layer to an `[h, w, in_c]f32` frame with named `stride: Pos = 1` and zero-padding `pad: Nat = 0`, producing `[oh, ow, out_c]f32`. Its `requires` contract checks statically that `oh == (h + 2 * pad - kh) / stride + 1` and `ow == (w + 2 * pad - kw) / stride + 1`.

```
use std.nn (Conv2d, conv2d, conv2d_init)
use std.random (seeded)

fn features(img: [4, 4, 3]f32) -> [4, 4, 8]f32 {
  layer: Conv2d[3, 8, 3, 3] = conv2d_init(seeded(7))
  conv2d(layer, img, stride: 1, pad: 1)
}
```

## Normalization

`Norm[d: Nat]` holds learnable `gain: [d]f32` and `bias: [d]f32` vectors, initialized to ones and zeros by `init_norm()`. `layer_norm` normalizes a `[d]f32` vector by its mean and variance (`eps = 1e-5`); `rms_norm` normalizes by its root mean square using a `gain: [d]f32` vector.

## Activations and losses

Scalar activations (`relu`, `sigmoid`, `silu`, `tanh`, `gelu`) apply to `f32` values and compose over arrays with `for i { ... }`. `softmax` and `log_softmax` operate over non-empty `[n]f32` vectors (`n: Pos`).

`mse` computes mean squared error between `[n]f32` predictions and targets. `cross_entropy` computes cross-entropy loss between unnormalized `[n]f32` logits and a target probability distribution (such as a vector from `one_hot`).

## Non-collapsing continuous representations

`ema_update(target, online, decay)` returns `decay * target + (1.0 - decay) * online` element-wise across any fixed-size model struct, tuple, or 1D/2D `f32` array via [`Code[T]`](../language/code.md), for JEPA / V-JEPA target encoders paired with [`std.autodiff.stop_grad`](autodiff.md).

`variance_loss(z; gamma, eps)` penalizes collapsed feature dimensions via the mean hinge `relu(gamma - sqrt(var(z[:, j]) + eps))`. `covariance_loss(z)` penalizes correlated feature dimensions via the sum of squared off-diagonal covariance entries divided by `d`. `vicreg_loss(z_pred, z_target; inv, var, cov)` combines invariance MSE with variance and covariance regularization.

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `Linear` | `struct Linear[i: Nat, o: Nat] { pub weight: [o, i]f32, pub bias: [o]f32 }` | A fixed-size linear layer |
| `linear` | `fn linear[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32) -> [o]f32` | `weight @ x + bias` |
| `apply` | `fn apply[i: Nat, o: Nat](layer: Linear[i, o], x: [i]f32) -> [o]f32` | Alias of `linear` |
| `init_linear` | `fn init_linear[i: Pos, o: Nat](key: take Key) -> Linear[i, o]` | Deterministic Kaiming normal init with zero bias |
| `init_linear_xavier` | `fn init_linear_xavier[i: Pos, o: Pos](key: take Key) -> Linear[i, o]` | Deterministic Xavier/Glorot normal init with zero bias |
| `patchify` | `fn patchify[ph: Pos, pw: Pos, p: Pos, c: Pos](frame: [ph * p, pw * p, c]f32) -> [ph * pw, p * p * c]f32` | Splits a 2D frame into flattened patches |
| `unpatchify` | `fn unpatchify[ph: Pos, pw: Pos, p: Pos, c: Pos](patches: [ph * pw, p * p * c]f32) -> [ph * p, pw * p, c]f32` | Reconstructs a 2D frame from flattened patches |
| `Conv2d` | `struct Conv2d[in_c: Nat, out_c: Nat, kh: Nat, kw: Nat] { pub weight: [out_c, in_c, kh, kw]f32, pub bias: [out_c]f32 }` | A fixed-size 2D convolution layer |
| `conv2d_init` | `fn conv2d_init[in_c: Pos, out_c: Nat, kh: Pos, kw: Pos](key: take Key) -> Conv2d[in_c, out_c, kh, kw]` | Deterministic Kaiming normal init with zero bias |
| `conv2d` | `fn conv2d[h: Pos, w: Pos, in_c: Pos, out_c: Nat, kh: Pos, kw: Pos, oh: Pos, ow: Pos](layer: Conv2d[in_c, out_c, kh, kw], input: [h, w, in_c]f32; stride: Pos = 1, pad: Nat = 0) -> [oh, ow, out_c]f32` | 2D spatial convolution with statically checked output size |
| `Norm` | `struct Norm[d: Nat] { pub gain: [d]f32, pub bias: [d]f32 }` | Learnable normalization parameters |
| `init_norm` | `fn init_norm[d: Nat]() -> Norm[d]` | Unit gains and zero biases |
| `layer_norm` | `fn layer_norm[d: Pos](n: Norm[d], x: [d]f32) -> [d]f32` | Layer normalization (`eps = 1e-5`) |
| `rms_norm` | `fn rms_norm[d: Pos](gain: [d]f32, x: [d]f32) -> [d]f32` | Root-mean-square normalization (`eps = 1e-5`) |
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
