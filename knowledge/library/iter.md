---
type: specification
title: Lazy iterators
description: The std.iter module: zero-allocation Iterate sources (range_step), adapters (filter, map, limit, skip, step, chunks, shuffle), and terminal consumers (sum, count, any, all, find, fold, collect) composed with |>.
status: built
---

# Lazy iterators

The module `std.iter` provides lazy, zero-allocation [`Iterate`](../language/iterate.md) sources, adapters, and terminal consumers written in pure Smith and composed with the [pipe operator](../language/operators.md#the-pipe-operator) `|>`.

```
fn range_step(start: Nat, end: Nat, step: Pos) -> RangeStep

fn filter[I: Iterate[I, T], T](inner: I, pred: fn(T) -> bool) -> Filter[I, T]
  requires Copy[I]
fn map[I: Iterate[I, T], T, U](inner: I, f: fn(T) -> U) -> Map[I, T, U]
  requires Copy[I]
fn limit[I: Iterate[I, T], T](inner: I, count: Nat) -> Limit[I]
  requires Copy[I]
fn skip[I: Iterate[I, T], T](inner: I, count: Nat) -> Skip[I]
  requires Copy[I]
fn step[I: Iterate[I, T], T](inner: I, stride: Nat) -> Step[I]
  requires Copy[I]
fn chunks[b: Pos, I: Iterate[I, T], T: Copy](inner: I) -> Chunks[b, I, T]
  requires Copy[I]
fn shuffle[I: Iterate[I, T], T: Copy](inner: I, window: Pos, key: take Key) -> Shuffle[I]
  requires Copy[I]

fn sum[I: Iterate[I, T], T: Sum](items: I) -> T
  requires Discard[T]
fn count[I: Iterate[I, T], T](items: I) -> Nat
fn any[I: Iterate[I, T], T](items: I, pred: fn(T) -> bool) -> bool
fn all[I: Iterate[I, T], T](items: I, pred: fn(T) -> bool) -> bool
fn find[I: Iterate[I, T], T: Copy](items: I, pred: fn(T) -> bool) -> Option[T]
fn fold[I: Iterate[I, T], T, A](items: I, init: take A, f: fn(take A, T) -> A) -> A
  requires Discard[A]
fn collect[I: Iterate[I, T], T: Copy](items: I) -> List[T] <Alloc>
```

Only `collect` carries `Alloc`, for the final `List` it builds. Every source, adapter, and other consumer allocates nothing and inlines into a single pass.

## Sources

- `range_step(start, end, step)` builds a `RangeStep` that implements `Iterate[RangeStep, Nat]` and `RandomAccess[RangeStep, Nat]`. It yields `start, start + step, start + 2 * step, ...` while `< end`, yields nothing when `start >= end`, and handles `end` up to `u64.max` without overflow. Because `RangeStep` is `Copy`, it works both directly in `loop i in iter.range_step(start, end, step)` and as the start of a `|>` pipeline.

## Adapters

Each adapter wraps an `Iterate` value with `Copy` — such as [`words(s)`](text.md#words), a `str`, a [`Slice`](slice.md) (including a borrowed slice `xs[..]` of a [`List`](list.md)), or another adapter — and implements `Iterate` itself.

- `filter(inner, pred)` yields only the elements of `inner` for which `pred` gives `true`.
- `map(inner, f)` yields `f(v)` for each element `v` of `inner`.
- `limit(inner, count)` yields at most `count` elements and stops `inner` with `Flow.stop` once `count` elements have been yielded (or immediately when `count == 0`). Because `take` is a reserved keyword in Smith, this adapter is named `limit`, matching [`std.sql.limit`](sql.md).
- `skip(inner, count)` discards the first `count` elements of `inner` and yields the rest.
- `step(inner, stride)` yields every `stride`-th element starting with the first, and yields nothing when `stride == 0`.
- `chunks[b](inner)` lazily groups `inner` into fixed-size `[b]T` arrays in bounded stack memory, dropping any trailing incomplete chunk if `inner` ends mid-chunk.
- `shuffle(inner, window, key)` performs a deterministic streaming windowed shuffle over `inner` in bounded stack memory (up to `min(window, 64)` elements) driven by `key`, yielding every element of `inner` exactly once.

```
use std.iter
use std.text

fn total_word_bytes(input: str) -> Nat {
  text.words(input)
    |> iter.filter { s -> s.size > 0 }
    |> iter.map { s -> s.size }
    |> iter.sum()
}
```

`total_word_bytes` carries no `Alloc`, builds no intermediate list, and runs in a single inlined loop.

To pipe a `List` through adapters without copying or consuming it, slice it with `xs[..]`:

```
use std.int (wrapping_mul)
use std.iter

fn scaled_above_two(xs: List[i64]) -> List[i64] <Alloc> {
  xs[..]
    |> iter.filter { x -> x > 2 }
    |> iter.map { x -> wrapping_mul(x, 10) }
    |> iter.collect()
}
```

Here only the final `List` returned by `collect` is allocated.

## Consumers

Consumers lend their `Iterate` argument, so they work on any `Iterate` value, including a `List` directly (`xs |> iter.sum()`).

- `sum(items)` adds every element using the `Sum` trait, starting from `Sum[T].sum_zero()`. `Sum` is implemented for `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64` (using `wrapping_add`) and for `f32` and `f64` (using `+`).
- `count(items)` gives the number of elements as a `Nat`.
- `any(items, pred)` gives `true` as soon as `pred` gives `true` for an element, short-circuiting the remaining elements via `Flow.stop`, and `false` otherwise.
- `all(items, pred)` gives `false` as soon as `pred` gives `false` for an element, short-circuiting the remaining elements via `Flow.stop`, and `true` otherwise.
- `find(items, pred)` gives `.some(v)` for the first element where `pred(v)` is `true`, short-circuiting the remaining elements via `Flow.stop`, and `.none` otherwise.
- `fold(items, init, f)` threads an accumulator starting from `init` through `f(acc, v)` for each element `v` and gives the final accumulator.
- `collect(items)` pushes each element into a new `List` and gives it.

## Random-access fast paths

Containers, sources, and adapters that implement [`RandomAccess`](../language/iterate.md#random-access) (`str`, `Slice[T]` and `List[T]` for `T: Copy`, `RangeStep`, and `Skip`, `Step`, `Limit`, and `Map` over any `RandomAccess` inner iterable) select specialized implementations via [bound-based trait specialization](../language/traits.md#when-two-impls-fit):

- `skip`, `step`, and `limit` iterate by direct `0..RandomAccess.size(c)` index access, so `s |> iter.skip(r) |> iter.step(k)` visits only `ceil((s.size - r) / k)` elements in O((n - r) / k) time without touching skipped elements.
- `map` preserves `RandomAccess` by applying `f` inside `RandomAccess.at`, so `s |> iter.map(f) |> iter.skip(r) |> iter.step(k)` invokes `f` only on yielded elements.
- `count` returns `RandomAccess.size(items)` in O(1) without looping.
- `collect` pre-allocates the output `List` once using [`with_capacity`](list.md) with `RandomAccess.size(items)`.

Non-`RandomAccess` iterables — such as `Filter`, `Chunks`, `Shuffle`, [`words`](text.md#words), `List` of a non-`Copy` element type, and custom `Iterate` structs — use the general O(n) `Iterate` fallback.

## The forms

| Written | Is |
| --- | --- |
| `iter.range_step(a, b, k)` | `RangeStep`, yielding `a, a + k, ...` while `< b` (`RandomAccess`) |
| `xs \|> iter.filter { x -> p }` | `Filter`, keeping elements where `p` is `true` |
| `xs \|> iter.map { x -> e }` | `Map`, transforming each element with `e` |
| `xs \|> iter.limit(n)` | `Limit`, yielding at most `n` elements and short-circuiting |
| `xs \|> iter.skip(n)` | `Skip`, dropping the first `n` elements |
| `xs \|> iter.step(k)` | `Step`, yielding every `k`-th element starting at the first |
| `xs \|> iter.chunks[b]()` | `Chunks`, lazily grouping elements into fixed-size `[b]T` arrays |
| `xs \|> iter.shuffle(w, take k)` | `Shuffle`, deterministic streaming windowed shuffle in bounded memory |
| `xs \|> iter.sum()` | Sum of all elements via `Sum` |
| `xs \|> iter.count()` | Number of elements as `Nat` (O(1) for `RandomAccess`) |
| `xs \|> iter.any { x -> p }` | `true` if any element satisfies `p` (short-circuits) |
| `xs \|> iter.all { x -> p }` | `true` if every element satisfies `p` (short-circuits) |
| `xs \|> iter.find { x -> p }` | First element satisfying `p` as `Option` (short-circuits) |
| `xs \|> iter.fold(init) { acc, x -> e }` | Left fold over all elements |
| `xs \|> iter.collect()` | Collects all elements into a `List` (`<Alloc>`, pre-allocated for `RandomAccess`) |
