---
type: specification
title: Serialize
description: The Serialize trait, by which a value describes its shape to a writer that knows a format, given automatically to a type whose parts have it.
status: partial
built:
  - "`std.serialize`, with `Serialize` and `Writer`, which a program imports with `use` and which the prelude does not hold"
  - "`Serialize`, which a whole number, `bool`, `str`, `()`, and every struct, enum, tuple, list, or `Option` is given unless a part lacks it, which `without Serialize for T` takes away, and which a type's own `impl` replaces, written part by part to a `Writer` with no value built between"
  - "not a float, and so not `Writer`'s `float`, which waits for `f64`; not `Slice` or an array; `Map[str, T]` has `Serialize` in `std.map`"
---

# Serialize

`Serialize` is the trait by which a value describes its shape to a writer. The writer knows a format, such as JSON, and the value knows none.

```
use std.console (Console, print)
use std.json (encode)

struct Point {
  x: Int
  y: Int
}

fn main() <Console, Alloc> {
  print(encode(Point(x: 3, y: 4)))
}
```

This prints `{"x":3,"y":4}`. `Point` has `Serialize` without a line written for it, and `encode` is a function of `std.json` that hands the value a writer of JSON. `Serialize` and `Writer` are in `std.serialize`, which a program imports with `use std.serialize (Serialize, Writer, write)`, and the prelude holds neither.

## The trait

`Serialize` has one function, which writes a value to a writer it is passed `mut`.

```
trait Serialize[T] {
  fn write[W: Writer](value: T, to: mut W) <Alloc>
}
```

The writer is changed in place, as [`mut`](../language/mut-parameters.md) says, so a value is written straight to where it goes, as `write(value, mut w)`, and nothing is built in between.

Every function of `Serialize` and of `Writer` has the effect `Alloc` and no other. A format writes into memory, and what is done with the bytes, sending them to a file or over a network, is done by whoever asked for them, with their own effects, so a writer does no input or output. A writer that asks for no memory writes `<Alloc>` on its functions as its trait does, since an `impl` has the effects of its trait's function, and asks for none when it runs.

## The shapes

A value describes itself with twelve shapes and no others. A format is a type that has `Writer`, which has a function for each.

| Shape | Is written by | For |
| --- | --- | --- |
| A boolean | `boolean(mut w, value)` | `bool` |
| A whole number | `signed(mut w, value)` and `unsigned(mut w, value)` | `i8` to `i64`, and `u8` to `u64` |
| A float | `float(mut w, value)` | `f32`, `f64` |
| A text | `text(mut w, value)` | `str` |
| Nothing | `nothing(mut w)` | `()` |
| A value that may be missing | `absent(mut w)`, or `present(mut w)` and then the value | `Option[T]` |
| A sequence | `sequence(mut w, size)`, each element, `end_sequence(mut w)` | `List[T]`, `Slice[T]`, an array |
| A tuple | `tuple(mut w, size)`, each part, `end_tuple(mut w)` | `(A, B)` |
| A struct | `structure(mut w, name, fields)`, then `field(mut w, name)` and the value for each field, `end_structure(mut w)` | A struct |
| A case of an enum | `case(mut w, of, name, holds)`, and then what it holds when it holds something | An enum |
| A map | `map(mut w, size)`, then a key and its value for each entry, `end_map(mut w)` | `Map[K, V]` |
| Bytes of a format | `raw(mut w, of, bytes)` | A value that holds the text of another value in a format, as `RawJson` |

```
trait Writer[W] {
  fn boolean(w: mut W, value: bool) <Alloc>
  fn signed(w: mut W, value: Int) <Alloc>
  fn unsigned(w: mut W, value: u64) <Alloc>
  fn text(w: mut W, value: str) <Alloc>
  fn nothing(w: mut W) <Alloc>
  fn absent(w: mut W) <Alloc>
  fn present(w: mut W) <Alloc>
  fn sequence(w: mut W, size: Nat) <Alloc>
  fn end_sequence(w: mut W) <Alloc>
  fn tuple(w: mut W, size: Nat) <Alloc>
  fn end_tuple(w: mut W) <Alloc>
  fn structure(w: mut W, name: str, fields: Nat) <Alloc>
  fn field(w: mut W, name: str) <Alloc>
  fn end_structure(w: mut W) <Alloc>
  fn case(w: mut W, of: str, name: str, holds: bool) <Alloc>
  fn map(w: mut W, size: Nat) <Alloc>
  fn end_map(w: mut W) <Alloc>
  fn raw(w: mut W, of: str, bytes: Slice[Byte]) <Alloc>
}
```

`Writer` has a `float(w: mut W, value: f64) <Alloc>` for the shape of a float, which is written once `f64` is built. `of` names the format that `bytes` are in, as `"json"` does for the text of a [`RawJson`](json.md#a-part-of-the-text-that-is-read-later). A writer of that format writes the bytes where they go, as one value, with nothing copied but the bytes into its output. Any other writer writes them as a text, as `text` does, so bytes are never put into a format they are not in. The bytes are a text until there is a format that is not text and a shape for bytes, so a writer is not given bytes that are not UTF-8. How a shape looks in the output is the format's to say: whether a case of an enum is a text or an object in JSON is said by `std.json`, and `Serialize` says only that it is a case.

## Given automatically

A struct, an enum, a tuple, a list, a slice, and an `Option` have `Serialize` when each of their parts has it, as they have [`Eq`](../language/comparisons.md). The numbers, `bool`, `str`, and `()` have it. What `Point` above is given is what this writes:

```
use std.serialize (Serialize, Writer)

impl Serialize[Point] {
  fn write[W: Writer](value: Point, to: mut W) <Alloc> {
    structure(mut to, "Point", 2)
    field(mut to, "x")
    write(value.x, mut to)
    field(mut to, "y")
    write(value.y, mut to)
    end_structure(mut to)
  }
}
```

The fields are written in the order the struct lists them.

## Taking it away

[`without`](../language/without.md) takes `Serialize` from a type, as it takes any trait that is given.

```
struct Session {
  token: str
}

without Serialize for Session
```

`encode(Session(token: "s"))` is then refused, and so is writing any struct that holds a `Session`.

## Writing it yourself

A type's own `impl` replaces the one it is given, wherever the type is a part of another. This writes a `Celsius` as the number it holds.

```
use std.serialize (Serialize, Writer)

struct Celsius {
  degrees: Int
}

impl Serialize[Celsius] {
  fn write[W: Writer](value: Celsius, to: mut W) <Alloc> { signed(mut to, value.degrees) }
}
```

`encode(Celsius(degrees: 21))` is `21`, and a struct with a `Celsius` field writes `21` for that field.

## A format of your own

A format is a type with an `impl` of `Writer`, written in any module. `std.json` is one, and it has no place the language knows of: a program's own format is written the same way and takes every type that has `Serialize`.

## The forms

| Written | Is |
| --- | --- |
| `write(value, mut w)` | `value` written to the writer `w` |
| A struct, enum, tuple, list, slice, or `Option` | Has `Serialize` when its parts have |
| `without Serialize for T` | `T` and what holds it cannot be written |
| `impl Serialize[T] { ... }` | Replaces what `T` is given |
| `impl Writer[F] { ... }` | Makes `F` a format |
