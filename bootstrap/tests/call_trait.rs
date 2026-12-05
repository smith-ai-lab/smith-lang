//! Tests for the prelude `Call` trait: invoking callable structs as `value(arg)`,
//! field calls, multi-argument tuple calls, `std.autodiff` integration, effect and
//! ownership checking, and refusal on non-`Call` types.

use smith::core::{Callee, Kind, Operator};
use smith::scalar::{self, Outcome};
use smith::{check, core_terms, lower};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "linear_struct_call_matches_explicit_call_trait",
        linear_struct_call_matches_explicit_call_trait,
    ),
    (
        "field_call_and_tuple_arguments",
        field_call_and_tuple_arguments,
    ),
    (
        "autodiff_value_and_grad_steps_into_call_trait",
        autodiff_value_and_grad_steps_into_call_trait,
    ),
    (
        "call_trait_effect_and_ownership_checking",
        call_trait_effect_and_ownership_checking,
    ),
    (
        "calling_non_call_struct_refused_naming_type",
        calling_non_call_struct_refused_naming_type,
    ),
    (
        "call_trait_lowers_to_core_terms",
        call_trait_lowers_to_core_terms,
    ),
];

fn eval_output(source: &str) -> String {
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
    let Outcome { stdout, status } = scalar::run(&program);
    assert_eq!(status, 0, "expected exit status 0");
    String::from_utf8(stdout).expect("utf8 output")
}

fn assert_approx(got: f64, expected: f64, label: &str) {
    assert!(
        (got - expected).abs() < 1e-6,
        "{label}: got {got}, expected {expected}"
    );
}

fn linear_struct_call_matches_explicit_call_trait() {
    let source = r#"use std.console (Console, print)

struct Linear {
  w: f64
  b: f64
}

impl Call[Linear, f64, f64] {
  fn call(f: Linear, arg: f64) -> f64 {
    f.w * arg + f.b
  }
}

struct Linear32 {
  w: f32
  b: f32
}

impl Call[Linear32, f32, f32] {
  fn call(f: Linear32, arg: f32) -> f32 {
    f.w * arg + f.b
  }
}

fn make_linear() -> Linear {
  Linear(w: 3.0, b: 2.0)
}

fn apply[F, A, R](f: F, x: A) -> R
  requires Call[F, A, R]
{
  f(x)
}

fn main() <Console, Alloc> {
  layer = Linear(w: 2.5, b: 1.5)
  a = layer(4.0)
  b = Call.call(layer, 4.0)
  c = make_linear()(5.0)
  d = apply(layer, 4.0)
  l32 = Linear32(w: 2.0, b: 3.0)
  e = l32(4.0)
  print("{a}")
  print("{b}")
  print("{c}")
  print("{d}")
  print("{e}")
}
"#;
    let out = eval_output(source);
    let vals: Vec<f64> = out
        .lines()
        .map(|l| l.trim().parse::<f64>().expect("float"))
        .collect();
    assert_eq!(vals.len(), 5, "output:\n{out}");
    assert_approx(vals[0], 11.5, "layer(4.0)");
    assert_approx(vals[1], 11.5, "Call.call(layer, 4.0)");
    assert_approx(vals[2], 17.0, "make_linear()(5.0)");
    assert_approx(vals[3], 11.5, "apply(layer, 4.0)");
    assert_approx(vals[4], 11.0, "l32(4.0)");
}

fn field_call_and_tuple_arguments() {
    let source = r#"use std.console (Console, print)

struct Linear {
  w: f64
  b: f64
}

impl Call[Linear, f64, f64] {
  fn call(f: Linear, arg: f64) -> f64 {
    f.w * arg + f.b
  }
}

struct Net {
  layer: Linear
}

struct Outer {
  net: Net
}

struct Adder {
  bias: 0..1000
}

impl Call[Adder, (0..1000, 0..1000), 0..3000] {
  fn call(f: Adder, arg: (0..1000, 0..1000)) -> 0..3000 {
    (x, y) = arg
    f.bias + x + y
  }
}

struct Constant {
  value: i64
}

impl Call[Constant, (), i64] {
  fn call(f: Constant, arg: ()) -> i64 {
    f.value
  }
}

fn plain_double(x: 0..1000) -> 0..2000 { x + x }

fn run_fn(f: fn(0..1000) -> 0..2000, x: 0..1000) -> 0..2000 { f(x) }

fn main() <Console, Alloc> {
  net = Net(layer: Linear(w: 2.0, b: 1.0))
  outer = Outer(net: net)
  r1 = net.layer(3.0)
  r2 = outer.net.layer(4.0)
  adder = Adder(bias: 10)
  s1 = adder((3, 4))
  s2 = adder(3, 4)
  pair: (0..1000, 0..1000) = (3, 4)
  s3 = Call.call(adder, pair)
  c = Constant(value: 42)
  z = c()
  p = plain_double(5)
  q = run_fn(plain_double, 6)
  print("{r1}")
  print("{r2}")
  print("{s1} {s2} {s3} {z} {p} {q}")
}
"#;
    let out = eval_output(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "output:\n{out}");
    assert_approx(lines[0].trim().parse().expect("f64"), 7.0, "net.layer(3.0)");
    assert_approx(
        lines[1].trim().parse().expect("f64"),
        9.0,
        "outer.net.layer(4.0)",
    );
    assert_eq!(lines[2].trim(), "17 17 17 42 10 12");
}

fn autodiff_value_and_grad_steps_into_call_trait() {
    let source = r#"use std.console (Console, print)
use std.autodiff (value_and_grad)

struct Linear {
  w: f64
  b: f64
}

impl Call[Linear, f64, f64] {
  fn call(f: Linear, arg: f64) -> f64 {
    f.w * arg + f.b
  }
}

struct TwoLayer {
  l1: Linear
  l2: Linear
}

impl Call[TwoLayer, f64, f64] {
  fn call(f: TwoLayer, arg: f64) -> f64 {
    h = f.l1(arg)
    f.l2(h)
  }
}

fn main() <Console, Alloc> {
  layer = Linear(w: 2.0, b: 1.0)
  x = 3.0
  y = 10.0
  (loss, g) = value_and_grad(layer) { m ->
    err = m(x) - y
    err * err
  }
  // m(3.0) = 2*3 + 1 = 7, err = -3, loss = 9
  // d(loss)/dw = 2 * (-3) * 3 = -18, d(loss)/db = 2 * (-3) * 1 = -6
  print("{loss}")
  print("{g.w}")
  print("{g.b}")

  net = TwoLayer(l1: Linear(w: 2.0, b: 1.0), l2: Linear(w: 3.0, b: 0.5))
  (loss2, g2) = value_and_grad(net) { m ->
    pred = m(2.0)
    pred * pred
  }
  // h = 2*2 + 1 = 5, pred = 3*5 + 0.5 = 15.5, loss2 = 240.25
  // d/d(pred) = 31.0
  // d/d(l2.w) = 31 * 5 = 155, d/d(l2.b) = 31
  // d/dh = 31 * 3 = 93 -> d/d(l1.w) = 93 * 2 = 186, d/d(l1.b) = 93
  print("{loss2}")
  print("{g2.l1.w}")
  print("{g2.l1.b}")
  print("{g2.l2.w}")
  print("{g2.l2.b}")
}
"#;
    let out = eval_output(source);
    let vals: Vec<f64> = out
        .lines()
        .map(|l| l.trim().parse::<f64>().expect("float"))
        .collect();
    assert_eq!(vals.len(), 8, "output:\n{out}");
    assert_approx(vals[0], 9.0, "loss");
    assert_approx(vals[1], -18.0, "g.w");
    assert_approx(vals[2], -6.0, "g.b");
    assert_approx(vals[3], 240.25, "loss2");
    assert_approx(vals[4], 186.0, "g2.l1.w");
    assert_approx(vals[5], 93.0, "g2.l1.b");
    assert_approx(vals[6], 155.0, "g2.l2.w");
    assert_approx(vals[7], 31.0, "g2.l2.b");
}

fn call_trait_effect_and_ownership_checking() {
    // Effect checking: an effectful argument inside `layer(noisy())` without
    // `<Console>` is refused, matching `Call.call(layer, noisy())`.
    let bad_effect = r#"use std.console (Console, print)

struct Linear {
  w: f64
}

impl Call[Linear, f64, f64] {
  fn call(f: Linear, arg: f64) -> f64 {
    f.w * arg
  }
}

fn noisy() -> f64 <Console> {
  print("hi")
  2.0
}

fn bad(layer: Linear) -> f64 {
  layer(noisy())
}

fn main() {
  _ = bad(Linear(w: 1.0))
}
"#;
    let errs = check(bad_effect.as_bytes()).expect_err("expected missing Console effect error");
    assert!(
        errs.iter().any(|e| e.message.contains("Console")),
        "expected Console effect error, got: {errs:?}"
    );

    // Ownership checking: calling a non-Copy callable after moving it with
    // `take` is refused, matching `Call.call(layer, x)`.
    let bad_ownership = r#"struct Owned {
  xs: List[f64]
}

impl Call[Owned, f64, f64] {
  fn call(f: Owned, arg: f64) -> f64 {
    arg
  }
}

fn consume(o: take Owned) {}

fn main() <Alloc> {
  o = Owned(xs: [1.0, 2.0])
  consume(take o)
  _ = o(3.0)
}
"#;
    let errs = check(bad_ownership.as_bytes()).expect_err("expected use-after-move error");
    assert!(
        !errs.is_empty(),
        "expected ownership error when calling moved struct"
    );
}

fn calling_non_call_struct_refused_naming_type() {
    let cases = [
        // Local binding
        r#"struct Plain {
  x: f64
}

fn main() {
  p = Plain(x: 1.0)
  _ = p(2.0)
}
"#,
        // Struct field
        r#"struct Plain {
  x: f64
}

struct Holder {
  p: Plain
}

fn main() {
  h = Holder(p: Plain(x: 1.0))
  _ = h.p(2.0)
}
"#,
        // Expression result
        r#"struct Plain {
  x: f64
}

fn make_plain() -> Plain {
  Plain(x: 1.0)
}

fn main() {
  _ = make_plain()(2.0)
}
"#,
    ];

    for source in cases {
        let errs = check(source.as_bytes())
            .expect_err("expected refusal for non-Call struct invocation");
        assert!(
            errs.iter()
                .any(|e| e.message.contains("Call") && e.message.contains("Plain")),
            "expected error naming `Call` and `Plain`, got: {errs:?}\n--- source ---\n{source}"
        );
    }
}

fn call_trait_lowers_to_core_terms() {
    let source = r#"struct Layer {
  bias: 0..1000
}

impl Call[Layer, 0..1000, 0..2000] {
  fn call(f: Layer, arg: 0..1000) -> 0..2000 {
    f.bias + arg
  }
}

struct Net {
  layer: Layer
}

struct Outer {
  net: Net
}

fn call_local(layer: Layer, x: 0..1000) -> 0..2000 {
  layer(x)
}

fn call_field(net: Net, x: 0..1000) -> 0..2000 {
  net.layer(x)
}

fn call_nested_field(outer: Outer, x: 0..1000) -> 0..2000 {
  outer.net.layer(x)
}

fn main() {
  l = Layer(bias: 5)
  n = Net(layer: l)
  o = Outer(net: n)
  _ = call_local(l, 1)
  _ = call_field(n, 2)
  _ = call_nested_field(o, 3)
}
"#;
    let terms = core_terms(source.as_bytes()).expect("core_terms should succeed");
    for fn_name in ["call_local", "call_field", "call_nested_field"] {
        let f = terms
            .iter()
            .find(|f| f.name == fn_name)
            .unwrap_or_else(|| panic!("expected core term for `{fn_name}`"));
        assert!(
            matches!(
                &f.body.kind,
                Kind::Call {
                    callee: Callee::Operator(Operator::Call),
                    args,
                } if args.len() == 2
            ),
            "expected `{fn_name}` body to lower to Operator::Call, got: {:?}",
            f.body.kind
        );
    }
}

