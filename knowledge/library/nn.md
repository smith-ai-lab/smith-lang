---
type: specification
title: Neural networks
description: std.nn and its layer submodules (std.nn.linear, std.nn.norm, std.nn.swiglu, std.nn.conv), with stateless functional ops, deterministic init constructors, Call impls, activations, losses, and VICReg/EMA helpers on CPU or GPU.
status: built
built:
  - "Stateless functional ops in `std.nn`: activations (`relu`, `sigmoid`, `silu`, `tanh`, `gelu`, `softmax`, `log_softmax`), losses (`mse` over `f32`/`f64`, `cross_entropy`, `one_hot`, `variance_loss`, `covariance_loss`, `vicreg_loss`), functional norms (`l2_norm`, `l1_norm`, stateless `rms_norm` over `f32`/`f64`), `ema_update` (over `f32`/`f64`), `patchify`, and `unpatchify` (over `f32`/`f64`)"
  - "`std.nn.linear`: `Linear[i: Nat, o: Nat]` (`f32`), `LinearF64[i: Nat, o: Nat]` (`f64`), `LinearInit[L]`, `init` (Kaiming normal), `init_xavier` (Xavier/Glorot normal), and `Call` impls for both `f32` and `f64`"
  - "`std.nn.norm`: `LayerNorm[d: Nat]` (`init_layer`, `layer_norm`, `Call`) and `RMSNorm[d: Nat]` (`init_rms`, N-D `rms_norm`, 1D `Call`)"
  - "`std.nn.swiglu`: `SwiGLU[i: Nat, h: Nat]`, `init`, N-D `apply`, and 1D `Call`"
  - "`std.nn.conv`: generalized N-dimensional `Conv[W, B]`, `init`, and `apply` (with `stride` and `pad`)"
  - "2D spatial primitives in `std.nn`: `bilinear_sample` and `avg_pool_2d` (pure and GPU-legal)"
---

# Neural networks

The module `std.nn` holds pure, stateless, effect-free neural network operations: activations, losses, functional norms (`l2_norm`, `l1_norm`, stateless `rms_norm`), whole-struct `ema_update`, and N-dimensional `patchify`/`unpatchify`. Stateful layers live in module-scoped submodules with `{module}.init` constructors and `Call` trait implementations: `std.nn.linear`, `std.nn.norm`, `std.nn.swiglu`, `std.nn.conv`, [`std.nn.attention`](attention.md), [`std.nn.titans` and `std.nn.delta`](nn-memory.md), [`std.nn.pc`](pc.md), [`std.nn.ssm`](ssm.md), and [`std.nn.evo`](evo.md).

Because every type has a fixed size and carries no `Alloc` or device tags, the same model code runs on the CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md), differentiates cleanly under [`std.autodiff`](autodiff.md), and checkpoints through [`std.safetensors`](safetensors.md).

## Linear layers (`std.nn.linear`)

`Linear[i: Nat, o: Nat]` holds `weight: [o, i]f32` and `bias: [o]f32` and implements `Call[Linear[i, o], [i]f32, [o]f32]`. `LinearF64[i: Nat, o: Nat]` holds `weight: [o, i]f64` and `bias: [o]f64` and implements `Call[LinearF64[i, o], [i]f64, [o]f64]`. Calling `w(x)` computes `weight @ x + bias` in the layer's float precision. Both implement `LinearInit[L]`: `linear.init(take key)` initializes weights deterministically from a [`std.random.Key`](random.md) with Kaiming normal scaling (`sqrt(2 / i)`) and zero biases, and `linear.init_xavier(take key)` uses Xavier/Glorot normal scaling (`sqrt(2 / (i + o))`).

```
use std.nn (relu)
use std.nn.linear
use std.random (seeded, split)

struct Mlp[i: Nat, h: Nat, o: Nat] {
  l1: linear.Linear[i, h]
  l2: linear.Linear[h, o]
}

fn forward[i: Nat, h: Nat, o: Nat](m: Mlp[i, h, o], x: [i]f32) -> [o]f32 {
  h0 = m.l1(x)
  h1 = for k { relu(h0[k]) }
  m.l2(h1)
}
```

## Normalization and feed-forward blocks (`std.nn.norm`, `std.nn.swiglu`)

`std.nn.norm` provides `LayerNorm[d: Nat]` (`gain: [d]f32`, `bias: [d]f32`), initialized by `norm.init_layer()` and callable as `ln(x)` or `norm.layer_norm(ln, x; eps)` (default `eps = 1e-5`), and `RMSNorm[d: Nat]` (`weight: [d]f32`), initialized to ones by `norm.init_rms()` and callable as `rn(x)` on `[d]f32` or `norm.rms_norm(rn, x; eps)` over the last axis of any 1D, 2D, 3D, or N-D `f32` array.

`std.nn.swiglu` provides `SwiGLU[i: Nat, h: Nat]` (`gate: Linear[i, h]`, `up: Linear[i, h]`, `down: Linear[h, i]`), initialized by `swiglu.init(take key)` and callable as `ffn(x)` on `[i]f32` or `swiglu.apply(ffn, x)` over the last axis of any 1D, 2D, 3D, or N-D `f32` array.

## Functional norms, activations, and losses (`std.nn`)

`l2_norm(x)` computes `sqrt(sum(x^2))` and `l1_norm(x)` computes `sum(|x|)` over any 1D, 2D, 3D, or N-D fixed-size `f32` or `f64` array, returning a scalar of the element float type. Stateless `rms_norm(x; eps)` normalizes `x / sqrt(mean(x^2) + eps)` (default `eps = 1e-5`) over the last axis of any N-D `f32` or `f64` array without requiring a learnable `RMSNorm` struct.

Scalar activations (`relu`, `sigmoid`, `silu`, `tanh`, `gelu`) apply to `f32` values and compose over arrays with `for i { ... }`. `softmax` and `log_softmax` operate over non-empty `[n]f32` vectors (`n: Pos`).

`mse` computes mean squared error between fixed-size `f32` or `f64` prediction and target arrays of any rank with positive dimensions, preserving the element float precision (`f32` or `f64`) and differentiating cleanly under [`std.autodiff`](autodiff.md). `cross_entropy` computes cross-entropy loss between unnormalized `[n]f32` logits and a target probability distribution (such as a vector from `one_hot`).

## Non-collapsing continuous representations (`std.nn`)

`ema_update(target, online, decay)` returns `decay * target + (1.0 - decay) * online` element-wise across any fixed-size `f32` or `f64` model struct, tuple, or fixed-size array via [`Code[T]`](../language/code.md), for JEPA / V-JEPA target encoders paired with [`std.autodiff.stop_grad`](autodiff.md).

`variance_loss(z; gamma, eps)` penalizes collapsed feature dimensions via the mean hinge `relu(gamma - sqrt(var(z[:, j]) + eps))`. `covariance_loss(z)` penalizes correlated feature dimensions via the sum of squared off-diagonal covariance entries divided by `d`. `vicreg_loss(z_pred, z_target; inv, var, cov)` combines invariance MSE with variance and covariance regularization.

## N-dimensional convolution and patchification (`std.nn.conv`, `std.nn`)

`std.nn.conv.Conv[W, B]` holds a weight tensor `weight: W` of shape `[out_c, in_c, k_0, ..., k_{d-1}]f32` and a bias vector `bias: B` of shape `[out_c]f32`, serving 1D audio (`[T, in_c]f32`), 2D images (`[H, W, in_c]f32`), 3D video (`[T, H, W, in_c]f32`), or any higher spatial rank with a single API. `conv.init(take key)` initializes `Conv[W, B]` deterministically with Kaiming He normal scaling (`sqrt(2 / (in_c * prod(k_m)))`) and zero biases. `conv.apply(layer, input; stride, pad)` validates all shapes at compile time via [`Code[T]`](../language/code.md) and emits a pure, differentiable, GPU-safe `for` expression producing `[o_0, ..., o_{d-1}, out_c]f32` where `o_m = (s_m + 2 * pad - k_m) / stride + 1`.

`std.nn.patchify(x, patch)` reshapes any `[s_0, ..., s_{d-1}, C]F` tensor (`F` in `f32`, `f64`, with every `s_m` divisible by `patch`) into `[prod(s_m / patch), patch^d * C]F` patches. `std.nn.unpatchify(patches, patch)` is its exact inverse, reconstructing `[s_0, ..., s_{d-1}, C]F` from the expected target type.

`std.nn.bilinear_sample(img, y, x, ch)` samples a `[h, w, c]f32` image at floating-point `(y, x)` for channel `ch: 0..c` with clamped borders, returning exact pixel values at integer coordinates and interpolating linearly between neighbors. `std.nn.avg_pool_2d[h, w, c, ph, pw](img)` computes exact non-overlapping `ph x pw` block averages into `[h / ph, w / pw, c]f32`. Both are pure and run identically on CPU and inside [`with device(gpu)`](../language/devices.md).

## What it holds

### `std.nn`

| Name | Signature | Gives |
| --- | --- | --- |
| `relu` | `fn relu(x: f32) -> f32` | `max(x, 0.0)` |
| `sigmoid` | `fn sigmoid(x: f32) -> f32` | `1.0 / (1.0 + exp(-x))` |
| `silu` | `fn silu(x: f32) -> f32` | `x * sigmoid(x)` |
| `tanh` | `fn tanh(x: f32) -> f32` | Hyperbolic tangent |
| `gelu` | `fn gelu(x: f32) -> f32` | Gaussian error linear unit (tanh approximation) |
| `softmax` | `fn softmax[n: Pos](x: [n]f32) -> [n]f32` | Max-shifted softmax probabilities |
| `log_softmax` | `fn log_softmax[n: Pos](x: [n]f32) -> [n]f32` | Max-shifted log-softmax |
| `mse` | `fn mse[X, F](pred: Code[X], target: Code[X]) -> Code[F]` | Mean squared error over any N-D `f32` or `f64` array |
| `cross_entropy` | `fn cross_entropy[n: Pos](logits: [n]f32, target: [n]f32) -> f32` | Cross-entropy loss over logits and target probabilities |
| `one_hot` | `fn one_hot[n: Pos](index: 0..n) -> [n]f32` | One-hot vector with `1.0` at `index` |
| `l2_norm` | `fn l2_norm[X, F](x: Code[X]) -> Code[F]` | Euclidean norm `sqrt(sum(x^2))` over any N-D `f32` or `f64` array |
| `l1_norm` | `fn l1_norm[X, F](x: Code[X]) -> Code[F]` | Manhattan norm `sum(\|x\|)` over any N-D `f32` or `f64` array |
| `rms_norm` | `fn rms_norm[X, E](x: Code[X]; eps: Code[E] = code { 0.00001 }) -> Code[X]` | Stateless root-mean-square normalization over the last axis of any N-D `f32` or `f64` array |
| `ema_update` | `fn ema_update[M, F](target: Code[M], online: Code[M], decay: Code[F]) -> Code[M]` | Whole-struct EMA `decay * target + (1.0 - decay) * online` over `f32` or `f64` models |
| `variance_loss` | `fn variance_loss[b: Pos, d: Pos](z: [b, d]f32; gamma: f32 = 1.0, eps: f32 = 0.0001) -> f32` | VICReg variance hinge loss across feature dimensions |
| `covariance_loss` | `fn covariance_loss[b: Pos, d: Pos](z: [b, d]f32) -> f32` | VICReg off-diagonal covariance penalty divided by `d` |
| `vicreg_loss` | `fn vicreg_loss[b: Pos, d: Pos](z_pred: [b, d]f32, z_target: [b, d]f32; inv: f32 = 25.0, var: f32 = 25.0, cov: f32 = 1.0) -> f32` | Full VICReg invariance, variance, and covariance loss |
| `patchify` | `fn patchify[X, Out](x: Code[X], patch: Pos) -> Code[Out]` | Generalized N-D tensor to `[N, P]f32` or `[N, P]f64` patch sequence |
| `unpatchify` | `fn unpatchify[P, Out](patches: Code[P], patch: Pos) -> Code[Out]` | Exact inverse of `patchify` into target `[s_0, ..., s_{d-1}, C]f32` or `f64` shape |
| `bilinear_sample` | `fn bilinear_sample[h: Pos, w: Pos, c: Pos](img: [h, w, c]f32, y: f32, x: f32, ch: 0..c) -> f32` | Clamped-border 2D bilinear sampling at `(y, x)` for channel `ch` |
| `avg_pool_2d` | `fn avg_pool_2d[h: Pos, w: Pos, c: Pos, ph: Pos, pw: Pos](img: [h, w, c]f32) -> [h / ph, w / pw, c]f32` | Exact non-overlapping `ph x pw` 2D block average pooling |

### `std.nn.linear`, `std.nn.norm`, `std.nn.swiglu`, `std.nn.conv`

| Module | Name | Signature | Gives |
| --- | --- | --- | --- |
| `std.nn.linear` | `Linear` | `struct Linear[i: Nat, o: Nat] { pub weight: [o, i]f32, pub bias: [o]f32 }` | Fixed-size `f32` linear layer with `Call[Linear[i, o], [i]f32, [o]f32]` |
| `std.nn.linear` | `LinearF64` | `struct LinearF64[i: Nat, o: Nat] { pub weight: [o, i]f64, pub bias: [o]f64 }` | Fixed-size `f64` linear layer with `Call[LinearF64[i, o], [i]f64, [o]f64]` |
| `std.nn.linear` | `LinearInit` | `trait LinearInit[L]` | Deterministic Kaiming and Xavier initializers for `Linear` and `LinearF64` |
| `std.nn.linear` | `init` | `fn init[L](key: take Key) -> L requires LinearInit[L]` | Deterministic Kaiming normal init with zero bias for `Linear[i, o]` or `LinearF64[i, o]` |
| `std.nn.linear` | `init_xavier` | `fn init_xavier[L](key: take Key) -> L requires LinearInit[L]` | Deterministic Xavier/Glorot normal init with zero bias for `Linear[i, o]` or `LinearF64[i, o]` |
| `std.nn.norm` | `LayerNorm` | `struct LayerNorm[d: Nat] { pub gain: [d]f32, pub bias: [d]f32 }` | Learnable layer normalization with `Call[LayerNorm[d], [d]f32, [d]f32]` |
| `std.nn.norm` | `init_layer` | `fn init_layer[d: Nat]() -> LayerNorm[d]` | Unit gains and zero biases |
| `std.nn.norm` | `layer_norm` | `fn layer_norm[d: Pos](n: LayerNorm[d], x: [d]f32; eps: f32 = 0.00001) -> [d]f32` | Layer normalization with configurable `eps` |
| `std.nn.norm` | `RMSNorm` | `struct RMSNorm[d: Nat] { pub weight: [d]f32 }` | Learnable RMSNorm scale with `Call[RMSNorm[d], [d]f32, [d]f32]` |
| `std.nn.norm` | `init_rms` | `fn init_rms[d: Nat]() -> RMSNorm[d]` | Unit `RMSNorm[d]` weights (`1.0`) |
| `std.nn.norm` | `rms_norm` | `fn rms_norm[N, X](norm: Code[N], x: Code[X]; eps: Code[f32] = code { 0.00001 }) -> Code[X]` | Learnable RMSNorm over the last axis of 1D/2D/3D/N-D `f32` arrays |
| `std.nn.swiglu` | `SwiGLU` | `struct SwiGLU[i: Nat, h: Nat] { pub gate: Linear[i, h], pub up: Linear[i, h], pub down: Linear[h, i] }` | SwiGLU feed-forward block with `Call[SwiGLU[i, h], [i]f32, [i]f32]` |
| `std.nn.swiglu` | `init` | `fn init[i: Pos, h: Pos](key: take Key) -> SwiGLU[i, h]` | Deterministic Kaiming normal init for `SwiGLU[i, h]` |
| `std.nn.swiglu` | `apply` | `fn apply[B, X](block: Code[B], x: Code[X]) -> Code[X]` | `down(silu(gate(x)) * up(x))` over the last axis of 1D/2D/3D/N-D `f32` arrays |
| `std.nn.conv` | `Conv` | `struct Conv[W, B] { pub weight: W, pub bias: B }` | Generalized N-dimensional convolution layer |
| `std.nn.conv` | `init` | `fn init[W, B](key: take Code[Key]) -> Code[Conv[W, B]]` | Deterministic Kaiming He init for N-D `Conv[W, B]` with zero bias |
| `std.nn.conv` | `apply` | `fn apply[W, B, X, Out](layer: Code[Conv[W, B]], input: Code[X]; stride: Pos = 1, pad: Nat = 0) -> Code[Out]` | Generalized N-dimensional convolution with compile-time shape checking |
