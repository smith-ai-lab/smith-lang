---
type: specification
title: try
description: try, which continues a function only when a step succeeded, and the Try trait that gives it its meaning.
status: partial
built:
  - "`try` as a statement, after a binding, and inside an expression, `Option`, `Result`, and the `Try` trait from the prelude, and a type of a program's own that implements `Try`"
  - "`try` written anywhere an expression is: in a `loop`, in a loop inside a loop, in an arm of a `match`, in a block of an `if`, and in an argument of a call, over an `Option`, a `Result`, a `Flow`, and a type of a program's own"
  - "`try` of a step whose failure converts to the failure of the function: the `impl` of `Try` for two `Result`s whose failures differ, with `requires Convert[E, F]`, in the prelude, so that a function gathers the failures of its steps into one enum, and a step whose failure has no `Convert` is refused with the words above"
  - "`Try` with the one function `split`, which gives a `Flow`, and `Flow` with its two type parameters"
  - "a `Result` that a statement gives and nothing uses is refused, with the fix that writes `try`, matches on it, or writes `_ =` before it"
  - "`x |> try f(a, b)` as `try f(x, a, b)` in pipelines (including zero-arg, module-qualified, and trailing-lambda calls), and `try x |> f() |> g()` wrapping the entire pipeline as `try (x |> f() |> g())`"
  - "`a ?? b`: right-associative fallback over any `Try` type (`Option`, `Result`, `Flow`, and custom `Try` types) at lowest binary precedence (below `|>`), desugaring to `match Try.split(a) { .go(v) { v } .stop(_) { b } }` with lazy right-hand evaluation and diverging `return` or `break` right sides"
---

# `try`

`try e` gives the value inside `e` when `e` succeeded, and returns from the function with the failure when it did not.

```
fn parse_pair(a: str, b: str) -> Result[(i32, i32), ParseError] {
  x = try parse_int(a)
  y = try parse_int(b)
  .ok((x, y))
}
```

If `parse_int(a)` fails, `parse_pair` returns that failure and the remaining lines do not run.

## A step that can fail

A function that can fail gives a `Result`, and `try` is written in a function whose own result is a `Result`. Here `find` fails with the name it looked for.

```
fn find(name: str, have: Option[str]) -> Result[str, str] {
  match have {
    .some(value) { .ok(value) }
    .none { .err(name) }
  }
}

fn both(a: Option[str], b: Option[str]) -> Result[(str, str), str] {
  x = try find("a", a)
  y = try find("b", b)
  .ok((x, y))
}
```

`both(.some("1"), .some("2"))` is `.ok(("1", "2"))`. `both(.some("1"), .none)` is `.err("b")`, since `find("b", b)` failed and `both` returned its failure. `both(.none, .none)` is `.err("a")`: the second `find` never ran.

## Where try is written

`x = try e` binds the value. A statement that gives no value to bind is written `try e`, and only the failure matters.

```
fn check(a: Option[str]) -> Result[str, str] {
  try find("a", a)
  .ok("done")
}
```

`check(.some("1"))` is `.ok("done")`, and `check(.none)` is `.err("a")`.

`try` also works inside a larger expression, and the formatter always writes `try e`.

```
fn pair(a: Option[str], b: Option[str]) -> Result[(str, str), str] {
  .ok((try find("a", a), try find("b", b)))
}
```

The two `try`s run from left to right, as the arguments of a call do, so `pair(.none, .none)` is `.err("a")`.

In a [pipeline](operators.md#the-pipe-operator), a leading `try` directly before a pipeline wraps the entire pipeline (`try x |> f() |> g()` means `try (x |> f() |> g())`, while `(try x) |> f()` unwraps `x` before piping), and `try` may also stand immediately before a piped call: `x |> try f(a, b)` means `try f(x, a, b)`, so fallible steps chain left to right without intermediate bindings:

```
fn process(raw: str) -> Result[Output, Error] {
  raw
    |> try parse()
    |> try validate()
    |> finish()
}
```

A `try` is written wherever an expression is, in an arm of a `match`, in a block of an `if`, and in a `loop`, where the failure ends the loop and the function with it:

```
use std.int (wrapping_add)

fn first_bad(xs: List[Result[u64, str]]) -> Result[u64, str] {
  mut total: u64 = 0
  loop i in 0..xs.size {
    v = try xs[i]
    total = wrapping_add(total, v)
  }
  .ok(total)
}
```

`first_bad([.ok(1), .err("x"), .ok(3)])` is `.err("x")`, having read two elements.

## A failure is a value

An error is an ordinary value. Nothing unwinds: `try` only returns a value, so code after a call always runs. A function that matches on the `Result` instead of writing `try` goes on with the next line whatever the result was.

```
fn report(a: Option[str]) -> str {
  match find("a", a) {
    .ok(value) { value }
    .err(name) { "no {name}" }
  }
}
```

A statement that gives a `Result` and does nothing with it is an error, as every [value that nothing uses](bindings.md#a-value-that-nothing-uses) is, so a failure is never dropped by leaving `try` out.

```
fn check(a: Option[str]) -> Result[str, str] {
  find("a", a)
  .ok("done")
}
```

This is refused: "this gives a `Result[str, str]`, which nothing uses, so a failure would be dropped", with the fix "write `try` before it, match on it, or write `_ =` before it to throw it away". A block that ends in a `Result`, as the block of an `if` with no `else` or of a `match` written as a statement does, is refused in the same way.

## What try means

`x = try e` splits `e` into a `Flow`, and goes on with the value in `.go`, or returns from the function with the value in `.stop`:

```
x = match Try.split(e) {
  .go(v) { v }
  .stop(r) { return r }
}
```

So `try` is written anywhere an expression is, and the rest of the function is no lambda: nothing runs it more than once, and a value the function owns is used after a `try` as before it. This is the `parse_pair` above, with each `try` written out:

```
fn parse_pair(a: str, b: str) -> Result[(i32, i32), ParseError] {
  x = match Try.split(parse_int(a)) {
    .go(v) { v }
    .stop(r) { return r }
  }
  y = match Try.split(parse_int(b)) {
    .go(v) { v }
    .stop(r) { return r }
  }
  .ok((x, y))
}
```

The keyword is fixed and its meaning is extensible. `split` is the one function of the `Try` trait, which relates a container `C`, the result of the function `try` is written in, `R`, and the value inside the container, `T`. `try` works on any type that has an implementation, and `split` takes its container, as [`take`](take.md) says, since the value it gives back is made of it. `Flow` is the prelude's, and its two types are each `()` when they are not written, as [Iterate](iterate.md) says:

```
enum Flow[T = (), R = ()] {
  go: T
  stop: R
}

trait Try[C, R, out T] {
  fn split(c: take C) -> Flow[T, R]
}
```

An `impl` takes its own type parameters in brackets. This is the one for `Result`, which keeps a failure as it is and gives it back as the failure of the function:

```
impl[T, U, E] Try[Result[T, E], Result[U, E], T] {
  fn split(c: take Result[T, E]) -> Flow[T, Result[U, E]] {
    match c {
      .ok(x) { .go(x) }
      .err(e) { .stop(.err(e)) }
    }
  }
}
```

The trait and its implementations for `Option`, `Result`, and `Flow` are the prelude's, so a program writes none of them to use `try` on those types. A function that gives an `Option` writes `try` on one.

```
fn first(o: Option[str]) -> Option[str] {
  x = try o
  .some(x)
}
```

`first(.some("a"))` is `.some("a")` and `first(.none)` is `.none`.

## What try needs

`try` needs an implementation of `Try` for the type it is applied to and the result type of the function it is written in. Where there is none, the program is refused. Using `try` on an `Option` inside a function that returns a `Result` does not compile, because no implementation relates the two, so the conversion is written out.

```
fn first(o: Option[str]) -> Result[str, str] {
  x = try o
  .ok(x)
}
```

This is refused: "there is no implementation of `Try` for `Option[str]` and `Result[str, str]`". A function that returns `str` is refused the same way, "for `Option[str]` and `str`", and so is a `try` inside a [lambda](lambdas.md), which returns from the lambda and not from the function around it: its result type is the lambda's.

```
fn each(f: fn(str) -> str) -> str { f("q") }

fn go() -> Result[str, str] {
  s = each() fn(v) {
    x = try find(v, .some(v))
    x
  }
  .ok(s)
}
```

This is refused: "there is no implementation of `Try` for `Result[str, str]` and `str`".

Any type joins by adding an `impl`. A type of a program's own that holds a value or nothing:

```
enum Maybe {
  some: str
  none
}

impl Try[Maybe, Maybe, str] {
  fn split(c: take Maybe) -> Flow[str, Maybe] {
    match c {
      .some(x) { .go(x) }
      .none { .stop(.none) }
    }
  }
}

fn go(m: Maybe) -> Maybe {
  x = try m
  .some(x)
}
```

`go(.some("a"))` is `.some("a")`, and `go(.none)` is `.none`.

## Failures of different types

A failure of one type becomes a failure of another on its way out, where the first [converts](conversion.md) to the second. So a function gathers the failures of the steps it takes into one enum, which is given a `Convert` from each of them.

```
enum PortError {
  number: ParseError
  range: RangeError
}

fn port(text: str) -> Result[u16, PortError] {
  n = try parse_int(text)
  p = try in_range(n)
  .ok(p)
}
```

`parse_int` fails with a `ParseError` and `in_range` with a `RangeError`, and `port` returns either as a `PortError`. Nothing about this is built in. It is one more implementation of `Try`, for two `Result`s whose failures differ:

```
impl[T, U, E, F] Try[Result[T, E], Result[U, F], T]
  requires Convert[E, F]
{
  fn split(c: take Result[T, E]) -> Flow[T, Result[U, F]] {
    match c {
      .ok(x) { .go(x) }
      .err(e) { .stop(.err(Convert.convert(take e))) }
    }
  }
}
```

Without a `Convert` from the step's failure to the function's, there is no such implementation, and the program is refused the same way as above: "there is no implementation of `Try` for `Result[str, A]` and `Result[str, B]`".

Only `try` converts. A function's own result is written out, as `.ok(p)` is.

## A fallback value

`a ?? b` gives the value inside `a` when `a` succeeded, or evaluates `b` lazily when `a` stopped.

```
x = .some(3) ?? 9
y = .none ?? 9
z = .ok(3) ?? 9
w = .err("bad") ?? 9
```

Here `x` and `z` are `3`, and `y` and `w` are `9`.

`a ?? b` means the same `match` over `Try.split(a)` as `try`, keeping `.go(v)` and evaluating `b` only on `.stop(_)`:

```
match Try.split(a) {
  .go(v) { v }
  .stop(_) { b }
}
```

So `??` works on `Option`, `Result`, `Flow`, and any type of a program's own that implements `Try`, and on `a ?? side_effect()`, `side_effect()` runs if and only if `a` stops.

`??` groups to the right at lowest binary [precedence](../grammar.md#precedence) (below `|>`), so `first ?? second ?? default` means `first ?? (second ?? default)`, `a |> b() |> c() ?? []` means `(a |> b() |> c()) ?? []`, `cached() ?? fresh() |> parse()` means `cached() ?? (fresh() |> parse())`, and a comparison on its result is parenthesized, as `(x ?? 0) == 0`.

A right side that leaves the function or loop works naturally:

```
fn unwrap_or_zero(opt: Option[u64]) -> u64 {
  x = opt ?? return 0
  x
}
```

Inside a `loop`, `x = opt ?? break` leaves the loop when `opt` is `.none`.

Using `??` on a left-hand type that does not implement `Try` is refused:

```
fn bad(x: u64) -> u64 {
  x ?? 9
}
```

This is refused: "there is no implementation of `Try` for `u64`". A non-diverging right side whose type does not match the `.go` type of the left side (such as `opt ?? "wrong"` when `opt` is `Option[u64]`) is refused as a type mismatch.

## The forms

| Written | Means |
| --- | --- |
| `x = try e` | The value inside `e`, or return the failure |
| `try e` | The same, for a step with no value to keep |
| `.ok((try a, try b))` | `try` inside an expression, left to right |
| `x \|> try f(a)` | `try f(x, a)`, unwrapping a piped call |
| `try x \|> f() \|> g()` | `try (x \|> f() \|> g())`, unwrapping the result of a pipeline |
| `x = try e` | `match Try.split(e)`, going on with `.go(v)` and doing `return r` for `.stop(r)` |
| `a ?? b` | `match Try.split(a) { .go(v) { v } .stop(_) { b } }`, right-associative below `|>`, lazy in `b` |
| `impl Try[C, R, T]` | How a type joins, with its own `split` |
| `Result[T, E]` into `Result[U, F]` | Allowed when `Convert[E, F]` exists |

Next: [`return`](return.md)
