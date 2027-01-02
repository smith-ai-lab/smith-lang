---
type: specification
title: Literals
description: How a number, a character, a text, true, false, or an array is written in code, which trait gives each its value, and how the type of a literal is decided.
status: partial
built:
  - "string literals that become `str`, `bool` with `true` and `false`, whole number literals in decimal, hexadecimal, and binary, with a `-` before one, that become `i8` to `i64` and `u8` to `u64`, as its use decides or `i64` when nothing does, including a literal given for a type parameter, which the place of the call's result decides when it names the parameter, a literal operand taking the type of the other, and a character between single quotes, with the escapes `\'`, `\\`, `\n`, `\r`, and `\t`, as a whole number, an error as a `u8` when it is not ASCII"
  - "a whole number that ends a block of an `if` or a `match` that gives a value, which takes the type of the other blocks, or of the place the value is used when every block ends in one"
  - "an array written in brackets where an array of a size written as a number is expected, which is refused when it has another number of elements"
  - "an array written in brackets where nothing says its type, as long as it is written, of the smallest range that holds its whole numbers, taken where a `List` of a wider whole number is needed, and refused when no one type holds its elements or it has none"
  - "a whole number bound to a name with no type, which keeps its own range, `n..n+1`, wherever the name is used, whatever the type its uses would decide, and is accepted and refused as the same program with that range written for the name is"
  - "not a whole number written in place, with no name, which is the type its use decides"
  - "a float written out, with a point or an exponent, with a `-` before it, which is the `f32` or `f64` its use decides (including comparisons in either operand order, `expect { ... }`, tuple arguments, and `Convert.convert(...)` calls whose target type fixes the float type), an `f64` when nothing does, rounded once to the nearest, ties to even, and refused where it is too large for its type; not a whole number where a float is expected, and not an array of floats written in brackets with no type to say what it is"
  - "an array of nothing, `[]`, given to a name whose element type a later use in the same body settles, as [Inference](inference.md#a-list-or-an-option-that-a-later-use-settles) says"
  - "a list literal (including `[]` and nested list literals) on either side of `==` or `!=`, in normal expressions and inside `expect { ... }`, taking the `List[T]` or fixed-size array type of the other operand"
  - "a comparison of two whole numbers that the two ranges decide, whatever the values are, which is refused in a body, a `requires`, an `ensures`, and the statement of a proof, with the fix to delete it, and a comparison that only a fact decides is not"
---

# Literals

A literal is a value written where it is used. Every literal form is backed by a trait, and the type that is expected picks which implementation runs. A whole number that becomes a range has no choice to make, as it is the range that holds it alone.

| Literal | Trait | Can become |
| --- | --- | --- |
| `5` | `FromInt[T]` | The range `5..6`, `f32` |
| `2.5` | `FromFloat[T]` | `f16`, `bf16`, `f32`, `f64` |
| `"hi"` | `FromString[T]` | `str` |
| `[1, 2, 3]` | `FromArray[T]` | An array of three elements |

That is why the `2.0` in the default of [`scale`](functions.md#defaults) is an `f32`: `scale` asked for one. The ranges and floats a number can become are on [Number types](number-types.md).

## A whole number

A whole number is written in digits. It is the range that holds it alone, so `5` is the range from 5 up to but not including 6, written `5..6`, as [Number types](number-types.md) says. It goes wherever a range that holds it is expected.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  small: 0..256 = 200
  wide: 0..100000 = 70000
  print("{small} {wide}")
}
```

This prints `200 70000`.

A whole number may also be written in hexadecimal, with `0x`, and in binary, with `0b`. An `_` between two digits is ignored, so a long number can be read.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  a = 1_000_000
  b = 0xff
  c = 0b1010
  d = 0b1111_0000
  print("{a} {b} {c} {d}")
}
```

This prints `1000000 255 10 240`. An `_` anywhere else is refused, and so is a digit the base does not have.

```
x = 1__0
```

This gives "`1__0` is not a number: an `_` stands only between two digits".

```
y = 0xZZ
```

This gives "`0xZZ` is not a number: `Z` is not a hexadecimal digit".

A `-` directly before a number is part of the literal, so `-128` is the range `-128..-127`, which fits `-128..128`. `128` does not.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  low: -128..128 = -128
  print("{low}")
}
```

This prints `-128`.

## A number that does not fit

A literal is a range of its own, so a number that a stated range cannot hold is refused where it enters that range, and no program is built that holds it.

```
use std.console (Console, print)

fn main() <Console> {
  small: 0..256 = 256
  print("done")
}
```

This is refused, as `256` is not in `0..256`. A negative number is refused by a range that starts at zero the same way, as `-5` is not in `0..256`.

## Where the type comes from

A literal bound to a name keeps its own range, so the name goes wherever a range that holds it is expected. After `x = 10`, a call `byte(x)` of a function that takes a `0..256` is accepted, and so is a call of one that takes a `-5..6000`.

```
use std.console (Console, print)

fn byte(n: 0..256) -> 0..256 { n }

fn word(n: 0..65536) -> 0..65536 { n }

fn main() <Console, Alloc> {
  x = 10
  print("{byte(x)} {word(x)}")
}
```

This prints `10 10`. A number that the range of a use cannot hold is refused at that use.

```
use std.console (Console)

fn byte(n: 0..256) -> 0..256 { n }

fn main() <Console> {
  x = 300
  byte(x)
}
```

This is refused, as `300` is not in `0..256`. A binding that states its range, as in `limit: 0..1000 = 100`, has that range, as [Bindings](bindings.md) says.

A whole number given for a type parameter is the range that holds it alone, and so is the type parameter.

```
use std.console (Console, print)

fn first[A, B](a: A, b: B) -> A { a }

fn main() <Console, Alloc> {
  print("{first(1, 2)}")
}
```

This prints `1`, with `A` the range `1..2` and `B` the range `2..3`.

## A literal beside another value

A literal beside another number is a range of its own, and the operator gives the exact range of the two, as [Integer arithmetic](arithmetic.md) says. Any two ranges are compared, unless their ranges already decide the answer.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  x: 0..256 = 7
  print("{x == 5} {x < 'a'}")
}
```

This prints `false true`. A whole number may become a float where a float is expected, as the table says.

A comparison that the two ranges decide, whatever the values are, is refused, as a `narrow` that is needless is. A literal that the other side cannot hold is such a comparison.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  x: 0..256 = 7
  print("{x == 300}")
}
```

This is refused: "this comparison is always `false`, as `x` is a `0..256` and `300` is not in it", with the fix "delete the comparison". `x < 300` and `x >= 0` are refused in the same way, as always `true`, and so is a comparison of two names whose ranges decide it. A comparison in a `requires`, an `ensures`, or a proof is under the same rule, and one that only a fact decides is not, as the two ranges do not say it: with `requires x < 10`, the `x < 20` of the body is true, and is not refused.

## A literal beside a value of a program's own type

When the other operand is a value that is not a number, the literal takes the one type that fits: a range that holds it, for which the operator has an implementation with the other operand's type. When more than one type fits, it is a compile error, and a binding that states its type settles it.

```
fn scaled(w: Weights) -> Weights { w * 2 }
```

When `Weights` is a struct of the program that has one `Mul` with an `Int` and no other, the `2` is an `Int`. When it has one with an `Int` and one with a `Byte`, both hold the `2`, and the line is refused. A binding that states the type settles it.

```
fn scaled(w: Weights) -> Weights {
  two: Int = 2
  w * two
}
```

## A character

A whole number may be written as a character between single quotes, and it is the character's code: `'a'` is `97`, the range `97..98`. It is a whole number like any other, and `b - '0'` is arithmetic. The escapes are `\'`, `\\`, `\n`, `\r`, and `\t`.

```
use std.console (Console, print)

fn is_digit(b: Byte) -> bool { b >= '0' and b <= '9' }

fn main() <Console, Alloc> {
  print("{is_digit('7')} {is_digit('x')}")
  print("{'a'} {'\''} {'\\'} {'\n'} {'\r'} {'\t'}")
}
```

This prints `true false` and then `97 39 92 10 13 9`. A character holds one character, so `'ab'` is refused: "a character has no closing `'`, and holds one character only".

A character outside ASCII takes more than one byte in a `str`, so as a `Byte` it is refused, and in a wider range it is its code point.

```
x: Byte = 'é'
```

This is refused, as `'é'` is not ASCII, so it takes more than one byte and is not a `Byte`.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  x: 0..1114112 = 'é'
  print("{x}")
}
```

This prints `233`.

## Text, true, and false

A string in double quotes is a `str`, which [Text and bytes](text.md) describes. A string may hold expressions in braces, or be written raw as `#"..."#` or `##"..."##` with no escapes and no interpolation, as [Strings that hold expressions](interpolation.md) says.

```
use std.console (Console, print)

fn main() <Console> {
  print("hi")
}
```

`bool` is an enum the prelude defines, with the cases `false` and `true`, which are written as bare names. They are its cases wherever they are written, in an expression and in a pattern alike.

```
use std.console (Console, print)

fn flip(b: bool) -> bool {
  match b {
    true { false }
    false { true }
  }
}

fn main() <Console, Alloc> {
  print("{flip(true)} {flip(false)}")
}
```

This prints `false true`. No other definition may be named `true` or `false`.

```
fn true() -> bool { false }
```

This gives "`true` is a case of `bool`, so nothing else can be named `true`". A number is not a `bool`: `y: bool = 1` gives "this is a number, where a `bool` is needed".

## A float and an array

A float has a digit on both sides of its point and may have an exponent, as `2.5` and `1e-5`. Its type comes from its use, and it is an `f64` when nothing decides.

```
fn half(x: f32) -> f32 { x * 0.5 }
```

Here the `0.5` is an `f32`, as the type of `x` is. The same holds in comparisons (`==`, `!=`, `<`, `<=`, `>`, `>=`), in either operand order and with unary `-`, both in expressions and inside `expect { ... }`, as well as inside tuple arguments and `Convert.convert(...)` calls whose target type determines the float type. A whole number may become a float, as the table says, so `y: f32 = 5` is `5.0`. Values that already have distinct float types (`f32` and `f64`) are never widened implicitly.

An array written in brackets is backed by `FromArray`, and its elements are literals that follow these rules. [Arrays](arrays.md) says what an array is.

Where nothing says what type it is, an array written in brackets is an array of as many elements as are written, and the type of its elements is the smallest that holds them all. For whole numbers that is one range, as each is the range that holds it alone.

```
xs = [1, 2, 3, 4]
```

`xs` is a `[4]1..5`: four elements, each at least `1` and below `5`. It is taken wherever a `List`, a `Slice`, or an array of a wider element is needed, as a range is taken where a wider one is, so `total(xs)` compiles for a `total` that takes a `List[Nat]`. On either side of `==` or `!=` (including inside `expect { ... }`), a list literal or `[]` takes the `List` or array type of the other operand. Elements that no one type holds, as `[1, "a"]`, are refused. An array of nothing, `[]`, has no element to say its type, so a later use in the same body settles it, as [Inference](inference.md#a-list-or-an-option-that-a-later-use-settles) says, and it is refused where nothing does.

## The forms

| Written | Is | Its type |
| --- | --- | --- |
| `255`, `1_000` | A whole number in decimal | The range that holds it alone, `255..256` |
| `0xff` | A whole number in hexadecimal | `255..256` |
| `0b1010` | A whole number in binary | `10..11` |
| `-5` | A negative whole number | `-5..-4` |
| `'a'` | The code of a character | `97..98` |
| `2.5`, `1e-5` | A float | `f64` when nothing decides |
| `"hi"` | A text | `str` |
| `#"hi"#` | A raw text (no escapes or interpolation) | `str` |
| `true`, `false` | The cases of `bool` | `bool` |
| `[1, 2, 3]` | An array | An array of three elements |

Next: [Number types](number-types.md)
