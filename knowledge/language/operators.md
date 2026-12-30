---
type: specification
title: Operators
description: An arithmetic operator as a call of a trait function, operands of different types, derive, and the pipe operator |> for chaining calls.
status: partial
built:
  - "`a + b`, `a - b`, `a * b`, and `a / b` as calls of `Add.add`, `Sub.sub`, `Mul.mul`, and `Div.div` where the two sides are not both whole numbers or both floats: an `impl` of the trait for the two types, whose `valid` is `true` or a comparison of the whole numbers it is given, makes the operator work on a type of a program's own, with the third type of the trait as its result, and no `impl` is one error that names the trait and both types"
  - "a type parameter that `Add`, `Sub`, or `Mul` bounds has the operator, `valid` is proven by a `requires` of the same call or at the call by the `impl` of the type, and for `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, and `u64` it is that the answer fits, which the `impl` of the prelude says with a function the compiler builds, so the operator is one instruction in a copy for a whole number type; a product of two sides that are not numbers known is not proven"
  - "`Div` and `Rem`, declared by the prelude as `Add` is, with an `impl` for each of `i8` to `i64` and `u8` to `u64` whose `valid` is that `a / b` or `a % b` of the type compiles: the divisor is not zero and, for a signed type, the least number is not divided by -1, which `%` asks only of `i64`; `Div.div(a, b)` and `Rem.rem(a, b)` are called by name, and `a / b` and `a % b` where a side is a type parameter bound by `Div` or `Rem` are calls of them, proven and made one instruction in a copy for a whole number type as `+` is, with a signed `%` of fewer than 64 bits taken to twice the size first"
  - "a whole number's `+`, `-`, `*`, `/`, and `%`, where both sides are whole numbers, as [Integer arithmetic](arithmetic.md) says, which is not a call; `%` of a type of a program's own, `-a`, floats for trait operators, and `derive` are not built"
  - "`a ^ b` for floats (`f32`/`f64`) with a float exponent or a non-negative integer exponent (`<= u64::MAX`), grouping to the right at higher precedence than unary `-` (`-x ^ 2` and `-2.0 ^ 2` mean `-(x ^ 2)` and `-(2.0 ^ 2)`)"
  - "`x |> f(a, b)` as `f(x, a, b)` (and `x |> f()` as `f(x)`), `x |> try f(a, b)` as `try f(x, a, b)`, and `try x |> f() |> g()` as `try (x |> f() |> g())`, grouping to the left below `or` and above `??` and continuing across line breaks before or after `|>`, refusing a non-call right side and refusing any callee whose first parameter is `mut` or `take`"
  - "`x |> f { u -> ... }` as `f(x) { u -> ... }` and `x |> f(a) { u -> ... }` as `f(x, a) { u -> ... }` (and with `try` before `f`), continuing across line breaks and refusing any callee whose first parameter is `mut` or `take`"
  - "`Call`, declared by the prelude as `trait Call[F, A, out R] { fn call(f: F, arg: A) -> R }`: invoking a non-function value `f(x)` (including a field `b.layer(x)` or multi-argument tuple `f(x, y)` / `f((x, y))`) desugars statically to `Call.call(f, x)` with zero runtime overhead, steps into `Call.call` in `Code[T]` functions such as `std.autodiff.value_and_grad`, and refuses a non-`Call` type naming the type"
  - "`a ?? b`: right-associative fallback operator over `Try` at lowest binary precedence (below `|>`), evaluating `b` lazily only when `Try.split(a)` stops"
---

# Operators

An operator is a call of a trait function. `a + b` means `Add.add(a, b)`, so a type has `+` when it has an `impl` of `Add`. The arithmetic operators are `+`, `-`, `*`, `/`, `%` for what is left over from dividing, and `^` for a power.

## The trait behind each operator

Each arithmetic operator has one trait, and the trait has one function.

| Written | Means | Trait |
| --- | --- | --- |
| `a + b` | `Add.add(a, b)` | `Add` |
| `a - b` | `Sub.sub(a, b)` | `Sub` |
| `a * b` | `Mul.mul(a, b)` | `Mul` |
| `a / b` | `Div.div(a, b)` | `Div` |
| `a % b` | `Rem.rem(a, b)` | `Rem` |
| `a ^ b` | `Pow.pow(a, b)` | `Pow` |
| `-a` | `Neg.neg(a)` | `Neg` |

The six that take two operands have one shape: the types of the two operands, and the type of the result, which they fix. Each has two functions: `valid`, which says for which operands the operator has an answer, and the function that gives it, which requires `valid`.

```
trait Add[A, B = A, out C = A] {
  fn valid(a: A, b: B) -> bool
  fn add(a: A, b: B) -> C
    requires valid(a, b)
}
```

`Sub`, `Mul`, `Div`, `Rem`, and `Pow` are the same with their own function. `Neg` takes one operand:

```
trait Neg[A, out C = A] {
  fn valid(a: A) -> bool
  fn neg(a: A) -> C
    requires valid(a)
}
```

`-a` has a trait of its own and is not zero less `a`, as a type may be turned around without having a zero.

## An operator on a type of your own

`Rect` has `+` once `Add` is implemented for it. `Add[Rect]` means `Add[Rect, Rect, Rect]`, as [`out` parameters](out-parameters.md) says.

```
struct Rect {
  w: Int
  h: Int
}

impl Add[Rect] {
  fn valid(a: Rect, b: Rect) -> bool { Add.valid(a.w, b.w) and Add.valid(a.h, b.h) }
  fn add(a: Rect, b: Rect) -> Rect { Rect(w: a.w + b.w, h: a.h + b.h) }
}
```

Two `Rect`s are added when both of their sides are, so `valid` says that, and with it known the two `+` inside `add` are proven.

Now `unit + unit` is a `Rect`, and it means `Add.add(unit, unit)`. The operator is the form that is written, and the call of `Add.add` is accepted because `add` is an ordinary trait function.

```
fn twice[T: Add](x: T) -> T
  requires Add.valid(x, x)
{
  x + x
}

big: Rect = twice(unit)
```

A type with no `impl` of `Add` has no `+`. `x + x` in `twice` is allowed only because `T` is bound by `Add`, as [Bounds and `requires`](bounds.md) says.

## When an operator has an answer

An operator compiles only where its `valid` is proven, as `x[i]` compiles only where the `valid` of [`Index`](indexing.md#indexing-is-a-trait) is. `valid` is used to prove, and is never run for an operator.

- For a whole number type, `valid` of `Add`, `Sub`, and `Mul` is that the answer fits the type, which is the rule of [Integer arithmetic](arithmetic.md): nothing overflows silently, and nothing is checked at run time. `valid` of `Div` and `Rem` is that the second operand is not zero, and that the answer fits.
- For a float, `valid` is `true`, as a float has an answer for every pair.
- For a type of a program's own, it is what its `impl` says, as `Rect` above.

Inside a function with a type parameter nothing is known of `T`, so nothing proves that `x + x` has an answer. The function says so in a `requires`, as `twice` does, and each caller proves it for the type it calls with. `twice(200)` with a `u8` is refused where it is called, as `200 + 200` written there would be. Without the `requires`, `twice` itself is refused at its `+`.

## Operands of different types

The operands of an arithmetic operator may differ in type, as `Add` has a `B` that is not always `A`. So a number times an array, or a number times a struct of weights, is one more `impl` of `Mul`.

```
struct Weights {
  a: f32
  b: f32
}

impl Mul[f32, Weights, Weights] {
  fn valid(k: f32, w: Weights) -> bool { true }
  fn mul(k: f32, w: Weights) -> Weights { Weights(a: k * w.a, b: k * w.b) }
}
```

`2.0 * w` is a `Weights`. The type of the result is the `out` parameter, so it is fixed by the types of the operands.

## derive

`derive Add for Circle` writes the `impl` that adds each field to the same field of the other.

```
struct Circle {
  r: Int
}

derive Add for Circle
```

This is the `impl` written out field by field, and it is the short way to write it.

## The pipe operator

`|>` passes the value on its left as the first positional argument of the call on its right: `x |> f(a, b)` means `f(x, a, b)`, and `x |> f()` means `f(x)`. It groups to the left below `or` and above `??`, so `a + b |> f(1) |> g(2)` means `g(f(a + b, 1), 2)`, and builds to the same code.

```
use std.console (Console, print)

fn bump(x: 0..100, by: 0..100) -> 0..200 {
  x + by
}

fn double(x: 0..200) -> 0..400 {
  x * 2
}

fn main() <Console, Alloc> {
  res = 1 + 2
    |> bump(4)
    |> double()
  print("{res}")
}
```

`|>` may start a new line, as above, or end one. The right side may be any call — a plain function, a module-qualified function `m.f(a)`, a trait function `Trait.f(a)`, a call with named arguments `f(by: 4)`, or a call with a trailing [lambda](lambdas.md), with or without parentheses — and may be preceded by `try` to unwrap the result of that stage: `x |> try f(a, b)` means `try f(x, a, b)`, `x |> try f()` means `try f(x)`, and `x |> try f { u -> ... }` means `try f(x) { u -> ... }`. A leading `try` directly before a pipeline wraps the entire pipeline (`try x |> f() |> g()` means `try (x |> f() |> g())`). A right side that is not a call, such as `x |> 5`, `x |> double`, or `x |> try 5`, is refused: "`|>` pipes into a function call, not this expression".

```
xs
  |> filter { x -> x > 0 }
  |> map_list { x -> x * 2 }
```

Here `xs |> filter { x -> x > 0 }` means `filter(xs) { x -> x > 0 }`, and `xs |> order_by(.asc) { u -> u.name }` means `order_by(xs, .asc) { u -> u.name }`.

`|>` never hides `mut` or `take`. Piping into a function whose first parameter is marked [`mut`](mut-parameters.md) or [`take`](take.md), such as `xs |> push(3)`, `xs |> try push(3)`, `xs |> freeze()`, or `xs |> update_in_place { x -> x + 1 }`, is refused: "`|>` cannot pass `xs` to `push`, because `list` is `mut` and `mut` must be written explicitly", with the call to write instead (`push(mut xs, 3)` or `freeze(take xs)`).

## Calling a value

Calling a non-function value is a trait function, as an operator or an index is. `f(x)` means `Call.call(f, x)` from the `Call` trait, so any struct or other type may be invoked directly with parentheses, with zero runtime overhead.

```
trait Call[F, A, out R] {
  fn call(f: F, arg: A) -> R
}
```

A struct that implements `Call` can be called as a local binding (`layer(x)`), as a struct field (`net.layer(x)`), or as the result of an expression. Multiple arguments are passed as a tuple, so an `impl Call[Adder, (i64, i64), i64]` can be invoked as `adder((a, b))` or `adder(a, b)`, and a zero-argument call `counter()` passes `()`.

```
struct Linear {
  w: f64
  b: f64
}

impl Call[Linear, f64, f64] {
  fn call(f: Linear, arg: f64) -> f64 {
    f.w * arg + f.b
  }
}
```

Now `layer(3.0)` means `Call.call(layer, 3.0)`, with the same type, effect, and ownership checking. In a [function over code](code.md) such as `std.autodiff.value_and_grad`, `m(x)` lowers through `Call.call` and steps into the implementation automatically. Calling a non-function value whose type does not implement `Call` is refused with an error naming the type.

## The fallback operator

`a ?? b` unwraps any `Try` value on its left (`Option`, `Result`, `Flow`, or a custom `Try` type) and evaluates `b` lazily only when `Try.split(a)` stops, as [`try`](try.md#a-fallback-value) specifies. It groups to the right at lowest binary [precedence](../grammar.md#precedence) (below `|>`), so `first ?? second ?? default` means `first ?? (second ?? default)`, `a |> b() |> c() ?? []` means `(a |> b() |> c()) ?? []`, `cached() ?? fresh() |> parse()` means `cached() ?? (fresh() |> parse())`, and `(x ?? 0) == 0` parenthesizes the fallback when comparing its result.

## The forms

| Written | Is |
| --- | --- |
| `a + b` | `Add.add(a, b)`, which compiles where `Add.valid(a, b)` is proven |
| `a - b`, `a * b`, `a / b`, `a % b`, `a ^ b` | `Sub.sub`, `Mul.mul`, `Div.div`, `Rem.rem`, `Pow.pow`, each shaped as `Add` is |
| `-a` | `Neg.neg(a)` |
| `impl Add[Rect] { ... }` | `+` for two `Rect`s |
| `impl Mul[f32, Weights, Weights] { ... }` | `*` for a number and a `Weights` |
| `derive Add for Circle` | An `Add` that works field by field |
| `x |> f(a, b)` | `f(x, a, b)`, where `f`'s first parameter is neither `mut` nor `take` |
| `x |> try f(a, b)` | `try f(x, a, b)`, unwrapping the result of the piped call |
| `x |> f { u -> e }` | `f(x) { u -> e }`, a piped call with a trailing lambda |
| `a ?? b` | `match Try.split(a) { .go(v) { v } .stop(_) { b } }`, right-associative below `|>` |
| `f(x)` on a value | `Call.call(f, x)`, for a type that implements `Call` |

Next: [Comparisons](comparisons.md)
