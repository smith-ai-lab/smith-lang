---
type: specification
title: Bit functions
description: The functions of std.bits, which work on the bits of a whole number and give the exact range of what they make, and the Bits trait of the ranges that fill a size.
status: built
---

# Bit functions

The module `std.bits` holds the `Bits` trait with its six functions, which work on a whole number as a row of bits. [Bits](../language/bits.md) says what each gives.

```
use std.bits (bit_and, shift_right)

fn second_byte(x: u32) -> u32 { bit_and(shift_right(x, 8), 0xff) }
```

`second_byte(0x1234)` is `0x12`.

## What it holds

| Name | Gives |
| --- | --- |
| `Bits` | The trait, which each range that fills a size has, and no other, for `bit_not` and for a number that may be negative |
| `bit_and`, `bit_or`, `bit_xor` | The bits of two numbers joined, place by place, with the exact range of the result for numbers that are not negative |
| `bit_not` | Every bit turned over |
| `shift_left`, `shift_right` | The bits moved by a number of places, none dropped |

A function is imported by its own name, as any function of a trait is, so a file that only calls `bit_and` lists `bit_and` alone. The names of sizes (`u8` to `u128`, `i8` to `i128`) are in the [prelude](../language/prelude.md).

Arithmetic that wraps is in [`std.int`](int.md).
