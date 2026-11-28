---
type: specification
title: Random values for tests
description: The Random trait, which gives a value of a type that is good at finding mistakes, who has it without writing it, how its values are drawn, and how to take it away or replace it.
status: partial
built:
  - "`trait Random[T] { fn random(key: take Key) -> T <alloc> }` in `std.random`, whose `random(take key)` is of the type its place asks for"
  - "`Random` of every whole-number type and every range of 64 bits or fewer, of `f32`, `f64`, `bool`, `()`, and `str`, drawn as [How a value is drawn](#how-a-value-is-drawn) says"
  - "`Random` given to a struct, an enum, and a tuple whose every part has it, a part drawn from its own key of a `split`, an enum's case by one choice, and a type that holds itself drawn to a depth of 8 cases of enums"
  - "`without Random for T`, which is refused where a value of `T` is drawn, and a type's own `impl Random[T]`, which replaces the one it was given"
  - "not `Random` of a range of more than 64 bits, or of a struct with a proof field"
---

# Random values for tests

`Random` is a trait with one function, `random`, which turns a key into a value of the type.

```
trait Random[T] {
  fn random(key: take Key) -> T <alloc>
}
```

A `Key` is used once, as [Lending and take](take.md) describes, so `random` takes it. A text, and a type that holds itself, are built in memory, so `random` lists `alloc`.

```
n: i32 = random(take key)
```

`random(take key)` is an `i32` when `n` says so. Every number type, `bool`, and `str` has `Random`.

## A type is given it

A struct, an enum, or a tuple is given `Random` automatically, as [`Copy`](ownership.md) is, unless one of its parts lacks it. So a type a program defines has it with nothing more written.

```
struct Point {
  x: i32
  y: i32
}

p: Point = random(take key)
```

`Point` has `Random` since `i32` has it. A `Point` that held a part with no `Random` would have none. A `List` is not given `Random`: a program that wants lists writes its own.

Each part is drawn from a key of its own. A struct or a tuple splits its key, the first part drawn from the first key and the rest from the second, split again for each part after it. An enum splits its key, picks its case by one choice of the first, and draws what the case holds from the second.

## How a value is drawn

Every value is built from [`bits`](../library/random.md), so under `smith test` every value is built from the recorded choices that [Properties](properties.md#when-it-fails) shrinks.

- **A choice of 0 gives the simplest value:** 0 for a number, or the end of a range nearest 0 for a range that does not hold 0; 0.0; `false`; the empty text; the first case of an enum. A smaller choice gives a value no farther from it, so shrinking a failing value leads toward the simplest one.
- **One value in 8 is an edge**, chosen by a choice of its own. The edges of a whole number are the least, the greatest, 0, 1, and -1, each where the range holds it. The edges of a float are 0.0, -0.0, 1.0, -1.0, the least and the greatest finite values, the least positive subnormal, both infinities, and NaN. A test that cannot take NaN or an infinity writes its own `impl`, or leaves them out itself.
- **Any other whole number is spread over its range**, weighted toward small magnitudes: a width of bits is drawn first, then a value of that width, so that a value of `0..2^64` is not almost always huge. Any other float is a uniform `u64` read as the float's bits.
- **A `str`** has a length from 0 to 64, weighted toward short. Each character is printable ASCII 7 times in 8, and otherwise any Unicode scalar value but a surrogate, so characters of 2, 3, and 4 bytes are drawn too. Every text is valid UTF-8.
- **An enum** picks its case with one choice. A type that holds itself is drawn to a bounded depth: past 8 cases of enums, only the cases that do not hold the type are picked.

## Taking it away

`without Random for T` takes it away, as [without](without.md) describes.

```
without Random for Point
```

After this a `Point` has no `Random`, so a test cannot take one as a parameter, and `random` is refused where it would give one.

## Replacing it

A type's own `impl` replaces the one it was given, which is how a test gets values of a particular shape.

```
use std.bits (i32)

struct Pair {
  a: i32
  b: i32
}

impl Random[Pair] {
  fn random(key: take Key) -> Pair <alloc> {
    n: i32 = random(take key)
    Pair(a: n, b: n)
  }
}
```

Every `Pair` that `random` gives has two equal parts.

## Random and Sample

`Random[T]` gives a value that is good at finding mistakes, and `Sample` draws from exactly the distribution it is given, as [Random](../library/random.md) describes.

## The forms

| Written | Means |
| --- | --- |
| `random(take key)` | A value of the type the context asks for |
| A number type, `bool`, or `str` | Has `Random` |
| A struct, enum, or tuple | Has `Random` when every part does, with nothing written |
| A choice of 0 | The simplest value |
| `without Random for T` | `T` has no `Random` |
| `impl Random[T] { ... }` | Replaces the `Random` that `T` was given |

Next: [Properties](properties.md)
