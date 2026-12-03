//! Properties and cases for Kotlin-style `{ x -> ... }` brace lambdas and
//! trailing-lambda `|>` pipes.

use smith::scalar::{self, Outcome};
use smith::{check, compile, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::any;

pub const ONCE: &[Test] = &[
    (
        "every_pure_brace_lambda_compiles_to_the_same_bytes_as_fn_lambda",
        every_pure_brace_lambda_compiles_to_the_same_bytes_as_fn_lambda,
    ),
    (
        "brace_lambdas_with_discard_mut_take_tuple_and_multiline_bodies",
        brace_lambdas_with_discard_mut_take_tuple_and_multiline_bodies,
    ),
    (
        "brace_lambda_diagnostics_hide_pattern_name_and_refuse_mismatched_take",
        brace_lambda_diagnostics_hide_pattern_name_and_refuse_mismatched_take,
    ),
    (
        "lifted_lambda_with_take_parameter_owns_its_argument",
        lifted_lambda_with_take_parameter_owns_its_argument,
    ),
    (
        "zero_arg_blocks_with_arrows_inside_are_not_mistaken_for_brace_lambdas",
        zero_arg_blocks_with_arrows_inside_are_not_mistaken_for_brace_lambdas,
    ),
    (
        "trailing_brace_lambdas_in_pipes_compile_to_the_same_bytes_as_nested_calls",
        trailing_brace_lambdas_in_pipes_compile_to_the_same_bytes_as_nested_calls,
    ),
    (
        "pipe_with_trailing_lambda_still_refuses_mut_and_take_first_parameter",
        pipe_with_trailing_lambda_still_refuses_mut_and_take_first_parameter,
    ),
];

#[derive(Debug)]
struct Pair {
    brace: String,
    fn_form: String,
}

/// Generates a pair of pure programs exercising all six lambda shapes
/// (single-arg, typed single-arg, multi-arg, typed multi-arg, multi-line
/// no-parens with capture, and `_` discard) in `{ params -> body }` vs
/// `fn(params) { body }` form.
fn lambda_pair(g: &mut Gen) -> Pair {
    let a = g.below(10) as i64;
    let b = g.below(10) as i64;
    let k = 1 + g.below(4) as i64;

    let brace_body = format!(
        "\
  r1 = apply({a}) {{ x -> x + {k} }}
  r2 = apply({a}) {{ x: 0..20 -> x + {k} }}
  r3 = combine(r1, r2) {{ x, y -> x + y }}
  r4 = combine({a}, {b}) {{ x: 0..30, y: 0..30 -> x * {k} + y }}
  r5 = at_five {{ v ->
    t = v * {k}
    t + base
  }}
  r6 = apply({a}) {{ _ -> {k} }}
  r3 + r4 + r5 + r6"
    );

    let fn_body = format!(
        "\
  r1 = apply({a}) fn(x) {{ x + {k} }}
  r2 = apply({a}) fn(x: 0..20) {{ x + {k} }}
  r3 = combine(r1, r2) fn(x, y) {{ x + y }}
  r4 = combine({a}, {b}) fn(x: 0..30, y: 0..30) {{ x * {k} + y }}
  r5 = at_five fn(v) {{
    t = v * {k}
    t + base
  }}
  r6 = apply({a}) fn(_) {{ {k} }}
  r3 + r4 + r5 + r6"
    );

    let wrap = |body: String| {
        format!(
            "\
fn apply(x: 0..20, f: fn(0..20) -> 0..30) -> 0..30 {{
  f(x)
}}

fn combine(a: 0..30, b: 0..30, f: fn(0..30, 0..30) -> 0..200) -> 0..200 {{
  f(a, b)
}}

fn at_five(f: fn(0..10) -> 0..100) -> 0..100 {{
  f(5)
}}

fn compute(base: 0..10) -> 0..600 {{
{body}
}}

fn main() {{
  _ = compute({b})
}}
"
        )
    };

    Pair {
        brace: wrap(brace_body),
        fn_form: wrap(fn_body),
    }
}

/// For every generated pure brace lambda, the compiled executable bytes are
/// identical to the `fn(...) { ... }` form.
fn every_pure_brace_lambda_compiles_to_the_same_bytes_as_fn_lambda() {
    let target = any();
    generate::check(1412, 10, lambda_pair, |p| {
        let brace_bytes = compile(p.brace.as_bytes(), target)
            .unwrap_or_else(|e| panic!("brace lambda failed: {e:?}\n{}", p.brace));
        let fn_bytes = compile(p.fn_form.as_bytes(), target)
            .unwrap_or_else(|e| panic!("fn lambda failed: {e:?}\n{}", p.fn_form));
        assert_eq!(
            brace_bytes, fn_bytes,
            "brace lambda and fn lambda must compile to the exact same bytes:\n--- brace ---\n{}\n--- fn ---\n{}",
            p.brace, p.fn_form
        );
    });
}

fn eval_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}\n{source}"));
    let Outcome { stdout, status } = scalar::run(&program);
    assert_eq!(status, 0, "expected status 0, got {status}\n{source}");
    String::from_utf8(stdout).expect("utf-8")
}

/// Brace lambdas support `_`, `mut` parameters, `take` parameters, tuple
/// destructuring, function-typed parameters, and multi-line statement bodies
/// (including trailing after `mut` arguments and effectful calls).
fn brace_lambdas_with_discard_mut_take_tuple_and_multiline_bodies() {
    let src = r#"
use std.console (Console, print)
use std.int (saturating_add, wrapping_add)

struct Count {
  n: u8
}

struct Boxed {
  xs: List[Byte]
}

fn apply_mut(c: mut Count, f: fn(mut Count)) {
  f(mut c)
}

fn consume_box(b: take Boxed, f: fn(take Boxed) -> Nat) -> Nat {
  f(take b)
}

fn with_pair(a: i32, b: i32, f: fn((i32, i32)) -> i32) -> i32 {
  f((a, b))
}

fn ignore_two(a: i32, b: i32, f: fn(i32, i32) -> i32) -> i32 {
  f(a, b)
}

fn update_count(c: mut Count, delta: u8, f: fn(u8) -> u8) {
  c.n = f(saturating_add(c.n, delta))
}

fn main() <Console, Alloc> {
  mut c = Count(n: 5)
  apply_mut(mut c) { x: mut Count ->
    x.n = 0
  }
  update_count(mut c, 3) { v -> saturating_add(v, 4) }

  b = Boxed(xs: [1, 2, 3])
  sz = consume_box(take b) { bx: take Boxed -> bx.xs.size }

  sum = with_pair(10, 20) { (x, y) -> wrapping_add(x, y) }
  disc = ignore_two(1, 2) { _, _ -> 99 }

  print("{c.n} {sz} {sum} {disc}")
}
"#;
    assert_eq!(eval_stdout(src), "7 3 30 99\n");
}

/// Diagnostics on `_` lambda parameters never leak the synthetic `pattern@`
/// name, and marking a lambda parameter `take` where the expected function
/// type lends it is refused.
fn brace_lambda_diagnostics_hide_pattern_name_and_refuse_mismatched_take() {
    let unexpected_mut = r#"
struct Count {
  n: u8
}

fn read(c: Count, f: fn(Count) -> u8) -> u8 {
  f(c)
}

fn main() {
  c = Count(n: 1)
  _ = read(c) { _: mut Count -> 0 }
}
"#;
    let errs = check(unexpected_mut.as_bytes()).expect_err("unexpected mut on _ must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("`_`") && e.message.contains("mut")),
        "expected `_` mut error, got: {errs:?}"
    );
    assert!(
        errs.iter().all(|e| !e.message.contains("pattern@")
            && e.fix.as_deref().is_none_or(|f| !f.contains("pattern@"))),
        "diagnostic leaked synthetic pattern@ name: {errs:?}"
    );

    let missing_mut = r#"
struct Count {
  n: u8
}

fn update(c: mut Count, f: fn(mut Count)) {
  f(mut c)
}

fn main() {
  mut c = Count(n: 1)
  update(mut c) { _ -> () }
}
"#;
    let errs = check(missing_mut.as_bytes()).expect_err("missing mut on _ must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("`_`") && e.message.contains("mut")),
        "expected `_` missing mut error, got: {errs:?}"
    );
    assert!(
        errs.iter().all(|e| !e.message.contains("pattern@")
            && e.fix.as_deref().is_none_or(|f| !f.contains("pattern@"))),
        "diagnostic leaked synthetic pattern@ name: {errs:?}"
    );

    let mismatched_take = r#"
struct Boxed {
  xs: List[Byte]
}

fn borrow_box(b: Boxed, f: fn(Boxed) -> Nat) -> Nat {
  f(b)
}

fn main() <Alloc> {
  b = Boxed(xs: [1, 2])
  _ = borrow_box(b) { bx: take Boxed -> bx.xs.size }
}
"#;
    let errs = check(mismatched_take.as_bytes()).expect_err("mismatched take must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("`bx`") && e.message.contains("take")),
        "expected mismatched take error, got: {errs:?}"
    );
}

/// A lifted lambda (bound to a name) whose parameter is marked `take` owns
/// that parameter and can give it away to a `take` callee.
fn lifted_lambda_with_take_parameter_owns_its_argument() {
    let src = r#"
use std.console (Console, print)

struct Boxed {
  xs: List[Byte]
}

fn measure_and_drop(b: take Boxed) -> Nat {
  b.xs.size
}

fn apply(f: fn(take Boxed) -> Nat, b: take Boxed) -> Nat {
  f(take b)
}

fn main() <Console, Alloc> {
  consume = fn(bx: take Boxed) -> Nat { measure_and_drop(take bx) }
  b = Boxed(xs: [1, 2, 3, 4])
  n = apply(consume, take b)
  print("{n}")
}
"#;
    assert_eq!(eval_stdout(src), "4\n");
}

/// Zero-argument `{ ... }` lambdas continue to work unchanged, even when
/// their bodies contain `->` inside a nested `fn(...) -> ...`, an annotated
/// local binding `y: i32 = ...`, or a nested brace lambda.
fn zero_arg_blocks_with_arrows_inside_are_not_mistaken_for_brace_lambdas() {
    let src = r#"
use std.console (Console, print)
use std.int (wrapping_add)

fn run[T](body: fn() -> T) -> T {
  body()
}

fn apply(x: i32, f: fn(i32) -> i32) -> i32 {
  f(x)
}

fn main() <Console, Alloc> {
  x = 10
  a = run { x }
  b = run {
    y: i32 = 20
    wrapping_add(y, 1)
  }
  c = run {
    apply(7) { v -> wrapping_add(v, 2) }
  }
  d = run {
    apply(4) fn(v: i32) -> i32 { wrapping_add(v, 3) }
  }
  print("{a} {b} {c} {d}")
}
"#;
    assert_eq!(eval_stdout(src), "10 21 9 7\n");

    // A standalone zero-arg block is still refused as an expression.
    let bad = "fn main() {\n  _ = { 1 }\n}\n";
    assert!(check(bad.as_bytes()).is_err());
}

/// Trailing brace lambdas work on `|>` pipes without empty `()` and after
/// `(...)`, across single-line and multi-line chains, and compile to the
/// exact same bytes as the nested-call form.
fn trailing_brace_lambdas_in_pipes_compile_to_the_same_bytes_as_nested_calls() {
    let header = r#"
use std.int (wrapping_add, wrapping_mul)

enum Dir {
  asc
  desc
}

fn transform(x: i64, f: fn(i64) -> i64) -> i64 {
  f(x)
}

fn combine_with(x: i64, dir: Dir, f: fn(i64) -> i64) -> i64 {
  match dir {
    .asc { wrapping_add(x, f(x)) }
    .desc { wrapping_add(f(x), 1) }
  }
}

fn compute(n: i64) -> i64 {
"#;
    let footer = "\n}\n\nfn main() {\n  _ = compute(7)\n}\n";

    let piped = format!(
        "{header}  n\n    |> transform {{ x -> wrapping_add(x, 3) }}\n    |> combine_with(.asc) {{ u -> wrapping_mul(u, 2) }}\n    |> transform {{ x -> wrapping_add(x, 1) }}{footer}"
    );
    let nested = format!(
        "{header}  transform(combine_with(transform(n, fn(x) {{ wrapping_add(x, 3) }}), .asc, fn(u) {{ wrapping_mul(u, 2) }}), fn(x) {{ wrapping_add(x, 1) }}){footer}"
    );

    let target = any();
    let piped_bytes =
        compile(piped.as_bytes(), target).unwrap_or_else(|e| panic!("piped failed: {e:?}"));
    let nested_bytes =
        compile(nested.as_bytes(), target).unwrap_or_else(|e| panic!("nested failed: {e:?}"));
    assert_eq!(piped_bytes, nested_bytes);
}

/// Piping into a call with a trailing lambda still refuses a callee whose
/// first parameter is `mut` or `take`.
fn pipe_with_trailing_lambda_still_refuses_mut_and_take_first_parameter() {
    let mut_src = r#"
struct Count {
  n: u8
}

fn update(c: mut Count, f: fn(u8) -> u8) {
  c.n = f(c.n)
}

fn main() {
  mut c = Count(n: 1)
  c |> update { x -> x }
}
"#;
    let errs = check(mut_src.as_bytes()).expect_err("piping into mut first param must fail");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("mut") && e.message.contains("update")),
        "expected mut pipe error, got: {errs:?}"
    );

    let take_src = r#"
struct Boxed {
  xs: List[Byte]
}

fn consume(b: take Boxed, f: fn(Nat) -> Nat) -> Nat {
  f(b.xs.size)
}

fn main() <Alloc> {
  b = Boxed(xs: [1, 2])
  _ = b |> consume { n -> n }
}
"#;
    let errs = check(take_src.as_bytes()).expect_err("piping into take first param must fail");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("take") && e.message.contains("consume")),
        "expected take pipe error, got: {errs:?}"
    );
}
