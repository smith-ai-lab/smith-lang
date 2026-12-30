//! Tests for Issue #1920 ergonomics:
//! - Compound assignments `+=`, `-=`, `*=`, `/=` on locals, struct fields, and
//!   indexed elements for integers (including range narrowing and loop range
//!   inference) and floats, plus compile-time refusals for out-of-range and
//!   non-`mut` targets.
//! - `try` wrapping calls that pass `mut` arguments (`try f(mut x, ...)`,
//!   `v = try f(mut x, ...)`, `_ = try f(mut x, ...)`, `a.b = try f(mut x, ...)`),
//!   preserving mutations on `.ok`, early-returning on `.err`, and preserving
//!   `mut` aliasing and placement rules.
//! - Generic `Result` / `Option` inference inside `match` scrutinees, including
//!   `match json.from_json(raw)` without an intermediate type-annotated binding.

use smith::scalar::{self, Outcome};
use smith::{check, lower};

use crate::Test;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "compound_assign_integers_ranges_fields_and_elements",
        compound_assign_integers_ranges_fields_and_elements,
    ),
    ("compound_assign_floats", compound_assign_floats),
    (
        "compound_assign_evaluates_index_expression_once",
        compound_assign_evaluates_index_expression_once,
    ),
    (
        "compound_assign_refuses_out_of_range_and_non_mut",
        compound_assign_refuses_out_of_range_and_non_mut,
    ),
    (
        "try_mut_call_statement_binding_and_nested_mut",
        try_mut_call_statement_binding_and_nested_mut,
    ),
    (
        "try_mut_call_refuses_aliasing_and_nested_expression",
        try_mut_call_refuses_aliasing_and_nested_expression,
    ),
    (
        "match_scrutinee_infers_json_from_json_without_binding",
        match_scrutinee_infers_json_from_json_without_binding,
    ),
];

pub const MACHINE: &[Test] = &[(
    "compound_assign_try_mut_and_match_json_on_every_runnable_target",
    compound_assign_try_mut_and_match_json_on_every_runnable_target,
)];

fn run(source: &str) -> Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    scalar::run(&program)
}

fn says(lines: &[&str]) -> Outcome {
    let mut stdout = lines.join("\n").into_bytes();
    stdout.push(b'\n');
    Outcome { stdout, status: 0 }
}

fn compound_assign_integers_ranges_fields_and_elements() {
    let source = r#"use std.console (Console, print)

struct Counter {
  n: 0..100
}

struct Outer {
  inner: Counter
}

fn main() <Console, Alloc> {
  mut n: 0..11 = 0
  n += 1
  n += 9
  n -= 4
  n *= 1
  n /= 2

  mut loop_total = 0
  loop i in 0..5 {
    loop_total += 1
  }

  mut c = Counter(n: 10)
  if c.n < 90 {
    c.n += 5
  }
  if c.n >= 3 {
    c.n -= 3
  }
  if c.n < 45 {
    c.n *= 2
  }
  c.n /= 4

  mut o = Outer(inner: Counter(n: 2))
  if o.inner.n < 90 {
    o.inner.n += 7
  }

  print("{n} {loop_total} {c.n} {o.inner.n}")
}
"#;
    assert_eq!(run(source), says(&["3 5 6 9"]));
}

fn compound_assign_floats() {
    let source = r#"use std.console (Console, print)

struct Acc {
  v: f64
}

fn grow(start: f32, rate: f32) -> f32 {
  mut total = start
  total *= 1.0 + rate
  total += 1.0
  total -= 0.5
  total /= 2.0
  total
}

fn main() <Console, Alloc> {
  g = grow(10.0, 0.5)
  mut a = Acc(v: 4.0)
  a.v += 6.0
  a.v *= 2.0
  a.v -= 5.0
  a.v /= 3.0
  mut fs: List[f64] = [1.0, 2.0]
  fs[0] += 3.5
  fs[1] *= 4.0
  print("{g} {a.v} {fs[0]} {fs[1]}")
}
"#;
    assert_eq!(run(source), says(&["7.75 5.0 4.5 8.0"]));
}

fn compound_assign_evaluates_index_expression_once() {
    let source = r#"use std.console (Console, print)

fn next_idx() -> 0..2 <Console> {
  print("idx")
  1
}

fn next_row() -> 0..2 <Console> {
  print("row")
  1
}

fn next_col() -> 0..2 <Console> {
  print("col")
  0
}

fn main() <Console, Alloc> {
  mut fs: List[f64] = [10.0, 20.0]
  fs[next_idx()] += 5.0
  mut m: [2, 2]f64 = [[1.0, 2.0], [3.0, 4.0]]
  m[next_row(), next_col()] += 10.0
  print("{fs[0]} {fs[1]} {m[1, 0]}")
}
"#;
    assert_eq!(run(source), says(&["idx", "row", "col", "10.0 25.0 13.0"]));
}

fn compound_assign_refuses_out_of_range_and_non_mut() {
    let out_of_range = r#"fn main() {
  mut n: 0..11 = 10
  n += 1
}
"#;
    let errors = check(out_of_range.as_bytes()).expect_err("out-of-range += must be refused");
    assert!(
        errors.iter().any(|e| e.message.contains("0..11")),
        "expected range error, got: {errors:?}"
    );

    let non_mut = r#"fn main() {
  n = 1
  n += 1
}
"#;
    let errors = check(non_mut.as_bytes()).expect_err("+= on non-mut must be refused");
    assert!(
        errors.iter().any(|e| e.message.contains("not a `mut`")),
        "expected non-mut error, got: {errors:?}"
    );

    let non_mut_field = r#"struct S { x: i32 }
fn main() {
  s = S(x: 1)
  s.x += 1
}
"#;
    let errors = check(non_mut_field.as_bytes()).expect_err("+= on non-mut field must be refused");
    assert!(
        errors.iter().any(|e| e.message.contains("not a `mut`")),
        "expected non-mut field error, got: {errors:?}"
    );
}

fn try_mut_call_statement_binding_and_nested_mut() {
    let source = r#"use std.console (Console, print)
use std.list (push)

struct Boxed {
  last: u32
}

fn push_checked(xs: mut List[u32], v: u32) -> Result[(), str] <Alloc> {
  if v == 0 {
    return .err("zero")
  }
  push(mut xs, v)
  .ok(())
}

fn push_and_count(xs: mut List[u32], v: u32) -> Result[u32, str] <Alloc> {
  if v == 0 {
    return .err("zero")
  }
  push(mut xs, v)
  .ok(v)
}

fn run_ok() -> Result[str, str] <Alloc> {
  mut xs: List[u32] = []
  try push_checked(mut xs, 10)
  v = try push_and_count(mut xs, 20)
  _ = try push_and_count(mut xs, 30)
  mut b = Boxed(last: 0)
  b.last = try push_and_count(mut xs, 40)
  .ok("{xs.size} {v} {b.last}")
}

fn run_err(xs: mut List[u32]) -> Result[u32, str] <Alloc> {
  try push_checked(mut xs, 7)
  v = try push_and_count(mut xs, 0)
  try push_checked(mut xs, 99)
  .ok(v)
}

fn main() <Console, Alloc> {
  match run_ok() {
    .ok(s) { print("ok:{s}") }
    .err(e) { print("err:{e}") }
  }
  mut xs: List[u32] = []
  res = run_err(mut xs)
  match res {
    .ok(v) { print("unexpected:{v}") }
    .err(e) {
      if xs.size > 0 {
        print("err:{e}:{xs.size}:{xs[0]}")
      }
    }
  }
}
"#;
    assert_eq!(run(source), says(&["ok:4 20 40", "err:zero:1:7"]));
}

fn try_mut_call_refuses_aliasing_and_nested_expression() {
    let aliased = r#"fn swap_or_err(a: mut u32, b: mut u32) -> Result[(), str] {
  t = a
  a = b
  b = t
  .ok(())
}

fn bad() -> Result[(), str] {
  mut x: u32 = 1
  try swap_or_err(mut x, mut x)
  .ok(())
}

fn main() {
  _ = bad()
}
"#;
    let errors = check(aliased.as_bytes()).expect_err("aliased try mut call must be refused");
    assert!(
        errors.iter().any(|e| e.message.contains("twice")),
        "expected aliasing error, got: {errors:?}"
    );

    let nested = r#"fn bump(x: mut u32) -> Result[u32, str] {
  .ok(x)
}

fn bad() -> Result[u32, str] {
  mut x: u32 = 1
  y = 1 + try bump(mut x)
  .ok(y)
}

fn main() {
  _ = bad()
}
"#;
    let errors = check(nested.as_bytes()).expect_err("nested try mut call must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("passes `mut`")),
        "expected placement error, got: {errors:?}"
    );
}

fn match_scrutinee_infers_json_from_json_without_binding() {
    let source = r#"use std.console (Console, print)
use std.json

struct Goal {
  title: str
  done: bool
}

fn format_goal(g: Goal) -> str <Alloc> {
  "{g.title}:{g.done}"
}

fn parse_with_return(raw: str) -> Goal <Alloc> {
  match json.from_json(raw) {
    .ok(g) { g }
    .err(_) { Goal(title: "fallback", done: false) }
  }
}

fn parse_to_option(raw: str) -> Option[Goal] <Alloc> {
  match json.from_json(raw) {
    .ok(g) { .some(g) }
    .err(_) { .none }
  }
}

fn parse_by_call(raw: str) -> str <Alloc> {
  match json.from_json(raw) {
    .ok(g) { format_goal(g) }
    .err(_) { "bad" }
  }
}

fn main() <Console, Alloc> {
  raw = "\{\"title\":\"ship\",\"done\":true\}"
  g1 = parse_with_return(raw)
  g2 = match json.from_json(raw) {
    .ok(g) { g }
    .err(_) { Goal(title: "none", done: false) }
  }
  s3 = parse_by_call(raw)
  mut g4 = Goal(title: "init", done: false)
  match json.from_json(raw) {
    .ok(g) { g4 = g }
    .err(_) { }
  }
  o5 = parse_to_option(raw)
  has5 = match o5 {
    .some(g) { g.title }
    .none { "no" }
  }
  print("{g1.title} {g2.done} {s3} {g4.title} {has5}")
}
"#;
    assert_eq!(run(source), says(&["ship true ship:true ship ship"]));
}

fn compound_assign_try_mut_and_match_json_on_every_runnable_target() {
    let source = r#"use std.console (Console, print)
use std.json
use std.list (push)

struct Item {
  name: str
  count: u32
}

fn add_item(xs: mut List[2..10], n: 2..10) -> Result[2..10, str] <Alloc> {
  push(mut xs, n)
  .ok(n)
}

fn collect() -> Result[0..100, str] <Alloc> {
  mut xs: List[2..10] = []
  a = try add_item(mut xs, 4)
  b = try add_item(mut xs, 6)
  mut total: 0..100 = 0
  total += a
  total += b
  total -= 2
  total *= 3
  total /= 4
  .ok(total)
}

fn main() <Console, Alloc> {
  mut f: f64 = 1.5
  f += 2.5
  f *= 2.0
  f -= 3.0
  f /= 2.0
  c = match collect() {
    .ok(v) { v }
    .err(_) { 0 }
  }
  item = match json.from_json("\{\"name\":\"ok\",\"count\":7\}") {
    .ok(it) { it }
    .err(_) { Item(name: "bad", count: 0) }
  }
  print("{f} {c} {item.name} {item.count}")
}
"#;
    let expected = run(source);
    assert_eq!(expected, says(&["2.5 6 ok 7"]));
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &expected);
    }
}
