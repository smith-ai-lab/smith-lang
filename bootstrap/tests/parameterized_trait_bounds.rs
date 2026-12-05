//! Parameterized trait bounds in generic functions, trait functions, and
//! generic `impl` headers, including nested `impl` resolution, `out` parameter
//! solving, ownership bounds on `out`-determined parameters, refusals, and
//! evaluator vs native target parity.

use smith::scalar::{self, Outcome};
use smith::{check, lower};

use crate::{Test, targets};

pub const ONCE: &[Test] = &[
    (
        "count_items_and_wrapper_impl_work_for_list_str_and_user_iterate",
        count_items_and_wrapper_impl_work_for_list_str_and_user_iterate,
    ),
    (
        "parameterized_bounds_on_multi_param_traits_with_and_without_out",
        parameterized_bounds_on_multi_param_traits_with_and_without_out,
    ),
    (
        "parameterized_bounds_refuse_missing_impl_and_wrong_args",
        parameterized_bounds_refuse_missing_impl_and_wrong_args,
    ),
];

pub const MACHINE: &[Test] = &[(
    "parameterized_trait_bounds_match_evaluator_on_every_runnable_target",
    parameterized_trait_bounds_match_evaluator_on_every_runnable_target,
)];

fn run(source: &str) -> Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|errs| {
        panic!(
            "expected program to compile, got errors:\n{}\n--- source ---\n{}",
            errs.iter()
                .map(|e| format!("{}:{}: {}", e.pos.line, e.pos.col, e.message))
                .collect::<Vec<_>>()
                .join("\n"),
            source
        )
    });
    scalar::run(&program)
}

fn says(lines: &[&str]) -> Outcome {
    let mut stdout = lines.join("\n").into_bytes();
    stdout.push(b'\n');
    Outcome { stdout, status: 0 }
}

fn errors_of(source: &str) -> String {
    let errs = check(source.as_bytes())
        .err()
        .unwrap_or_else(|| panic!("expected program to be refused:\n{source}"));
    errs.iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

const ITERATE_PROGRAM: &str = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (copy)

struct Countdown {
  from: Nat
}

impl Iterate[Countdown, Nat] {
  fn each(c: Countdown, body: fn(Nat) -> Flow) -> Flow {
    loop i in 0..c.from {
      try body(c.from - i)
    }
    .go
  }
}

struct Wrapper[I] {
  inner: I
}

impl[I: Iterate[I, T], T] Iterate[Wrapper[I], T] {
  fn each(c: Wrapper[I], body: fn(T) -> Flow) -> Flow {
    loop x in c.inner {
      try body(x)
    }
    .go
  }
}

struct Forward[I] {
  inner: I
}

impl[I: Iterate[I, T], T] Iterate[Forward[I], T] {
  fn each(c: Forward[I], body: fn(T) -> Flow) -> Flow {
    Iterate.each(c.inner, body)
  }
}

fn count_items[I: Iterate[I, T], T](items: I) -> Nat {
  mut n: Nat = 0
  loop x in items {
    n = wrapping_add(n, 1)
  }
  n
}

fn count_up_to[I: Iterate[I, T], T](items: I, limit: Nat) -> Nat {
  mut n: Nat = 0
  loop x in items {
    if n >= limit { break }
    n = wrapping_add(n, 1)
  }
  n
}

fn main() <Console, Alloc> {
  xs: List[i64] = [10, 20, 30, 40]
  print("{count_items(xs)}")
  print("{count_items("hello")}")
  print("{count_items(Countdown(from: 5))}")
  print("{count_items(Wrapper(inner: copy(xs)))}")
  print("{count_items(Wrapper(inner: "abc"))}")
  print("{count_items(Wrapper(inner: Countdown(from: 3)))}")
  print("{count_items(Wrapper(inner: Wrapper(inner: copy(xs))))}")
  print("{count_items(Wrapper(inner: Wrapper(inner: "xy")))}")
  print("{count_items(Forward(inner: copy(xs)))}")
  print("{count_up_to(Wrapper(inner: xs), 2)}")
}
"#;

fn count_items_and_wrapper_impl_work_for_list_str_and_user_iterate() {
    assert_eq!(
        run(ITERATE_PROGRAM),
        says(&["4", "5", "5", "4", "3", "3", "4", "2", "4", "2"])
    );
}

fn parameterized_bounds_on_multi_param_traits_with_and_without_out() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)

trait Combine[A, B, out C] {
  fn combine(a: A, b: B) -> C
}

impl Combine[Nat, Nat, Nat] {
  fn combine(a: Nat, b: Nat) -> Nat { wrapping_add(a, b) }
}

impl Combine[str, Nat, str] {
  fn combine(a: str, b: Nat) -> str { a }
}

fn run_combine[A: Combine[A, B, C], B, C](a: A, b: B) -> C {
  combine(a, b)
}

trait Pair[A, B] {
  fn join(a: A, b: B) -> str
}

impl Pair[bool, str] {
  fn join(a: bool, b: str) -> str { b }
}

fn show_pair[A: Pair[A, B], B](a: A, b: B) -> str {
  join(a, b)
}

trait Step1[X, out Y] {
  fn step1(x: X) -> Y
}

trait Step2[Y, out Z] {
  fn step2(y: take Y) -> Z
}

impl Step1[i64, bool] {
  fn step1(x: i64) -> bool { x > 0 }
}

impl Step2[bool, str] {
  fn step2(y: take bool) -> str {
    if y { "pos" } else { "nonpos" }
  }
}

fn chain[X: Step1[X, Y], Y: Step2[Y, Z], Z](x: X) -> Z {
  step2(step1(x))
}

trait Collector[C] {
  fn collect[I: Iterate[I, T], T](c: C, items: I) -> Nat
}

struct Counter {
  base: Nat
}

impl Collector[Counter] {
  fn collect[I: Iterate[I, T], T](c: Counter, items: I) -> Nat {
    mut n: Nat = c.base
    loop x in items {
      n = wrapping_add(n, 1)
    }
    n
  }
}

fn first_twice[I: Iterate[I, T], T: Copy](items: I) -> Option[(T, T)] {
  loop x in items {
    return .some((x, x))
  }
  .none
}

fn main() <Console, Alloc> {
  a: Nat = 4
  b: Nat = 5
  print("{run_combine(a, b)}")
  print("{run_combine("ok", b)}")
  print("{show_pair(true, "pair")}")
  v: i64 = 7
  print("{chain(v)}")
  xs: List[i64] = [10, 20, 30]
  print("{collect(Counter(base: 10), xs)}")
  match first_twice(xs) {
    .some((p, q)) { print("{p}:{q}") }
    .none { print("none") }
  }
}
"#;
    assert_eq!(run(source), says(&["9", "ok", "pair", "pos", "13", "10:10"]));
}

fn parameterized_bounds_refuse_missing_impl_and_wrong_args() {
    // 1. Direct type that does not implement `Iterate`.
    let missing_direct = r#"use std.int (wrapping_add)

fn count_items[I: Iterate[I, T], T](items: I) -> Nat {
  mut n: Nat = 0
  loop x in items {
    n = wrapping_add(n, 1)
  }
  n
}

fn main() {
  x: i64 = 42
  _ = count_items(x)
}
"#;
    let err = errors_of(missing_direct);
    assert!(
        err.contains("Iterate") && err.contains("i64"),
        "expected Iterate + i64 error, got: {err}"
    );

    // 2. Wrapped type whose inner type does not implement `Iterate`.
    let missing_wrapped = r#"use std.int (wrapping_add)

struct Wrapper[I] {
  inner: I
}

impl[I: Iterate[I, T], T] Iterate[Wrapper[I], T] {
  fn each(c: Wrapper[I], body: fn(T) -> Flow) -> Flow {
    loop x in c.inner {
      try body(x)
    }
    .go
  }
}

fn count_items[I: Iterate[I, T], T](items: I) -> Nat {
  mut n: Nat = 0
  loop x in items {
    n = wrapping_add(n, 1)
  }
  n
}

fn main() {
  x: i64 = 42
  _ = count_items(Wrapper(inner: x))
}
"#;
    let err = errors_of(missing_wrapped);
    assert!(
        err.contains("Iterate") && err.contains("Wrapper"),
        "expected Iterate + Wrapper error, got: {err}"
    );

    // 3. Mismatched `out` parameter type (`List[i64]` has `i64`, bound needs `str`).
    let wrong_out = r#"use std.int (wrapping_add)

fn count_strs[I: Iterate[I, str]](items: I) -> Nat {
  mut n: Nat = 0
  loop x in items {
    n = wrapping_add(n, 1)
  }
  n
}

fn main() <Alloc> {
  xs: List[i64] = [1, 2, 3]
  _ = count_strs(xs)
}
"#;
    let err = errors_of(wrong_out);
    assert!(
        err.contains("Iterate") && err.contains("List[i64]") && err.contains("str"),
        "expected Iterate + List[i64] + str error, got: {err}"
    );

    // 4. Conflicting `out` parameters across two bounds sharing `T`.
    let conflicting_outs = r#"use std.int (wrapping_add)

fn same_elem[A: Iterate[A, T], B: Iterate[B, T], T](a: A, b: B) -> Nat {
  mut n: Nat = 0
  loop x in a { n = wrapping_add(n, 1) }
  loop y in b { n = wrapping_add(n, 1) }
  n
}

fn main() <Alloc> {
  xs: List[i64] = [1, 2]
  _ = same_elem(xs, "hi")
}
"#;
    let err = errors_of(conflicting_outs);
    assert!(
        err.contains("Iterate") && err.contains("str"),
        "expected Iterate + str error, got: {err}"
    );

    // 5. Wrong number of type arguments in parameterized bound.
    let wrong_arity = r#"fn bad[I: Iterate[I, T, U], T, U](items: I) -> Nat {
  0
}

fn main() {
  _ = bad("hi")
}
"#;
    let err = errors_of(wrong_arity);
    assert!(
        err.contains("Iterate"),
        "expected Iterate arity error, got: {err}"
    );

    // 6. Multi-parameter trait without `out` called with wrong argument order.
    let wrong_pair = r#"trait Pair[A, B] {
  fn join(a: A, b: B) -> str
}

impl Pair[bool, str] {
  fn join(a: bool, b: str) -> str { b }
}

fn show_pair[A: Pair[A, B], B](a: A, b: B) -> str {
  join(a, b)
}

fn main() {
  _ = show_pair("a", true)
}
"#;
    let err = errors_of(wrong_pair);
    assert!(
        err.contains("Pair") && err.contains("str") && err.contains("bool"),
        "expected Pair + str + bool error, got: {err}"
    );

    // 7. `Copy` bound on an `out`-determined type parameter refused for non-`Copy` elements.
    let missing_copy_on_out = r#"fn first_twice[I: Iterate[I, T], T: Copy](items: I) -> Option[(T, T)] {
  loop x in items {
    return .some((x, x))
  }
  .none
}

fn main() <Alloc> {
  inner: List[i64] = [1, 2]
  xs: List[List[i64]] = [inner]
  _ = first_twice(xs)
}
"#;
    let err = errors_of(missing_copy_on_out);
    assert!(
        err.contains("Copy") && err.contains("List[i64]"),
        "expected Copy + List[i64] error, got: {err}"
    );
}

fn parameterized_trait_bounds_match_evaluator_on_every_runnable_target() {
    let expected = run(ITERATE_PROGRAM);
    assert_eq!(
        expected,
        says(&["4", "5", "5", "4", "3", "3", "4", "2", "4", "2"])
    );
    for target in targets::runnable() {
        targets::runs_as(ITERATE_PROGRAM.as_bytes(), target, &expected);
    }
}
