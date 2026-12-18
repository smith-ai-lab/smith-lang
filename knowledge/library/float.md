---
type: specification
title: Float functions
description: The functions of std.float: sqrt, exp, ln, sin, and cos, each rounded once, and floor, ceil, trunc, and round, which round a float to a whole number that is still a float.
status: built
built:
  - "`sqrt` of an `f32` and an `f64`, on every target, as one instruction of the form that each chip has"
  - "`exp` of an `f32` and an `f64`, correctly rounded, on every target and in the evaluator: by a fast way that works the result out to about 20 bits more than a float has and is sure of the nearest float for all but about 1 in 300,000 of the floats of 64 bits and 1 in 10^13 of those of 32, and by the exact way, in 256-bit fixed point, for those and for the floats that have no normal result, with no host libm; measured at about 25 nanoseconds a call on x86-64 Linux against the host's 6, about 4 times, where the exact way alone is about 3 microseconds"
  - "`ln` of an `f32` and an `f64`, correctly rounded, on every target and in the evaluator: by a fast way in 64-bit float arithmetic with a 64-entry table that works the result out to about 20 bits more than an `f64` has and falls back to the exact 256-bit fixed-point path when the error bound can cross a midpoint or the input is not a positive normal `f64`"
  - "`sin` and `cos` of an `f32` and an `f64`, correctly rounded for a float of any size, on every target and in the evaluator: by a fast way in 64-bit float arithmetic using 3-part Cody-Waite reduction for `|x| <= 65536` and double-double Taylor series to >75 bits, falling back to the exact 256-bit Payne-Hanek fixed-point path when the error bound can cross a midpoint or `|x| > 65536`"
  - "`floor`, `ceil`, `trunc`, and `round` of an `f32` and an `f64`, on every target and in the evaluator, each as one instruction of the form that each chip has: `roundss` or `roundsd` on x86-64, `frintm`, `frintp`, `frintz`, and `frintn` on arm64, and `floor`, `ceil`, `trunc`, and `nearest` in WebAssembly"
  - "`is_nan`, `is_finite`, `clamp`, and `fixed` for both `f32` and `f64`"
---

# Float functions

The module `std.float` holds `sqrt`, `exp`, `ln`, `sin`, and `cos`, the four functions that round a float, and helpers for classifying, clamping, and formatting floats.

## Roots, powers of e, logarithms, and angles

`sqrt`, `exp`, `ln`, `sin`, and `cos` each take a float of any float type and give a float of the same type. Each gives the float nearest the exact result, and the even one of the two where the result is half way between them, as `+` and `/` of floats do, so every target and the evaluator give the same bits. None asks a library of the host for it.

```
use std.float (sqrt)

fn hypotenuse(a: f64, b: f64) -> f64 { sqrt(a * a + b * b) }
```

`hypotenuse(3.0, 4.0)` is `5.0`.

| Name | Gives | Where it has no number |
| --- | --- | --- |
| `sqrt(x)` | The square root of `x` | `nan` for a number below `0.0` and for `nan`; `-0.0` for `-0.0` |
| `exp(x)` | `e` to the power `x` | `inf` for a number past the greatest float it gives, `0.0` for one below the least, `nan` for `nan` |
| `ln(x)` | The logarithm of `x` to the base `e` | `-inf` for `0.0` and `-0.0`, `nan` for a number below `0.0` and for `nan` |
| `sin(x)` | The sine of `x`, which is in radians | `nan` for `inf`, `-inf`, and `nan`; `x` itself for a zero |
| `cos(x)` | The cosine of `x`, which is in radians | `nan` for `inf`, `-inf`, and `nan` |

## Rounding to a whole number

The four functions that round a float each take a float of any float type and gives a float of the same type that holds a whole number. A float becomes a value of a range through `narrow` or `clamp`, as [A float entering a range](../language/arithmetic.md#a-float-entering-a-range) says, and these say which way it is rounded first.

```
use std.float (floor)

fn whole_below(x: f64) -> f64 { floor(x) }
```

`whole_below(-2.5)` is `-3.0`. Of `-2.5`, `ceil` gives `-2.0`, `trunc` gives `-2.0`, and `round` gives `-2.0`, the even one of `-3.0` and `-2.0`.

## What it holds

| Name | Gives |
| --- | --- |
| `abs` | The absolute value of any type with [`Abs`](int.md#absolute-value-with-abs-and-abs) (`f32`, `f64`, and signed integers `i8`..`i64`); gives `0.0` for `-0.0` and `nan` for `nan` |
| `is_nan(x)` | `true` when `x` (`f32` or `f64`) is `nan`, and `false` otherwise |
| `is_finite(x)` | `true` when `x` (`f32` or `f64`) is neither `nan` nor `inf`/`-inf`, and `false` otherwise |
| `clamp(x, lo, hi)` | `lo` when `x < lo`, `hi` when `x > hi`, and `x` otherwise (preserving `nan`) |
| `fixed(x, digits)` | A `str <Alloc>` formatting `x` (`f32` or `f64`) with `digits` decimal places (ties to even), or `"nan"`, `"inf"`, `"-inf"` for non-finite values |
| `floor` | The greatest whole number that is not above the float |
| `ceil` | The least whole number that is not below the float |
| `trunc` | The float with its fraction left off, which is the whole number next to it towards zero |
| `round` | The nearest whole number, and the even one of the two when the float is exactly half way between them |

An infinity and a float that is not a number are given back as they are. `round` goes to the even number at a half, as `clamp` of a float does, so `clamp(round(x))` is `clamp(x)`.
