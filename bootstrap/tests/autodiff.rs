//! Tests for `std.autodiff` (`grad` and `value_and_grad`) implemented in pure
//! Smith over `Code[T]`.

use smith::scalar::{self, Outcome};
use smith::{check, lower};

use crate::Test;
use crate::generate::{Gen, check as prop_check};

pub const ONCE: &[Test] = &[
    ("grad_named_scalar_f32_and_f64", grad_named_scalar_f32_and_f64),
    (
        "grad_struct_and_nested_struct",
        grad_struct_and_nested_struct,
    ),
    ("grad_tuple", grad_tuple),
    (
        "grad_extra_non_differentiated_params",
        grad_extra_non_differentiated_params,
    ),
    (
        "grad_inline_trailing_lambda_and_unary_neg",
        grad_inline_trailing_lambda_and_unary_neg,
    ),
    (
        "value_and_grad_inline_scalar_and_struct",
        value_and_grad_inline_scalar_and_struct,
    ),
    (
        "grad_helper_calls_bindings_and_branches",
        grad_helper_calls_bindings_and_branches,
    ),
    (
        "grad_rejects_non_differentiable_calls_early_return_and_loop",
        grad_rejects_non_differentiable_calls_early_return_and_loop,
    ),
    (
        "grad_struct_and_tuple_if_branches",
        grad_struct_and_tuple_if_branches,
    ),
    (
        "value_and_grad_preserves_f32_on_constant_fn",
        value_and_grad_preserves_f32_on_constant_fn,
    ),
    (
        "grad_preserves_integer_zero_arithmetic",
        grad_preserves_integer_zero_arithmetic,
    ),
    (
        "grad_code_eval_block_lexical_scoping",
        grad_code_eval_block_lexical_scoping,
    ),
    (
        "property_grad_and_value_and_grad_match_finite_differences",
        property_grad_and_value_and_grad_match_finite_differences,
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

fn parse_floats(output: &str) -> Vec<f64> {
    output
        .lines()
        .map(|l| {
            l.trim()
                .parse::<f64>()
                .unwrap_or_else(|e| panic!("expected float line, got `{l}`: {e}"))
        })
        .collect()
}

fn assert_close(actual: f64, expected: f64, tol: f64, label: &str) {
    let diff = (actual - expected).abs();
    assert!(
        diff <= tol,
        "{label}: actual={actual}, expected={expected}, diff={diff} > tol={tol}"
    );
}

fn grad_named_scalar_f32_and_f64() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

fn square(x: f32) -> f32 { x * x }

fn cubic64(x: f64) -> f64 { x * x * x - 2.0 * x + 5.0 }

square_grad: fn(f32) -> f32 = grad(square)

fn main() <Console, Alloc> {
  g32 = grad(square)
  g64 = grad(cubic64)
  print("{square_grad(3.0)}")
  print("{g32(4.5)}")
  print("{g64(2.0)}")
  print("{g64(-3.0)}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], 6.0, 1e-5, "square_grad(3.0)");
    assert_close(vals[1], 9.0, 1e-5, "g32(4.5)");
    assert_close(vals[2], 10.0, 1e-12, "cubic64'(2.0)");
    assert_close(vals[3], 25.0, 1e-12, "cubic64'(-3.0)");
}

fn grad_struct_and_nested_struct() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

struct Point {
  x: f32
  y: f32
}

struct Line {
  p: Point
  scale: f32
}

fn norm_squared(p: Point) -> f32 { p.x * p.x + p.y * p.y }

fn scaled_norm(line: Line) -> f32 {
  line.scale * (line.p.x * line.p.x + line.p.y * line.p.y)
}

fn main() <Console, Alloc> {
  point_grad = grad(norm_squared)
  pg = point_grad(Point(x: 3.0, y: 4.0))
  print("{pg.x}")
  print("{pg.y}")

  line_grad = grad(scaled_norm)
  lg = line_grad(Line(p: Point(x: 2.0, y: 3.0), scale: 5.0))
  print("{lg.p.x}")
  print("{lg.p.y}")
  print("{lg.scale}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 5);
    assert_close(vals[0], 6.0, 1e-5, "pg.x");
    assert_close(vals[1], 8.0, 1e-5, "pg.y");
    assert_close(vals[2], 20.0, 1e-5, "lg.p.x");
    assert_close(vals[3], 30.0, 1e-5, "lg.p.y");
    assert_close(vals[4], 13.0, 1e-5, "lg.scale");
}

fn grad_tuple() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

fn bilinear(p: (f64, f64)) -> f64 {
  (a, b) = p
  a * b + 3.0 * a * a
}

fn main() <Console, Alloc> {
  g = grad(bilinear)
  (da, db) = g((2.0, 5.0))
  print("{da}")
  print("{db}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 2);
    // d/da = b + 6a = 5 + 12 = 17; d/db = a = 2
    assert_close(vals[0], 17.0, 1e-12, "da");
    assert_close(vals[1], 2.0, 1e-12, "db");
}

fn grad_extra_non_differentiated_params() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

struct Weights {
  slope: f32
  bias: f32
}

fn mse(w: Weights, x: f32, y: f32) -> f32 {
  pred = w.slope * x + w.bias
  err = pred - y
  err * err
}

fn main() <Console, Alloc> {
  w = Weights(slope: 2.0, bias: 1.0)
  // pred = 2*3 + 1 = 7, err = 7 - 4 = 3
  // d/d(slope) = 2 * err * x = 18, d/d(bias) = 2 * err = 6
  g = grad(mse)(w, 3.0, 4.0)
  print("{g.slope}")
  print("{g.bias}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 2);
    assert_close(vals[0], 18.0, 1e-5, "g.slope");
    assert_close(vals[1], 6.0, 1e-5, "g.bias");
}

fn grad_inline_trailing_lambda_and_unary_neg() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

fn main() <Console, Alloc> {
  g = grad { x: f32 -> x * x + 2.0 * x }
  neg_g = grad { x: f64 -> -(x * x) / (x + 1.0) }
  print("{g(3.0)}")
  // d/dx [-x^2 / (x + 1)] = -(2x(x+1) - x^2) / (x+1)^2 = -(x^2 + 2x) / (x+1)^2
  // at x = 2.0: -(4 + 4) / 9 = -8/9
  print("{neg_g(2.0)}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 2);
    assert_close(vals[0], 8.0, 1e-5, "g(3.0)");
    assert_close(vals[1], -8.0 / 9.0, 1e-12, "neg_g(2.0)");
}

fn value_and_grad_inline_scalar_and_struct() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)

struct Point {
  x: f32
  y: f32
}

fn loss_at(w: Point, target: f32) -> (f32, Point) {
  value_and_grad(w) { p ->
    d = p.x * p.y - target
    d * d
  }
}

fn main() <Console, Alloc> {
  w = Point(x: 3.0, y: 4.0)
  // d = 12 - 10 = 2, loss = 4, d/dx = 2*2*4 = 16, d/dy = 2*2*3 = 12
  (loss, g) = loss_at(w, 10.0)
  print("{loss}")
  print("{g.x}")
  print("{g.y}")

  x: f64 = 2.5
  (v, dx) = value_and_grad(x) { t -> t * t * t + t }
  print("{v}")
  print("{dx}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 5);
    assert_close(vals[0], 4.0, 1e-5, "loss");
    assert_close(vals[1], 16.0, 1e-5, "g.x");
    assert_close(vals[2], 12.0, 1e-5, "g.y");
    assert_close(vals[3], 2.5 * 2.5 * 2.5 + 2.5, 1e-12, "v");
    assert_close(vals[4], 3.0 * 2.5 * 2.5 + 1.0, 1e-12, "dx");
}

fn grad_helper_calls_bindings_and_branches() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

enum Mode {
  quad
  linear
}

fn relu(t: f64) -> f64 {
  if t > 0.0 { t } else { 0.0 }
}

fn helper(u: f64, v: f64) -> f64 {
  s = u + v
  s * s + u * v
}

fn composite(x: f64, mode: Mode) -> f64 {
  a = x * x
  b = relu(x - 1.0)
  base = helper(a, b)
  match mode {
    .quad { base }
    .linear { 3.0 * x + b }
  }
}

fn main() <Console, Alloc> {
  g = grad(composite)
  // At x = 2.0, .quad: a = 4, b = 1, s = 5, base = 25 + 4 = 29
  // da/dx = 4, db/dx = 1, ds/dx = 5
  // d(base)/dx = 2*5*5 + (4*1 + 4*1) = 50 + 8 = 58
  print("{g(2.0, .quad)}")
  // At x = -1.0, .quad: a = 1, b = 0, s = 1, base = 1
  // da/dx = -2, db/dx = 0, ds/dx = -2
  // d(base)/dx = 2*1*(-2) + (-2*0 + 1*0) = -4
  print("{g(-1.0, .quad)}")
  // At x = 2.0, .linear: 3x + (x - 1) => derivative 4
  print("{g(2.0, .linear)}")
  // At x = -1.0, .linear: 3x + 0 => derivative 3
  print("{g(-1.0, .linear)}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], 58.0, 1e-12, "composite'(2.0, .quad)");
    assert_close(vals[1], -4.0, 1e-12, "composite'(-1.0, .quad)");
    assert_close(vals[2], 4.0, 1e-12, "composite'(2.0, .linear)");
    assert_close(vals[3], 3.0, 1e-12, "composite'(-1.0, .linear)");
}

#[derive(Clone, Debug)]
enum ScalarExpr {
    Var,
    Const(i32),
    Neg(Box<ScalarExpr>),
    Add(Box<ScalarExpr>, Box<ScalarExpr>),
    Sub(Box<ScalarExpr>, Box<ScalarExpr>),
    Mul(Box<ScalarExpr>, Box<ScalarExpr>),
    /// `num / (1.0 + denom * denom)` so the denominator is always >= 1.0.
    SafeDiv(Box<ScalarExpr>, Box<ScalarExpr>),
}

impl ScalarExpr {
    fn to_smith(&self) -> String {
        match self {
            ScalarExpr::Var => "x".to_string(),
            ScalarExpr::Const(c) => format!("{c}.0"),
            ScalarExpr::Neg(e) => format!("(-({}))", e.to_smith()),
            ScalarExpr::Add(a, b) => format!("({} + {})", a.to_smith(), b.to_smith()),
            ScalarExpr::Sub(a, b) => format!("({} - {})", a.to_smith(), b.to_smith()),
            ScalarExpr::Mul(a, b) => format!("({} * {})", a.to_smith(), b.to_smith()),
            ScalarExpr::SafeDiv(a, b) => {
                let d = b.to_smith();
                format!("(({}) / (1.0 + ({d}) * ({d})))", a.to_smith())
            }
        }
    }

    fn eval(&self, x: f64) -> f64 {
        match self {
            ScalarExpr::Var => x,
            ScalarExpr::Const(c) => f64::from(*c),
            ScalarExpr::Neg(e) => -e.eval(x),
            ScalarExpr::Add(a, b) => a.eval(x) + b.eval(x),
            ScalarExpr::Sub(a, b) => a.eval(x) - b.eval(x),
            ScalarExpr::Mul(a, b) => a.eval(x) * b.eval(x),
            ScalarExpr::SafeDiv(a, b) => {
                let d = b.eval(x);
                a.eval(x) / (1.0 + d * d)
            }
        }
    }
}

fn gen_expr(g: &mut Gen, depth: usize) -> ScalarExpr {
    if depth == 0 {
        if g.below(3) < 2 {
            return ScalarExpr::Var;
        }
        let c = (g.below(7) as i32) - 3;
        return ScalarExpr::Const(c);
    }
    match g.below(7) {
        0 => ScalarExpr::Var,
        1 => ScalarExpr::Const((g.below(7) as i32) - 3),
        2 => ScalarExpr::Neg(Box::new(gen_expr(g, depth - 1))),
        3 => ScalarExpr::Add(
            Box::new(gen_expr(g, depth - 1)),
            Box::new(gen_expr(g, depth - 1)),
        ),
        4 => ScalarExpr::Sub(
            Box::new(gen_expr(g, depth - 1)),
            Box::new(gen_expr(g, depth - 1)),
        ),
        5 => ScalarExpr::Mul(
            Box::new(gen_expr(g, depth - 1)),
            Box::new(gen_expr(g, depth - 1)),
        ),
        _ => ScalarExpr::SafeDiv(
            Box::new(gen_expr(g, depth - 1)),
            Box::new(gen_expr(g, depth - 1)),
        ),
    }
}

#[derive(Clone, Debug)]
struct DiffCase {
    expr: ScalarExpr,
    x: f64,
}

fn gen_case(g: &mut Gen) -> DiffCase {
    let expr = gen_expr(g, 3);
    // Pick a moderate evaluation point in [-2.0, 2.0] with 0.25 steps.
    let step = (g.below(17) as i32) - 8;
    let x = f64::from(step) * 0.25;
    DiffCase { expr, x }
}

fn property_grad_and_value_and_grad_match_finite_differences() {
    prop_check(0xAD1F_F001, 12, gen_case, |case| {
        let body = case.expr.to_smith();
        let x = case.x;
        let source = format!(
            r#"use std.autodiff (grad, value_and_grad)
use std.console (Console, print)

fn f(x: f64) -> f64 {{
  res = {body}
  res
}}

fn main() <Console, Alloc> {{
  x: f64 = {x:?}
  g = grad(f)
  (val, vg) = value_and_grad(x) {{ t -> f(t) }}
  print("{{f(x)}}")
  print("{{g(x)}}")
  print("{{val}}")
  print("{{vg}}")
}}
"#
        );
        let vals = parse_floats(&eval_output(&source));
        assert_eq!(vals.len(), 4);
        let (fx, gx, val, vg) = (vals[0], vals[1], vals[2], vals[3]);
        let expected_f = case.expr.eval(x);
        let h = 1e-6;
        let fd = (case.expr.eval(x + h) - case.expr.eval(x - h)) / (2.0 * h);
        let val_tol = 1e-9 * (1.0 + expected_f.abs());
        let grad_tol = 1e-4 * (1.0 + fd.abs() + expected_f.abs());
        assert_close(fx, expected_f, val_tol, "f(x)");
        assert_close(val, fx, val_tol, "value_and_grad value");
        assert_close(gx, fd, grad_tol, "grad(f)(x) vs finite diff");
        assert_close(vg, gx, 1e-9 * (1.0 + gx.abs()), "value_and_grad grad vs grad");
    });
}

fn grad_rejects_non_differentiable_calls_early_return_and_loop() {
    let sin_call = r#"use std.autodiff (grad)
use std.float (sin)

fn f(x: f64) -> f64 { sin(x) }

fn main() {
  g = grad(f)
  _ = g(1.0)
}
"#;
    let errs = check(sin_call.as_bytes()).expect_err("non-differentiable call sin(x) must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("sin")),
        "expected error mentioning `sin`, got: {errs:?}"
    );

    let early_return = r#"use std.autodiff (grad)

fn f(x: f64) -> f64 {
  if x > 0.0 { return x * x }
  x
}

fn main() {
  g = grad(f)
  _ = g(2.0)
}
"#;
    let errs = check(early_return.as_bytes()).expect_err("early return in grad must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("return")),
        "expected error mentioning `return`, got: {errs:?}"
    );

    let with_loop = r#"use std.autodiff (grad)

fn f(x: f64) -> f64 {
  mut acc: f64 = 0.0
  loop _ in 0..3 {
    acc = acc + x
  }
  acc
}

fn main() {
  g = grad(f)
  _ = g(2.0)
}
"#;
    let errs = check(with_loop.as_bytes()).expect_err("loop in grad must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("loop")),
        "expected error mentioning `loop`, got: {errs:?}"
    );
}

fn grad_struct_and_tuple_if_branches() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

struct Point {
  x: f64
  y: f64
}

fn branch_point(x: f64) -> f64 {
  p = if x > 0.0 { Point(x: x, y: 2.0 * x) } else { Point(x: 0.0, y: x) }
  p.x + p.y
}

fn branch_tuple(x: f64) -> f64 {
  (a, b) = if x > 0.0 {
    r = (x * x, 2.0 * x)
    r
  } else {
    r = (x, 3.0 * x)
    r
  }
  a + b
}

fn main() <Console, Alloc> {
  gp = grad(branch_point)
  gt = grad(branch_tuple)
  print("{gp(1.0)}")
  print("{gp(-1.0)}")
  print("{gt(2.0)}")
  print("{gt(-2.0)}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], 3.0, 1e-12, "branch_point'(1.0)");
    assert_close(vals[1], 1.0, 1e-12, "branch_point'(-1.0)");
    assert_close(vals[2], 6.0, 1e-12, "branch_tuple'(2.0)");
    assert_close(vals[3], 4.0, 1e-12, "branch_tuple'(-2.0)");
}

fn value_and_grad_preserves_f32_on_constant_fn() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)

fn c(p: f32) -> f32 { 5.0 }

fn check_f32(a: f32, b: f32) -> f32 { a + b }

fn main() <Console, Alloc> {
  x: f32 = 3.0
  (v, g) = value_and_grad(x, c)
  print("{check_f32(v, g)}")
  print("{v}")
  print("{g}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 3);
    assert_close(vals[0], 5.0, 1e-5, "check_f32(v, g)");
    assert_close(vals[1], 5.0, 1e-5, "v");
    assert_close(vals[2], 0.0, 1e-5, "g");
}

fn grad_preserves_integer_zero_arithmetic() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

fn f(x: f64, n: i32) -> f64 {
  k = 0 + n
  if k > 0 { x * x } else { x }
}

fn main() <Console, Alloc> {
  g = grad(f)
  print("{g(3.0, 1)}")
  print("{g(3.0, 0)}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 2);
    assert_close(vals[0], 6.0, 1e-12, "g(3.0, 1)");
    assert_close(vals[1], 1.0, 1e-12, "g(3.0, 0)");
}

fn grad_code_eval_block_lexical_scoping() {
    let source = r#"use std.console (Console, print)

fn pick(c: Code[i32]) -> Code[i32] {
  x: i32 = 10
  _ = if true {
    y: i32 = 99
    y
  } else {
    0
  }
  _ = match 1 {
    1 {
      z: i32 = 42
      z
    }
    _ { 0 }
  }
  if x == 10 { c } else { code { 0 } }
}

fn main() <Console, Alloc> {
  v: i32 = 7
  print("{pick(v)}")
}
"#;
    assert_eq!(eval_output(source).trim(), "7");
}
