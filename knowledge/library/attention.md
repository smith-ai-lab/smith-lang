---
type: specification
title: Attention
description: std.nn.attention, with rotary positional embeddings (RoPE), causal and bidirectional scaled dot-product attention (SDPA), and multi-head / grouped-query attention (MHA / GQA) on CPU or GPU.
status: built
built:
  - "`rope` rotary positional embeddings over `[t, dh]f32`, `[t, h, dh]f32`, and `[b, t, h, dh]f32` with compile-time even head-dimension checking"
  - "`sdpa` scaled dot-product attention (`softmax((q @ k^T) / sqrt(dh) + mask) @ v`) with max-subtraction and exact zero causal masking"
  - "`Attention[d, h, kvh]`, `attention_init`, and `apply` supporting MHA (`h == kvh`) and GQA (`h % kvh == 0`) with RoPE, differentiable under `std.autodiff`, runnable inside `with device(gpu)`, and checkpointable through `std.safetensors`"
---

# Attention

The module `std.nn.attention` holds fixed-size, effect-free attention building blocks: rotary positional embeddings (`rope`), scaled dot-product attention (`sdpa`), and multi-head / grouped-query self-attention (`Attention`, `attention_init`, `apply`). Because every type has a fixed size and carries no `Alloc` or device tags, the same code runs on the CPU and inside [`with device(gpu)`](../language/devices.md) or [`std.gpu.Buffer`](gpu.md), differentiates cleanly under [`std.autodiff`](autodiff.md), and checkpoints through [`std.safetensors`](safetensors.md).

## Rotary positional embeddings (`rope`)

`rope(x, base)` applies pairwise sin/cos rotation across sequence positions to `[t, dh]f32`, `[t, h, dh]f32`, or `[b, t, h, dh]f32` arrays with positive even head dimension `dh` (`base` defaults to `10000.0`). For each pair `k` in `0..(dh / 2)` at sequence position `pos`:

- `theta = pos / base^(2k / dh)`
- `out[..., 2k] = x[..., 2k] * cos(theta) - x[..., 2k + 1] * sin(theta)`
- `out[..., 2k + 1] = x[..., 2k] * sin(theta) + x[..., 2k + 1] * cos(theta)`

Because each pair undergoes an orthogonal 2D rotation, `rope` preserves vector L2 norm.

## Scaled dot-product attention (`sdpa`)

`sdpa(q, k, v, causal)` computes `softmax((q @ k^T) / sqrt(dh) + mask) @ v` over `q: [tq, dh]f32`, `k: [tk, dh]f32`, and `v: [tk, dv]f32` (`causal` defaults to `false`). Each query row subtracts its maximum score before exponentiation for numerical stability. When `causal == true`, entries with `j > i` are masked before max-subtraction and multiplied by exact `0.0`, so perturbing any future token `k[j]` or `v[j]` (`j > i`) produces zero change in output row `i`.

## Multi-head and grouped-query attention (`Attention`)

`Attention[d, h, kvh]` holds four [`Linear`](nn.md) projections: `wq: Linear[d, d]`, `wk: Linear[d, kvh * (d / h)]`, `wv: Linear[d, kvh * (d / h)]`, and `wo: Linear[d, d]`. For standard multi-head attention (`h == kvh`), `wk` and `wv` project to `d` (`Attention[d, h, h]`). For grouped-query attention (`h % kvh == 0`), they project to `kvh * (d / h)` (`Attention[d, h, kvh]`).

`attention_init(take key)` initializes all four projections deterministically with Xavier/Glorot normal weights and zero biases. `apply(layer, x, causal, rope_base)` projects `x: [t, d]f32` into Q, K, and V, reshapes into heads, applies `rope` to Q and K when `d / h` is even, maps each query head `hi` to key/value head `hi / (h / kvh)`, runs scaled dot-product attention, concatenates heads, and projects through `wo`.

```
use std.nn.attention (Attention, apply, attention_init)
use std.random (seeded)

fn forward(layer: Attention[8, 4, 2], x: [3, 8]f32) -> [3, 8]f32 {
  apply(layer, x, causal: true)
}

fn make_layer() -> Attention[8, 4, 2] {
  attention_init(seeded(42))
}
```

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `Attention` | `struct Attention[d: Nat, h: Nat, kvh: Nat] { pub wq: Linear[d, d], pub wk: Linear[d, kvh * (d / h)], pub wv: Linear[d, kvh * (d / h)], pub wo: Linear[d, d] }` | Fixed-size MHA / GQA self-attention layer |
| `attention_init` | `fn attention_init[d: Pos, h: Pos, kvh: Pos](key: take Key) -> Attention[d, h, kvh]` | Deterministic Xavier normal initialization with zero biases |
| `rope` | `fn rope[X](x: Code[X], base: f32 = 10000.0) -> Code[X]` | Rotary positional embeddings over `[t, dh]f32`, `[t, h, dh]f32`, or `[b, t, h, dh]f32` |
| `sdpa` | `fn sdpa[tq: Pos, tk: Pos, dh: Pos, dv: Pos](q: [tq, dh]f32, k: [tk, dh]f32, v: [tk, dv]f32, causal: bool = false) -> [tq, dv]f32` | Numerically stable scaled dot-product attention with optional causal masking |
| `apply` | `fn apply[t: Pos, d: Pos, h: Pos, kvh: Pos](layer: Attention[d, h, kvh], x: [t, d]f32, causal: bool = false, rope_base: f32 = 10000.0) -> [t, d]f32` | Multi-head / grouped-query self-attention with RoPE and SDPA |
