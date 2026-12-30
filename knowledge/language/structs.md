---
type: specification
title: Structs
description: Structs with named fields and defaults, reading a field, assigning to a field of a mut, and a definition at the top level of a file.
status: partial
built:
  - "structs with fields and defaults, reading a field, and assigning to a field of a `mut` with `=`"
  - "a struct that takes a whole number as a parameter, written `[n: Nat]` or `[n: Pos]`, which a type names with the number written out, as `Box[10]`, and whose name is a bound in the type of a field, as `0..n`, or part of a compile-time arithmetic expression (`+`, `-`, `*`, `/`, `%`, parentheses) in a field's type arguments or array sizes, with division or remainder by zero, results below zero, and `0` for a `Pos` refused at compile time, and a construction that leaves the number out, which takes it from the type it must give"
  - "a field whose type is a statement, which holds a proof, as [A struct that holds a proof](proof-fields.md) says"
  - "a value at the top level of a file, `x = e` or `x: T = e`, with optional `pub` for cross-module imports, inferring its type from `e` when `: T` is omitted (and refusing ambiguous initializers such as `xs = []`), worked out when the program is built from literals, structs, enums, tuples, lists, other top-level values, and calls of functions that carry no effect, and read with no call and no memory asked for; one that needs an effect or is defined by itself, an assignment to one, and a second definition of its name are refused at the name"
  - "a list or a slice at the top level whose elements hold a text or a list, as `keywords: List[str]`, on every target, read with no call and no memory asked for, and copied by a `push` to a list read from it"
  - "base-first struct update syntax `S(..base, field: e)` (and `S(..take base, field: e)` for non-`Copy` structs), evaluating `base` once, copying or moving every unmentioned field from `base`, dropping overridden non-`Copy` fields when `base` is consumed, and refusing unknown or duplicate fields, a mismatched base type, misplaced `..`, `..` on a non-struct call, and private fields from another module"
  - "dependent struct fields where a field's array dimensions reference earlier `Nat` or `Pos` fields of the same struct, checking shapes on construction and struct update (refusing mismatched shapes, forward references, and non-`Nat` fields), projecting `img.pixels` on an immutable binding with type `[img.h, img.w, ...]T` (refusing `mut` bindings, temporary values, and assigning to a field named by another field's type), and passing projected fields into generic functions with compile-time shape and bounds proofs"
  - "compound assignment (`+=`, `-=`, `*=`, `/=`) to a field of a `mut`"
---

# Structs

A struct is a value that holds several values, each under a name. It is declared with `struct`, and its fields are written one per line, each as `name: Type`.

```
struct Rect {
  w: i32
  h: i32
}
```

## Making one and reading a field

A struct is made by calling its name, with every field given by name. `.` reads a field.

```
use std.console (Console, print)

fn wider(a: Rect, b: Rect) -> bool { a.w > b.w }

fn main() <Console, Alloc> {
  r = Rect(w: 3, h: 4)
  print("{r.w} {r.h}")
}
```

This prints `3 4`. A struct is a value like any other: it can be bound, passed to a function, and returned from one.

The fields are given by name, so the order they are given in is not the order they are declared in. `Rect(h: 4, w: 3)` is the same value as `Rect(w: 3, h: 4)`.

A call that leaves a field out, names one the struct does not have, gives a field a value of another type, or gives fields without names is refused.

```
r = Rect(w: 3)
```

This gives "`Rect` needs a value for `h`".

```
r = Rect(w: 3, h: 4, d: 1)
```

This gives "`Rect` has no field named `d`".

```
r = Rect(w: 3, h: "four")
```

This gives "this gives text, where a `i32` is needed".

```
r = Rect(3, 4)
```

This gives "the fields of `Rect` are given by name", with the fix "write `w: ` before it". So there is one way to build a struct, the one with names.

Reading a field the struct does not have is refused the same way: `r.depth` gives "`Rect` has no field named `depth`".

## One field to a line

A struct's fields are written one to a line. `struct Rect { w: i32, h: i32 }` is refused: "expected a line break or `}`, found `,`".

## Changing a field of a `mut`

A field of a [`mut`](mut.md) can be assigned with `=`.

```
use std.console (Console, print)

fn widen(r: Rect, to: i32) -> Rect {
  mut wide = r
  wide.w = to
  wide
}

fn main() <Console, Alloc> {
  r = Rect(w: 3, h: 4)
  w = widen(r, 9)
  print("{r.w} {w.w} {w.h}")
}
```

This prints `3 9 4`. Nothing else can name the value a `mut` holds, so the change is seen through that `mut` alone: it now holds a copy of the struct with the field replaced, and `widen` leaves `r` as it was. A field of a field is assigned the same way, as `o.inner.v = 4` is for a `mut` named `o`.

The other forms of assignment, `+=`, `-=`, `*=`, and `/=`, work on a field as they do on a `mut`. With `wide.w += 2`, the field `w` of `wide` becomes the field plus 2.

A field that a [proof field](proof-fields.md#changing-a-field) or the type of another field names is not assigned: the value is built again. Assigning to a field of a name that is not a `mut` is refused, and so is assigning to a field in another module than the one that defines its struct, as [Building and changing a struct from another module](pub.md#building-and-changing-a-struct-from-another-module) says.

```
use std.console (Console)

fn main() <Console, Alloc> {
  r = Rect(w: 3, h: 4)
  r.w = 5
}
```

This gives "`r` is not a `mut`, so it cannot be assigned to", with the fix "declare it with `mut`: write `mut r` where it is defined". A value of the wrong type is refused as it is for a call: `r.w = "x"` on a `mut r` gives "this gives text, where a `i32` is needed". Assigning to a field the struct does not have gives "`Rect` has no field named `depth`".

## Updating a struct

A new struct that keeps most fields of an existing one writes `..base` first, followed by the fields that change by name.

```
use std.console (Console, print)

struct Body {
  x: f32
  y: f32
  vx: f32
  vy: f32
  radius: f32
  brightness: f32
}

fn step_x(b: Body, dt: f32) -> Body {
  Body(..b, x: b.x + b.vx * dt)
}

fn main() <Console, Alloc> {
  b = Body(x: 1.0, y: 2.0, vx: 0.5, vy: 0.0, radius: 0.1, brightness: 1.0)
  next = step_x(b, 2.0)
  print("{next.x} {next.y} {next.radius}")
}
```

This prints `2.0 2.0 0.1`. The base expression is evaluated once, and every field not named after it is copied from `base`. Writing `Body(..b)` with no overrides copies every field.

When the struct has no `Copy` and any copied field has no `Copy`, `..take base` moves the unmentioned fields out of `base` and drops any overridden fields. Overridden field expressions may still read from `base` before it is moved, as in `State(..take s, step: s.step + 1)`. If every copied field has `Copy`, `..base` without `take` borrows `base` without moving it.

Writing `..base` after a field argument, naming a field twice, naming a field the struct does not have, giving a `base` of another type, using `..` in a call that does not build a struct, or updating a struct with a private field from another module is refused.

## Defaults

A field may have a default, written after its type with `=`, as a [parameter's](functions.md) is. A default is a fixed value, and any field may have one, wherever it stands. Construction may then leave the field out.

```
use std.console (Console, print)

struct Border {
  width: i32 = 1
  inset: i32 = 0
}

fn main() <Console, Alloc> {
  thin = Border()
  wide = Border(width: 4)
  print("{thin.width} {thin.inset} {wide.width} {wide.inset}")
}
```

This prints `1 0 4 0`. A field that comes after one with a default may have none, because fields are always given by name.

```
use std.console (Console, print)

struct Margin {
  width: i32 = 1
  inset: i32
}

fn main() <Console, Alloc> {
  a = Margin(inset: 2)
  b = Margin(width: 4, inset: 3)
  print("{a.width} {a.inset} {b.width} {b.inset}")
}
```

This prints `1 2 4 3`. A field with no default still has to be given: `Margin()` gives "`Margin` needs a value for `inset`".

## A struct that takes a whole number

A struct may take a whole number as a parameter, written in brackets after its name as `[n: Nat]`. The number is known when the program is built, so it costs nothing when the program runs. Its name stands for the number in the type of a field, wherever a number may be written, as `0..most` is.

```
struct Box[most: Nat] {
  at: 0..most
}
```

A type names the number by writing it out. `Box[10]` is a `Box` whose `at` is a `0..10`, and a `Box[10]` is a `Box[3]` never: two types are one type exactly when their numbers are equal.

```
fn top() -> Box[10] { Box(at: 9) }
```

The construction leaves the number out and takes it from the type it must give, so `Box(at: 9)` is a `Box[10]` here, and `9` is proven to be below 10. `Box(at: 10)` is refused: "`10` does not fit `0..10`, which holds 0 to 9". A construction that nothing gives a type is refused: "the whole number `most` of `Box` is not known here, as no argument and no type that the call must give says it", with the fix "write it after the name, as `Box[4]`". `Box[4](at: 1)` writes it.

A number that must not be zero is declared `[n: Pos]`. `Row[0]` is refused for `struct Row[n: Pos]`: "`0` is not a `Pos`, which `n` of `Row` is". A function takes a number the same way, as [Inference](inference.md#a-whole-number-a-call-leaves-out) says.

A field's type may compute a whole-number type argument from the struct's parameters using `+`, `-`, `*`, `/`, `%`, and parentheses, as well as in an [array size](arrays.md#arithmetic-on-sizes).

```
struct Grid[h: Nat, w: Nat, p: Nat] {
  rows: Box[h / p]
  cells: Box[(h / p) * (w / p)]
}
```

The expression is evaluated when the program is built. Division or remainder by zero, a result below zero, a result that does not fit a `Nat`, or `0` for a `Pos` parameter is refused at compile time.

## Dependent fields

A field whose type is an [array](arrays.md) may name an earlier `Nat` or `Pos` field of the same struct as a dimension. The struct then carries its runtime dimensions alongside the array, and functions can construct, return, and unpack runtime-dimensioned arrays with compile-time shape proofs.

```
use std.console (Console, print)

struct Image {
  h: Pos
  w: Pos
  pixels: [h, w, 3]f32
}

fn brighten[h: Pos, w: Pos](x: [h, w, 3]f32) -> [h, w, 3]f32 {
  for i, j, c { x[i, j, c] + 1.0 }
}

fn make_image(h: Pos, w: Pos) -> Image {
  px: [h, w, 3]f32 = for i, j, c { float(i + j + c) }
  Image(h: h, w: w, pixels: px)
}

fn main() <Console, Alloc> {
  h: Pos = 2
  w: Pos = 3
  img = make_image(h, w)
  bright = brighten(img.pixels)
  print("{sum(bright)}")
}
```

This prints `63.0`. Constructing `Image(h: a, w: b, pixels: arr)` checks at compile time that `arr` has shape `[a, b, 3]f32`, regardless of the order the fields are given in. Passing an array of a different shape (such as `[b, a, 3]f32` or `[4, 4, 3]f32` when `a` and `b` are runtime values without a proof that they are equal) is refused:

```
fn bad(a: Pos, b: Pos) -> Image {
  arr: [b, a, 3]f32 = zeros()
  Image(h: a, w: b, pixels: arr)
}
```

This gives "this gives `[b, a, 3]f32`, where `[a, b, 3]f32` is needed". Referencing a field declared later in the struct or a field whose type is not a `Nat` is also refused.

Reading `img.pixels` from an immutable binding `img: Image` gives type `[img.h, img.w, 3]f32`. Callers can index it in `loop i in 0..img.h` / `loop j in 0..img.w` or pass `img.pixels` directly into a generic function such as `brighten` without losing compile-time shape or bounds proofs. Updating a struct with `Image(..img, pixels: bright)` checks that `bright` matches `[img.h, img.w, 3]f32`, and updating a dimension field without updating the dependent field (`Image(..img, h: other)`) is refused unless `other == img.h` is proven.

A field named by another field's array dimension cannot be assigned on a `mut` (as [Changing a field](proof-fields.md#changing-a-field) says: "`h` cannot be assigned, as the type of `pixels` names it"). Projecting a dependent field from a `mut` binding or a temporary value is refused because the dimension fields could change or have no binding in scope:

```
mut m = img
sum(m.pixels)
```

This gives "cannot project dependent field `pixels` from `mut` binding `m`", with the fix "bind `m` to an immutable name first, as `x = m`". Reading from a temporary, as `make_image(h, w).pixels`, gives "cannot project dependent field `pixels` from a temporary `Image` value".

## At the top level of a file

A value may be defined at the top level of a file, outside every function. It may omit its type and infer it from its initializer, or state its type explicitly. Here `unit` is a `Rect` that any function of the file can read.

```
unit = Rect(w: 1, h: 1)
```

An initializer whose type is not known without an annotation, such as `xs = []`, is refused until its type is written (`xs: List[Nat] = []`). A top-level value may be marked `pub` so other modules can import it.

A top-level value is fixed. It is worked out when the program is built and kept in the executable, so it costs nothing when the program starts, and it cannot be assigned, as no name that is not a `mut` can.

It is made of literals, structs, enums, tuples, lists, other top-level values, and calls of functions that carry no effect. A list is allowed, though building one in a function needs `Alloc`, since here the compiler builds it.

```
keywords: List[str] = ["fn", "if", "else", "loop", "match"]

fn area(r: Rect) -> Int { r.w * r.h }

unit_area = area(unit)
```

A top-level value that needs an effect is refused: one that prints, reads a file, or calls a function that carries `Diverge`. So is one that is defined by itself, directly or through another. What a program must do when it starts, it does in `main`, where its effects are in the signature. What a build must read from the project's files, a [build step](build-steps.md) reads.

## The forms

| Written | Is |
| --- | --- |
| `struct S { a: T }` | A struct with a field `a` of type `T`, one field to a line |
| `struct S { a: T = e }` | The same, where construction may leave `a` out and it is `e` |
| `S(a: e)` | A `S` whose field `a` is `e`, every field named |
| `S(..base, a: e)` or `S(..take base, a: e)` | A `S` with `a` as `e` and every other field copied or moved from `base` |
| `s.a` | The field `a` of `s` |
| `s.a = e` | Replaces the field `a` of the `mut` `s` |
| `struct S[n: Nat] { a: 0..n }` | A struct whose field has a bound that is a whole number the type names |
| `S[10]` | The type of that struct for `n` as 10, which is no other type |
| `struct S { h: Pos; w: Pos; data: [h, w]f32 }` (one field per line) | A struct whose array field dimensions reference earlier `Nat`/`Pos` fields |
| `x = e` or `x: T = e` at the top level | A fixed value, worked out when the program is built, from what carries no effect |

Next: [Tuples](tuples.md)
