---
type: specification
title: Functions over code
description: A function that receives the checked code of an argument when the program is built and returns code that takes the place of the call, which is how expect is a library function.
status: partial
built:
  - "the core term as data, in `bootstrap/src/core.rs`: the nodes `lit`, `name`, `call`, `apply`, `lambda`, `bind`, `make`, `field`, and `choose`, each holding its type and its place in the source, with their parts and a one-line printing; `bool` is an enum of the prelude and has no node of its own, and `for` and `loop` are not nodes yet"
  - "the checker produces the core term of a function of the file that is made of whole numbers and `bool`: a number, a name, `+`, `-`, `*` as calls of operators with the exact range, the six comparisons, `and`, `or`, `not`, `if`, a binding, a call of a function like it, a text, a struct or a tuple that is built, a case of an enum with what it holds, a field of a struct or a tuple, and a `match` on any of these by number, text, name, case, and tuple patterns; a list that is built, a function written where it is used, and a call of a name that holds a function, as `lambda` and `apply`; a `loop` over a range, a list, or a text, or open-ended, whose round is names given values, `mut`s assigned and `if` with no `else` that ends in `break`, with the `mut`s it assigns handed from round to round; `xs.size`, `xs[i]`, and `t.bytes` as calls of operations of their own, and a `loop` over a `str`, which runs over its bytes; a function with anything else, such as an assignment in a branch that does not end in `break`, a `return` in a loop, an index, or a type parameter, has none yet"
  - "`expect` of `std.test` as a plain Smith function over code (`fn expect(check: Code[fn() -> bool]) -> Code[Result[(), Failed]]`), as [Test](../library/test.md) says, and `where`, `order_by`, `fragment`, and `sql_text` of `std.sql` as plain Smith functions over code, as [SQL queries](../library/sql.md) says"
  - "`Code[T]` in the prelude with the eleven core-term cases (`literal`, `name`, `call`, `apply`, `fn`, `bind`, `make`, `field`, `match`, `for`, `loop`), accepting `.fn`, `.match`, `.for`, and `.loop` as enum case names after `.`"
  - "`code { ... }` expressions with hygienic `run(...)` splices and cross-module name qualification, `code { ... }` patterns in `match` arms binding sub-terms as `Code[...]` values, and compile-time evaluation and splicing of pure functions taking `Code[T]` and returning `Code[R]` (checking arguments as `T` before running)"
  - "compile-time core-term inspection and construction inside functions over code: reading a node's kind, label, source text, call-site path/line/column, type, struct/tuple fields, arguments, `match`/`if` arm bodies, and a named function's or lambda's parameters, return type, and body, plus constructing typed core-term nodes, capture-avoiding substitution, and lifting spliced typed lambdas"
---

# Functions over code

A function over code receives the code of an argument instead of its value. It runs when the program is built, and the code it returns takes the place of the call. This is how the library provides what would otherwise be built into the compiler.

## A call that receives code

`expect` is a function over code. It takes a check as a lambda and, when a comparison fails, reports both of its sides, each written by [`Repr`](repr.md).

```
fn test_tokens(text: str) -> Result[(), Failed] {
  tokens = encode(text)
  try expect { tokens.size <= text.size }
  expect { decode(tokens) == text }
}
```

When the second check fails, it reports the code of the comparison and what each side was.

```
tokenizer_test.smith:4:3: expected decode(tokens) == text
  left:  "helo"
  right: "hello"
```

A call looks like any other call. `expect` is given one lambda, so it is written without parentheses, as [Lambdas](lambdas.md) says. What `expect` receives is the code `decode(tokens) == text`, and that is how it can report both sides.

## The declaration

The declaration shows which parameters receive code. A parameter of type `Code[T]` receives the checked code of a `T`.

```
fn expect(check: Code[fn() -> bool]) -> Code[Result[(), Failed]]
```

## What a function over code does and does not

- **The argument is checked as a `T` first.** `expect { 3 }` is an ordinary type error: the lambda must give a `bool` and gives a number. It is refused before the function over code runs.
- **It runs when the program is built, and it carries no effect.** It reads nothing, writes nothing, and ends. The signature of `expect` lists no effect.
- **When it returns `Code[R]`, the call is an `R`.** The returned code is checked as an `R`. In `test_tokens`, the first `expect` is a `Result[(), Failed]`, so `try` takes it, and the second is the value of the function.
- **It sees only what it is passed.** `expect` never sees the line `tokens = encode(text)`, only the code of its lambda. It adds no syntax: a call of a function over code is a call.

## Code built from code

`code` is itself a function over code. It returns the code of its lambda, and inside that lambda `run(c)` stands for the code `c`. `both` receives two checks and returns the code of one expression.

```
fn both(first: Code[fn() -> bool], second: Code[fn() -> bool]) -> Code[bool] {
  code { run(first)() and run(second)() }
}
```

A call of `both` is the expression `run(first)() and run(second)()` with the two checks in place of `first` and `second`. The names in those checks are the names of the function that called `both`, and bindings introduced inside `code { ... }` are hygienic and do not capture or collide with names at the call site.

```
fn ordered(a: i32, b: i32, c: i32) -> bool {
  both({ a < b }) { b < c }
}
```

`ordered` means `a < b and b < c`. The first check is passed inside the parentheses and the last after the call, as [Lambdas](lambdas.md) says of a call with two lambdas.

## Hygiene

A binding introduced inside `code { ... }` belongs to that block and never collides with a variable of the same name at the call site.

```
fn both_checked(first: Code[fn() -> bool], second: Code[fn() -> bool]) -> Code[bool] {
  code {
    r = run(first)()
    r and run(second)()
  }
}

fn ordered(r: i32, b: i32, c: i32) -> bool {
  both_checked({ r < b }) { b < c }
}
```

`both_checked` defines a `bool` local named `r`, while `ordered` has an `i32` parameter named `r`. Inside `{ r < b }`, `r` still means the `i32` parameter of `ordered`, so `ordered(1, 2, 3)` is `true` and `ordered(5, 2, 3)` is `false`.

## Matching code by shape

A `match` on a `Code[T]` can also match concrete typed Smith shapes with `code { ... }` patterns, where `run(name)` binds the matching sub-expression as a `Code[...]` value.

```
fn swap_eq(expr: Code[bool]) -> Code[bool] {
  match expr {
    code { run(a) == run(b) } { code { run(b) == run(a) } }
    _ { expr }
  }
}
```

Because a `code { ... }` pattern matches one shape, a `match` using it includes a fallback arm such as `_`.

## What code is

Code is data. A `Code[T]` is an enum in the prelude for the compiler's own typed core term, so a function over code looks inside the code it is given with an exhaustive [`match`](match.md) over its cases or with `code { ... }` patterns, and builds code with `code { ... }`. The keywords `fn`, `match`, `for`, and `loop` are allowed as enum case names after `.` so the core term uses Smith's own words.

The core term is what a program is once it has been checked. It is small: everything else the language has is one of these by then, so an operator, an index, `try`, and `convert` are each a `call`, the block after a `with` is a `fn`, and `if` is a `match`.

| Case | Is | What becomes it |
| --- | --- | --- |
| `.literal` | A literal | `5`, `2.5`, `"hi"` |
| `.name` | A parameter or a binding | `x` |
| `.call` | A call of a function that has a name, with its types settled | `f(x)`, `a + b`, `x[i]`, `try e` |
| `.apply` | A call of a function held in a value | `callback(x)` |
| `.fn` | A function written where it is used | `fn(x) { ... }`, the rest of a block after `with` |
| `.bind` | A name given a value, and then what follows | `y = e` and the lines after it |
| `.make` | A struct, a tuple, a case of an enum, or a list that is built | `Point(x: 1, y: 2)`, `.some(v)`, `[a, b]` |
| `.field` | A part that is read | `p.x` |
| `.match` | One block picked by a pattern | `if`, `match` |
| `.for` | An array described by its indices | `for i { ... }`, `x + y` of two arrays, `a @ b` |
| `.loop` | Rounds in order, each handing values to the next | `loop`, and a `mut` that one assigns |

An exhaustive `match` over all eleven cases handles every kind of core term.

```
fn kind[T](expr: Code[T]) -> Code[str] {
  match expr {
    .literal(_) { code { "literal" } }
    .name(_) { code { "name" } }
    .call(_) { code { "call" } }
    .apply(_) { code { "apply" } }
    .fn(_) { code { "fn" } }
    .bind(_) { code { "bind" } }
    .make(_) { code { "make" } }
    .field(_) { code { "field" } }
    .match(_) { code { "match" } }
    .for(_) { code { "for" } }
    .loop(_) { code { "loop" } }
  }
}
```

With `n: i32 = 5`, `kind(42)` is `"literal"`, `kind(n)` is `"name"`, `kind(n + 1)` is `"call"`, and `kind(if n == 5 { 1 } else { 2 })` is `"match"`. Leaving out a case, such as `.loop(_)`, is refused: "this `match` does not cover `.loop(_)`".

Use a `code { ... }` pattern when looking for a few concrete expression shapes such as `run(a) == run(b)` and passing everything else through a fallback arm. Use an exhaustive `match` over the eleven `Code[T]` cases when the function must account for every core term, such as walking or transforming an arbitrary expression.

Each node holds its type and the place in the source it came from. There is no node for an assignment: a `mut` that a loop assigns is a value the loop hands from one round to the next.

A `loop` holds what it runs over (a range, a list, or nothing when it is open-ended), the name each round gives the next of it, the `mut`s it assigns each with what it held when the loop began, and the body of a round. The body gives the values of those `mut`s for the next round, or, where it ends in `break`, the values the loop ends with. The loop is the tuple of the values it ended with. A `mut` that the loop assigns is, after the loop, bound again to its part of that tuple.

A name in a `call` holds what it names: the signature of the function, and its body as a core term where the source of it is there. A type holds its fields or its cases. So a function over code sees only what it is passed, and what it is passed is enough to follow a call into the function that is called, and to read the fields of a struct. That is how [`grad`](differentiation.md) differentiates through the functions `f` calls, and how `derive` writes an `impl` field by field.

## What is refused

An argument to a `Code[T]` parameter is type-checked as a `T` before the function over code runs.

```
fn bad(a: i32, b: i32) -> bool {
  both({ 3 }) { a < b }
}
```

This gives "this is a number, where a `bool` is needed".

A function over code runs when the program is built and carries no effect.

```
use std.console (Console, print)

fn log_code(x: Code[i32]) -> Code[i32] <Console> {
  print("compiling")
  x
}
```

This gives "`log_code` is a function over code, which carries no effect".

`code { ... }` builds code only inside a function over code, never at run time.

```
fn main() {
  c = code { 1 + 2 }
  _ = c
}
```

This gives "`code { ... }` can only be used inside a function over code".

Each `run(name)` inside a `code { ... }` pattern introduces a distinct binding, so repeating a name is refused.

```
fn same_sides(expr: Code[bool]) -> Code[bool] {
  match expr {
    code { run(a) == run(a) } { code { true } }
    _ { expr }
  }
}
```

This gives "`a` is already defined".

## When not to use `Code[T]`

Most functions do not need `Code[T]`. If a function only needs a value, write an ordinary [function](functions.md). If it works over any type, use a [type parameter](type-parameters.md). If it needs to delay or repeat a computation, take a [lambda](lambdas.md). Reach for `Code[T]` only when the function genuinely needs to inspect or rewrite expression structure, as `expect`, `grad`, and `derive` do.

## Other functions over code

[`grad`](differentiation.md) and [`derive`](operators.md#derive) are functions of this kind too.

## The forms

| Written | Is |
| --- | --- |
| `p: Code[T]` | A parameter that receives the checked code of a `T` |
| `-> Code[R]` | A function whose call is an `R`, the code it returns |
| `code { e }` | The code of `e` |
| `run(c)` inside `code` | The code `c` |
| `code { run(a) == run(b) }` in `match` | Matches a `Code[T]` by shape, binding `a` and `b` as `Code[...]` |
| `match c { ... }` on a `Code[T]` | Looks inside the code, by the eleven cases of `Code[T]` |

Next: [Differentiation](differentiation.md)
