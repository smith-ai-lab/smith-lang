---
type: specification
title: Ranges and slices
description: A range a..b runs from a up to but not including b and is also the type of those numbers, and x[a..b] is the part of x between them, with x[..k] and x[k..] as short forms.
status: partial
built:
  - "`a..b` as the range of a `loop`, which runs in order"
  - "`x[a..b]`, `x[..k]`, and `x[k..]` on a [`Slice`](../library/slice.md), a `Slice` that shares the memory of `x`, compiled when `arith` proves `a <= b` and `b <= x.size`, and a piece of a piece"
  - "`a..b` written as a value, which is a `Range` of the prelude with `start` and `end`, both `Nat`, and whose ends `arith` knows as the ends that were written"
  - "`loop i in a..b` written only where `arith` proves `a <= b`, refused with \"cannot prove that `a <= b`, which the range `a..b` needs\" where it does not"
  - "a `Range` that holds the proof `ordered: start <= end`, which `arith` builds where the range is written as a value, so that `3..1` is refused and so is `from..to` where `arith` cannot prove `from <= to`"
  - "`x[a..b]`, `x[..k]`, `x[k..]`, and `x[..]` on a [`List`](../library/list.md), a borrowed [`Slice`](../library/slice.md) that shares the memory of `x` without consuming it, compiled when `arith` proves `a <= b` and `b <= x.size`, refusing mutation or moving of `x` while a derived slice is still live and refusing returning a slice of a lent or `mut` list"
  - "not a range as a type, or a piece of an array"
  - "`x[a..b]`, `x[..k]`, and `x[k..]` on a `str`, as [A piece of a text](text.md#a-piece-of-a-text) says"
  - "a number of any range as an end of a piece, of a `loop`, and of a range written as a value, taken as a `Nat` where `arith` shows it is not below 0, with the bounds of its type known; in a `loop`, an end beside a `Nat`, two ends of different ranges from 0, or a number written out that the range of the other end does not hold, each taken as a `Nat`, and the counter a `Nat`"
---

# Ranges and slices

A range `a..b` is the numbers from `a` up to `b`, and it excludes `b`. It is also the type of those numbers. A slice `x[a..b]` is the part of `x` that a range picks out.

## A range

`0..3` is `0`, `1`, and `2`. It has three numbers, and `3` is not one of them. A range that begins where it ends, as `3..3`, is empty. A range never ends below where it begins: `5..2` is refused, as the next section says.

A [`loop`](loop.md) runs over a range.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  loop i in 0..3 { print("{i}") }
}
```

This prints `0`, `1`, and `2`. A range whose two ends are equal, as `3..3`, runs the body no times.

## A range is ordered

A range is written only where its first end is proven not to be above its second, as the [slice](#a-slice-must-be-proven-inside) is. [`arith`](arith.md) proves it by itself for `0..n`, since a `Nat` is at least 0, so a loop over the size of a list needs nothing written. Two numbers written out the wrong way round are refused, as a range written as a type is.

```
loop i in 5..2 { print("{i}") }
```

This is refused: "cannot prove that `5 <= 2`, which the range `5..2` needs". For names that `arith` knows nothing of, the proof is stated, as for a slice, with an `if` or a `requires`.

```
use std.console (Console, print)

fn show_from(from: Nat, to: Nat) <Console, Alloc>
  requires from <= to
{
  loop i in from..to { print("{i}") }
}

fn show_if(from: Nat, to: Nat) <Console, Alloc> {
  if from <= to {
    loop i in from..to { print("{i}") }
  }
}
```

`loop i in from..to` with no `requires` and no `if` is refused: "cannot prove that `from <= to`, which the range `from..to` needs". Going backward is written with [`reversed`](loop.md#going-backward).

## A range as a type

The numbers of `0..3` are the values of the type `0..3`, as [Number types](number-types.md) says. A bound may be a name that cannot change, as a size may, as in `0..n`.

```
fn pick[n: Nat](i: 0..n) -> Nat { i }
```

`pick` takes a number below `n`, whatever `n` is, and gives it back as a `Nat`. A `0..n` has no value when `n` is `0`, since the range has no numbers, and it is a type all the same, as [Number types](number-types.md#a-range-as-a-type) says.

## A range as a value

A range written anywhere but the head of a `loop`, an index, and a type is a `Range`, a struct of [the prelude](prelude.md) with two fields, `start` and `end`, both `Nat`, and a proof that the first is not above the second.

```
struct Range {
  start: Nat
  end: Nat
  ordered: start <= end
}
```

```
fn first(r: Range) -> Nat { r.start }

fn demo() -> (Nat, Nat, Nat) {
  r = 2..5
  (r.start, r.end, first(1..4))
}
```

`demo()` is `(2, 5, 1)`. Each end is a `Nat`, so an end that is negative or not a whole number is refused where the range is written. A `Range` has `Copy`, and takes the bytes of its two `Nat` and nothing else, as the proof is erased. As for any [proof field](proof-fields.md), `ordered` is left out of the construction, which `arith` builds, and `3..1` is refused where it is written.

[`arith`](arith.md) knows the ends that were written. After `r = a..b`, `r.start` is `a` and `r.end` is `b`, and `r.ordered` is the proof that `a <= b`, so a proof that needs `a <= b` from the range holds with nothing more written.

```
fn between(xs: Slice[Byte], from: Nat, to: Nat) -> Nat
  requires from <= to and to <= xs.size
{
  r = from..to
  xs[r.start..r.end].size
}
```

## A slice

`x[a..b]` is the elements of `x` from place `a` up to place `b`, so its size is `b - a`.

```
fn middle(a: [4]Byte) -> [2]Byte { a[1..3] }
```

`middle([10, 20, 30, 40])` is `[20, 30]`. Its size is `3 - 1`, which is `2`, so it is a `[2]u8`.

A slice is read through [`Index`](indexing.md), with a range as the index. The slice of a text is a `str`, which is built in and not read through `Index`, and asks more of its ends, as [A piece of a text](text.md#a-piece-of-a-text) says.

## A slice must be proven inside

A slice compiles only when [`arith`](arith.md) proves that the range lies inside: that its first end is not above its second, and that its second is not above the size. This is the `valid` of `Index` for a range, as [Indexing](indexing.md#indexing-is-a-trait) says of one index, so nothing is checked when the program runs.

```
fn word(src: List[Byte], from: u64, to: u64) -> List[Byte]
  requires from <= to and to <= src.size
{
  src[from..to]
}
```

`word("let x", 4, 5)` is the one byte of `x`. Without the `requires`, `src[from..to]` is refused, and the error states what is needed, as it does for an index. The three ways to supply it are those of an index: the range of a `loop`, an `if`, or a `requires`.

An end is a `Nat`, and a number of any range is taken as one where it is shown not to be below 0, as at an argument. With `j: 1..3`, `x[j..3]` needs nothing more, as `arith` knows from the type that `j <= 2`. With `j: -2..3` it is refused, "cannot prove that `j >= 0`, so `j` may not fit `Nat`", until an `if` or a `requires` shows it. So it is for the ends of a `loop` and of a range written as a value.

## A slice of a list

A [`List`](../library/list.md) is owned and may still grow, so `xs[a..b]` gives a borrowed [`Slice`](../library/slice.md) that shares the memory of `xs` without consuming it. Nothing is copied, and `xs` remains usable for reading afterward.

```
fn first_two_total(xs: List[u32]) -> u32
  requires xs.size >= 2
{
  total(xs[..2])
}
```

`total` is a function that takes a `List[u32]` and adds its elements, so `first_two_total([4, 9, 6])` is `13`. While a slice derived from `xs` is still live, `xs` cannot be mutated or moved; once the slice is no longer used, `xs` may be mutated or moved again. A slice derived from a lent or `mut` list cannot be returned. A piece that is kept independently is a copy, written `copy(xs[..2])`.

A [`Slice`](../library/slice.md) cannot change, so a piece of it is a `Slice` that shares its memory and is kept like any value, as a piece of a text is.

## Leaving an end out

Where the range begins at the start, the first end is left out, and where it ends at the end, the second is. `x[..k]` is `x[0..k]`, `x[k..]` is `x[k..x.size]`, and `x[..]` is `x[0..x.size]`. The short form is the one that is written: the formatter rewrites `x[0..k]` as `x[..k]` and `x[k..x.size]` as `x[k..]`.

```
fn drop_one(a: [4]Byte) -> [3]Byte { a[1..] }

fn take_two(a: [4]Byte) -> [2]Byte { a[..2] }
```

`drop_one([10, 20, 30, 40])` is `[20, 30, 40]`, and `take_two` of it is `[10, 20]`.

## The forms

| Written | Is |
| --- | --- |
| `a..b` | The numbers from `a` up to `b`, excluding `b`, and the type that holds them, written where `a <= b` is proven |
| `a..b` as a value | A `Range` with `start` `a`, `end` `b`, and the proof that `a <= b` |
| `x[a..b]` | The elements of `x` from `a` up to `b`, of size `b - a`, compiled when `a <= b` and `b <= x.size` are proven |
| `xs[a..b]` on a `List` | A borrowed `Slice` of `xs` that shares its memory while `xs` is not mutated or moved |
| `s[a..b]` on a `Slice` | A `Slice` that shares the memory of `s` |
| `x[..k]` | `x[0..k]`, which the formatter writes this way |
| `x[k..]` | `x[k..x.size]`, which the formatter writes this way |
| `x[..]` | `x[0..x.size]`, the whole sequence as a slice |

Next: [Patterns in brackets](array-patterns.md)
