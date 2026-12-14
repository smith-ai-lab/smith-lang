//! Properties and cases for the `is` pattern-matching predicate expression:
//! parity with `match v { p { true } _ { false } }`, nested enum/tuple/literal
//! patterns with `_` wildcards, `std.test.expect` pass and failure reporting,
//! comparison-level precedence (`not`, `and`, `or`, non-chaining), non-`Copy`
//! lending, total patterns (`_`, single-case enums), compile-time refusal of
//! variable bindings in `is` patterns, and native target parity.

use smith::scalar::{self, Outcome};
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "is_matches_four_line_match_for_generated_enum_values_and_patterns",
        is_matches_four_line_match_for_generated_enum_values_and_patterns,
    ),
    (
        "is_nested_cli_style_result_and_expect_failure_reporting",
        is_nested_cli_style_result_and_expect_failure_reporting,
    ),
    (
        "is_respects_comparison_precedence_and_refuses_chaining",
        is_respects_comparison_precedence_and_refuses_chaining,
    ),
    (
        "is_lends_non_copy_values_and_allows_total_patterns",
        is_lends_non_copy_values_and_allows_total_patterns,
    ),
    (
        "is_refuses_variable_bindings_in_patterns",
        is_refuses_variable_bindings_in_patterns,
    ),
];

pub const MACHINE: &[Test] = &[(
    "is_evaluates_identically_on_every_runnable_target",
    is_evaluates_identically_on_every_runnable_target,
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

/// For generated enum values `v` and binding-free patterns `p`, `v is p`
/// evaluates to the exact same `bool` as `match v { p { true } _ { false } }`.
fn is_matches_four_line_match_for_generated_enum_values_and_patterns() {
    let values = [
        "Result.ok(0)",
        "Result.ok(1)",
        "Result.ok(2)",
        "Result.err(.missing_required(\"name\"))",
        "Result.err(.unknown_flag(\"--bogus\"))",
        "Result.err(.help(\"usage\"))",
    ];
    let patterns = [
        ".ok(_)",
        ".ok(0)",
        ".ok(1)",
        ".err(_)",
        ".err(.missing_required(_))",
        ".err(.missing_required(\"name\"))",
        ".err(.unknown_flag(_))",
        ".err(.help(_))",
    ];
    let cases = |g: &mut Gen| (g.below(values.len()), g.below(patterns.len()));
    generate::check(1678, 25, cases, |&(vi, pi)| {
        let value = values[vi];
        let pattern = patterns[pi];
        let body = |expr: &str| {
            format!(
                "use std.console (Console, print)\n\n\
                 enum ParseErr {{\n  missing_required: str\n  unknown_flag: str\n  help: str\n}}\n\n\
                 fn test_val(v: Result[i32, ParseErr]) -> bool {{\n  {expr}\n}}\n\n\
                 fn main() <Console, Alloc> {{\n  v: Result[i32, ParseErr] = {value}\n  \
                 if test_val(v) {{ print(\"true\") }} else {{ print(\"false\") }}\n}}\n"
            )
        };
        let is_src = body(&format!("v is {pattern}"));
        let match_src = body(&format!(
            "match v {{\n    {pattern} {{ true }}\n    _ {{ false }}\n  }}"
        ));
        let got = run(&is_src);
        let expected = run(&match_src);
        assert_eq!(
            got, expected,
            "`v is {pattern}` differed from `match` for `{value}`"
        );
    });
}

/// `parse_args([]) is .err(.missing_required(_))` evaluates to `true`/`false`
/// as expected, and `try expect { ... }` compiles and reports the check text
/// cleanly when false.
fn is_nested_cli_style_result_and_expect_failure_reporting() {
    let source = r#"
use std.console (Console, print)
use std.test (Failed, expect)

enum ParseErr {
  missing_required: str
  unknown_flag: str
}

fn parse_args(args: List[str]) -> Result[str, ParseErr] {
  if args.size == 0 {
    .err(.missing_required("name"))
  } else if args[0] == "--ok" {
    .ok("Ada")
  } else {
    .err(.unknown_flag(args[0]))
  }
}

fn check_pass() -> Result[(), Failed] <Alloc> {
  try expect { parse_args([]) is .err(.missing_required(_)) }
  expect { parse_args(["--bogus"]) is .err(.unknown_flag(_)) }
}

fn check_fail() -> Result[(), Failed] <Alloc> {
  try expect { parse_args(["--ok"]) is .err(.missing_required(_)) }
  .ok(())
}

fn main() <Console, Alloc> {
  a = parse_args([]) is .err(.missing_required(_))
  b = parse_args(["--ok"]) is .err(.missing_required(_))
  print("{a} {b}")
  match check_pass() {
    .ok(()) { print("pass") }
    .err(_) { print("unexpected-fail") }
  }
  match check_fail() {
    .ok(()) { print("unexpected-pass") }
    .err(f) { print("failed:{f.check}") }
  }
}
"#;
    assert_eq!(
        run(source),
        says(&[
            "true false",
            "pass",
            "failed:parse_args([\"--ok\"]) is .err(.missing_required(_))",
        ])
    );
}

/// `is` binds at comparison precedence (tighter than `not`, `and`, `or`;
/// looser than arithmetic/calls/field-access) and refuses unparenthesized
/// chaining with comparisons or another `is`.
fn is_respects_comparison_precedence_and_refuses_chaining() {
    let source = r#"
use std.console (Console, print)

struct Boxed {
  opt: Option[i32]
}

fn main() <Console, Alloc> {
  a: Option[i32] = .some(2)
  b: Option[i32] = .none
  c: Result[i32, str] = .ok(5)
  bx = Boxed(opt: .some(3))
  p1 = not b is .some(_)
  p2 = not a is .none
  p3 = c is .ok(_) and a is .some(2)
  p4 = b is .some(_) or bx.opt is .some(3)
  p5 = 1 + 2 is 3
  p6 = (a is .some(_)) == true
  print("{p1} {p2} {p3} {p4} {p5} {p6}")
}
"#;
    assert_eq!(run(source), says(&["true true true true true true"]));

    for bad in [
        "fn f(a: Option[i32]) -> bool {\n  a is .some(_) == true\n}\nfn main() {}\n",
        "fn f(a: Option[i32]) -> bool {\n  a is .some(_) is true\n}\nfn main() {}\n",
        "fn f(a: i32, b: i32) -> bool {\n  a == b is true\n}\nfn main() {}\n",
    ] {
        let errs = check(bad.as_bytes()).expect_err("chained comparison with `is` must fail");
        assert!(
            errs.iter().any(|e| e.message.contains("parentheses")),
            "expected parentheses error for:\n{bad}\ngot: {errs:?}"
        );
    }
}

/// `is` lends non-`Copy` owned values without consuming them, and accepts
/// patterns that cover every value (`_`, single-case enums) without an
/// unreachable-arm error on the synthetic fallback.
fn is_lends_non_copy_values_and_allows_total_patterns() {
    let source = r#"
use std.console (Console, print)
use std.text as text

enum Only {
  one
}

fn main() <Console, Alloc> {
  mut t = text.new()
  text.append(mut t, "hello")
  opt: Option[text.Text] = .some(t)
  has_some = opt is .some(_)
  still_there = match opt {
    .some(s) { text.finish(take s) }
    .none { "" }
  }
  u = Only.one
  always1 = u is .one
  always2 = u is _
  print("{has_some} {still_there} {always1} {always2}")
}
"#;
    assert_eq!(run(source), says(&["true hello true true"]));
}

/// Variable bindings inside `is` patterns are refused at compile time.
fn is_refuses_variable_bindings_in_patterns() {
    let cases = [
        (
            "fn main() {\n  x: Option[i32] = .some(1)\n  _ = x is .some(v)\n}\n",
            "v",
        ),
        (
            "fn main() {\n  x: Option[i32] = .some(1)\n  _ = x is other\n}\n",
            "other",
        ),
        (
            "fn main() {\n  x: (i32, i32) = (1, 2)\n  _ = x is (1, y)\n}\n",
            "y",
        ),
        (
            "fn main() {\n  x: Option[i32] = .some(1)\n  _ = x is mut m\n}\n",
            "m",
        ),
        (
            "fn main() <Alloc> {\n  x: List[i32] = [1, 2]\n  _ = x is [first, _]\n}\n",
            "first",
        ),
        (
            "enum Inner { tag: str }\nfn main() {\n  x: Result[i32, Inner] = .err(.tag(\"a\"))\n  _ = x is .err(.tag(name))\n}\n",
            "name",
        ),
    ];
    for (src, bound) in cases {
        let errs = check(src.as_bytes()).expect_err("binding in `is` pattern must fail");
        assert!(
            errs.iter()
                .any(|e| e.message.contains("is") && e.message.contains(bound)),
            "expected `is` binding error mentioning `{bound}` for:\n{src}\ngot: {errs:?}"
        );
    }
}

/// `is` compiles and runs identically to the evaluator on every runnable target.
fn is_evaluates_identically_on_every_runnable_target() {
    let source = r#"
use std.console (Console, print)
use std.test (Failed, expect)

enum ParseErr {
  missing_required: str
  unknown_flag: str
}

enum Only {
  one
}

fn parse_args(args: List[str]) -> Result[str, ParseErr] {
  if args.size == 0 {
    .err(.missing_required("name"))
  } else {
    .ok(args[0])
  }
}

fn run_expect() -> Result[(), Failed] <Alloc> {
  try expect { parse_args([]) is .err(.missing_required(_)) }
  expect { parse_args(["ok"]) is .ok("ok") }
}

fn main() <Console, Alloc> {
  a = parse_args([]) is .err(.missing_required(_))
  b = not parse_args(["hi"]) is .err(_)
  c = (1, "x") is (1, "x") and not (1, "y") is (1, "x")
  d = Only.one is .one and Only.one is _
  ok = run_expect() is .ok(())
  print("{a} {b} {c} {d} {ok}")
}
"#;
    let expected = run(source);
    assert_eq!(expected, says(&["true true true true true"]));
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &expected);
    }
}
