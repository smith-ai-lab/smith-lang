//! Path-sensitive range narrowing after early-exit compound `or` guards,
//! `else` branches of `or`, chained `or`, nested `not`/`and`/`or`, and
//! soundness checks (no unsound narrowing in `then`, after `mut` mutation,
//! after non-exiting `if`, or leaking out of loops).

use smith::{check, lower, scalar};

use crate::Test;
use crate::numbers::with_header;

pub const ONCE: &[Test] = &[
    (
        "early_return_and_else_compound_or_guards_narrow_ranges_for_linear_and_nonlinear_ops",
        early_return_and_else_compound_or_guards_narrow_ranges_for_linear_and_nonlinear_ops,
    ),
    (
        "chained_or_nested_not_and_and_multiple_variables_narrow_ranges_in_any_order",
        chained_or_nested_not_and_and_multiple_variables_narrow_ranges_in_any_order,
    ),
    (
        "early_break_compound_or_guard_narrows_within_loop_and_not_after",
        early_break_compound_or_guard_narrows_within_loop_and_not_after,
    ),
    (
        "compound_or_narrowing_stays_sound_in_then_after_mutation_and_non_exiting_if",
        compound_or_narrowing_stays_sound_in_then_after_mutation_and_non_exiting_if,
    ),
];

fn compiles(source: &str) -> bool {
    check(source.as_bytes()).is_ok()
}

fn stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("failed for\n{source}\n{e:?}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout).expect("utf-8")
}

fn program(body: &str) -> String {
    with_header(body.to_string())
}

fn early_return_and_else_compound_or_guards_narrow_ranges_for_linear_and_nonlinear_ops() {
    let source = program(
        r#"
fn takes_narrow(x: 1..1000001) -> u64 { x }

fn sq_early_return(n: u64) -> u64 {
  if n == 0 or n > 1000000 { return 0 }
  _ = takes_narrow(n)
  _ = 1000000 / n
  n * n
}

fn sq_narrow_result(n: u64) -> 0..1000000000001 {
  if n == 0 or n > 1000000 { return 0 }
  n * n
}

fn sq_else_or(n: u64) -> u64 {
  if n == 0 or n > 1000000 { 0 } else { n * n }
}

fn sq_u32(n: u32) -> u32 {
  if n == 0 or n > 1000 { return 0 }
  n * n
}

fn sq_loop_counter(n: u64) -> u64 {
  if n == 0 or n > 1000000 { return 0 }
  mut last: u64 = 0
  loop i in 0..n {
    last = i * i
  }
  last
}

fn main() <Console, Alloc> {
  print("{sq_early_return(0)} {sq_early_return(12)} {sq_early_return(1000001)}")
  print("{sq_narrow_result(0)} {sq_narrow_result(15)}")
  print("{sq_else_or(0)} {sq_else_or(13)}")
  print("{sq_u32(0)} {sq_u32(25)}")
  print("{sq_loop_counter(0)} {sq_loop_counter(5)}")
}
"#,
    );
    assert_eq!(
        stdout(&source),
        "0 144 0\n0 225\n0 169\n0 625\n0 16\n",
        "for\n{source}"
    );
}

fn chained_or_nested_not_and_and_multiple_variables_narrow_ranges_in_any_order() {
    let source = program(
        r#"
fn chained_forward(n: i64) -> i64 {
  if n < 0 or n == 0 or n > 1000000 { return 0 }
  x: 1..1000001 = n
  x * n
}

fn chained_reversed(n: i64) -> i64 {
  if n == 0 or n < 0 or n > 1000000 { return 0 }
  x: 1..1000001 = n
  x * n
}

fn nested_not_and(n: i64) -> i64 {
  if not (n >= 1 and n <= 1000000) { return 0 }
  x: 1..1000001 = n
  x * n
}

fn two_vars_div(a: u64, b: u64) -> u64 {
  if a == 0 or b == 0 { return 0 }
  100 / a + 100 / b
}

fn two_vars_mul(a: u64, b: u64) -> u64 {
  if a > 1000000 or b > 1000000 { return 0 }
  a * b
}

fn aliased_binding(n: u64) -> u64 {
  if n == 0 or n > 1000000 { return 0 }
  m = n
  m * m
}

fn main() <Console, Alloc> {
  print("{chained_forward(-2)} {chained_forward(0)} {chained_forward(9)}")
  print("{chained_reversed(-2)} {chained_reversed(0)} {chained_reversed(8)}")
  print("{nested_not_and(0)} {nested_not_and(11)}")
  print("{two_vars_div(0, 5)} {two_vars_div(4, 5)}")
  print("{two_vars_mul(7, 8)} {two_vars_mul(1000001, 2)}")
  print("{aliased_binding(6)}")
}
"#,
    );
    assert_eq!(
        stdout(&source),
        "0 0 81\n0 0 64\n0 121\n0 45\n56 0\n36\n",
        "for\n{source}"
    );
}

fn early_break_compound_or_guard_narrows_within_loop_and_not_after() {
    let ok = program(
        r#"
fn loop_break(n: u64) -> u64 {
  mut res: u64 = 0
  loop i in 0..3 {
    if n == 0 or n > 1000000 { break }
    res = n * n
  }
  res
}

fn main() <Console, Alloc> {
  print("{loop_break(0)} {loop_break(14)} {loop_break(1000001)}")
}
"#,
    );
    assert_eq!(stdout(&ok), "0 196 0\n", "for\n{ok}");

    let leaked = program(
        r#"
fn loop_leak(n: u64) -> u64 {
  loop i in 0..1 {
    if n == 0 or n > 1000000 { break }
  }
  n * n
}

fn main() <Console, Alloc> {
  print("{loop_leak(5)}")
}
"#,
    );
    assert!(!compiles(&leaked), "narrowing inside loop must not leak after loop:\n{leaked}");
}

fn compound_or_narrowing_stays_sound_in_then_after_mutation_and_non_exiting_if() {
    let then_branch_two_vars = program(
        r#"
fn bad(a: u64, b: u64) -> u64 {
  if a <= 1000000 or b <= 1000000 { a * b } else { 0 }
}

fn main() <Console, Alloc> {
  print("{bad(5, 6)}")
}
"#,
    );
    assert!(
        !compiles(&then_branch_two_vars),
        "then branch of `a or b` must not assume both hold:\n{then_branch_two_vars}"
    );

    let then_branch_div = program(
        r#"
fn bad(a: u64, b: u64) -> u64 {
  if a > 0 or b > 0 { 100 / a } else { 0 }
}

fn main() <Console, Alloc> {
  print("{bad(5, 6)}")
}
"#,
    );
    assert!(
        !compiles(&then_branch_div),
        "then branch of `a > 0 or b > 0` must not assume `a > 0`:\n{then_branch_div}"
    );

    let after_mut_reassign = program(
        r#"
fn bad(raw: u64, other: u64) -> u64 {
  mut n: u64 = raw
  if n == 0 or n > 1000000 { return 0 }
  n = other
  n * n
}

fn main() <Console, Alloc> {
  print("{bad(5, 6)}")
}
"#,
    );
    assert!(
        !compiles(&after_mut_reassign),
        "reassigning a `mut` must invalidate its narrowed range:\n{after_mut_reassign}"
    );

    let non_exiting_if = program(
        r#"
fn bad(n: u64) -> u64 {
  if n == 0 or n > 1000000 { _ = 0 }
  n * n
}

fn main() <Console, Alloc> {
  print("{bad(5)}")
}
"#,
    );
    assert!(
        !compiles(&non_exiting_if),
        "non-exiting `if` must not narrow the fallthrough path:\n{non_exiting_if}"
    );
}
