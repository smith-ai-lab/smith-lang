//! Monomorphization of functions that store a `fn(...) -> ...` parameter in a
//! returned struct or return it directly, including generic structs like
//! `Filter[I, T]`, distinct capturing lambdas (`Copy` and owned), nested
//! combinators, ownership soundness (refusing lent captures, borrowed slices,
//! `mut` captures, use-after-move, and runtime choices), and evaluator vs
//! native target parity.

use smith::target::Target;
use smith::{check, compile, lower, scalar};

use crate::Test;
use crate::targets::{fingerprinting, record, run, runnable};

pub const ONCE: &[Test] = &[
    (
        "fn_param_stored_in_generic_struct_monomorphizes_distinct_lambdas_with_captures",
        fn_param_stored_in_generic_struct_monomorphizes_distinct_lambdas_with_captures,
    ),
    (
        "fn_param_returned_directly_and_nested_combinators_monomorphize",
        fn_param_returned_directly_and_nested_combinators_monomorphize,
    ),
    (
        "fn_param_stored_or_returned_refuses_lent_slice_mut_and_use_after_move",
        fn_param_stored_or_returned_refuses_lent_slice_mut_and_use_after_move,
    ),
    (
        "fn_param_runtime_choice_between_lambdas_is_still_refused",
        fn_param_runtime_choice_between_lambdas_is_still_refused,
    ),
    (
        "fn_param_duplicated_in_returned_struct_refuses_non_copy_and_accepts_copy",
        fn_param_duplicated_in_returned_struct_refuses_non_copy_and_accepts_copy,
    ),
    (
        "fn_param_generic_without_take_enforces_stored_ownership",
        fn_param_generic_without_take_enforces_stored_ownership,
    ),
    (
        "fn_param_local_wrap_and_branch_wrap_refuse_without_panic",
        fn_param_local_wrap_and_branch_wrap_refuse_without_panic,
    ),
];

pub const MACHINE: &[Test] = &[(
    "fn_param_monomorphized_native_matches_evaluator",
    fn_param_monomorphized_native_matches_evaluator,
)];

fn eval_stdout(source: &str) -> Vec<u8> {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    scalar::run(&program).stdout
}

/// `fn wrap[I, T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T]`
/// specializes at each call site for distinct lambdas (non-capturing, capturing
/// `Copy` values, capturing owned non-`Copy` values, named functions, and bound
/// lambdas).
fn fn_param_stored_in_generic_struct_monomorphizes_distinct_lambdas_with_captures() {
    let source = "\
use std.console (Console, print)

struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

fn wrap[I, T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

fn test_filter[I, T](fl: Filter[I, T], x: T) -> bool {
  fl.pred(x)
}

fn is_zero(x: Int) -> bool { x == 0 }

fn main() <Console, Alloc> {
  xs1: List[Int] = [1, 2]
  xs2: List[Int] = [3, 4]
  xs3: List[Int] = [5, 6]
  xs4: List[Int] = [7, 8]
  xs5: List[Int] = [9, 10]
  k: Int = 5
  owned: List[Int] = [10, 20, 30]
  bound = fn(x: Int) -> bool { x == k }

  f1 = wrap(take xs1) { x: Int -> x > 0 }
  f2 = wrap(take xs2) { x: Int -> x > k }
  f3 = wrap(take xs3) { x: Int -> x >= owned.size }
  f4 = wrap(take xs4, is_zero)
  f5 = wrap(take xs5, bound)

  print(\"{test_filter(f1, 1)} {test_filter(f1, -1)} {test_filter(f2, 6)} {test_filter(f2, 4)} {test_filter(f3, 3)} {test_filter(f3, 2)} {test_filter(f4, 0)} {test_filter(f5, 5)}\")
}
";
    assert_eq!(eval_stdout(source), b"true false true false true false true true\n");
}

/// Directly returning a `fn` parameter (`keep`), nested combinators
/// (`wrap(wrap(xs) { ... }) { ... }`), and generic closure parameters (`Step[F]`)
/// all monomorphize cleanly.
fn fn_param_returned_directly_and_nested_combinators_monomorphize() {
    let source = "\
use std.console (Console, print)
use std.int (wrapping_add)

struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

fn wrap[I, T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

fn keep(f: fn(u64) -> u64) -> fn(u64) -> u64 { f }

fn keep_twice(f: fn(u64) -> u64) -> fn(u64) -> u64 { keep(f) }

struct Step[F] {
  run: F
}

fn make_step[F](f: take F) -> Step[F] {
  Step(run: f)
}

fn main() <Console, Alloc> {
  k: u64 = 7
  owned: List[Int] = [1, 2, 3, 4]

  g1 = keep { x -> wrapping_add(x, 1) }
  g2 = keep { x -> wrapping_add(x, k) }
  g3 = keep_twice { x -> wrapping_add(x, owned.size) }
  direct = keep { x -> wrapping_add(x, k) }(10)

  xs: List[Int] = [1, 2, 3]
  nested = wrap(wrap(take xs) { x: Int -> x > 0 }) { x: Int -> x < 10 }
  inner = nested.inner

  st = make_step(fn(x: u64) -> u64 { wrapping_add(x, k) })

  print(\"{g1(5)} {g2(5)} {g3(5)} {direct} {inner.pred(5)} {nested.pred(5)} {inner.pred(-2)} {nested.pred(12)} {st.run(3)}\")
}
";
    assert_eq!(eval_stdout(source), b"6 12 9 17 true true false false 10\n");
}

/// Ownership soundness: lent captures, borrowed slices, `mut` captures,
/// use-after-move of owned captures, and unlisted effects MUST all be refused
/// for the exact ownership/effect reason.
fn fn_param_stored_or_returned_refuses_lent_slice_mut_and_use_after_move() {
    let head = "\
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

fn wrap[I, T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

fn keep(f: fn(u64) -> u64) -> fn(u64) -> u64 { f }

";

    // 1. Lent List captured in lambda passed to `wrap` and `keep`.
    let lent_wrap = format!(
        "{head}\
fn bad(xs: List[Int]) -> Filter[Int, Int] {{
  wrap(0) {{ x: Int -> x > xs.size }}
}}
fn main() <Alloc> {{
  ys: List[Int] = [1, 2]
  _ = bad(ys)
}}
"
    );
    let lent_keep = format!(
        "{head}\
fn bad(xs: List[Int]) -> fn(u64) -> u64 {{
  keep {{ x -> wrapping_add(x, xs.size) }}
}}
fn main() <Alloc> {{
  ys: List[Int] = [1, 2]
  _ = bad(ys)(1)
}}
"
    );
    // 2. Bound lambda holding lent List passed to `wrap`.
    let lent_bound = format!(
        "{head}\
fn bad(xs: List[Int]) -> Filter[Int, Int] {{
  f = fn(x: Int) -> bool {{ x > xs.size }}
  wrap(0, f)
}}
fn main() <Alloc> {{
  ys: List[Int] = [1, 2]
  _ = bad(ys)
}}
"
    );
    // 3. Borrowed Slice from a lent List returned via `wrap` and `keep`.
    let borrowed_slice_return_wrap = format!(
        "{head}\
fn bad(xs: List[Int]) -> Filter[Int, Int] {{
  s = xs[0..]
  wrap(0) {{ x: Int -> x > s.size }}
}}
fn main() <Alloc> {{
  ys: List[Int] = [1, 2, 3]
  _ = bad(ys).pred(1)
}}
"
    );
    let borrowed_slice_return_keep = format!(
        "{head}\
fn bad(xs: List[Int]) -> fn(u64) -> u64 {{
  s = xs[0..]
  keep {{ x -> wrapping_add(x, s.size) }}
}}
fn main() <Alloc> {{
  ys: List[Int] = [1, 2, 3]
  _ = bad(ys)(1)
}}
"
    );
    // 4. Borrowed Slice captured via `keep`, then source List mutated before call.
    let borrowed_slice_mutated = format!(
        "{head}\
fn main() <Alloc> {{
  mut xs: List[Int] = [1, 2, 3]
  s = xs[0..2]
  f = keep {{ x -> wrapping_add(x, s.size) }}
  push(mut xs, 4)
  _ = f(1)
}}
"
    );
    // 5. Lambda assigning a `mut` of enclosing function passed to `wrap` / `keep`.
    let mut_wrap = format!(
        "{head}\
fn main() {{
  mut m: Int = 0
  f = wrap(0) {{ x: Int ->
    m = x
    m > 0
  }}
  _ = f.pred(1)
}}
"
    );
    let mut_keep = format!(
        "{head}\
fn main() {{
  mut m: u64 = 0
  f = keep {{ x ->
    m = x
    m
  }}
  _ = f(1)
}}
"
    );
    // 6. Use-after-move of an owned non-`Copy` capture passed to `wrap` / `keep`.
    let move_wrap = format!(
        "{head}\
fn main() <Alloc> {{
  owned: List[Int] = [1, 2, 3]
  f = wrap(0) {{ x: Int -> x > owned.size }}
  _ = owned.size
  _ = f.pred(5)
}}
"
    );
    let move_keep = format!(
        "{head}\
fn main() <Alloc> {{
  owned: List[Int] = [1, 2, 3]
  f = keep {{ x -> wrapping_add(x, owned.size) }}
  _ = owned.size
  _ = f(5)
}}
"
    );
    // 7. Unlisted effect inside lambda passed to `keep`.
    let effect_keep = format!(
        "{head}\
fn main() <Console, Alloc> {{
  f = keep {{ x ->
    print(\"hi\")
    x
  }}
  _ = f(1)
}}
"
    );

    let cases: &[(&str, String, &str)] = &[
        ("lent_wrap", lent_wrap, "lent"),
        ("lent_keep", lent_keep, "lent"),
        ("lent_bound", lent_bound, "lent"),
        (
            "borrowed_slice_return_wrap",
            borrowed_slice_return_wrap,
            "slice of a lent list",
        ),
        (
            "borrowed_slice_return_keep",
            borrowed_slice_return_keep,
            "slice of a lent list",
        ),
        ("borrowed_slice_mutated", borrowed_slice_mutated, "borrows"),
        ("mut_wrap", mut_wrap, "a lambda cannot be"),
        ("mut_keep", mut_keep, "a lambda cannot be"),
        ("move_wrap", move_wrap, "after it was given away"),
        ("move_keep", move_keep, "after it was given away"),
        ("effect_keep", effect_keep, "`Console` effect"),
    ];
    for (label, source, expected_fragment) in cases {
        let errors = check(source.as_bytes())
            .expect_err(&format!("expected `{label}` to be refused:\n{source}"));
        assert!(
            errors.iter().any(|e| e.message.contains(expected_fragment)),
            "expected `{label}` to fail with `{expected_fragment}`, got: {errors:?}\nfor:\n{source}"
        );
    }
}

/// Choosing between two different concrete lambdas at runtime in one value is
/// still refused.
fn fn_param_runtime_choice_between_lambdas_is_still_refused() {
    let head = "\
struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

fn wrap[I, T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

fn keep(f: fn(u64) -> u64) -> fn(u64) -> u64 { f }

";
    let cases = [
        format!(
            "{head}\
fn choose(cond: bool) -> Filter[Int, Int] {{
  if cond {{ wrap(0) {{ x: Int -> x > 0 }} }} else {{ wrap(0) {{ x: Int -> x < 10 }} }}
}}
fn main() {{ _ = choose(true).pred(5) }}
"
        ),
        format!(
            "{head}\
fn choose(cond: bool) -> fn(u64) -> u64 {{
  if cond {{ keep {{ x -> x }} }} else {{ keep {{ x -> x }} }}
}}
fn main() {{ _ = choose(true)(5) }}
"
        ),
    ];
    for source in cases {
        let errors = check(source.as_bytes()).expect_err("runtime choice must be refused");
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("must be known when the program is built")),
            "unexpected error for\n{source}\ngot: {errors:?}"
        );
    }
}

/// Native target output matches the scalar evaluator for monomorphized `fn`
/// parameters with captures and nested wrappers.
fn fn_param_monomorphized_native_matches_evaluator() {
    let source = "\
use std.console (Console, print)
use std.int (wrapping_add)

struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

fn wrap[I, T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

fn keep(f: fn(u64) -> u64) -> fn(u64) -> u64 { f }

fn main() <Console, Alloc> {
  k: Int = 4
  owned: List[Int] = [1, 2, 3]
  xs: List[Int] = [10, 20]
  nested = wrap(wrap(take xs) { x: Int -> x > k }) { x: Int -> x < 10 }
  inner = nested.inner
  f = keep { x -> wrapping_add(x, owned.size) }
  print(\"{inner.pred(5)} {nested.pred(5)} {f(7)}\")
}
";
    let expected = eval_stdout(source);
    assert_eq!(expected, b"true true 10\n");

    let Some(host) = Target::host().filter(|h| runnable().contains(h)) else {
        return;
    };
    let bytes = compile(source.as_bytes(), host).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    record(host, &[&bytes]);
    if fingerprinting() {
        return;
    }
    let ran = run(&bytes);
    assert_eq!(ran.status, 0);
    assert_eq!(ran.stdout, expected);
}

/// Storing a `fn` parameter in more than one field of a returned struct
/// requires `Copy` on the closure's captures (preventing double-free of owned
/// non-`Copy` captures), while `Copy` captures continue to work.
fn fn_param_duplicated_in_returned_struct_refuses_non_copy_and_accepts_copy() {
    let head = "\
use std.console (Console, print)

struct Pair {
  a: fn(Int) -> bool
  b: fn(Int) -> bool
}

fn dup(f: fn(Int) -> bool) -> Pair {
  Pair(a: f, b: f)
}

";
    let bad = format!(
        "{head}\
fn main() <Console, Alloc> {{
  owned: List[Int] = [1, 2, 3]
  p = dup {{ x -> x > owned.size }}
  print(\"{{p.a(4)}} {{p.b(2)}}\")
}}
"
    );
    let errors = check(bad.as_bytes()).expect_err("duplicating non-Copy capture must be refused");
    assert!(
        errors.iter().any(|e| e.message.contains("without `Copy`")),
        "expected Copy error, got: {errors:?}"
    );

    let ok = format!(
        "{head}\
fn main() <Console, Alloc> {{
  limit: Int = 3
  p = dup {{ x -> x > limit }}
  print(\"{{p.a(4)}} {{p.b(2)}}\")
}}
"
    );
    assert_eq!(eval_stdout(&ok), b"true false\n");
}

/// Passing a typed closure to a generic parameter `F` without `take` still
/// enforces `Flow::Stored` ownership (preventing slice UAF, lent-list capture,
/// and moving owned captures without marking them gone).
fn fn_param_generic_without_take_enforces_stored_ownership() {
    let leaky_slice = "\
use std.list (push)

fn leaky[F: Copy](f: F) -> F { f }

fn main() <Alloc> {
  mut xs: List[Int] = [1, 2, 3]
  s = xs[0..2]
  f = leaky(fn(x: Int) -> bool { x > s.size })
  push(mut xs, 40)
  _ = f(5)
}
";
    let lent_list = "\
fn use_fn[F](f: F) -> Int { 0 }

fn bad(xs: List[Int]) -> Int {
  use_fn(fn(x: Int) -> bool { x > xs.size })
}

fn main() <Alloc> {
  ys: List[Int] = [1, 2]
  _ = bad(ys)
}
";
    let owned_list_use_after_move = "\
use std.list (push)

fn use_fn[F](f: F) -> Int { 0 }

fn main() <Alloc> {
  mut owned: List[Int] = [1, 2, 3]
  _ = use_fn(fn(x: Int) -> bool { x > owned.size })
  push(mut owned, 5)
}
";
    for (label, source, fragment) in [
        ("leaky_slice", leaky_slice, "borrows"),
        ("lent_list", lent_list, "lent"),
        (
            "owned_list_use_after_move",
            owned_list_use_after_move,
            "after it was given away",
        ),
    ] {
        let errors = check(source.as_bytes())
            .expect_err(&format!("expected `{label}` to be refused:\n{source}"));
        assert!(
            errors.iter().any(|e| e.message.contains(fragment)),
            "expected `{label}` to fail with `{fragment}`, got: {errors:?}\nfor:\n{source}"
        );
    }
}

/// Forwarding a `fn` parameter into a local `wrap(0, f)`, local `keep(f)`, or
/// `if cond { wrap(0, f) } else { wrap(0, g) }` is refused cleanly with no
/// compiler panic.
fn fn_param_local_wrap_and_branch_wrap_refuse_without_panic() {
    let head = "\
struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

fn wrap[I, T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

fn keep(f: fn(Int) -> bool) -> fn(Int) -> bool { f }

";
    let local_wrap = format!(
        "{head}\
fn run(f: fn(Int) -> bool) -> bool {{
  fl = wrap(0, f)
  fl.pred(5)
}}
fn main() {{ _ = run {{ x -> x > 0 }} }}
"
    );
    let branch_wrap = format!(
        "{head}\
fn run(cond: bool, f: fn(Int) -> bool, g: fn(Int) -> bool) -> bool {{
  fl = if cond {{ wrap(0, f) }} else {{ wrap(0, g) }}
  fl.pred(5)
}}
fn main() {{ _ = run(true, {{ x -> x > 0 }}) {{ x -> x < 10 }} }}
"
    );
    let local_keep = format!(
        "{head}\
fn run(f: fn(Int) -> bool) -> bool {{
  g = keep(f)
  g(5)
}}
fn main() {{ _ = run {{ x -> x > 0 }} }}
"
    );
    for (label, source) in [
        ("local_wrap", local_wrap),
        ("branch_wrap", branch_wrap),
        ("local_keep", local_keep),
    ] {
        let errors = check(source.as_bytes())
            .expect_err(&format!("expected `{label}` to be refused:\n{source}"));
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("must be known when the program is built")),
            "expected `{label}` to fail with WHICH_FUNCTION, got: {errors:?}\nfor:\n{source}"
        );
    }
}
