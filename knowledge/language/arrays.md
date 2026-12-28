---
type: specification
title: Arrays and sizes
description: An array is a fixed number of elements of one type, with its size in its type, where a size is a Nat that may be any name that cannot change, and a List is an array kept together with its size.
status: partial
built:
  - "the `size` of a `List` and of a `str`, a `Nat`, which a program writes as a parameter, a result, a field, and inside another type, and an arithmetic on a `Nat` that `arith` proves fits"
  - "an array of a size written as a number, `[3]f32`, as a parameter, a result, a binding, a `mut`, a field, a case, a tuple, and an element of a list, written as `[1.0, 2.0, 3.0]` where it is expected, which is the same type as another exactly when the size and the element are, and refused when the number of elements written is not the size; its elements are read and assigned at any index that `arith` proves below the size, and a `loop` runs over its elements in order, held in place in the frame of the function (with large arrays in programs whose `main` carries `<Alloc>` backed by the two-stack region, as [Memory](../compiler/memory.md) says, and programs whose `main` does not carry `<Alloc>`, including freestanding programs without `<Alloc>`, asking for no memory)"
  - "a pattern in brackets on a `List`, as [Patterns in brackets](array-patterns.md) says, and not on an array"
  - "a size that is a whole number parameter in brackets after the name of a function or a struct, `[n]f32` with `[n: Nat]`, which a call settles from an argument or from the type the call must give, as [A whole number a call leaves out](inference.md#a-whole-number-a-call-leaves-out) says, and a size written as `+`, `-`, `*`, `/` and `%` of such sizes and numbers, in brackets or not, as `[n + w - 1]f32` or `[h / p, w / p]f32`, worked out exactly and refused where it is below zero or divides by zero; the item is checked and built once for each choice of sizes, as if each size were written as a number there, so two sizes are the same exactly when their numbers are, and a read or a write is refused at an index `arith` does not prove below the size"
  - "a matrix, `[2, 3]f32`, with a size for each axis written as the size of an array is, as a parameter, a result, a binding and a `mut`, built by a [`for`](for.md) over its indices, which is the same type as another exactly when every size and the element are, and held row after row in the frame (or in the two-stack region when large in a program carrying `<Alloc>`, as [Memory](../compiler/memory.md) says)"
  - "the built-in array construction helpers `zeros()`, `concat(a, b)`, and `stack(a, b, ...)` / `stack([a, b, ...])`, which build an all-zero fixed-size numeric array of the expected shape, join two fixed-size arrays of matching element type and trailing dimensions along axis 0, and stack fixed-size arrays of matching shape along a new leading axis"
  - "the built-in `reshape[d0, d1, ...](x)` and context-inferred `reshape(x)` for fixed-size arrays, verifying at compile time that source and destination shapes have the same total element count and reinterpreting elements in row-major order across CPU, `device(gpu)`, and `std.autodiff`"
  - "runtime-valued dependent array dimensions on CPU: `[n]T` and `[h, w, 3]T` where each dimension is a compile-time constant or an immutable runtime `Nat`/`Pos` parameter or local binding (refusing `mut` variables and non-`Nat` types), supporting `zeros()`, `for`, element and sub-array indexing proven by `arith` (`0..n`, `loop i in 0..n`, `if i < n`, `requires i < n`), copy-on-write indexed assignment on `mut`, element-wise arithmetic (`+`, `-`, `*`, `/`, `-x`) with compile-time shape matching (refusing distinct bindings `n` and `m` unless `n == m` is proven), `sum`, `mean` (with positive dimensions proven), `map`, and passing runtime-dimensioned arrays to generic functions `[h: Pos, w: Pos]` (while keeping zero-cost static layout for compile-time constant dimensions), stored in contiguous row-major region buffers"
  - "not a size that is a struct field, runtime-dimensioned arrays inside `with device(gpu)`, a size that uses an operation other than `+`, `-`, `*`, `/` and `%`, a matrix written out in brackets, or `Fmt` and `Repr` of a matrix or runtime-dimensioned array"
---

# Arrays and sizes

An array is a fixed number of elements of one type, and the number is part of its type.

## The type of an array

`[3]f32` is three floats. An array written in brackets, as `[1.0, 2.0, 3.0]`, has that type, as [Literals](literals.md) says.

```
fn pass_on(a: [3]f32) -> [3]f32 { a }
```

`pass_on` takes three floats and gives them back. Two arrays have the same type only when their sizes are the same.

A matrix is an array with two sizes written in one pair of brackets. `[m, k]f32` is `m` rows of `k` floats, an `m` by `k` matrix. [Indexing](indexing.md) says how to read one element of it.

## A size is a `Nat`

A size is a `Nat`, and it may be any name that cannot change. There are four places such a name comes from.

- A name in brackets after the function's name, which the compiler works out from the arguments. Here `n` is the size of whatever array is passed.

  ```
  fn pass_any[n: Nat](a: [n]f32) -> [n]f32 { a }
  ```

  `pass_any` takes an array of any size and gives back one of the same size.
- An ordinary parameter. Here the size is a number the caller gives.

  ```
  fn zeros(n: Nat) -> [n]f32 { for i { 0.0 } }
  ```

  `zeros(4)` is four floats, each `0.0`. [`for`](for.md) builds an array of the size the type names.
- A binding.

  ```
  fn pair(x: f32) -> [2]f32 {
    n = 2
    a: [n]f32 = [x, x]
    a
  }
  ```
- An earlier field of the same struct. A later field's type may mention it.

  ```
  struct Row {
    n: Nat
    cells: [n]f32
  }
  ```

A name that can change cannot be a size. [`mut`](mut.md) names are the ones that can: writing `[n]f32` for `mut n: Nat` is refused with `` `n` is a `mut`, which can change, so it cannot be an array size ``.

## Arithmetic on sizes

A size inside a type may be worked out from others, as in `[n + w - 1]f32`. The arithmetic is exact and has no limit, because it is reasoned about and never computed.

```
fn widen[n: Nat, w: Nat](a: [n]f32, kernel: [w]f32) -> [n + w - 1]f32
```

`widen` gives an array of `n + w - 1` floats, so a call with arrays of 5 and 3 gives one of 7.

## A size known only when the program runs

A size may be known only when the program runs, as an immutable `Nat` or `Pos` parameter or local binding. The unified `[n]T` and `[h, w, 3]T` syntax works for both compile-time constant dimensions and runtime bindings:

```
fn blend[h: Pos, w: Pos](a: [h, w, 3]f32, b: [h, w, 3]f32) -> [h, w, 3]f32 {
  for i, j, c { a[i, j, c] * 0.5 + b[i, j, c] * 0.5 }
}

fn render(h: Pos, w: Pos) -> [h, w, 3]f32 {
  a: [h, w, 3]f32 = for i, j, c { float(i + j + c) }
  b: [h, w, 3]f32 = zeros()
  blend(a, b)
}
```

Compile-time shape and bounds checking apply unchanged to runtime dimensions:

- Distinct runtime bindings `n: Nat` and `m: Nat` give distinct types `[n]f32` and `[m]f32`. Passing `[n]f32` where `[m]f32` is expected, or writing `a + b` on `[n]f32` and `[m]f32` without a proof that `n == m` (such as `if n == m` or `requires n == m`), is refused at compile time with a shape-mismatch error.
- Indexing `a[i]` or `img[r, c, ch]` requires `arith` to prove each index below its dimension (`0..n`, `loop i in 0..n`, `if i < n`, or `requires i < n`), with no runtime bounds check.
- Compile-time constant dimensions (such as `[48, 64, 3]f32`) keep their zero-cost static layout, and calling a generic function like `blend` with constant dimensions specializes it statically. Arrays with runtime dimensions are stored as contiguous row-major buffers in the region allocator and released automatically when their function or loop round ends, as [Memory](../compiler/memory.md) says.

Whatever the size is, the program holds it as a `Nat`, and a `Nat` that the program holds is 64 bits on every target, so the size of an array that exists always fits.

A `Nat` worked out from others, such as `n * 2`, is an ordinary integer once the program holds it, and it must be shown to fit, as any other integer must.

```
fn doubled(n: Nat) -> Nat { n * 2 }
```

This is refused, as `n * 2` needs more than 64 bits and `n` may be too great for it to fit a `Nat`. A count is shown to fit with a [`requires`](contracts.md) or an `if`, as [What arith proves](arith.md) says.

## An array kept with its size

An array that is kept together with its size is a [`List`](../library/list.md). Its size is a field, `size`, which is a `Nat` and so can be read like any other.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  xs: List[Byte] = [10, 20, 30]
  print("{xs.size}")
}
```

This prints `3`.

## What an array is given

An array has [`Fmt` and `Repr`](repr.md) when its element has them, and is written as a list is: `[1, 2, 3]`, and `[[1, 2], [3, 4]]` for an array of arrays. It has `Eq`, `Ord`, and `Copy` when its element has them, as [Traits a type is given](automatic-traits.md) says.

## Building arrays: `zeros`, `concat`, `stack`

Three built-in helpers construct fixed-size arrays without writing element-by-element loops:

- `zeros()` builds an all-zero fixed-size numeric array of the shape expected by its context:

  ```
  ctx: [2, 2]f32 = zeros()
  ```

- `concat(a, b)` joins two fixed-size arrays along axis 0. Both arrays must have the same element type, the same rank, and matching trailing dimensions; `[m, d]T` and `[n, d]T` produce `[m + n, d]T`.

  ```
  pair: [4]f32 = concat([1.0, 2.0], [3.0, 4.0])
  ```

- `stack(a, b, ...)` (or `stack([a, b, ...])`) stacks fixed-size arrays of the same shape and element type along a new leading axis; two `[4]f32` arrays produce `[2, 4]f32`.

  ```
  batch: [2, 4]f32 = stack(p0, p1)
  ```

- `reshape[d0, d1, ...](x)` (or `reshape(x)` when the target array type is given by context) reinterprets a fixed-size array with a new shape in row-major order without changing its element type. Each dimension in brackets is a compile-time constant integer, and the compiler verifies that the product of the source dimensions equals the product of the destination dimensions; a mismatch is a compile error naming both shapes and element counts.

  ```
  img = reshape[8, 8, 3](pixels)
  flat: [192]f32 = reshape(img)
  ```

A function of the same name in scope shadows any of these helpers.

## The forms

| Written | Is |
| --- | --- |
| `[3]f32` | Three floats |
| `[m, k]f32` | An `m` by `k` matrix of floats |
| `[n]f32` with `n: Nat` in brackets | An array of whatever size the argument has |
| `[n + w - 1]f32` | An array whose size is worked out from others, exactly |
| `zeros()` | An all-zero fixed-size numeric array of the expected shape |
| `concat(a, b)` | Two fixed-size arrays joined along axis 0 |
| `stack(a, b, ...)` / `stack([a, b, ...])` | Fixed-size arrays stacked along a new leading axis |
| `reshape[d0, d1, ...](x)` / `reshape(x)` | A fixed-size array reinterpreted in row-major order with equal element count |
| `List[f32]` | Floats kept together with their size |

Next: [Indexing](indexing.md)
