---
type: specification
title: Traits a type is given
description: Eq and Ord, which a struct, an enum, a tuple, an array, a List, or a Slice is given without an impl, how each orders its values, and how without takes one away.
status: partial
built:
  - "`Ord` given to a `str`, a struct, an enum, a tuple, `bool`, and `()`, from their parts as the page says, and `without Ord for T`, which takes it away, and a type's own `impl Ord`, which replaces it"
  - "An `impl Eq[T]` that a program writes is refused, as `==` is only the `Eq` a type is given"
  - "`Eq` of a `List`, a `Slice`, and a fixed-size array, which are equal when they have the same size and equal elements in order, and one whose element has no `Eq` has none"
  - "`Ord` of a `List` and of a `Slice`, which orders them by their first elements that are not equal and puts one that is the start of another first, and a list whose element has no `Ord` has none"
  - "`Eq`, `Ord`, `Fmt`, `Repr`, and `Hash` of a struct, which leave its proof fields out"
  - "`without Eq for T`, which takes away the `Eq` a struct was given, and a struct with a part that has no `Eq` has none"
---

# Traits a type is given

`Eq` and `Ord` are given automatically, as [`Copy`](ownership.md) is. A type that has them needs no `impl` to be compared. [`Fmt` and `Repr`](repr.md) are given to a struct, an enum, a tuple, an array, and a `List` from their parts in the same way.

## Given from its parts

A struct, an enum, a tuple, an array, a `List`, or a `Slice` has `Eq` and `Ord` unless one of its parts lacks it, and the part of a list is its element. So `Door` has `Eq` when `Key` has it.

```
struct Key {
  secret: str
}

struct Door {
  key: Key
  name: str
}
```

`Door(key: Key(secret: "k"), name: "front") == Door(key: Key(secret: "k"), name: "front")` is `true`.

## How a given Ord orders

The `Ord` a type is given orders it from its parts, as a dictionary orders words.

- A struct is ordered by its fields, in the order they are written.
- A tuple and an array are ordered by their elements, in order.
- A `List` and a `Slice` are ordered by their elements, in order, and one that is the start of another comes before it. So `[1, 2] < [1, 3]` and `[1, 2] < [1, 2, 0]` are both `true`.
- An enum is ordered by the order of its cases, and then by what a case holds.
- Text is ordered by its bytes.

```
struct Version {
  major: Int
  minor: Int
}
```

`Version(major: 1, minor: 9) < Version(major: 2, minor: 0)` is `true`, as `major` is compared first, and `minor` only when the majors are equal.

## A proof field is left out

A field that holds a [proof](proof-fields.md) has no data, so `Eq`, `Ord`, `Fmt`, and `Repr` leave it out. Two values are equal when their data fields are, they are ordered by their data fields, and only the data fields are shown and written.

```
struct Cursor[size: Nat] {
  at: Nat
  inside: at <= size
}
```

`Cursor(at: 4) == Cursor(at: 4)` is `true`, and `Cursor(at: 1) < Cursor(at: 4)` is `true`. `"{Cursor(at: 4)}"` is `Cursor(at: 4)`, and so is `Repr.repr(Cursor(at: 4))`, which is how the value is written in source: a program that holds that text builds the `Cursor` again, and the construction proves `inside` again. `Hash`, `Serialize`, and `Describe` leave it out as well. `Deserialize` reads the data fields, then tests the statement of each proof field of what was read, as [`check`](check.md) does, and gives the [error](../library/deserialize.md#what-was-wrong) that names the struct, the field, and the statement when one is false.

## Taking one away

`without Eq for Key` takes away the `Eq` that `Key` was given. Then `Key` cannot be compared, and neither can a type that has a `Key`.

```
use std.console (Console, print)

struct Key {
  secret: str
}

without Eq for Key

struct Door {
  key: Key
}

fn main() <Console> {
  a = Door(key: Key(secret: "a"))
  if a == a { print("same") }
}
```

This is refused: "there is no implementation of `Eq` for `Door`, as `Key` has no `Eq`". The same comparison of two `Key`s is refused: "there is no implementation of `Eq` for `Key`".

## Writing your own

`Eq` is not written by a program. `==` means that two values are the same value, so the `Eq` a type is given is the only one it has, and an `impl Eq[Cat]` is refused, as [Comparisons](comparisons.md) says. A looser comparison is a function with a name of its own.

## The forms

| Written | Is |
| --- | --- |
| a struct, enum, tuple, array, `List`, or `Slice` | Has `Eq` and `Ord` when each of its parts has, a proof field not counted |
| `without Eq for T` | `T` has no `Eq` |
| `without Ord for T` | `T` has no `Ord` |
| `impl Eq[T] { ... }` | Refused: `==` means the same value, and is not written by a program |

Next: [Literals](literals.md)
