//! Properties and cases for the `??` fallback operator over `Try`:
//! desugaring parity with `match Try.split(a) { .go(v) { v } .stop(_) { b } }`,
//! bare case literals (`.some`, `.none`, `.ok`, `.err`, `.go`, `.stop`),
//! right-associative chaining, precedence below `|>`, lazy RHS
//! evaluation, diverging `return`/`break` RHS, non-`Copy` ownership, and
//! compile-time refusal of non-`Try` left operands and incompatible right
//! operands.

use smith::scalar::{self, Outcome};
use smith::{check, compile, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "fallback_matches_try_split_desugaring_for_option_result_flow_and_custom_try",
        fallback_matches_try_split_desugaring_for_option_result_flow_and_custom_try,
    ),
    (
        "fallback_on_bare_case_literals_some_none_ok_err_go_stop",
        fallback_on_bare_case_literals_some_none_ok_err_go_stop,
    ),
    (
        "fallback_chains_right_associatively_and_respects_precedence",
        fallback_chains_right_associatively_and_respects_precedence,
    ),
    (
        "fallback_evaluates_right_hand_side_lazily_on_stop_only",
        fallback_evaluates_right_hand_side_lazily_on_stop_only,
    ),
    (
        "fallback_supports_diverging_return_and_break",
        fallback_supports_diverging_return_and_break,
    ),
    (
        "fallback_handles_non_copy_owned_values_and_arith_proofs",
        fallback_handles_non_copy_owned_values_and_arith_proofs,
    ),
    (
        "fallback_refuses_non_try_lhs_and_incompatible_rhs",
        fallback_refuses_non_try_lhs_and_incompatible_rhs,
    ),
];

pub const MACHINE: &[Test] = &[(
    "fallback_matches_try_split_on_every_runnable_target",
    fallback_matches_try_split_on_every_runnable_target,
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

/// For `Option`, `Result`, `Flow`, a same-type custom `Try`, and a
/// distinct-stop custom `Try`, `a ?? b` produces the exact same evaluator
/// output and compiled executable as `match Try.split(a) { .go(v) { v } .stop(_) { b } }`.
fn fallback_matches_try_split_desugaring_for_option_result_flow_and_custom_try() {
    let target = targets::any();
    let cases = |g: &mut Gen| {
        let family = g.below(5);
        let stops = g.below(2) == 0;
        let go_val = g.below(50) as u64;
        let fallback_val = 50 + g.below(50) as u64;
        (family, stops, go_val, fallback_val)
    };
    generate::check(1519, 25, cases, |&(family, stops, go_val, fallback_val)| {
        let (extra, ty, stop_ty, make_expr) = match family {
            0 => (
                "",
                "Option[u64]",
                "Option[u64]",
                if stops {
                    "Option.none".to_string()
                } else {
                    format!("Option.some({go_val})")
                },
            ),
            1 => (
                "",
                "Result[u64, str]",
                "Result[u64, str]",
                if stops {
                    "Result.err(\"bad\")".to_string()
                } else {
                    format!("Result.ok({go_val})")
                },
            ),
            2 => (
                "",
                "Flow[u64, str]",
                "Flow[u64, str]",
                if stops {
                    "Flow.stop(\"halt\")".to_string()
                } else {
                    format!("Flow.go({go_val})")
                },
            ),
            3 => (
                "enum Maybe {\n  some: u64\n  none\n}\n\n\
                 impl Try[Maybe, Maybe, u64] {\n  fn split(c: take Maybe) -> Flow[u64, Maybe] {\n    \
                 match c {\n      .some(x) { .go(x) }\n      .none { .stop(.none) }\n    }\n  }\n}\n\n",
                "Maybe",
                "Maybe",
                if stops {
                    "Maybe.none".to_string()
                } else {
                    format!("Maybe.some({go_val})")
                },
            ),
            _ => (
                "enum Gate {\n  open: u64\n  closed: str\n}\n\n\
                 struct GateStop {\n  reason: str\n}\n\n\
                 impl Try[Gate, GateStop, u64] {\n  fn split(c: take Gate) -> Flow[u64, GateStop] {\n    \
                 match c {\n      .open(x) { .go(x) }\n      .closed(r) { .stop(GateStop(reason: r)) }\n    }\n  }\n}\n\n",
                "Gate",
                "GateStop",
                if stops {
                    "Gate.closed(\"locked\")".to_string()
                } else {
                    format!("Gate.open({go_val})")
                },
            ),
        };

        let make_program = |body_expr: &str| {
            format!(
                "use std.console (Console, print)\n\n\
                 {extra}\
                 fn make() -> {ty} {{\n  {make_expr}\n}}\n\n\
                 fn fallback() -> u64 <Console> {{\n  print(\"rhs\")\n  {fallback_val}\n}}\n\n\
                 fn main() <Console, Alloc> {{\n  v = {body_expr}\n  print(\"{{v}}\")\n}}\n"
            )
        };

        let with_op = make_program("make() ?? fallback()");
        let with_match = make_program(&format!(
            "match Try[{ty}, {stop_ty}, u64].split(make()) {{\n    .go(v) {{ v }}\n    .stop(_) {{ fallback() }}\n  }}"
        ));

        let op_out = run(&with_op);
        let match_out = run(&with_match);
        assert_eq!(op_out, match_out, "evaluator mismatch:\n{with_op}");

        let expected_val = if stops { fallback_val } else { go_val };
        let expected_lines: Vec<String> = if stops {
            vec!["rhs".to_string(), expected_val.to_string()]
        } else {
            vec![expected_val.to_string()]
        };
        let refs: Vec<&str> = expected_lines.iter().map(String::as_str).collect();
        assert_eq!(op_out, says(&refs), "{with_op}");

        compile(with_op.as_bytes(), target)
            .unwrap_or_else(|e| panic!("compile failed: {e:?}\n{with_op}"));
    });
}

/// Bare case literals `.some(3) ?? 9`, `.none ?? 9`, `.ok(3) ?? 9`,
/// `.err("bad") ?? 9`, `.go(3) ?? 9`, and `.stop("bad") ?? 9` all typecheck
/// and evaluate to the expected values.
fn fallback_on_bare_case_literals_some_none_ok_err_go_stop() {
    let source = "\
use std.console (Console, print)

fn main() <Console, Alloc> {
  a = .some(3) ?? 9
  b = .none ?? 9
  c = .ok(3) ?? 9
  d = .err(\"bad\") ?? 9
  e = .go(3) ?? 9
  f = .stop(\"bad\") ?? 9
  g: u64 = .some(3) ?? 9
  h: u64 = .none ?? 9
  i: u64 = .ok(3) ?? 9
  j: u64 = .err(\"bad\") ?? 9
  print(\"{a} {b} {c} {d} {e} {f} {g} {h} {i} {j}\")
}
";
    assert_eq!(run(source), says(&["3 9 3 9 3 9 3 9 3 9"]));
}

/// `??` is right-associative (`first ?? second ?? default`), binds more loosely
/// than `|>`, `or`, `and`, and comparisons, and evaluates a right-hand `|>`
/// pipeline lazily.
fn fallback_chains_right_associatively_and_respects_precedence() {
    let source = "\
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)

fn double(x: u64) -> u64 {
  wrapping_mul(x, 2)
}

fn inc(x: u64) -> u64 {
  wrapping_add(x, 1)
}

fn check_even(x: u64) -> Option[u64] {
  if x % 2 == 0 { .some(x) } else { .none }
}

fn pick(a: Option[u64], b: Option[u64], d: u64) -> u64 {
  a ?? b ?? d
}

fn flag(a: Option[bool]) -> bool {
  a ?? false or true
}

fn flag_and(a: Option[bool]) -> bool {
  a ?? true and false
}

fn piped_or_return(x: u64) -> u64 {
  v = x |> inc() |> check_even() ?? return 99
  v
}

fn cached(hit: bool) -> Option[u64] <Console> {
  if hit { .some(42) } else { .none }
}

fn fresh() -> u64 <Console> {
  print(\"fresh\")
  5
}

fn parse_val(x: u64) -> u64 <Console> {
  print(\"parse\")
  double(x)
}

fn main() <Console, Alloc> {
  r1 = pick(.some(1), .some(2), 9)
  r2 = pick(.none, .some(2), 9)
  r3 = pick(.none, .none, 9)
  r4 = .none ?? .some(4) ?? 9
  r5 = .err(\"x\") ?? .ok(5) ?? 9
  zero: Option[u64] = .none
  eq0 = (zero ?? 0) == 0
  f1 = flag(.some(false))
  f2 = flag(.none)
  f3 = flag_and(.some(true))
  f4 = flag_and(.none)
  p1 = Option.none ?? 7 |> double()
  p2 = Option.some(6) ?? 7 |> double()
  p3 = 3 |> inc() |> check_even() ?? 0
  p4 = 2 |> inc() |> check_even() ?? 0
  p5 = piped_or_return(3)
  p6 = piped_or_return(2)
  c1 = cached(true) ?? fresh() |> parse_val()
  c2 = cached(false) ?? fresh() |> parse_val()
  print(\"{r1} {r2} {r3} {r4} {r5} {eq0} {f1} {f2} {f3} {f4} {p1} {p2} {p3} {p4} {p5} {p6} {c1} {c2}\")
}
";
    assert_eq!(
        run(source),
        says(&[
            "fresh",
            "parse",
            "1 2 9 4 5 true false true true false 14 6 4 0 4 99 42 10",
        ])
    );
}

/// On `a ?? side_effect()`, `side_effect()` runs if and only if `a` stops; in
/// a chain `a ?? b ?? c`, evaluation stops at the first `.go`.
fn fallback_evaluates_right_hand_side_lazily_on_stop_only() {
    let cases = |g: &mut Gen| (g.below(2) == 0, g.below(2) == 0);
    generate::check(1520, 8, cases, |&(a_ok, b_ok)| {
        let a_expr = if a_ok { "Option.some(1)" } else { "Option.none" };
        let b_expr = if b_ok { "Option.some(2)" } else { "Option.none" };
        let source = format!(
            "use std.console (Console, print)\n\n\
             fn step_a() -> Option[u64] <Console> {{\n  print(\"a\")\n  {a_expr}\n}}\n\n\
             fn step_b() -> Option[u64] <Console> {{\n  print(\"b\")\n  {b_expr}\n}}\n\n\
             fn step_c() -> u64 <Console> {{\n  print(\"c\")\n  3\n}}\n\n\
             fn main() <Console, Alloc> {{\n  v = step_a() ?? step_b() ?? step_c()\n  print(\"{{v}}\")\n}}\n"
        );
        let expected: Vec<&str> = if a_ok {
            vec!["a", "1"]
        } else if b_ok {
            vec!["a", "b", "2"]
        } else {
            vec!["a", "b", "c", "3"]
        };
        assert_eq!(run(&source), says(&expected), "{source}");
    });
}

/// Diverging right-hand sides (`return 0`, `return`, `break`) work naturally
/// with `??`.
fn fallback_supports_diverging_return_and_break() {
    let source = "\
use std.console (Console, print)
use std.int (wrapping_add)

fn unwrap_or_return(o: Option[u64]) -> u64 {
  x = o ?? return 99
  wrapping_add(x, 1)
}

fn chain_or_return(a: Option[u64], b: Option[u64]) -> u64 {
  x = a ?? b ?? return 77
  x
}

fn maybe_print(o: Option[u64]) <Console, Alloc> {
  x = o ?? return
  print(\"got {x}\")
}

fn sum_until_none(xs: List[Option[u64]]) -> u64 {
  mut total: u64 = 0
  loop i in 0..xs.size {
    v = xs[i] ?? break
    total = wrapping_add(total, v)
  }
  total
}

fn main() <Console, Alloc> {
  a = unwrap_or_return(.some(4))
  b = unwrap_or_return(.none)
  c = chain_or_return(.none, .some(8))
  d = chain_or_return(.none, .none)
  maybe_print(.none)
  maybe_print(.some(12))
  xs: List[Option[u64]] = [.some(10), .some(20), .none, .some(40)]
  s = sum_until_none(xs)
  print(\"{a} {b} {c} {d} {s}\")
}
";
    assert_eq!(run(source), says(&["got 12", "5 99 8 77 30"]));
}

/// Non-`Copy` values (`Option[List[u64]]`, `Result[Text, str]`,
/// `Result[u64, List[u64]]`) work without double-free or leak, and `??` works
/// with `arith` range proofs.
fn fallback_handles_non_copy_owned_values_and_arith_proofs() {
    let source = "\
use std.console (Console, print)
use std.text

fn make_list(present: bool) -> Option[List[u64]] <Alloc> {
  if present {
    xs: List[u64] = [10, 20, 30]
    .some(xs)
  } else {
    .none
  }
}

fn make_text(ok: bool) -> Result[text.Text, str] <Alloc> {
  if ok {
    mut t = text.new()
    text.append(mut t, \"hello\")
    .ok(t)
  } else {
    .err(\"missing\")
  }
}

fn make_err_list(ok: bool) -> Result[u64, List[u64]] <Alloc> {
  if ok {
    .ok(42)
  } else {
    e: List[u64] = [1, 2, 3]
    .err(e)
  }
}

fn bounded(o: Option[0..10]) -> 0..20 {
  v = o ?? 5
  v + 10
}

fn main() <Console, Alloc> {
  d1: List[u64] = [7, 8]
  l1 = make_list(true) ?? d1
  d2: List[u64] = [7, 8]
  l2 = make_list(false) ?? d2

  mut fb1 = text.new()
  text.append(mut fb1, \"fallback\")
  t1 = make_text(true) ?? fb1
  s1 = text.finish(take t1)

  mut fb2 = text.new()
  text.append(mut fb2, \"fallback\")
  t2 = make_text(false) ?? fb2
  s2 = text.finish(take t2)

  n1 = make_err_list(true) ?? 9
  n2 = make_err_list(false) ?? 9

  b1 = bounded(.some(3))
  b2 = bounded(.none)

  print(\"{l1.size} {l2.size} {s1} {s2} {n1} {n2} {b1} {b2}\")
}
";
    assert_eq!(
        run(source),
        says(&["3 2 hello fallback 42 9 13 15"])
    );
}

/// Using `??` on a left-hand type without `Try`, or with a non-diverging
/// right-hand type incompatible with `Go`, is refused at compile time.
fn fallback_refuses_non_try_lhs_and_incompatible_rhs() {
    let non_try_cases = [
        "fn main() -> u64 {\n  x: u64 = 42\n  x ?? 9\n}\n",
        "fn main() -> str {\n  \"hi\" ?? \"bye\"\n}\n",
        "struct Boxed { value: u64 }\nfn main() -> u64 {\n  b = Boxed(value: 1)\n  b ?? 9\n}\n",
    ];
    for source in non_try_cases {
        let errs = check(source.as_bytes()).expect_err(source);
        assert!(
            errs.iter().any(|e| e.message.contains("Try")),
            "expected error mentioning Try for:\n{source}\ngot: {errs:?}"
        );
    }

    let bad_rhs_cases = [
        "fn f(o: Option[u64]) -> u64 {\n  o ?? \"wrong\"\n}\nfn main() {\n  _ = f(.none)\n}\n",
        "fn f(r: Result[u64, str]) -> u64 {\n  r ?? true\n}\nfn main() {\n  _ = f(.err(\"e\"))\n}\n",
        "fn main() -> u64 {\n  .some(3) ?? \"bad\"\n}\n",
    ];
    for source in bad_rhs_cases {
        let errs = check(source.as_bytes()).expect_err(source);
        assert!(
            !errs.is_empty() && errs.iter().all(|e| !e.message.contains("dead code")),
            "expected type error for:\n{source}\ngot: {errs:?}"
        );
    }

    // Regression: an untyped `.err(payload) ?? rhs` where `payload` mutates a
    // local must check `rhs` against post-LHS facts (not stale pre-LHS facts),
    // so out-of-bounds indexing and violated `requires` are refused.
    let stale_fact_cases = [
        "\
fn main() {
  xs: List[u64] = [10]
  mut i: u64 = 0
  v = .err(if true { i = 5\n    0 } else { 0 }) ?? xs[i]
  _ = v
}
",
        "\
fn need_zero(x: u64) -> u64
  requires x == 0
{
  x
}

fn main() {
  mut x: u64 = 0
  v = .err(if true { x = 1\n    0 } else { 0 }) ?? need_zero(x)
  _ = v
}
",
    ];
    for source in stale_fact_cases {
        let errs = check(source.as_bytes()).expect_err(source);
        assert!(
            !errs.is_empty() && errs.iter().all(|e| !e.message.contains("dead code")),
            "expected arith/bounds refusal for:\n{source}\ngot: {errs:?}"
        );
    }
}

/// Runs `??` across `Option`, `Result`, `Flow`, custom `Try`, chaining,
/// laziness, diverging `return`/`break`, and non-`Copy` values on every
/// runnable native target and compares with the evaluator.
fn fallback_matches_try_split_on_every_runnable_target() {
    let source = "\
use std.console (Console, print)
use std.int (wrapping_add)
use std.text

enum Maybe {
  some: u64
  none
}

impl Try[Maybe, Maybe, u64] {
  fn split(c: take Maybe) -> Flow[u64, Maybe] {
    match c {
      .some(x) { .go(x) }
      .none { .stop(.none) }
    }
  }
}

fn rhs(tag: str, v: u64) -> u64 <Console, Alloc> {
  print(\"rhs:{tag}\")
  v
}

fn early(o: Option[u64]) -> u64 {
  x = o ?? return 55
  wrapping_add(x, 1)
}

fn loop_stop(xs: List[Option[u64]]) -> u64 {
  mut sum: u64 = 0
  loop i in 0..xs.size {
    v = xs[i] ?? break
    sum = wrapping_add(sum, v)
  }
  sum
}

fn main() <Console, Alloc> {
  a = .some(3) ?? rhs(\"a\", 9)
  b = .none ?? rhs(\"b\", 9)
  c = .ok(4) ?? rhs(\"c\", 9)
  d = .err(\"e\") ?? rhs(\"d\", 9)
  e = Flow.go(5) ?? rhs(\"e\", 9)
  f = Flow.stop(\"s\") ?? rhs(\"f\", 9)
  g = Maybe.some(6) ?? rhs(\"g\", 9)
  h = Maybe.none ?? rhs(\"h\", 9)
  ch = Option.none ?? Option.some(7) ?? rhs(\"ch\", 9)
  r1 = early(.some(10))
  r2 = early(.none)
  xs: List[Option[u64]] = [.some(2), .some(3), .none, .some(99)]
  ls = loop_stop(xs)
  mut t = text.new()
  text.append(mut t, \"ok\")
  res: Result[text.Text, str] = .ok(t)
  mut fb = text.new()
  text.append(mut fb, \"no\")
  s = text.finish(res ?? fb)
  print(\"{a} {b} {c} {d} {e} {f} {g} {h} {ch} {r1} {r2} {ls} {s}\")
}
";
    let expected = run(source);
    assert_eq!(
        expected,
        says(&[
            "rhs:b",
            "rhs:d",
            "rhs:f",
            "rhs:h",
            "3 9 4 9 5 9 6 9 7 11 55 5 ok",
        ])
    );
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &expected);
    }
}
