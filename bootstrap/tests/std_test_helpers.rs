//! `expect_ok`, `expect_err`, and `expect_close` in `std.test`.

use smith::{lower, scalar};

use crate::Test;
use crate::cli::{folder, smith, stderr};
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "expect_ok_and_expect_err_unwrap_and_report_failures_without_alloc",
        expect_ok_and_expect_err_unwrap_and_report_failures_without_alloc,
    ),
    (
        "expect_ok_and_expect_err_work_on_non_copy_types",
        expect_ok_and_expect_err_work_on_non_copy_types,
    ),
    (
        "expect_ok_and_expect_err_property_over_results",
        expect_ok_and_expect_err_property_over_results,
    ),
    (
        "expect_close_handles_f32_f64_literals_nan_inf_and_sides",
        expect_close_handles_f32_f64_literals_nan_inf_and_sides,
    ),
    (
        "smith_test_reports_expect_ok_expect_err_and_expect_close_failures",
        smith_test_reports_expect_ok_expect_err_and_expect_close_failures,
    ),
];

fn run_smith(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(
        out.status,
        0,
        "program exited with {}:\nstdout:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn expect_ok_and_expect_err_unwrap_and_report_failures_without_alloc() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect_err, expect_ok)

struct ParseErr {
  msg: str
}

impl Fmt[ParseErr] {
  fn fmt(value: ParseErr) -> str <Alloc> { "parse failed: {value.msg}" }
}

struct Opaque {
  code: i32
}

without Fmt for Opaque
without Repr for Opaque

// Notice: no <Alloc> effect on these test-like functions.
fn ok_pass() -> Result[i32, Failed] {
  r: Result[i32, ParseErr] = .ok(42)
  v = try expect_ok(r)
  .ok(v)
}

fn ok_fail() -> Result[i32, Failed] {
  r: Result[i32, ParseErr] = .err(ParseErr(msg: "missing --name"))
  v = try expect_ok(r)
  .ok(v)
}

fn err_pass() -> Result[ParseErr, Failed] {
  r: Result[Opaque, ParseErr] = .err(ParseErr(msg: "bad flag"))
  e = try expect_err(r)
  .ok(e)
}

fn err_fail() -> Result[ParseErr, Failed] {
  r: Result[Opaque, ParseErr] = .ok(Opaque(code: 7))
  e = try expect_err(r)
  .ok(e)
}

fn main() <Console, Alloc> {
  match ok_pass() {
    .ok(v) { print("ok_pass:{v}") }
    .err(f) { print("unexpected:{f.check}") }
  }
  match ok_fail() {
    .ok(_) { print("unexpected") }
    .err(f) { print("ok_fail:{f.check}") }
  }
  match err_pass() {
    .ok(e) { print("err_pass:{e.msg}") }
    .err(f) { print("unexpected:{f.check}") }
  }
  match err_fail() {
    .ok(_) { print("unexpected") }
    .err(f) { print("err_fail:{f.check}") }
  }
}
"#;
    let out = run_smith(source);
    assert!(out.contains("ok_pass:42\n"), "{out}");
    assert!(
        out.contains("ok_fail:") && out.contains("parse failed: missing --name"),
        "{out}"
    );
    assert!(out.contains("err_pass:bad flag\n"), "{out}");
    assert!(out.contains("err_fail:"), "{out}");
}

fn expect_ok_and_expect_err_work_on_non_copy_types() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect_err, expect_ok)

struct OwnedVal {
  n: i32
}

without Copy for OwnedVal

struct OwnedErr {
  code: i32
}

without Copy for OwnedErr

fn make_ok() -> Result[OwnedVal, OwnedErr] {
  .ok(OwnedVal(n: 99))
}

fn make_err() -> Result[OwnedVal, OwnedErr] {
  .err(OwnedErr(code: 404))
}

fn check_owned() -> Result[(), Failed] {
  v = try expect_ok(make_ok())
  if v.n != 99 {
    return .err(Failed(path: "", line: 0, column: 0, check: "wrong n", sides: .none))
  }
  e = try expect_err(make_err())
  if e.code != 404 {
    return .err(Failed(path: "", line: 0, column: 0, check: "wrong code", sides: .none))
  }
  // Also works with explicit `take` on a local non-Copy Result.
  local_ok = make_ok()
  v2 = try expect_ok(take local_ok)
  if v2.n != 99 {
    return .err(Failed(path: "", line: 0, column: 0, check: "wrong n2", sides: .none))
  }
  local_err = make_err()
  e2 = try expect_err(take local_err)
  if e2.code != 404 {
    return .err(Failed(path: "", line: 0, column: 0, check: "wrong code2", sides: .none))
  }
  .ok(())
}

fn main() <Console, Alloc> {
  match check_owned() {
    .ok(_) { print("owned_ok") }
    .err(f) { print("failed:{f.check}") }
  }
}
"#;
    let out = run_smith(source);
    assert_eq!(out, "owned_ok\n");
}

#[derive(Debug)]
struct ResultCase {
    is_ok: bool,
    val: i32,
    err: i32,
}

fn gen_result_case(g: &mut Gen) -> ResultCase {
    ResultCase {
        is_ok: g.one_in(2),
        val: g.below(200) as i32 - 100,
        err: g.below(200) as i32 - 100,
    }
}

fn expect_ok_and_expect_err_property_over_results() {
    generate::check(1685, 8, gen_result_case, |case| {
        let ctor = if case.is_ok {
            format!(".ok({})", case.val)
        } else {
            format!(".err({})", case.err)
        };
        let source = format!(
            r#"use std.console (Console, print)
use std.test (Failed, expect_err, expect_ok)

fn main() <Console, Alloc> {{
  r1: Result[i32, i32] = {ctor}
  r2: Result[i32, i32] = {ctor}
  match expect_ok(r1) {{
    .ok(v) {{ print("ok:{{v}}") }}
    .err(f) {{ print("ok_err:{{f.check}}") }}
  }}
  match expect_err(r2) {{
    .ok(e) {{ print("err:{{e}}") }}
    .err(_) {{ print("err_fail") }}
  }}
}}
"#
        );
        let out = run_smith(&source);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2, "{out}");
        if case.is_ok {
            assert_eq!(lines[0], format!("ok:{}", case.val), "{out}");
            assert_eq!(lines[1], "err_fail", "{out}");
        } else {
            assert!(
                lines[0].starts_with("ok_err:") && lines[0].contains(&case.err.to_string()),
                "{out}"
            );
            assert_eq!(lines[1], format!("err:{}", case.err), "{out}");
        }
    });
}

fn expect_close_handles_f32_f64_literals_nan_inf_and_sides() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect_close)

// Notice: no <Alloc> effect on these check functions.
fn check_f32_pass(a: f32, b: f32) -> Result[(), Failed] {
  try expect_close(a, b, tol: 0.0001)
  expect_close(a, 1.5, tol: 0.001)
}

fn check_f64_pass(a: f64, b: f64) -> Result[(), Failed] {
  try expect_close(a, b, tol: 0.0001)
  expect_close(a, 2.5, tol: 0.001)
}

fn check_f32_fail(a: f32, b: f32) -> Result[(), Failed] {
  expect_close(a, b, tol: 0.0001)
}

fn check_f64_fail(a: f64, b: f64) -> Result[(), Failed] {
  expect_close(a, b, tol: 0.0001)
}

fn is_ok(r: Result[(), Failed]) -> bool {
  match r {
    .ok(_) { true }
    .err(_) { false }
  }
}

fn main() <Console, Alloc> {
  a32: f32 = 1.50005
  b32: f32 = 1.5
  a64: f64 = 2.50005
  b64: f64 = 2.5

  print("f32_pass:{is_ok(check_f32_pass(a32, b32))}")
  print("f64_pass:{is_ok(check_f64_pass(a64, b64))}")

  // Exact zero / negative zero
  neg_zero_32: f32 = -0.0
  pos_zero_32: f32 = 0.0
  print("zero_32:{is_ok(expect_close(neg_zero_32, pos_zero_32, tol: 0.0))}")

  // NaN always fails (actual, expected, tol) for both f32 and f64
  zero32: f32 = 0.0
  nan32: f32 = zero32 / zero32
  inf32: f32 = 1.0 / zero32
  ninf32: f32 = -1.0 / zero32
  print("nan32_a:{is_ok(expect_close(nan32, 1.0, tol: 0.0001))}")
  print("nan32_b:{is_ok(expect_close(1.0, nan32, tol: 0.0001))}")
  print("nan32_both:{is_ok(expect_close(nan32, nan32, tol: 0.0001))}")
  print("nan32_tol:{is_ok(expect_close(1.0, 1.0, tol: nan32))}")
  print("neg_tol_32:{is_ok(expect_close(1.0, 1.0, tol: -0.0001))}")
  print("inf32_same:{is_ok(expect_close(inf32, inf32, tol: 0.0001))}")
  print("ninf32_same:{is_ok(expect_close(ninf32, ninf32, tol: 0.0001))}")
  print("inf32_opp:{is_ok(expect_close(inf32, ninf32, tol: 0.0001))}")
  print("inf32_fin:{is_ok(expect_close(1.0, inf32, tol: 0.0001))}")

  zero64: f64 = 0.0
  nan64: f64 = zero64 / zero64
  inf64: f64 = 1.0 / zero64
  ninf64: f64 = -1.0 / zero64
  print("nan64_a:{is_ok(expect_close(nan64, 1.0, tol: 0.0001))}")
  print("nan64_b:{is_ok(expect_close(1.0, nan64, tol: 0.0001))}")
  print("nan64_tol:{is_ok(expect_close(1.0, 1.0, tol: nan64))}")
  print("neg_tol_64:{is_ok(expect_close(1.0, 1.0, tol: -0.0001))}")
  print("inf64_same:{is_ok(expect_close(inf64, inf64, tol: 0.0001))}")
  print("inf64_opp:{is_ok(expect_close(inf64, ninf64, tol: 0.0001))}")
  print("inf64_fin:{is_ok(expect_close(1.0, inf64, tol: 0.0001))}")

  // Failure sides report actual and expected
  match check_f32_fail(1.25, 2.5) {
    .ok(_) { print("unexpected") }
    .err(f) {
      match f.sides {
        .some(s) { print("f32_sides:{s.left}|{s.right}") }
        .none { print("f32_sides:none") }
      }
    }
  }
  match check_f64_fail(3.25, 4.5) {
    .ok(_) { print("unexpected") }
    .err(f) {
      match f.sides {
        .some(s) { print("f64_sides:{s.left}|{s.right}") }
        .none { print("f64_sides:none") }
      }
    }
  }
}
"#;
    let out = run_smith(source);
    for expected_line in [
        "f32_pass:true",
        "f64_pass:true",
        "zero_32:true",
        "nan32_a:false",
        "nan32_b:false",
        "nan32_both:false",
        "nan32_tol:false",
        "neg_tol_32:false",
        "inf32_same:true",
        "ninf32_same:true",
        "inf32_opp:false",
        "inf32_fin:false",
        "nan64_a:false",
        "nan64_b:false",
        "nan64_tol:false",
        "neg_tol_64:false",
        "inf64_same:true",
        "inf64_opp:false",
        "inf64_fin:false",
        "f32_sides:1.25|2.5",
        "f64_sides:3.25|4.5",
    ] {
        assert!(
            out.lines().any(|l| l == expected_line),
            "missing `{expected_line}` in:\n{out}"
        );
    }
}

fn smith_test_reports_expect_ok_expect_err_and_expect_close_failures() {
    let dir = folder("std_test_helpers_runner");
    std::fs::write(
        dir.join("helpers_test.smith"),
        r#"use std.test (Failed, expect_close, expect_err, expect_ok)

fn test_pass_all() -> Result[(), Failed] {
  ok_r: Result[i32, str] = .ok(7)
  v = try expect_ok(ok_r)
  err_r: Result[i32, str] = .err("boom")
  _e = try expect_err(err_r)
  x: f32 = 1.00001
  try expect_close(x, 1.0, tol: 0.0001)
  if v == 7 { .ok(()) } else { .err(Failed(path: "", line: 0, column: 0, check: "v", sides: .none)) }
}

fn test_fail_ok() -> Result[(), Failed] {
  r: Result[i32, str] = .err("missing flag")
  _ = try expect_ok(r)
  .ok(())
}

fn test_fail_close() -> Result[(), Failed] {
  expect_close(1.25, 2.5, tol: 0.001)
}
"#,
    )
    .unwrap();

    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(1), "{}", stderr(&ran));
    let out = String::from_utf8_lossy(&ran.stdout);
    let err = stderr(&ran);
    assert!(out.contains("passed helpers_test.smith test_pass_all"), "{out}");
    assert!(out.contains("failed helpers_test.smith test_fail_ok"), "{out}");
    assert!(
        out.contains("failed helpers_test.smith test_fail_close"),
        "{out}"
    );
    assert!(err.contains("missing flag"), "{err}");
    assert!(err.contains("1.25") && err.contains("2.5"), "{err}");
}
