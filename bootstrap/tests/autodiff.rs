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
    (
        "grad_differentiable_custom_backward_and_primitives",
        grad_differentiable_custom_backward_and_primitives,
    ),
    (
        "grad_sum_squares_and_for_array_differentiation",
        grad_sum_squares_and_for_array_differentiation,
    ),
    (
        "value_and_grad_call_trait_mean_over_for",
        value_and_grad_call_trait_mean_over_for,
    ),
    (
        "property_grad_for_sum_and_primitives_match_finite_differences",
        property_grad_for_sum_and_primitives_match_finite_differences,
    ),
    (
        "grad_rejects_runtime_array_index_and_runtime_int_pow",
        grad_rejects_runtime_array_index_and_runtime_int_pow,
    ),
    (
        "differentiable_rejects_non_function_explicit_impl",
        differentiable_rejects_non_function_explicit_impl,
    ),
    (
        "grad_2d_matrix_matches_finite_differences",
        grad_2d_matrix_matches_finite_differences,
    ),
    (
        "grad_two_layer_mlp_d64_matches_finite_differences",
        grad_two_layer_mlp_d64_matches_finite_differences,
    ),
    (
        "grad_transformer_titans_block_t8_d16_h2_ffn32_matches_finite_differences",
        grad_transformer_titans_block_t8_d16_h2_ffn32_matches_finite_differences,
    ),
    (
        "grad_for_sum_comptime_work_is_o1_in_tensor_dims",
        grad_for_sum_comptime_work_is_o1_in_tensor_dims,
    ),
    (
        "grad_mean_large_multidim_tensor_is_o1_and_exact",
        grad_mean_large_multidim_tensor_is_o1_and_exact,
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

fn native_or_eval_output(name: &str, source: &str) -> String {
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
    if let Some(host) = smith::target::Target::host() {
        let bytes = host.emit(&program);
        let exe = crate::scratch::path(name);
        crate::executable::write(&exe, &bytes);
        let ran = crate::clock::output_within(&mut std::process::Command::new(&exe), true)
            .expect("native binary runs within timeout");
        assert!(
            ran.status.success(),
            "native binary failed: {:?}\nstderr: {}",
            ran.status,
            String::from_utf8_lossy(&ran.stderr)
        );
        String::from_utf8(ran.stdout).expect("utf8 output")
    } else {
        let Outcome { stdout, status } = scalar::run(&program);
        assert_eq!(status, 0, "expected exit status 0");
        String::from_utf8(stdout).expect("utf8 output")
    }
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
    let floor_call = r#"use std.autodiff (grad)
use std.float (floor)

fn f(x: f64) -> f64 { floor(x) }

fn main() {
  g = grad(f)
  _ = g(1.0)
}
"#;
    let errs =
        check(floor_call.as_bytes()).expect_err("non-differentiable call floor(x) must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("floor")),
        "expected error mentioning `floor`, got: {errs:?}"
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

fn grad_differentiable_custom_backward_and_primitives() {
    let source = r#"use std.autodiff (Differentiable, grad, value_and_grad)
use std.console (Console, print)
use std.float (cos, exp, ln, sin, sqrt)

// User function with a custom Differentiable backward pass (deliberately
// distinct from its body's derivative to prove `grad` and `value_and_grad`
// invoke `backward` directly rather than differentiating the body).
fn custom_scale(x: f64) -> f64 { x * x }

impl Differentiable[custom_scale] {
  fn backward(args: Args, d: f64) -> Args { Args(x: d * 42.0) }
}

// Multi-argument user function with custom backward pass.
fn weighted(a: f64, b: f64) -> f64 { a * b }

impl Differentiable[weighted] {
  fn backward(args: Args, d: f64) -> Args {
    Args(a: d * args.b, b: d * args.a)
  }
}

fn use_custom(x: f64) -> f64 { custom_scale(x) + 3.0 * x }

fn use_weighted(p: (f64, f64)) -> f64 {
  (a, b) = p
  weighted(a, b) + sin(a)
}

fn all_primitives(x: f64) -> f64 {
  sin(x) + cos(x) + exp(x * 0.5) + ln(x + 2.0) + sqrt(x + 3.0)
}

fn main() <Console, Alloc> {
  gc = grad(use_custom)
  print("{gc(2.0)}")

  x0: f64 = 2.0
  (vc, gvc) = value_and_grad(x0) { x -> custom_scale(x) }
  print("{vc}")
  print("{gvc}")

  gw = grad(use_weighted)
  (da, db) = gw((1.0, 5.0))
  print("{da}")
  print("{db}")

  gp = grad(all_primitives)
  print("{gp(1.2)}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 6);
    // custom_scale backward gives 42.0, + 3.0 = 45.0
    assert_close(vals[0], 45.0, 1e-12, "use_custom'(2.0)");
    assert_close(vals[1], 4.0, 1e-12, "custom_scale(2.0)");
    assert_close(vals[2], 42.0, 1e-12, "value_and_grad custom_scale'(2.0)");
    // da = b + cos(a) = 5 + cos(1), db = a = 1
    assert_close(vals[3], 5.0 + 1.0f64.cos(), 1e-12, "weighted da");
    assert_close(vals[4], 1.0, 1e-12, "weighted db");
    let x = 1.2f64;
    let expected = x.cos() - x.sin() + 0.5 * (0.5 * x).exp() + 1.0 / (x + 2.0)
        + 0.5 / (x + 3.0).sqrt();
    assert_close(vals[5], expected, 1e-12, "all_primitives'(1.2)");
}

fn grad_sum_squares_and_for_array_differentiation() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

fn sum_squares(v: [3]f32) -> f32 { sum(for k { v[k] ^ 2 }) }

fn composed_for(v: [3]f64) -> f64 {
  doubled = for k { v[k] * 2.0 + 1.0 }
  sum(for k { doubled[k] ^ 2 })
}

fn mean_cubes(v: [4]f64) -> f64 {
  mean(for k { v[k] ^ 3 })
}

struct LinearVec {
  w: [3]f32
  b: f32
}

fn dot_sq(m: LinearVec, x: [3]f32) -> f32 {
  y = sum(for k { m.w[k] * x[k] }) + m.b
  y ^ 2
}

fn main() <Console, Alloc> {
  g1 = grad(sum_squares)([1.0, 2.0, 3.0])
  print("{g1[0]}")
  print("{g1[1]}")
  print("{g1[2]}")

  g2 = grad(composed_for)([1.0, 2.0, 3.0])
  print("{g2[0]}")
  print("{g2[1]}")
  print("{g2[2]}")

  g3 = grad(mean_cubes)([1.0, 2.0, 3.0, 4.0])
  print("{g3[0]}")
  print("{g3[1]}")
  print("{g3[2]}")
  print("{g3[3]}")

  m = LinearVec(w: [1.0, 2.0, 3.0], b: 0.5)
  x: [3]f32 = [2.0, -1.0, 4.0]
  // y = 1*2 + 2*(-1) + 3*4 + 0.5 = 12.5; dy^2/dy = 25.0
  // dw = [50.0, -25.0, 100.0], db = 25.0
  gm = grad(dot_sq)(m, x)
  print("{gm.w[0]}")
  print("{gm.w[1]}")
  print("{gm.w[2]}")
  print("{gm.b}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 14);
    assert_close(vals[0], 2.0, 1e-5, "sum_squares[0]");
    assert_close(vals[1], 4.0, 1e-5, "sum_squares[1]");
    assert_close(vals[2], 6.0, 1e-5, "sum_squares[2]");
    // d/dv_k (2 v_k + 1)^2 = 4 (2 v_k + 1) -> [12, 20, 28]
    assert_close(vals[3], 12.0, 1e-12, "composed_for[0]");
    assert_close(vals[4], 20.0, 1e-12, "composed_for[1]");
    assert_close(vals[5], 28.0, 1e-12, "composed_for[2]");
    // d/dv_k (v_k^3 / 4) = 3/4 v_k^2 -> [0.75, 3.0, 6.75, 12.0]
    assert_close(vals[6], 0.75, 1e-12, "mean_cubes[0]");
    assert_close(vals[7], 3.0, 1e-12, "mean_cubes[1]");
    assert_close(vals[8], 6.75, 1e-12, "mean_cubes[2]");
    assert_close(vals[9], 12.0, 1e-12, "mean_cubes[3]");
    assert_close(vals[10], 50.0, 1e-4, "dot_sq.w[0]");
    assert_close(vals[11], -25.0, 1e-4, "dot_sq.w[1]");
    assert_close(vals[12], 100.0, 1e-4, "dot_sq.w[2]");
    assert_close(vals[13], 25.0, 1e-4, "dot_sq.b");
}

fn value_and_grad_call_trait_mean_over_for() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)

struct Linear {
  w: f64
  b: f64
}

impl Call[Linear, f64, f64] {
  fn call(f: Linear, arg: f64) -> f64 {
    f.w * arg + f.b
  }
}

fn mse(pred: f64, target: f64) -> f64 {
  err = pred - target
  err ^ 2
}

fn main() <Console, Alloc> {
  model = Linear(w: 2.0, b: 1.0)
  xs: [4]f64 = [1.0, 2.0, 3.0, 4.0]
  ys: [4]f64 = [2.0, 4.0, 6.0, 8.0]
  (loss, grads) = value_and_grad(model) { m -> mean(for n { mse(m(xs[n]), ys[n]) }) }
  // pred = [3, 5, 7, 9], ys = [2, 4, 6, 8], err = [1, 1, 1, 1]
  // loss = mean([1, 1, 1, 1]) = 1.0
  // d(loss)/dw = mean([2*1*1, 2*1*2, 2*1*3, 2*1*4]) = (2+4+6+8)/4 = 5.0
  // d(loss)/db = mean([2*1, 2*1, 2*1, 2*1]) = 2.0
  print("{loss}")
  print("{grads.w}")
  print("{grads.b}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 3);
    assert_close(vals[0], 1.0, 1e-12, "loss");
    assert_close(vals[1], 5.0, 1e-12, "grads.w");
    assert_close(vals[2], 2.0, 1e-12, "grads.b");
}

#[derive(Clone, Debug)]
enum ArrElemExpr {
    Elem,
    Const(f64),
    Pow2(Box<ArrElemExpr>),
    Sin(Box<ArrElemExpr>),
    Cos(Box<ArrElemExpr>),
    Exp(Box<ArrElemExpr>),
    LnShift(Box<ArrElemExpr>),
    SqrtShift(Box<ArrElemExpr>),
    Add(Box<ArrElemExpr>, Box<ArrElemExpr>),
    Mul(Box<ArrElemExpr>, Box<ArrElemExpr>),
}

impl ArrElemExpr {
    fn eval(&self, x: f64) -> f64 {
        match self {
            ArrElemExpr::Elem => x,
            ArrElemExpr::Const(c) => *c,
            ArrElemExpr::Pow2(a) => a.eval(x).powi(2),
            ArrElemExpr::Sin(a) => a.eval(x).sin(),
            ArrElemExpr::Cos(a) => a.eval(x).cos(),
            ArrElemExpr::Exp(a) => (0.25 * a.eval(x)).exp(),
            ArrElemExpr::LnShift(a) => (a.eval(x).powi(2) + 1.5).ln(),
            ArrElemExpr::SqrtShift(a) => (a.eval(x).powi(2) + 1.5).sqrt(),
            ArrElemExpr::Add(a, b) => a.eval(x) + b.eval(x),
            ArrElemExpr::Mul(a, b) => a.eval(x) * b.eval(x),
        }
    }

    fn format(&self) -> String {
        match self {
            ArrElemExpr::Elem => "v[k]".to_string(),
            ArrElemExpr::Const(c) => format!("{c:.2}"),
            ArrElemExpr::Pow2(a) => format!("(({}) ^ 2)", a.format()),
            ArrElemExpr::Sin(a) => format!("sin({})", a.format()),
            ArrElemExpr::Cos(a) => format!("cos({})", a.format()),
            ArrElemExpr::Exp(a) => format!("exp(0.25 * ({}))", a.format()),
            ArrElemExpr::LnShift(a) => format!("ln((({}) ^ 2) + 1.5)", a.format()),
            ArrElemExpr::SqrtShift(a) => format!("sqrt((({}) ^ 2) + 1.5)", a.format()),
            ArrElemExpr::Add(a, b) => format!("({} + {})", a.format(), b.format()),
            ArrElemExpr::Mul(a, b) => format!("({} * {})", a.format(), b.format()),
        }
    }
    fn uses_elem(&self) -> bool {
        match self {
            ArrElemExpr::Elem => true,
            ArrElemExpr::Const(_) => false,
            ArrElemExpr::Pow2(a)
            | ArrElemExpr::Sin(a)
            | ArrElemExpr::Cos(a)
            | ArrElemExpr::Exp(a)
            | ArrElemExpr::LnShift(a)
            | ArrElemExpr::SqrtShift(a) => a.uses_elem(),
            ArrElemExpr::Add(a, b) | ArrElemExpr::Mul(a, b) => a.uses_elem() || b.uses_elem(),
        }
    }
}

fn gen_arr_elem_expr(g: &mut Gen, depth: usize) -> ArrElemExpr {
    if depth == 0 {
        return match g.below(3) {
            0 | 1 => ArrElemExpr::Elem,
            _ => {
                let c = (g.below(7) as f64 - 3.0) * 0.5;
                ArrElemExpr::Const(c)
            }
        };
    }
    match g.below(8) {
        0 => ArrElemExpr::Pow2(Box::new(gen_arr_elem_expr(g, depth - 1))),
        1 => ArrElemExpr::Sin(Box::new(gen_arr_elem_expr(g, depth - 1))),
        2 => ArrElemExpr::Cos(Box::new(gen_arr_elem_expr(g, depth - 1))),
        3 => ArrElemExpr::Exp(Box::new(gen_arr_elem_expr(g, depth - 1))),
        4 => ArrElemExpr::LnShift(Box::new(gen_arr_elem_expr(g, depth - 1))),
        5 => ArrElemExpr::SqrtShift(Box::new(gen_arr_elem_expr(g, depth - 1))),
        6 => ArrElemExpr::Add(
            Box::new(gen_arr_elem_expr(g, depth - 1)),
            Box::new(gen_arr_elem_expr(g, depth - 1)),
        ),
        _ => ArrElemExpr::Mul(
            Box::new(gen_arr_elem_expr(g, depth - 1)),
            Box::new(gen_arr_elem_expr(g, depth - 1)),
        ),
    }
}

#[derive(Clone, Debug)]
struct ArrayDiffCase {
    expr: ArrElemExpr,
    use_mean: bool,
    xs: [f64; 3],
}

fn gen_array_diff_case(g: &mut Gen) -> ArrayDiffCase {
    let raw = gen_arr_elem_expr(g, 2);
    let expr = if raw.uses_elem() {
        raw
    } else {
        ArrElemExpr::Add(Box::new(ArrElemExpr::Elem), Box::new(raw))
    };
    let use_mean = g.below(2) == 1;
    let mut xs = [0.0; 3];
    for x in &mut xs {
        *x = (g.below(17) as f64 - 8.0) * 0.25;
    }
    ArrayDiffCase { expr, use_mean, xs }
}

fn property_grad_for_sum_and_primitives_match_finite_differences() {
    prop_check(1472, 10, gen_array_diff_case, |case| {
        let reducer = if case.use_mean { "mean" } else { "sum" };
        let body = case.expr.format();
        let [x0, x1, x2] = case.xs;
        let source = format!(
            "use std.autodiff (grad)\n\
             use std.console (Console, print)\n\
             use std.float (cos, exp, ln, sin, sqrt)\n\n\
             fn f(v: [3]f64) -> f64 {{ {reducer}(for k {{ {body} }}) }}\n\n\
             fn main() <Console, Alloc> {{\n\
               v: [3]f64 = [{x0:.6}, {x1:.6}, {x2:.6}]\n\
               g = grad(f)(v)\n\
               print(\"{{g[0]}}\")\n\
               print(\"{{g[1]}}\")\n\
               print(\"{{g[2]}}\")\n\
             }}\n"
        );
        let vals = parse_floats(&eval_output(&source));
        assert_eq!(vals.len(), 3);
        let h = 1e-6;
        let scale = if case.use_mean { 1.0 / 3.0 } else { 1.0 };
        for (i, (&actual, x)) in vals.iter().zip(case.xs).enumerate() {
            let fd = scale * (case.expr.eval(x + h) - case.expr.eval(x - h)) / (2.0 * h);
            let tol = 1e-4 * (1.0 + fd.abs() + case.expr.eval(x).abs());
            assert_close(actual, fd, tol, &format!("grad[{i}] vs finite diff"));
        }
    });
}

fn grad_rejects_runtime_array_index_and_runtime_int_pow() {
    let runtime_index = r#"use std.autodiff (grad)

fn pick(v: [3]f64, i: 0..2) -> f64 { v[i] }

fn main() {
  _ = grad(pick)([1.0, 2.0, 3.0], 1)
}
"#;
    let errs = check(runtime_index.as_bytes()).expect_err("expected runtime indexing to fail");
    assert!(
        errs.iter().any(|e| e.message.contains("constant")),
        "expected compile-time constant index error, got: {errs:?}"
    );

    let runtime_int_pow = r#"use std.autodiff (grad)

fn power(x: f64, n: u64) -> f64 { x ^ n }

fn main() {
  _ = grad(power)(2.0, 3)
}
"#;
    let errs =
        check(runtime_int_pow.as_bytes()).expect_err("expected runtime integer exponent to fail");
    assert!(
        errs.iter().any(|e| e.message.contains("^")),
        "expected exponent error mentioning `^`, got: {errs:?}"
    );
}

fn differentiable_rejects_non_function_explicit_impl() {
    let non_fn = r#"use std.autodiff (Differentiable)

struct NotAFn {
  x: f64
}

impl Differentiable[NotAFn, NotAFn, f64] {
  fn backward(args: NotAFn, d_out: f64) -> NotAFn {
    NotAFn(x: args.x * d_out)
  }
}

fn main() {}
"#;
    let errs = check(non_fn.as_bytes())
        .expect_err("expected explicit Differentiable impl on non-function to fail");
    assert!(
        errs.iter().any(|e| e.message.contains("Function")),
        "expected Function requirement error, got: {errs:?}"
    );

    let wrong_out = r#"use std.autodiff (Differentiable)

fn square(x: f32) -> f32 { x * x }

impl Differentiable[square, f64, f64] {
  fn backward(args: f64, d_out: f64) -> f64 {
    args * d_out
  }
}

fn main() {}
"#;
    let errs = check(wrong_out.as_bytes())
        .expect_err("expected explicit Differentiable impl with mismatched out types to fail");
    assert!(
        errs.iter().any(|e| e.message.contains("Function")),
        "expected Function out-type mismatch error, got: {errs:?}"
    );
}

fn grad_2d_matrix_matches_finite_differences() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

fn mat_sq(m: [2, 3]f32) -> f32 {
  sum(for i, j { m[i, j] ^ 2 })
}

fn main() <Console, Alloc> {
  m: [2, 3]f32 = [[1.0, -2.0, 3.0], [0.5, 4.0, -1.5]]
  g = grad(mat_sq)(m)
  print("{g[0, 0]}")
  print("{g[0, 1]}")
  print("{g[0, 2]}")
  print("{g[1, 0]}")
  print("{g[1, 1]}")
  print("{g[1, 2]}")
  neg_pow: f64 = -2.0 ^ 2
  print("{neg_pow}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 7);
    let inputs = [1.0, -2.0, 3.0, 0.5, 4.0, -1.5];
    let h = 1e-4;
    for (i, (&actual, x)) in vals[..6].iter().zip(inputs).enumerate() {
        let fd = ((x + h) * (x + h) - (x - h) * (x - h)) / (2.0 * h);
        assert_close(actual, fd, 1e-3, &format!("matrix grad[{i}] vs finite diff"));
    }
    assert_close(vals[6], -4.0, 1e-9, "-2.0 ^ 2 == -(2.0 ^ 2)");
}

fn grad_two_layer_mlp_d64_matches_finite_differences() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn (tanh)
use std.nn.linear (Linear, init as init_linear)
use std.random (seeded, split)

struct Mlp64 {
  l1: Linear[64, 64]
  l2: Linear[64, 64]
}

fn mlp64_loss(m: Mlp64, x: [64]f32, target: [64]f32) -> f32 {
  z1 = m.l1(x)
  h1: [64]f32 = for i { tanh(z1[i]) }
  y = m.l2(h1)
  mean(for i { (y[i] - target[i]) ^ 2 })
}

fn main() <Console, Alloc> {
  (k1, k2) = split(seeded(42))
  m = Mlp64(l1: init_linear(take k1), l2: init_linear(take k2))
  x: [64]f32 = for i { float(i) * 0.02 - 0.5 }
  y: [64]f32 = for i { float(i) * 0.01 - 0.2 }
  g = grad(mlp64_loss)(m, x, y)
  h: f32 = 0.001

  m1p = Mlp64(
    l1: Linear(
      weight: for r, c { if r == 3 and c == 5 { m.l1.weight[r, c] + h } else { m.l1.weight[r, c] } },
      bias: m.l1.bias,
    ),
    l2: m.l2,
  )
  m1m = Mlp64(
    l1: Linear(
      weight: for r, c { if r == 3 and c == 5 { m.l1.weight[r, c] - h } else { m.l1.weight[r, c] } },
      bias: m.l1.bias,
    ),
    l2: m.l2,
  )
  fd1 = (mlp64_loss(m1p, x, y) - mlp64_loss(m1m, x, y)) / (2.0 * h)

  m2p = Mlp64(
    l1: m.l1,
    l2: Linear(
      weight: for r, c { if r == 7 and c == 11 { m.l2.weight[r, c] + h } else { m.l2.weight[r, c] } },
      bias: m.l2.bias,
    ),
  )
  m2m = Mlp64(
    l1: m.l1,
    l2: Linear(
      weight: for r, c { if r == 7 and c == 11 { m.l2.weight[r, c] - h } else { m.l2.weight[r, c] } },
      bias: m.l2.bias,
    ),
  )
  fd2 = (mlp64_loss(m2p, x, y) - mlp64_loss(m2m, x, y)) / (2.0 * h)

  print("{g.l1.weight[3, 5]}")
  print("{fd1}")
  print("{g.l2.weight[7, 11]}")
  print("{fd2}")
}
"#;
    let vals = parse_floats(&native_or_eval_output("autodiff-mlp64", source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], vals[1], 1e-3, "mlp64 l1.weight[3, 5] vs fd");
    assert_close(vals[2], vals[3], 1e-3, "mlp64 l2.weight[7, 11] vs fd");
}

fn grad_transformer_titans_block_t8_d16_h2_ffn32_matches_finite_differences() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn.attention (Attention)
use std.nn.attention
use std.nn.linear (Linear)
use std.nn.norm (RMSNorm)
use std.nn.norm
use std.nn.swiglu (SwiGLU)
use std.nn.swiglu
use std.nn.titans (Titans)
use std.nn.titans
use std.random (seeded, split)

struct FullBlock {
  norm: RMSNorm[16]
  attn: Attention[16, 2, 2]
  ffn: SwiGLU[16, 32]
  mem: Titans[16, 16]
}

fn full_block_loss(
  blk: FullBlock,
  x: [8, 16]f32,
  target: [8, 16]f32,
) -> f32 {
  h = norm.rms_norm(blk.norm, x)
  a = attention.apply(blk.attn, h, causal: true)
  res1: [8, 16]f32 = for t, c { x[t, c] + a[t, c] }
  f = swiglu.apply(blk.ffn, res1)
  res2: [8, 16]f32 = for t, c { res1[t, c] + f[t, c] }
  k_vec: [16]f32 = for c { mean(for t { res2[t, c] }) }
  v_vec: [16]f32 = for c { mean(for t { target[t, c] }) }
  (_, mem_out) = titans.step(blk.mem, k_vec, v_vec, k_vec)
  seq_loss = mean(for t, c { (res2[t, c] - target[t, c]) ^ 2 })
  mem_loss = mean(for c { (mem_out[c] - v_vec[c]) ^ 2 })
  seq_loss + mem_loss
}

fn bump_norm(blk: FullBlock, delta: f32) -> FullBlock {
  FullBlock(
    norm: RMSNorm(weight: for c { if c == 0 { blk.norm.weight[c] + delta } else { blk.norm.weight[c] } }),
    attn: blk.attn, ffn: blk.ffn, mem: blk.mem,
  )
}

fn bump_attn_wq(blk: FullBlock, delta: f32) -> FullBlock {
  FullBlock(
    norm: blk.norm, ffn: blk.ffn, mem: blk.mem,
    attn: Attention(
      wq: Linear(
        weight: for r, c { if r == 0 and c == 0 { blk.attn.wq.weight[r, c] + delta } else { blk.attn.wq.weight[r, c] } },
        bias: blk.attn.wq.bias,
      ),
      wk: blk.attn.wk, wv: blk.attn.wv, wo: blk.attn.wo,
    ),
  )
}

fn bump_ffn_down(blk: FullBlock, delta: f32) -> FullBlock {
  FullBlock(
    norm: blk.norm, attn: blk.attn, mem: blk.mem,
    ffn: SwiGLU(
      gate: blk.ffn.gate, up: blk.ffn.up,
      down: Linear(
        weight: for r, c { if r == 1 and c == 2 { blk.ffn.down.weight[r, c] + delta } else { blk.ffn.down.weight[r, c] } },
        bias: blk.ffn.down.bias,
      ),
    ),
  )
}

fn bump_mem_w2(blk: FullBlock, delta: f32) -> FullBlock {
  FullBlock(
    norm: blk.norm, attn: blk.attn, ffn: blk.ffn,
    mem: Titans(
      w1: blk.mem.w1, b1: blk.mem.b1, b2: blk.mem.b2,
      s_w1: blk.mem.s_w1, s_b1: blk.mem.s_b1, s_w2: blk.mem.s_w2, s_b2: blk.mem.s_b2,
      w2: for r, c { if r == 0 and c == 1 { blk.mem.w2[r, c] + delta } else { blk.mem.w2[r, c] } },
    ),
  )
}

fn main() <Console, Alloc> {
  (k1, k_r1) = split(seeded(42))
  (k2, k3) = split(take k_r1)
  blk = FullBlock(
    norm: norm.init_rms(),
    attn: attention.init(take k1),
    ffn: swiglu.init(take k2),
    mem: titans.init(take k3),
  )
  x: [8, 16]f32 = for t, c { float(t * 3 + c) * 0.02 - 0.2 }
  target: [8, 16]f32 = for t, c { float(t + c * 2) * 0.02 - 0.2 }
  g = grad(full_block_loss)(blk, x, target)
  h: f32 = 0.001

  fd_n = (full_block_loss(bump_norm(blk, h), x, target) - full_block_loss(bump_norm(blk, -h), x, target)) / (2.0 * h)
  fd_attn = (full_block_loss(bump_attn_wq(blk, h), x, target) - full_block_loss(bump_attn_wq(blk, -h), x, target)) / (2.0 * h)
  fd_ffn = (full_block_loss(bump_ffn_down(blk, h), x, target) - full_block_loss(bump_ffn_down(blk, -h), x, target)) / (2.0 * h)
  fd_mem = (full_block_loss(bump_mem_w2(blk, h), x, target) - full_block_loss(bump_mem_w2(blk, -h), x, target)) / (2.0 * h)

  print("{g.norm.weight[0]}")
  print("{fd_n}")
  print("{g.attn.wq.weight[0, 0]}")
  print("{fd_attn}")
  print("{g.ffn.down.weight[1, 2]}")
  print("{fd_ffn}")
  print("{g.mem.w2[0, 1]}")
  print("{fd_mem}")
}
"#;
    let vals = parse_floats(&native_or_eval_output("autodiff-transformer-titans", source));
    assert_eq!(vals.len(), 8);
    assert_close(vals[0], vals[1], 1e-3, "full_block norm.weight[0] vs fd");
    assert_close(
        vals[2],
        vals[3],
        1e-3,
        "full_block attn.wq.weight[0, 0] vs fd",
    );
    assert_close(
        vals[4],
        vals[5],
        1e-3,
        "full_block ffn.down.weight[1, 2] vs fd",
    );
    assert_close(vals[6], vals[7], 1e-3, "full_block mem.w2[0, 1] vs fd");
}

fn grad_for_sum_comptime_work_is_o1_in_tensor_dims() {
    // Compile-time differentiation of `for` + `sum(for ...)` must not unroll
    // per element, so D=128 compiles cleanly with the same O(1) AST structure as D=4.
    let make_src = |t: usize, d: usize| {
        format!(
            r#"use std.autodiff (grad)

fn contract(w: [{d}, {d}]f32, x: [{t}, {d}]f32) -> f32 {{
  y: [{t}, {d}]f32 = for ti, r {{ sum(for c {{ w[r, c] * x[ti, c] }}) }}
  mean(for ti, r {{ y[ti, r] * y[ti, r] }})
}}

fn main() {{
  w: [{d}, {d}]f32 = for r, c {{ 0.01 }}
  x: [{t}, {d}]f32 = for ti, c {{ 0.02 }}
  _ = grad(contract)(w, x)
}}
"#
        )
    };
    let small = make_src(4, 4);
    let large = make_src(32, 128);
    check(small.as_bytes()).unwrap_or_else(|e| panic!("D=4 failed: {e:?}"));
    check(large.as_bytes()).unwrap_or_else(|e| panic!("D=128 failed: {e:?}"));
}

fn grad_mean_large_multidim_tensor_is_o1_and_exact() {
    // Tests both `.tensor_reduce` (`mean(x)` on `[4, 32, 32]f32`, N = 4096) and
    // `.reduce_for` (`mean(for a, i, j, b { ... })` over `[2, 256, 256, 2]`,
    // N = 262_144 > 100_000) so `dims_product` exceeds the old 100_000 cutoff
    // without allocating a huge stack tensor, verifying O(1) comptime product
    // computation and exact analytical gradients (`1 / 4096` and `1 / 256`).
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)

fn mean_direct(x: [4, 32, 32]f32) -> f32 {
  mean(x)
}

fn mean_outer_4d(x: [256]f32, y: [256]f32, z: [2]f32, w: [2]f32) -> f32 {
  mean(for a, i, j, b { z[a] * x[i] * y[j] * w[b] })
}

fn main() <Console, Alloc> {
  x3: [4, 32, 32]f32 = for b, r, c { 0.5 }
  g1 = grad(mean_direct)(x3)

  x: [256]f32 = for i { 1.0 }
  y: [256]f32 = for j { 1.0 }
  z: [2]f32 = for a { 1.0 }
  w: [2]f32 = for b { 1.0 }
  g2 = grad(mean_outer_4d)(x, y, z, w)

  print("{g1[0, 0, 0]}")
  print("{g1[3, 31, 31]}")
  print("{g2[0]}")
  print("{g2[255]}")
}
"#;
    let vals = parse_floats(&native_or_eval_output("autodiff-mean-large", source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], 1.0_f64 / 4096.0, 1e-8, "mean_direct g1[0, 0, 0]");
    assert_close(vals[1], 1.0_f64 / 4096.0, 1e-8, "mean_direct g1[3, 31, 31]");
    assert_close(vals[2], 1.0_f64 / 256.0, 1e-8, "mean_outer_4d g2[0]");
    assert_close(vals[3], 1.0_f64 / 256.0, 1e-8, "mean_outer_4d g2[255]");
}
