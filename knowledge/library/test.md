---
type: specification
title: Test
description: std.test, with expect, expect_ok, expect_err, and expect_close, and Failed and Sides, which say where a check failed and what each side of a comparison was.
status: built
---

# Test

`std.test` holds `expect`, `expect_ok`, `expect_err`, and `expect_close`, the checks of a [test](../language/tests.md), and what a check that fails gives.

```
use std.test (Failed, expect)

fn test_one_and_one() -> Result[(), Failed] {
  expect { 1 + 1 == 2 }
}
```

`expect` gives `.ok(())` when its check is `true`, and otherwise a `Failed`. It is given its check in braces after it, as one expression, because it reads the code of the check, as [Functions over code](../language/code.md) says. `expect(holds)` with a check held in a name is refused at the call. When unwrapped with [`try`](../language/try.md) (or matched on `.ok`), any comparison or logical predicate in `expect` that [`arith`](../language/arith.md#what-it-starts-from) decides holds as a fact for the rest of the block, so later indexing or arithmetic needs no duplicate `if` guard.

## Unwrapping results and comparing floats

`expect_ok`, `expect_err`, and `expect_close` are ordinary functions that return a `Result` with `Failed` as its error, so they chain with [`try`](../language/try.md) alongside `expect`.

```
use std.test (Failed, expect_close, expect_err, expect_ok)

fn test_helpers() -> Result[(), Failed] {
  got = try expect_ok(parse_args(["--name", "Ada"]))
  _err = try expect_err(parse_args([]))
  expect_close(got.score, 1.0, tol: 0.0001)
}
```

| Function | Signature | Behaviour |
| --- | --- | --- |
| `expect_ok` | `fn expect_ok[T, E](result: take Result[T, E]) -> Result[T, Failed]` (`Fmt[E]`, `Discard[E]`) | Returns `.ok(v)` on `.ok(v)`, and `.err(Failed)` containing the formatted error on `.err(e)`. |
| `expect_err` | `fn expect_err[T, E](result: take Result[T, E]) -> Result[E, Failed]` (`Discard[T]`) | Returns `.ok(e)` on `.err(e)`, and `.err(Failed)` on `.ok(_)`. |
| `expect_close` | `fn expect_close[T](actual: T, expected: T, tol: T) -> Result[(), Failed]` (`f32` or `f64`) | Returns `.ok(())` when `actual` and `expected` are equal (including matching infinities) or within `tol`, and fails on `nan`, negative `tol`, or differing values with `actual` and `expected` in `Failed.sides`. |

## `Failed` and `Sides`

```
pub struct Failed {
  pub path: str
  pub line: Nat
  pub column: Nat
  pub check: str
  pub sides: Option[Sides]
}

pub struct Sides {
  pub left: str
  pub right: str
}
```

A `Failed` holds the file of the `expect`, its line and column, and the check as it is written. When the check is a comparison, with `==`, `!=`, `<`, `<=`, `>`, or `>=`, or a failed `expect_close`, `sides` holds what each side was, as `repr` writes it, and each side is worked out once. Any other check, `not (a == b)` among them, has no sides. A test that lists no `Alloc` can fail: the failure asks for its memory under a handler of its own.
