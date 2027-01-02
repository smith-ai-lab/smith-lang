//! Bidirectional enum shorthand and generic enum variant inference on both
//! sides of `==` and `!=`, both in normal expressions and inside `expect { ... }`,
//! including `Option`, `Result`, custom generic and non-generic enums,
//! failure side reporting, mismatch/unconstrained refusal, and leak-free drop
//! safety under `poison_freed` + bounded memory.

use smith::scalar::handler;
use smith::{check, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "enum_eq_bidirectional_in_expressions_and_expect",
        enum_eq_bidirectional_in_expressions_and_expect,
    ),
    (
        "enum_eq_expect_failure_reports_both_sides",
        enum_eq_expect_failure_reports_both_sides,
    ),
    (
        "enum_eq_refuses_mismatched_and_unconstrained",
        enum_eq_refuses_mismatched_and_unconstrained,
    ),
    (
        "enum_eq_temporary_payload_drops_without_leak_or_uaf",
        enum_eq_temporary_payload_drops_without_leak_or_uaf,
    ),
];

fn enum_eq_bidirectional_in_expressions_and_expect() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect)

enum Color {
  red
  blue
}

enum Boxed[T] {
  empty
  full: T
}

fn no_int() -> Option[Int] { .none }

fn some_int() -> Option[Int] { .some(42) }

fn some_f32() -> Option[f32] { .some(1.5) }

fn some_list() -> Option[List[Int]] <Alloc> { .some([1, 2]) }

fn nested_opt() -> Option[Option[Int]] { .some(.none) }

fn ok_res() -> Result[Int, str] { .ok(1) }

fn err_res() -> Result[Int, str] { .err("bad") }

fn get_color() -> Color { .red }

fn empty_box() -> Boxed[Int] { .empty }

fn full_box() -> Boxed[Int] { .full(7) }

fn check_all() -> Result[(), Failed] <Alloc> {
  opt_none = no_int()
  opt_some = some_int()
  res_ok = ok_res()
  res_err = err_res()
  c = get_color()
  b_empty = empty_box()
  b_full = full_box()

  // Option: RHS shorthand & qualified variants (bindings and calls).
  a1 = opt_none == .none
  a2 = opt_some != .none
  a3 = no_int() == .none
  a4 = no_int() == Option.none
  a5 = opt_none == Option.none
  a6 = opt_some == .some(42)
  a7 = some_int() == .some(42)
  a8 = opt_some == Option.some(42)
  a9 = some_int() == Option.some(42)
  a10 = some_f32() == .some(1.5)
  a11 = some_list() == .some([1, 2])
  a12 = some_list() != .some([])
  a13 = nested_opt() == .some(.none)

  // Option: LHS shorthand & qualified variants (bindings and calls).
  b1 = .none == opt_none
  b2 = .none != opt_some
  b3 = .none == no_int()
  b4 = Option.none == no_int()
  b5 = Option.none == opt_none
  b6 = .some(42) == opt_some
  b7 = .some(42) == some_int()
  b8 = Option.some(42) == opt_some
  b9 = Option.some(42) == some_int()
  b10 = .some(1.5) == some_f32()
  b11 = .some([1, 2]) == some_list()
  b12 = .some([]) != some_list()
  b13 = .some(.none) == nested_opt()

  // Result: both sides, shorthand & qualified.
  r1 = res_ok == .ok(1)
  r2 = .ok(1) == res_ok
  r3 = res_err == .err("bad")
  r4 = .err("bad") == res_err
  r5 = ok_res() == Result.ok(1)
  r6 = Result.ok(1) == ok_res()
  r7 = err_res() == Result.err("bad")
  r8 = Result.err("bad") == err_res()
  r9 = ok_res() != .err("bad")
  r10 = .err("bad") != ok_res()

  // Custom non-generic and generic enums, both orders.
  c1 = c == .red
  c2 = .red == c
  c3 = get_color() == .red
  c4 = .red == get_color()
  c5 = Color.red == .red
  c6 = .red == Color.red
  c7 = Color.red == Color.red
  c8 = b_empty == .empty
  c9 = .empty == b_empty
  c10 = empty_box() == Boxed.empty
  c11 = Boxed.empty == empty_box()
  c12 = b_full == .full(7)
  c13 = .full(7) == b_full
  c14 = full_box() == Boxed.full(7)
  c15 = Boxed.full(7) == full_box()

  // Qualified + shorthand peer.
  q1 = Option.some("a") == .some("a")
  q2 = .none != Option.some("a")

  try expect { a1 and a2 and a3 and a4 and a5 and a6 and a7 and a8 and a9 and a10 and a11 and a12 and a13 }
  try expect { b1 and b2 and b3 and b4 and b5 and b6 and b7 and b8 and b9 and b10 and b11 and b12 and b13 }
  try expect { r1 and r2 and r3 and r4 and r5 and r6 and r7 and r8 and r9 and r10 }
  try expect { c1 and c2 and c3 and c4 and c5 and c6 and c7 and c8 and c9 and c10 and c11 and c12 and c13 and c14 and c15 }
  try expect { q1 and q2 }

  // Direct comparisons inside expect { ... } in both orders.
  try expect { no_int() == .none }
  try expect { .none == no_int() }
  try expect { no_int() == Option.none }
  try expect { Option.none == no_int() }
  try expect { some_int() != .none }
  try expect { .none != some_int() }
  try expect { some_int() == .some(42) }
  try expect { .some(42) == some_int() }
  try expect { some_int() == Option.some(42) }
  try expect { Option.some(42) == some_int() }
  try expect { ok_res() == .ok(1) }
  try expect { .ok(1) == ok_res() }
  try expect { err_res() == .err("bad") }
  try expect { .err("bad") == err_res() }
  try expect { ok_res() == Result.ok(1) }
  try expect { Result.ok(1) == ok_res() }
  try expect { get_color() == .red }
  try expect { .red == get_color() }
  try expect { empty_box() == .empty }
  try expect { .empty == empty_box() }
  try expect { full_box() == .full(7) }
  try expect { .full(7) == full_box() }
  try expect { full_box() == Boxed.full(7) }
  expect { Boxed.full(7) == full_box() }
}

fn main() <Console, Alloc> {
  match check_all() {
    .ok(_) { print("ok") }
    .err(f) { print("err: {f.check}") }
  }
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n");
}

fn enum_eq_expect_failure_reports_both_sides() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect)

fn some_int() -> Option[Int] { .some(42) }

fn ok_res() -> Result[Int, str] { .ok(1) }

fn fail_rhs_none() -> Result[(), Failed] <Alloc> {
  expect { some_int() == .none }
}

fn fail_lhs_none() -> Result[(), Failed] <Alloc> {
  expect { .none == some_int() }
}

fn fail_rhs_qual() -> Result[(), Failed] <Alloc> {
  expect { some_int() == Option.none }
}

fn fail_ne_some() -> Result[(), Failed] <Alloc> {
  expect { some_int() != .some(42) }
}

fn fail_lhs_some() -> Result[(), Failed] <Alloc> {
  expect { .some(7) == some_int() }
}

fn fail_res_err() -> Result[(), Failed] <Alloc> {
  expect { ok_res() == .err("bad") }
}

fn show(tag: str, r: Result[(), Failed]) <Console, Alloc> {
  match r {
    .ok(_) { print("{tag}:unexpected") }
    .err(f) {
      match f.sides {
        .some(s) { print("{tag}:{s.left}|{s.right}") }
        .none { print("{tag}:none") }
      }
    }
  }
}

fn main() <Console, Alloc> {
  show("rn", fail_rhs_none())
  show("ln", fail_lhs_none())
  show("rq", fail_rhs_qual())
  show("ne", fail_ne_some())
  show("ls", fail_lhs_some())
  show("re", fail_res_err())
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(out.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "rn:.some(42)|.none\nln:.none|.some(42)\nrq:.some(42)|.none\nne:.some(42)|.some(42)\nls:.some(7)|.some(42)\nre:.ok(1)|.err(\"bad\")\n"
    );
}

fn enum_eq_refuses_mismatched_and_unconstrained() {
    let cases = [
        // Wrong variant name on RHS.
        r#"fn main() {
  opt: Option[Int] = .none
  _ = opt == .err("x")
}
"#,
        // Wrong variant name on LHS.
        r#"fn main() {
  opt: Option[Int] = .none
  _ = .err("x") == opt
}
"#,
        // Wrong payload type on RHS.
        r#"fn main() {
  opt: Option[Int] = .some(1)
  _ = opt == .some("wrong")
}
"#,
        // Wrong payload type on LHS.
        r#"fn main() {
  opt: Option[Int] = .some(1)
  _ = .some("wrong") == opt
}
"#,
        // Wrong payload type with qualified variant.
        r#"fn main() {
  opt: Option[Int] = .some(1)
  _ = opt == Option.some("wrong")
}
"#,
        // Different enum on RHS.
        r#"fn main() {
  opt: Option[Int] = .some(1)
  _ = opt == Result.ok(1)
}
"#,
        // Both sides unconstrained shorthand.
        r#"fn main() {
  _ = .none == .none
}
"#,
        // Both sides unconstrained generic qualified variant.
        r#"fn main() {
  _ = Option.none == Option.none
}
"#,
        // Unconstrained shorthand and unconstrained generic qualified variant.
        r#"fn main() {
  _ = .none == Option.none
}
"#,
        // Wrong variant inside expect.
        r#"use std.test (expect)

fn main() <Alloc> {
  opt: Option[Int] = .none
  _ = expect { opt == .err("x") }
}
"#,
        // Wrong payload inside expect.
        r#"use std.test (expect)

fn main() <Alloc> {
  opt: Option[Int] = .some(1)
  _ = expect { opt == .some("wrong") }
}
"#,
        // Both sides unconstrained inside expect.
        r#"use std.test (expect)

fn main() <Alloc> {
  _ = expect { .none == .none }
}
"#,
    ];

    for (idx, source) in cases.iter().enumerate() {
        let result = check(source.as_bytes());
        assert!(
            result.is_err(),
            "case {idx} should be refused:\n{source}"
        );
    }
}

fn enum_eq_temporary_payload_drops_without_leak_or_uaf() {
    let program_for = |rounds: u64| {
        format!(
            r#"use std.console (Console, print)
use std.int (wrapping_add)

fn some_rows() -> Option[List[Int]] <Alloc> {{ .some([3, 4, 3, 5, 6, 7]) }}

fn ok_rows() -> Result[List[Int], str] <Alloc> {{ .ok([1, 2, 3, 4]) }}

fn main() <Console, Alloc> {{
  mut hits: u64 = 0
  loop _ in 0..{rounds} {{
    if some_rows() == .some([3, 4, 3, 5, 6, 7]) {{ hits = wrapping_add(hits, 1) }}
    if .some([3, 4, 3, 5, 6, 7]) == some_rows() {{ hits = wrapping_add(hits, 1) }}
    if some_rows() != .none {{ hits = wrapping_add(hits, 1) }}
    if .none != some_rows() {{ hits = wrapping_add(hits, 1) }}
    if some_rows() == Option.some([3, 4, 3, 5, 6, 7]) {{ hits = wrapping_add(hits, 1) }}
    if Option.some([3, 4, 3, 5, 6, 7]) == some_rows() {{ hits = wrapping_add(hits, 1) }}
    if ok_rows() == .ok([1, 2, 3, 4]) {{ hits = wrapping_add(hits, 1) }}
    if .ok([1, 2, 3, 4]) == ok_rows() {{ hits = wrapping_add(hits, 1) }}
  }}
  print("{{hits}}")
}}
"#
        )
    };

    let run_checked = |rounds: u64| -> (Vec<u8>, usize) {
        let source = program_for(rounds);
        let mut program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(scalar::check(&program), Ok(()));
        let (plain, peak) = scalar::run_peak_memory(&program, usize::MAX);
        assert_eq!(plain.status, 0);
        handler::poison_freed(&mut program);
        assert_eq!(scalar::check(&program), Ok(()));
        let (poisoned, _) = scalar::run_poisoning_freed_frames(&program, usize::MAX);
        assert_eq!(poisoned.status, 0);
        assert_eq!(poisoned.stdout, plain.stdout);
        (plain.stdout, peak)
    };

    let (out_small, peak_small) = run_checked(5);
    let (out_large, peak_large) = run_checked(60);
    assert_eq!(String::from_utf8_lossy(&out_small), "40\n");
    assert_eq!(String::from_utf8_lossy(&out_large), "480\n");
    assert!(
        peak_large <= peak_small * 2 + 4096,
        "temporary enum payloads in ==/!= leaked memory across loop rounds: small={peak_small}B, large={peak_large}B"
    );
}
