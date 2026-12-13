//! Unsuffixed float literals infer `f32` in comparisons (all six operators,
//! both operand orders, and unary `-`), inside `expect { ... }`, and in tuple
//! or `Convert.convert(...)` arguments, without implicit widening between
//! `f32` and `f64`.

use smith::{check, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "f32_comparisons_infer_float_literals_in_normal_code_and_expect",
        f32_comparisons_infer_float_literals_in_normal_code_and_expect,
    ),
    (
        "f32_expect_failure_reports_both_sides_with_float_literal",
        f32_expect_failure_reports_both_sides_with_float_literal,
    ),
    (
        "convert_tuple_arguments_infer_f32_literals_without_temp_binding",
        convert_tuple_arguments_infer_f32_literals_without_temp_binding,
    ),
    (
        "f32_and_f64_are_still_refused_without_implicit_widening",
        f32_and_f64_are_still_refused_without_implicit_widening,
    ),
];

fn f32_comparisons_infer_float_literals_in_normal_code_and_expect() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect)

fn check_all(x: f32) -> Result[(), Failed] {
  // Normal comparisons: all 6 operators, both orders, unary minus.
  a = x == 1.5 and x != 0.0 and x < 2.0 and x <= 1.5 and x > 0.0 and x >= 1.5
  b = 1.5 == x and 0.0 != x and 0.0 < x and 1.5 <= x and 2.0 > x and 1.5 >= x
  c = x > -1.0 and -1.0 < x and x > -(1.0) and -(1.0) < x
  try expect { a and b and c }

  // Compound expression inside expect.
  try expect { x > 0.0 and x < 2.0 }

  // Direct comparisons inside expect: all 6 operators, both orders, unary minus.
  try expect { x == 1.5 }
  try expect { x != 0.0 }
  try expect { x < 2.0 }
  try expect { x <= 1.5 }
  try expect { x > 0.0 }
  try expect { x >= 1.5 }
  try expect { 1.5 == x }
  try expect { 0.0 != x }
  try expect { 0.0 < x }
  try expect { 1.5 <= x }
  try expect { 2.0 > x }
  try expect { 1.5 >= x }
  try expect { x > -1.0 }
  try expect { -1.0 < x }
  try expect { x > -(1.0) }
  expect { -(1.0) < x }
}

fn main() <Console, Alloc> {
  x: f32 = 1.5
  match check_all(x) {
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

fn f32_expect_failure_reports_both_sides_with_float_literal() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect)

fn fail_right(x: f32) -> Result[(), Failed] {
  expect { x > 2.0 }
}

fn fail_left(x: f32) -> Result[(), Failed] {
  expect { 2.0 < x }
}

fn main() <Console, Alloc> {
  x: f32 = 1.5
  match fail_right(x) {
    .ok(_) { print("unexpected") }
    .err(f) {
      match f.sides {
        .some(s) { print("r:{s.left}|{s.right}") }
        .none { print("none") }
      }
    }
  }
  match fail_left(x) {
    .ok(_) { print("unexpected") }
    .err(f) {
      match f.sides {
        .some(s) { print("l:{s.left}|{s.right}") }
        .none { print("none") }
      }
    }
  }
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(out.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "r:1.5|2.0\nl:2.0|1.5\n"
    );
}

fn convert_tuple_arguments_infer_f32_literals_without_temp_binding() {
    let source = r#"use std.console (Console, print)
use std.gpu (Vec2, Vec3, Vec4, vec2, vec3)

fn to_clip(scaled: Vec2) -> Vec4 {
  clip: Vec4 = Convert.convert((scaled, 0.0, 1.0))
  clip
}

fn to_rgba(color: Vec3) -> Vec4 {
  Convert.convert((color, 1.0))
}

fn main() <Console, Alloc> {
  c1 = to_clip(vec2(0.5, -0.25))
  c2 = to_rgba(vec3(0.2, 0.4, 0.6))
  print("{c1.x},{c1.y},{c1.z},{c1.w}|{c2.x},{c2.y},{c2.z},{c2.w}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(out.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "0.5,-0.25,0.0,1.0|0.2,0.4,0.6,1.0\n"
    );
}

fn f32_and_f64_are_still_refused_without_implicit_widening() {
    let cases = [
        // Comparing f32 with f64 in normal code.
        "fn bad(x: f32, y: f64) -> bool { x > y }\n",
        "fn bad(x: f32, y: f64) -> bool { x == y }\n",
        // Comparing f32 with f64 inside expect.
        "use std.test (Failed, expect)\nfn bad(x: f32, y: f64) -> Result[(), Failed] { expect { x > y } }\n",
        // Float literal overflowing f32 is refused when compared with f32.
        "fn bad(x: f32) -> bool { x > 1e39 }\n",
        "use std.test (Failed, expect)\nfn bad(x: f32) -> Result[(), Failed] { expect { x > 1e39 } }\n",
        // Convert.convert with an f64 value in a tuple expecting f32 is refused.
        "use std.gpu (Vec2, Vec4)\nfn bad(s: Vec2, w: f64) -> Vec4 { Convert.convert((s, 0.0, w)) }\n",
    ];
    for src in cases {
        let errs = check(src.as_bytes()).unwrap_err();
        assert!(
            !errs.is_empty(),
            "expected compile error for:\n{src}"
        );
    }
}
