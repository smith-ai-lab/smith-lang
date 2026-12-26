---
type: specification
title: Indexing
description: x[i] reads one element, an index is proven to be in range when the program is built or has a range for a type that says so, and indexing is the Index trait, whose valid says which indices a container has.
status: partial
built:
  - "indexing a `List` of whole numbers or `bool`s as `xs[i]`, which compiles when `arith` proves `i < xs.size` from the size of a list written out or given to a name, the range of a `loop`, an `if`, or a `requires` over a list's `size`, where `i` is a whole number of an unsigned type"
  - "an array whose size is in its type, `a[i]` read and `a[i] = e` assigned of a `mut`, which compile when `arith` proves `i` below the size, from the type of the index, an `if`, or a `requires`, and are refused with `cannot prove that `3 < 3`` otherwise"
  - "a matrix read as `m[r, c]` and assigned as `m[r, c] = e` of a `mut`, with one index for each size, or with fewer leading indices as a sub-array (`frames[i]` of `[4, 8, 8]f32` gives `[8, 8]f32`, `frames[i, j]` gives `[8]f32`, and `frames[i] = sub` assigns the slice), each index compiling when `arith` proves it below its size, and refused when there are more indices than sizes"
  - "`Index` in the prelude, as a trait a program implements for a type of its own: `x[i]` of that type is a call of the `at` its `impl` gives, which compiles where `valid` is proven, at the index, from a `valid` that is `true`, for a generic `impl` too, or a comparison of the index, and a type with no `impl` is refused with an error that names `Index`; a literal index is of the index type of the one `impl` the type has"
  - "an element of a `mut` list assigned as `xs[i] = e`, of a field as `v.f[i] = e`, or of a `mut` parameter, which compiles where `i < xs.size` is proven as a read is, writes the list where it is, and keeps what is known of `xs.size` and `v.f.size`; one that is lent, or whose elements have no `Discard`, is refused at the list"
  - "`x[i]` of a type parameter bounded by `Index[C, I, T]`, compiling where `Index.valid(x, i)` is proven (such as from `requires Index.valid(c, i)`), with `Index` implemented in the prelude for `List[T]`, `Slice[T]`, and `str`"
  - "compile-time static slicing `a[start..end]` (and `a[..end]`, `a[start..]`, `a[..]`) along axis 0 of a fixed-size array `[N]T` or matrix `[N, D1, ...]T`, where `start` and `end` are compile-time constant integers verified to satisfy `0 <= start <= end <= N`, producing `[end - start]T` or `[end - start, D1, ...]T` across CPU, `device(gpu)`, and `std.autodiff`"
---

# Indexing

`x[i]` reads the element of `x` at the place `i`, and the first element is at place `0`. An index is proven to be in range when the program is built, so reading an element needs no bounds check.

## Reading an element

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  xs: List[Byte] = [10, 20, 30]
  print("{xs[0]}")
  print("{xs[2]}")
}
```

This prints `10` and `30`. The same is written on an array, as `a[0]` for a `[3]f32`, and with one index for each size of a matrix, as `a[r, c]` for an `[m, k]f32`.

## An index must be proven in range

An index is a whole number, and it must be at least 0 and below the size of what it reads. The compiler proves that, with the procedure [`arith`](arith.md), from what is in scope, which includes the range that is the type of the index. When it cannot, the program is refused.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  xs: List[Byte] = [10, 20, 30]
  print("{xs[3]}")
}
```

This is refused: "cannot prove that `3 < xs.size`, which indexing `xs` needs", with the fix "put `3` in the range of a `loop` over `0..xs.size`, check `3 < xs.size` with an `if`, or state it in a `requires`". The compiler states what it needs, such as `3 < xs.size`, and the author supplies it in one of the three ways the fix names. A literal index on an array whose size is in its type, as `a[3]` on a `[3]f32`, is a compile error in the same way.

The size of a list that is written out, or that is given to a name, is known, so `xs[0]` above compiles. An empty list has no index that compiles: `xs[0]` on `xs: List[u8] = []` is refused with the same words, "cannot prove that `0 < xs.size`, which indexing `xs` needs".

### From the type of the index

An index whose type is `0..n` is below `n` and at least 0, and the type says it, so nothing is proven.

```
fn get[n: Nat](xs: [n]f32, i: 0..n) -> f32 { xs[i] }
```

`get([1.0, 2.0, 3.0], 2)` is `3.0`. The `2` is a `2..3`, which goes where a `0..3` is expected, as [Number types](number-types.md) says. A call with `3` is refused, as 3 is not in `0..3`. A matrix is read the same way, with a range for each size.

```
fn entry[m: Nat, k: Nat](a: [m, k]f32, r: 0..m, c: 0..k) -> f32 { a[r, c] }
```

### From a `loop`

Inside `loop i in 0..xs.size`, `i` is below `xs.size`.

```
fn largest(xs: List[u32]) -> u32 {
  mut best: u32 = 0
  loop i in 0..xs.size {
    if xs[i] > best { best = xs[i] }
  }
  best
}
```

`largest` of `[4, 9, 6]` is `9`. A range that is not the size is not enough: `loop i in 0..4` over a list of three gives "cannot prove that `i < xs.size`, which indexing `xs` needs". [`loop`](loop.md) says more about its range.

### From an `if`

Inside the block of `if i < xs.size`, the index is proven.

```
fn at_or_zero(xs: List[Byte], i: Nat) -> Byte {
  if i < xs.size { xs[i] } else { 0 }
}
```

`at_or_zero` of `[5, 6, 7]` and `1` is `6`, and with `5` it is `0`. Without the `if`, `fn third(xs: List[Byte], i: Nat) -> Byte { xs[i] }` is refused: "cannot prove that `i < xs.size`, which indexing `xs` needs".

### From a `requires`

A function can state what it needs of its arguments with `requires`, and then the callers prove it.

```
fn at(xs: List[Byte], i: u64) -> Byte
  requires i < xs.size
{
  xs[i]
}
```

`at(xs, 1)` on `[5, 6, 7]` is `6`. A call whose index is not proven is refused where it is called: `at(xs, 3)` gives "cannot prove that `3 < xs.size`, which `at` requires of its arguments", with the fix "check the arguments first with an `if`, or state it in a `requires`". A matrix is read the same way, with a `requires` for each size.

```
fn entry[m: Nat, k: Nat](a: [m, k]f32, r: Nat, c: Nat) -> f32
  requires r < m and c < k
{
  a[r, c]
}
```

## What an index is

An index is a whole number, a range. A `Byte` and a `Nat` are indices when they are proven below the size, and an `Int` is one when it is also proven at least 0.

```
fn at_or_zero(xs: List[Byte], i: Int) -> Byte {
  if 0 <= i and i < xs.size { xs[i] } else { 0 }
}
```

`at_or_zero([5, 6, 7], 1)` is `6`, and with `-1` or `5` it is `0`. With `if i < xs.size` alone, `xs[i]` is refused, as `i` may be below 0. A `size` is a `Nat`, as [Arrays and sizes](arrays.md) says, and any two ranges are compared, so an `Int` compares with it.

Only a type that implements `Index` can be indexed. With `n: Byte`, `n[0]` is refused, as there is no implementation of `Index` for a `Byte`.

## Indexing is a trait

Indexing is a trait function, as an operator is. `x[i]` means `Index.at(x, i)` from the `Index` trait, so any type may implement it, and nothing about the brackets of an array is special.

```
trait Index[C, I, out T] {
  fn valid(c: C, i: I) -> bool
  fn at(c: C, i: I) -> T
    requires valid(c, i)
}
```

`valid` says which indices a container has, and `at` requires it. For an array, `valid` is that the index is at least 0 and below the size. That is why `x[i]` is written with nothing beside it, and compiles when `arith` proves `Index.valid(x, i)`. `valid` is used to prove, and it is never run for an index.

A [`List`](../library/list.md), a [`Slice`](ranges.md), and a `str` each implement `Index` in the prelude with `valid` as `i < c.size` (`List[T]` and `Slice[T]` require `T: Copy` and give `T`, and `str` gives `Byte`). A piece of a text (`s[a..b]`) is not read through `Index`: it is built in, and asks of both of its ends that they fall between characters, as [A piece of a text](text.md#a-piece-of-a-text) says. A type whose `at` answers for every index, as one that returns an `Option` does, has a `valid` that is `true`. A [`Map`](../library/map.md) is one, so `m[key]` is `.some` of the value or `.none`, and is never refused.

A generic function can index any type parameter bounded by `Index` when `Index.valid(c, i)` is proven:

```
fn get_at[C: Index[C, Nat, T], T](c: C, i: Nat) -> T
  requires Index.valid(c, i)
{
  c[i]
}
```

Each call proves `Index.valid(c, i)` for the concrete container's `impl` — `i < xs.size` for a `List`, `Slice`, or `str`, or the `valid` of a program's own `Index` implementation. Without `requires Index.valid(c, i)` (or another proof), `c[i]` is refused.

## Assigning an element

An element of a `mut` array is assigned as a field is, and only that `mut` sees the change.

```
fn bump(a: [3]f32) -> [3]f32 {
  mut b = a
  b[0] = 1.0
  b
}
```

`bump` gives `a` with its first element `1.0`, and the `a` that was passed is unchanged.

An element of a `mut` [`List`](../library/list.md) is assigned the same way, where its index is proven as for a read, and the list changes where it is. Assigning an element never changes the list's `size`, so what is known of `xs.size` (or `v.f.size`) still holds after `xs[i] = e` and across a `loop i in 0..xs.size`.

```
fn zeroed(xs: take List[Byte]) -> List[Byte] {
  mut ys = xs
  loop i in 0..ys.size { ys[i] = 0 }
  ys
}
```

A list is held by one name, so no other name sees the change. A list that is lent is shared with what lent it, so an element of one is not assigned: `fn zeroed(xs: List[Byte])` is refused at `ys[i]`, with the fix to write `take` before its type. The element that is replaced is dropped, so the elements of the list need [`Discard`](ownership.md#discard).

## Indexing leading axes (sub-arrays)

A multi-dimensional array may be indexed with fewer indices than it has sizes. Each index is proven below its axis's size as for a single element, and the result is the sub-array of the remaining trailing sizes:

```
fn frame_at(frames: [4, 8, 8]f32, idx: 0..4) -> [8, 8]f32 {
  frames[idx]
}
```

For `a: [d0, d1, d2]f32`, `a[i]` has type `[d1, d2]f32`, `a[i, j]` has type `[d2]f32`, and `a[i][j, k] == a[i, j, k]` and `a[i, j][k] == a[i, j, k]` for every valid `i`, `j`, and `k`. A sub-array of a `mut` multi-dimensional array can be assigned in the same way, as `frames[idx] = next_frame`. Supplying more indices than the array has sizes is refused.

## Static array slicing

A fixed-size array `x: [N]T` or multi-dimensional array `m: [N, D1, ...]T` may be sliced along axis 0 with compile-time constant integer bounds `start..end` (or `..end`, `start..`, `..`). The compiler checks `0 <= start <= end <= N` at compile time and gives the slice type `[end - start]T` (or `[end - start, D1, ...]T`):

```
fn split_obs(obs: [195]f32) -> ([192]f32, [3]f32) {
  (obs[0..192], obs[192..195])
}
```

Bounds that are not compile-time constants, reversed (`start > end`), or out of bounds (`end > N`) are refused at compile time.

## The forms

| Written | Means |
| --- | --- |
| `x[i]` | `Index.at(x, i)`, the element at place `i`, compiled when `Index.valid(x, i)` is proven |
| `a[r, c]` | The element of a matrix at row `r` and column `c` |
| `frames[i]`, `frames[i, j]` | The sub-array along the leading axes of a multi-dimensional array |
| `x[start..end]`, `x[..end]`, `x[start..]` | Static slice along axis 0 of a fixed-size array with compile-time bounds |
| `a[0] = e`, `frames[i] = sub` | Assigns an element or sub-array of a `mut` array or list |
| `Index.valid(x, i)` | Whether `x` has the index `i`, used to prove and never run |
| `i: 0..n` on an index of size `n` | An index whose type proves it |
| `loop i in 0..xs.size`, `if i < xs.size`, `requires i < xs.size` | The three ways to prove an index |

Next: [Ranges and slices](ranges.md)
