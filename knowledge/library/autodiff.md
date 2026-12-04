---
type: specification
title: Autodiff
description: std.autodiff, with grad and value_and_grad for scalar reverse-mode automatic differentiation over Code[T].
status: partial
built:
  - "`grad` and `value_and_grad` in `std/autodiff.smith`, implemented in pure Smith over `Code[T]` for `f32` and `f64`, structs and tuples of floats, `+`, `-`, `*`, `/`, unary `-`, local bindings, `if`/`match` branches, helper function calls, inline trailing lambdas, and extra non-differentiated parameters after the first"
  - "not array/`for` differentiation or custom `Differentiable` backward rules yet"
---

# Autodiff

The module `std.autodiff` holds `grad` and `value_and_grad`, [functions over code](../language/code.md) that perform reverse-mode [differentiation](../language/differentiation.md) when the program is built.

## `grad`

`grad(f)` returns a function with the same parameters as `f` that computes the gradient of `f` with respect to its first parameter. Extra parameters after the first are passed through untouched.

```
use std.autodiff (grad)

fn square(x: f32) -> f32 { x * x }

fn main() {
  square_grad = grad(square)
  // square_grad(3.0) is 6.0
}
```

`f` may be a named function or an inline trailing lambda (`grad { x: f32 -> x * x + 2.0 * x }`). When the first parameter is a struct or tuple of floats (including nested structs and tuples), the gradient has the same type as that parameter.

```
use std.autodiff (grad)

struct Point {
  x: f32
  y: f32
}

fn norm_squared(p: Point) -> f32 { p.x * p.x + p.y * p.y }

// grad(norm_squared)(Point(x: 3.0, y: 4.0)) is Point(x: 6.0, y: 8.0)
```

## `value_and_grad`

`value_and_grad(x) { p -> ... }` evaluates the function and its gradient with respect to `p` at `x` in one reverse-mode pass, returning `(value, grad)`. The type of `p` is inferred from `x`.

```
use std.autodiff (value_and_grad)

fn step(w: Point) -> (f32, Point) {
  value_and_grad(w) { p -> p.x * p.x + p.y * p.y }
}
```

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `grad` | `fn grad[F, G](f: Code[F]) -> Code[G]` | The gradient function of `f` with respect to its first parameter |
| `value_and_grad` | `fn value_and_grad[X, R](x: Code[X], f: Code[fn(X) -> R]) -> Code[(R, X)]` | The pair `(value, grad)` of `f` at `x` |
