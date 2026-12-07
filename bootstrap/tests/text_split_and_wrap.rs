//! Tests for lazy zero-allocation `std.text.split`, size-shrinking `ensures`
//! postconditions on `split_once` and `strip_prefix`, and `std.int.Wrap[T]`.

use smith::scalar::{self, Op, Outcome};
use smith::{check, lower};

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "text_split_yields_all_pieces_and_handles_edge_cases",
        text_split_yields_all_pieces_and_handles_edge_cases,
    ),
    (
        "text_split_performs_zero_heap_allocation",
        text_split_performs_zero_heap_allocation,
    ),
    (
        "split_once_and_strip_prefix_prove_loop_decreases_termination",
        split_once_and_strip_prefix_prove_loop_decreases_termination,
    ),
    (
        "wrap_operators_match_wrapping_arithmetic_across_all_fixed_width_integers",
        wrap_operators_match_wrapping_arithmetic_across_all_fixed_width_integers,
    ),
    (
        "wrap_preserves_copy_eq_hash_fmt_and_refuses_non_wrapping_ranges",
        wrap_preserves_copy_eq_hash_fmt_and_refuses_non_wrapping_ranges,
    ),
    (
        "ensure_enum_refuses_non_constructor_returns_and_pattern_mismatch",
        ensure_enum_refuses_non_constructor_returns_and_pattern_mismatch,
    ),
];

pub const MACHINE: &[Test] = &[(
    "every_executable_runs_text_split_and_wrap_as_the_evaluator_does",
    every_executable_runs_text_split_and_wrap_as_the_evaluator_does,
)];

fn run(source: &str) -> Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    scalar::run(&program)
}

fn text_split_yields_all_pieces_and_handles_edge_cases() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.text

fn show(s: str, sep: str) <Console, Alloc> {
  print("---")
  loop part in text.split(s, sep) {
    print("[{part}]")
  }
}

fn first_two_sum(s: str) -> Nat {
  mut total: Nat = 0
  mut seen: Nat = 0
  loop part in text.split(s, ",") {
    if seen == 2 { break }
    total = wrapping_add(total, part.size)
    seen = wrapping_add(seen, 1)
  }
  total
}

fn has_part(s: str, target: str) -> bool {
  loop part in text.split(s, ",") {
    if part == target { return true }
  }
  false
}

fn main() <Console, Alloc> {
  show("1,2,3", ",")
  show(",a,,b,", ",")
  show("", ",")
  show("abc", "")
  show("", "")
  show("a::b::c", "::")
  show("a—b—c", "—")
  print("{first_two_sum("ab,cde,fghi")}")
  print("{has_part("x,y,z", "y")}")
  print("{has_part("x,y,z", "w")}")
}
"#;
    let out = run(source);
    assert_eq!(out.status, 0);
    let expected = "\
---
[1]
[2]
[3]
---
[]
[a]
[]
[b]
[]
---
[]
---
[abc]
---
[]
---
[a]
[b]
[c]
---
[a]
[b]
[c]
5
true
false
";
    assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
}

fn text_split_performs_zero_heap_allocation() {
    let source = r#"use std.int (wrapping_add)
use std.text

fn count_parts(s: str, sep: str) -> Nat {
  mut n: Nat = 0
  loop part in text.split(s, sep) {
    if part.size > 0 {
      n = wrapping_add(n, 1)
    }
  }
  n
}

fn main() {
  _ = count_parts("1,2,3", ",")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let optimized = scalar::passes(&program);
    let has_alloc = optimized.functions.iter().any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|inst| {
                matches!(
                    inst.op,
                    Op::System {
                        call: scalar::System::Allocate,
                        ..
                    }
                )
            })
    });
    assert!(
        !has_alloc,
        "text.split must perform zero heap allocation in lowered IR"
    );
}

fn split_once_and_strip_prefix_prove_loop_decreases_termination() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.text

fn count_commas(s: str) -> Nat {
  mut rest = s
  mut count: Nat = 0
  loop decreases rest.size {
    match text.split_once(rest, ",") {
      .some((p, tail)) {
        if p.size > 0 { count = wrapping_add(count, 1) } else { count = wrapping_add(count, 1) }
        rest = tail
      }
      .none { break }
    }
  }
  count
}

fn count_via_local(s: str, sep: str) -> Nat
  requires sep.size > 0
{
  mut rest = s
  mut count: Nat = 0
  loop decreases rest.size {
    found = text.split_once(rest, sep)
    match found {
      .some((_, tail)) {
        count = wrapping_add(count, 1)
        rest = tail
      }
      .none { break }
    }
  }
  count
}

fn strip_all(s: str, prefix: str) -> str
  requires prefix.size > 0
{
  mut rest = s
  loop decreases rest.size {
    match text.strip_prefix(rest, prefix) {
      .some(tail) { rest = tail }
      .none { break }
    }
  }
  rest
}

fn main() <Console, Alloc> {
  print("{count_commas("a,b,c,d")}")
  print("{count_via_local("x::y::z", "::")}")
  print(strip_all("abababhi", "ab"))
}
"#;
    let out = run(source);
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "3\n2\nhi\n");

    // Empty separator does not shrink `rest.size`, so `loop decreases rest.size` must be refused.
    let bad_empty_sep = r#"use std.text

fn spin(s: str) {
  mut rest = s
  loop decreases rest.size {
    match text.split_once(rest, "") {
      .some((_, tail)) { rest = tail }
      .none { break }
    }
  }
}

fn main() { spin("abc") }
"#;
    assert!(
        check(bad_empty_sep.as_bytes()).is_err(),
        "split_once with empty separator must not prove loop decreases rest.size"
    );

    // An enum `ensures` whose body violates its postcondition must be refused.
    let bad_ensures = r#"fn liar(s: str) -> r: Option[str]
  ensures match r {
    .some(tail) { tail.size < s.size }
    .none { true }
  }
{
  .some(s)
}

fn main() { _ = liar("hi") }
"#;
    assert!(
        check(bad_ensures.as_bytes()).is_err(),
        "function violating enum ensures must be refused"
    );
}

fn wrap_operators_match_wrapping_arithmetic_across_all_fixed_width_integers() {
    let source = r#"use std.console (Console, print)
use std.int (Wrap, wrap, wrapping_add, wrapping_sub, wrapping_mul)

fn hash_step(x: u64, d: u64) -> u64 {
  (Wrap(value: x) * Wrap(value: 10) + Wrap(value: d)).value
}

fn hash_step_fn(x: u64, d: u64) -> u64 {
  (wrap(x) * wrap(10) + wrap(d)).value
}

fn left_literal(x: u64) -> u64 {
  (Wrap(value: 10) * Wrap(value: x)).value
}

fn check_u8(a: u8, b: u8) -> bool {
  (Wrap(value: a) + Wrap(value: b)).value == wrapping_add(a, b) and
    (Wrap(value: a) - Wrap(value: b)).value == wrapping_sub(a, b) and
    (Wrap(value: a) * Wrap(value: b)).value == wrapping_mul(a, b)
}

fn check_u16(a: u16, b: u16) -> bool {
  (Wrap(value: a) + Wrap(value: b)).value == wrapping_add(a, b) and
    (Wrap(value: a) - Wrap(value: b)).value == wrapping_sub(a, b) and
    (Wrap(value: a) * Wrap(value: b)).value == wrapping_mul(a, b)
}

fn check_u32(a: u32, b: u32) -> bool {
  (Wrap(value: a) + Wrap(value: b)).value == wrapping_add(a, b) and
    (Wrap(value: a) - Wrap(value: b)).value == wrapping_sub(a, b) and
    (Wrap(value: a) * Wrap(value: b)).value == wrapping_mul(a, b)
}

fn check_u64(a: u64, b: u64) -> bool {
  (Wrap(value: a) + Wrap(value: b)).value == wrapping_add(a, b) and
    (Wrap(value: a) - Wrap(value: b)).value == wrapping_sub(a, b) and
    (Wrap(value: a) * Wrap(value: b)).value == wrapping_mul(a, b)
}

fn check_i8(a: i8, b: i8) -> bool {
  (Wrap(value: a) + Wrap(value: b)).value == wrapping_add(a, b) and
    (Wrap(value: a) - Wrap(value: b)).value == wrapping_sub(a, b) and
    (Wrap(value: a) * Wrap(value: b)).value == wrapping_mul(a, b)
}

fn check_i16(a: i16, b: i16) -> bool {
  (Wrap(value: a) + Wrap(value: b)).value == wrapping_add(a, b) and
    (Wrap(value: a) - Wrap(value: b)).value == wrapping_sub(a, b) and
    (Wrap(value: a) * Wrap(value: b)).value == wrapping_mul(a, b)
}

fn check_i32(a: i32, b: i32) -> bool {
  (Wrap(value: a) + Wrap(value: b)).value == wrapping_add(a, b) and
    (Wrap(value: a) - Wrap(value: b)).value == wrapping_sub(a, b) and
    (Wrap(value: a) * Wrap(value: b)).value == wrapping_mul(a, b)
}

fn check_i64(a: i64, b: i64) -> bool {
  (Wrap(value: a) + Wrap(value: b)).value == wrapping_add(a, b) and
    (Wrap(value: a) - Wrap(value: b)).value == wrapping_sub(a, b) and
    (Wrap(value: a) * Wrap(value: b)).value == wrapping_mul(a, b)
}

fn main() <Console, Alloc> {
  print("{hash_step(123, 4)} {hash_step_fn(123, 4)} {left_literal(7)}")
  u8_max: u8 = 255
  u8_zero: u8 = 0
  print("{(Wrap(value: u8_max) + Wrap(value: 1)).value} {(Wrap(value: u8_zero) - Wrap(value: 1)).value}")
  i64_min: i64 = -9223372036854775808
  print("{(Wrap(value: i64_min) - Wrap(value: 1)).value}")
  ok = check_u8(255, 1) and
    check_u8(200, 3) and
    check_u16(65535, 2) and
    check_u32(4294967295, 7) and
    check_u64(18446744073709551615, 1) and
    check_i8(127, 1) and
    check_i8(-128, 1) and
    check_i16(32767, 5) and
    check_i32(-2147483648, 1) and
    check_i64(-9223372036854775808, 1)
  print("{ok}")
}
"#;
    let out = run(source);
    assert_eq!(out.status, 0);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "1234 1234 70\n0 255\n9223372036854775807\ntrue\n"
    );
}

fn wrap_preserves_copy_eq_hash_fmt_and_refuses_non_wrapping_ranges() {
    let source = r#"use std.console (Console, print)
use std.int (Wrap)
use std.map (Map, insert)

fn main() <Console, Alloc> {
  a: Wrap[u64] = Wrap(value: 42)
  b = a
  c = a + Wrap(value: 1)
  mut m: Map[Wrap[u64], str] = []
  insert(mut m, a, "answer")
  got = match m[b] {
    .some(v) { v }
    .none { "missing" }
  }
  print("{a == b} {a == c} {got} {a}")
}
"#;
    let out = run(source);
    assert_eq!(out.status, 0);
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with("true false answer "), "got: {stdout}");

    // A non-wrapping range (0..100) must be refused by Wrap's Add/Sub/Mul impls.
    let bad_range = r#"use std.int (Wrap)

fn bad(a: 0..100, b: 0..100) -> Wrap[0..100] {
  Wrap(value: a) + Wrap(value: b)
}

fn main() { _ = bad(1, 2) }
"#;
    assert!(
        check(bad_range.as_bytes()).is_err(),
        "Wrap[0..100] must not implement Add"
    );
}

fn every_executable_runs_text_split_and_wrap_as_the_evaluator_does() {
    let source = r#"use std.console (Console, print)
use std.int (Wrap, wrapping_add)
use std.text

fn main() <Console, Alloc> {
  mut acc: Wrap[u64] = Wrap(value: 0)
  loop part in text.split("10,20,,30", ",") {
    acc = acc * Wrap(value: 31) + Wrap(value: part.size)
  }
  mut rest = "aa:bb:cc"
  mut parts: Nat = 0
  loop decreases rest.size {
    match text.split_once(rest, ":") {
      .some((_, tail)) {
        parts = wrapping_add(parts, 1)
        rest = tail
      }
      .none { break }
    }
  }
  print("{acc.value} {parts} {rest}")
}
"#;
    let said = run(source);
    assert_eq!(said.status, 0);
    for target in runnable() {
        runs_as(source.as_bytes(), target, &said);
    }
}

fn ensure_enum_refuses_non_constructor_returns_and_pattern_mismatch() {
    // PoC 1a: returning a struct field named `none` must not be treated as `Option.none`.
    let field_return = r#"struct Boxed {
  none: Option[str]
}

fn fake_none(b: Boxed) -> r: Option[str]
  ensures match r {
    .some(x) { x.size == 0 }
    .none { true }
  }
{
  b.none
}

fn main() {
  _ = fake_none(Boxed(none: .some("nonempty")))
}
"#;
    assert!(
        check(field_return.as_bytes()).is_err(),
        "struct field `b.none` must not satisfy `ensures match r`"
    );

    // PoC 1b: returning a qualified call through a struct function field named `some`
    // must not be treated as `Option.some`.
    let call_return = r#"struct Helper {
  some: fn(str) -> Option[str]
}

fn make_big(_: str) -> Option[str] {
  .some("nonempty")
}

fn fake_some(h: Helper) -> r: Option[str]
  ensures match r {
    .some(x) { x.size == 0 }
    .none { true }
  }
{
  h.some("")
}

fn main() {
  _ = fake_some(Helper(some: make_big))
}
"#;
    assert!(
        check(call_return.as_bytes()).is_err(),
        "qualified call `h.some(\"\")` must not satisfy `ensures match r`"
    );

    // PoC 2: structural mismatch between `.some((before, rest))` and `.some(pair)`
    // must not fall through to outer locals named `before` and `rest`.
    let pattern_mismatch = r#"fn fake_tuple(s: str) -> r: Option[(str, str)]
  ensures match r {
    .some((before, rest)) { before.size == 0 and rest.size == 0 }
    .none { true }
  }
{
  before = ""
  rest = ""
  _ = before.size + rest.size
  pair = (s, s)
  .some(pair)
}

fn main() {
  _ = fake_tuple("nonempty")
}
"#;
    assert!(
        check(pattern_mismatch.as_bytes()).is_err(),
        "pattern mismatch `.some((before, rest))` against `.some(pair)` must not use outer locals"
    );

    // PoC 3: an earlier tuple binder `a` must not shadow an outer local `a`
    // referenced in a later tuple element of the returned payload.
    let tuple_shadow = r#"fn fake_swap(s: str) -> r: Option[(str, str)]
  ensures match r {
    .some((a, b)) { b.size == 0 }
    .none { true }
  }
{
  a = s
  .some(("", a))
}

fn main() {
  _ = fake_swap("nonempty")
}
"#;
    assert!(
        check(tuple_shadow.as_bytes()).is_err(),
        "tuple binder `a` must not shadow outer `a` in `.some((\"\", a))`"
    );

    // Positive sanity check: genuine qualified enum constructors still prove `ensures match`.
    let qualified_ok = r#"fn real_option(flag: bool) -> r: Option[str]
  ensures match r {
    .some(x) { x.size == 0 }
    .none { true }
  }
{
  if flag {
    Option.some("")
  } else {
    Option.none
  }
}

fn main() {
  _ = real_option(true)
}
"#;
    assert!(
        check(qualified_ok.as_bytes()).is_ok(),
        "genuine Option.some / Option.none must satisfy `ensures match r`"
    );
}

