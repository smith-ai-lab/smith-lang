---
type: specification
title: Strings that hold expressions
description: A string that holds expressions in braces, which the Fmt trait turns into text, and the escapes that write a brace or a quote.
status: partial
built:
  - "strings that hold expressions of any type that implements `Fmt`, an `impl` of `Fmt`, and every escape"
  - "an array in the braces, written as a list is"
  - "a `List` or a `Slice` in the braces, written as [Repr](repr.md) says"
  - "a string whose interpolated expressions are all known at compile time, evaluated at compile time into static read-only data with no `Alloc`"
  - "raw string literals `#\"...\"#` and `##\"...\"##` (one or more `#` before `\"`, closed by `\"` followed by the same number of `#`), single-line with no escapes and no interpolation"
---

# Strings that hold expressions

A string literal in double quotes may hold expressions in braces. Each expression is turned into text by the `Fmt` trait, and the pieces are joined into one `str`. When text holds quotes, braces, or backslashes that should stay literal, write a [raw string](#raw-strings) instead.

```
use std.console (Console, print)

fn greet(name: str, age: i32) <Console, Alloc> {
  print("hello {name}, you are {age}")
}
```

`greet("Ana", 31)` prints `hello Ana, you are 31`.

- The braces hold any expression of a type that has `Fmt`, as `{2 + 3}` does.
- Nothing is special-cased. A `str` in braces goes through its own `Fmt` implementation, like a value of any other type.
- `print` never formats anything: it only ever receives a `str`.
- A string with an expression in it carries `Alloc` when an expression depends on a run-time value. When every expression in braces is known at compile time (such as `name = "Joe"; "Hello {name}"`), the compiler evaluates it at compile time into static read-only data and discharges `Alloc`, as [Compile-time evaluation of `Alloc`](effects.md#compile-time-evaluation-of-alloc) says. A plain string literal never carries `Alloc`.
- Empty braces are refused: "expected an expression, found `}`". So is a name that is not defined: "there is no name `missing` defined before this in `main`".

## `Fmt`

`Fmt` is text for a person.

```
trait Fmt[T] {
  fn fmt(value: T) -> str <Alloc>
}
```

A `str`, an integer, and a `bool` have it, and the text they give is the value as it reads: `{"inner"}` gives `inner`, `{1 == 2}` gives `false`. A struct, an enum, a tuple, and an array have it too, as [Repr](repr.md) says.

A type that should read differently implements `Fmt` itself.

```
use std.console (Console, print)

struct Money {
  cents: i32
}

impl Fmt[Money] {
  fn fmt(value: Money) -> str <Alloc> { "{value.cents} cents" }
}

fn price(m: Money) <Console, Alloc> {
  print("{m}")
}
```

`price(Money(cents: 5))` prints `5 cents`.

A type that has no `Fmt` cannot be put in braces. If `Secret` has none, `"{Secret(key: 1)}"` is refused: "there is no implementation of `Fmt` for `Secret`".

There are no format options inside the braces. A width or a number of decimal places is an ordinary function call, as in `"{fixed(x, 2)}"`. A whole number in another base is written with the functions of [Number bases](../library/text.md#number-bases), as in `"U+{hex(code, width: 4)}"`.

## Writing a brace, a quote, and a break

A backslash writes a character that would otherwise mean something else. These escapes are the whole set.

| Written | Means |
| --- | --- |
| `\"` | A double quote |
| `\\` | A backslash |
| `\{` and `\}` | A brace |
| `\n` | A line break |
| `\r` | A carriage return |
| `\t` | A tab |

```
use std.console (Console, print)

fn show(x: i32, y: i32) <Console, Alloc> {
  print("point \{{x}, {y}\}")
}
```

`show(3, 4)` prints `point {3, 4}`. `print("a\tb\\c \"q\"\nnext")` prints `a`, a tab, `b\c "q"`, and on the next line `next`.

- Any other character after a backslash is refused: "unknown escape: a backslash is followed by `q`, not one of " \ { } n r t".
- A brace that is not escaped always opens or closes an expression. A `}` on its own, as in `"a } b"`, is refused: "a `}` in a string closes no expression", with the fix "write `\}` for a brace". A `{` that is never closed, as in `"{x"`, is refused as a string with no closing quote.
- A string literal ends on the line it starts. A string that runs onto the next line is refused: "this string has no closing quote on the line it starts". A line break in the text is written `\n`.

## Raw strings

One or more `#` directly before `"` opens a raw string, and `"` followed by the exact same number of `#` closes it. Inside a raw string, backslashes and braces are ordinary characters: nothing is escaped, and nothing is interpolated.

```
use std.console (Console, print)

fn main() <Console> {
  print(#"{"jsonrpc":"2.0","id":1}"#)
  print(##"contains "# inside"##)
}
```

This prints `{"jsonrpc":"2.0","id":1}` and then `contains "# inside`.

- A `"` followed by fewer `#` than the opening delimiter is literal text. Add another `#` to both ends whenever the text contains the closing delimiter.
- A raw string ends on the line it starts. A line break or end of file before the closing delimiter is refused: "this string has no closing quote on the line it starts".
- A raw string never carries `Alloc`, and can be written anywhere a plain string literal can, including in a `match` or `is` pattern.

## The forms

| Written | Is |
| --- | --- |
| `"{e}"` | The `Fmt` of `e`, written in place |
| `"\{"` and `"\}"` | A brace |
| `"\n"`, `"\r"`, and `"\t"` | A line break, a carriage return, and a tab |
| `"\""` and `"\\"` | A quote and a backslash |
| `#"..."#`, `##"..."##` | A raw string with no escapes and no interpolation |

Next: [Repr](repr.md)
