---
type: specification
title: Evolutionary meta-learning
description: std.nn.evo, with whole-struct crossover and Gaussian mutation over Code[T], Git Re-Basin neuron alignment, and deterministic tournament and elitist selection.
status: built
built:
  - "Whole-struct `crossover_lerp[M]`, `crossover_uniform[M]`, and `mutate[M]` via `Code[T]` over `f32` scalars, fixed-size arrays/matrices, tuples, and structs"
  - "Greedy cosine-similarity neuron alignment `align_neurons` with `permute_rows`, `permute_vec`, and `permute_cols`"
  - "Deterministic `tournament_select`, `best_index`, and `top_k` selection helpers"
---

# Evolutionary meta-learning

The module `std.nn.evo` holds pure, fixed-size primitives for evolving populations of models: whole-struct weight recombination and Gaussian mutation, Git Re-Basin neuron alignment, and tournament / elitist selection. Every operation is deterministic given a [`std.random.Key`](random.md) and carries no `Alloc` effect. Importing `use std.nn.evo` binds the default local qualifier `evo`.

## Whole-struct recombination and mutation

`crossover_lerp(a, b, ratio)`, `crossover_uniform(a, b, key)`, and `mutate(model, rate, scale, key)` walk any fixed-size model type `M` made of `f32` scalars, fixed-size arrays or matrices, tuples, and structs at compile time via [`Code[T]`](../language/code.md), emitting `for` loops over array dimensions rather than unrolling elements.

- `crossover_lerp(a, b, ratio)` computes `(1.0 - ratio) * a + ratio * b` element-wise, so `ratio = 0.0` gives `a` and `ratio = 1.0` gives `b`.
- `crossover_uniform(a, b, key)` deterministically picks each element from `a` or `b` with 50/50 probability using `key`.
- `mutate(model, rate, scale, key)` perturbs each `f32` element with probability `rate` by adding zero-mean Gaussian noise with standard deviation `scale` (Box-Muller transform from `std.random.threefry`).

```
use std.nn.evo
use std.nn (Linear, init_linear)
use std.random (seeded, split)

struct Agent {
  enc: Linear[4, 6]
  head: Linear[6, 2]
}

fn spawn_child(a: Agent, b: Agent, seed: u64) -> Agent {
  (k_cross, k_mut) = split(seeded(seed))
  child = evo.crossover_uniform(a, b, k_cross)
  evo.mutate(child, 0.25, 0.05, k_mut)
}
```

## Neuron alignment

`align_neurons(ref_w, target_w)` computes a greedy maximum cosine-similarity bijection `perm: [out_c]Nat` matching each row `i` of `ref_w` to its best unmatched row `perm[i]` of `target_w`. Applying `permute_rows` to the layer's weight matrix, `permute_vec` to its bias vector, and `permute_cols` to the downstream layer's weight matrix aligns `target` to `ref` without changing the network's function, removing permutation barriers before `crossover_lerp`.

## Selection

- `tournament_select(fitnesses, k, key)` draws `k` candidates deterministically from `key` and returns the `0..n` index of the highest-fitness candidate.
- `best_index(fitnesses)` returns the `0..n` index of the highest-fitness entry (ties go to the earliest index).
- `top_k[n, k](fitnesses)` returns the indices of the `k` highest-fitness entries in descending order without replacement.

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `crossover_lerp` | `fn crossover_lerp[M](a: Code[M], b: Code[M], ratio: Code[f32]) -> Code[M]` | Element-wise `(1.0 - ratio) * a + ratio * b` over `M` |
| `crossover_uniform` | `fn crossover_uniform[M](a: Code[M], b: Code[M], key: Code[Key]) -> Code[M]` | Deterministic 50/50 per-element crossover of `a` and `b` |
| `mutate` | `fn mutate[M](model: Code[M], rate: Code[f32], scale: Code[f32], key: Code[Key]) -> Code[M]` | Per-element Gaussian mutation with probability `rate` and std `scale` |
| `align_neurons` | `fn align_neurons[out_c: Nat, in_c: Nat](ref_w: [out_c, in_c]f32, target_w: [out_c, in_c]f32) -> [out_c]Nat` | Greedy maximum cosine-similarity neuron matching permutation |
| `permute_rows` | `fn permute_rows[r: Nat, c: Nat](w: [r, c]f32, perm: [r]Nat) -> [r, c]f32` | Matrix with rows reordered by `perm` |
| `permute_vec` | `fn permute_vec[n: Nat](v: [n]f32, perm: [n]Nat) -> [n]f32` | Vector with elements reordered by `perm` |
| `permute_cols` | `fn permute_cols[r: Nat, c: Nat](w: [r, c]f32, perm: [c]Nat) -> [r, c]f32` | Matrix with columns reordered by `perm` |
| `best_index` | `fn best_index[n: Pos](fitnesses: [n]f32) -> 0..n` | Index of the highest-fitness entry |
| `top_k` | `fn top_k[n: Pos, k: Pos](fitnesses: [n]f32) -> [k]Nat` | Indices of the `k` highest-fitness entries in descending order |
| `tournament_select` | `fn tournament_select[n: Pos](fitnesses: [n]f32, k: Pos, key: take Key) -> 0..n` | Index of the highest-fitness entry among `k` deterministic draws |
