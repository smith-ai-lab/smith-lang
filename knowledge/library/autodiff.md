---
type: specification
title: Autodiff
description: std.autodiff, with grad, value_and_grad, and Differentiable for reverse-mode automatic differentiation over Code[T].
status: partial
built:
  - "`grad`, `value_and_grad`, and `Differentiable` in `std/autodiff.smith`, implemented in pure Smith over `Code[T]` for `f32` and `f64`, structs, tuples, and fixed-size arrays of floats, `+`, `-`, `*`, `/`, `^`, unary `-`, local bindings, `if`/`match` branches, `for` array comprehensions, `sum`/`mean` reductions, helper function calls, `Call` trait invocations, custom `Differentiable` backward rules (including `std.float` primitives `sin`, `cos`, `exp`, `ln`, `sqrt`), inline trailing lambdas, and extra non-differentiated parameters after the first"
---

# Autodiff

The module `std.autodiff` holds `grad`, `value_and_grad`, and [`Differentiable`](../language/differentiable.md), [functions over code](../language/code.md) that perform reverse-mode [differentiation](../language/differentiation.md) when the program is built.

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

`f` may be a named function or an inline trailing lambda (`grad { x: f32 -> x * x + 2.0 * x }`). When the first parameter is a struct, tuple, or fixed-size array of floats (including nested structs, tuples, and arrays), the gradient has the same type as that parameter.

```
use std.autodiff (grad)

fn sum_squares(v: [3]f32) -> f32 { sum(for k { v[k] ^ 2 }) }

// grad(sum_squares)([1.0, 2.0, 3.0]) is [2.0, 4.0, 6.0]
```

Fixed-size N-D float arrays, `for` comprehensions, and `sum`/`mean` reductions are differentiated symbolically without unrolling per element, so compile-time work is O(1) in tensor dimensions and full multi-layer blocks (such as `RMSNorm`, causal RoPE `Attention`, `SwiGLU`, and `Titans`) differentiate in a single `grad` or `value_and_grad` call.

## `value_and_grad`

`value_and_grad(x) { p -> ... }` evaluates the function and its gradient with respect to `p` at `x` in one reverse-mode pass, returning `(value, grad)`. The type of `p` is inferred from `x`. When `x` implements [`Call`](../language/operators.md#calling-a-value), `grad` and `value_and_grad` differentiate through `p(arg)` invocations as well as `for`, `sum`, and `mean`.

```
use std.autodiff (value_and_grad)

fn step(model: Linear, xs: [4]f64, ys: [4]f64) -> (f64, Linear) {
  value_and_grad(model) { m -> mean(for n { mse(m(xs[n]), ys[n]) }) }
}
```

## `Differentiable`

Implementing `Differentiable[f]` supplies a custom `backward` pass that `grad` and `value_and_grad` discover automatically whenever they encounter a call to `f`, without changing `std.autodiff`. Built-in rules are provided for `std.float`'s `sin`, `cos`, `exp`, `ln`, and `sqrt`.

```
use std.autodiff (Differentiable, grad)

fn weighted(a: f64, b: f64) -> f64 { a * b }

impl Differentiable[weighted] {
  fn backward(args: Args, d: f64) -> Args {
    Args(a: d * args.b, b: d * args.a)
  }
}
```

## What it holds

| Name | Signature | Gives |
| --- | --- | --- |
| `grad` | `fn grad[F, G](f: Code[F]) -> Code[G]` | The gradient function of `f` with respect to its first parameter |
| `value_and_grad` | `fn value_and_grad[X, R](x: Code[X], f: Code[fn(X) -> R]) -> Code[(R, X)]` | The pair `(value, grad)` of `f` at `x` |
| `Differentiable` | `trait Differentiable[F, out Args, out R] requires Function[F, Args, R]` | Custom reverse-mode `backward(args: Args, d: R) -> Args` rule for `F` |
| `stop_grad` | `fn stop_grad[T](x: take T) -> T` | Returns `x` unchanged in the forward pass with zero derivative under `grad` / `value_and_grad` |
