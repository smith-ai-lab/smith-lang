---
type: specification
title: Whole number functions
description: The functions of std.int: narrow and clamp, which take a value into the range expected, and the arithmetic that wraps or saturates for the ranges that fill a size.
status: planned
---

# Whole number functions

The module `std.int` holds `narrow` and `clamp`, which take a value into the range expected, and the functions that wrap or saturate. A plain `+` gives the exact range of its result and cannot fail, as [Integer arithmetic](../language/arithmetic.md) says, and nothing wraps or saturates unless one of these functions is called.

```
use std.int (clamp, narrow, saturating_add, wrapping_add)

fn next(i: Byte) -> Byte { wrapping_add(i, 1) }

fn next_or_none(i: Byte) -> Option[Byte] { narrow(i + 1) }

fn next_stopping(i: Byte) -> Byte { clamp(i + 1) }

fn next_saturating(i: Byte) -> Byte { saturating_add(i, 1) }
```

`next(255)` is `0`, `next_or_none(255)` is `.none`, and `next_stopping(255)` and `next_saturating(255)` are `255`.

## What it holds

| Name | Gives |
| --- | --- |
| `narrow` | An `Option` of the range expected: `.some` of the value when it is in it, `.none` when it is not |
| `clamp` | The value of the range expected that is nearest the value |
| `min_value` | Calls `Bounded[T].min_value()` for any `T` with [`Bounded`](../language/prelude.md), callable with an explicit type argument (`min_value[Int]()`, `min_value[0..101]()`) or inferred from context |
| `max_value` | Calls `Bounded[T].max_value()` for any `T` with [`Bounded`](../language/prelude.md), callable with an explicit type argument (`max_value[Int]()`, `max_value[0..101]()`) or inferred from context |
| `Wrap[T]` | A wrapper struct `{ pub value: T }` whose `+`, `-`, and `*` wrap for any `T` with `Wrapping[T]` |
| `wrap(value)` | `Wrap(value: value)` |
| `Abs[T, out R]` | Trait for absolute value: `fn abs(x: T) -> R` |
| `abs(x)` | Calls `Abs[T, R].abs(x)` for signed integers (`i8`..`i64` -> `u8`..`u64`) and floats (`f32`, `f64`) |

Both `narrow` and `clamp` take a value of any range, or a float, as [A float entering a range](../language/arithmetic.md#a-float-entering-a-range) says. [Integer arithmetic](../language/arithmetic.md#entering-a-range-with-no-proof) says more.

| Does | Wraps | Saturates | Checked (`Option[T]`) |
| --- | --- | --- | --- |
| Adds | `wrapping_add` | `saturating_add` | `checked_add` |
| Subtracts | `wrapping_sub` | `saturating_sub` | `checked_sub` |
| Multiplies | `wrapping_mul` | `saturating_mul` | `checked_mul` |
| Divides | `wrapping_div` | | `checked_div` |
| Gives what is left over | `wrapping_rem` | | |
| Shifts the bits up | `wrapping_shift_left` | | |

A function that wraps keeps the low bits of the exact result. A function that saturates gives the value of the type nearest it: the result when it fits, the greatest value when it is above, and the least when it is below, so `saturating_sub` of two `Byte`s is never below 0. A checked function gives `.some(result)` when the mathematical result fits in `T` (and the divisor is non-zero for `checked_div`), and `.none` otherwise.

Each function that wraps, saturates, or checks is a function of the ranges that fill a size exactly, `0..256`, `0..65536`, and the others that [Bit operations](../language/bits.md#a-number-that-may-be-negative-and-bit_not) lists, and of no other range. A `Nat` and an `Int` fill a size, so each has them. The functions on bits are in [`std.bits`](bits.md).

## Wrapping operators with `Wrap`

`Wrap[T]` wraps a fixed-width integer and implements [`Add`, `Sub`, and `Mul`](../language/operators.md) using `wrapping_add`, `wrapping_sub`, and `wrapping_mul` for any `T` that implements `Wrapping[T]` (`i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, and `u64`). Its `valid` is always `true`, so wrapping arithmetic expressions read with `+`, `-`, and `*` without weakening exact arithmetic on plain integers.

```
use std.int (Wrap)

fn step(acc: u64, d: u64) -> u64 {
  (Wrap(value: acc) * Wrap(value: 10) + Wrap(value: d)).value
}
```

`wrap(value)` is a shorthand for `Wrap(value: value)`. Because `Wrap[T]` is a plain struct, it keeps `Copy`, `Eq`, `Ord`, `Hash`, `Fmt`, and `Repr` whenever `T` has them.

## Absolute value with `Abs` and `abs`

`Abs[T, out R]` defines `fn abs(x: T) -> R`, callable as `abs(x)` (also exported from [`std.float`](float.md)).

- For signed integers (`i8 -> u8`, `i16 -> u16`, `i32 -> u32`, `i64 -> u64`), `abs` returns the unsigned type of the same width, so the least negative value (`-128`, `-32768`, `-2147483648`, `-9223372036854775808`) never overflows.
- For floats (`f32 -> f32`, `f64 -> f64`), `abs` clears the sign of `-0.0` (giving `0.0`), gives `inf` for `-inf`, and keeps `nan`.
