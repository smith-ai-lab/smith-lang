//! Tests for `std.nn` Transformer / SSM building blocks:
//! `RMSNorm[d]`, `rms_norm_init`, `rms_norm`, and `SwiGLU[i, h]`,
//! `swiglu_init`, `swiglu` across 1D, 2D, and 3D inputs — covering exact
//! reference math (`1e-5`), `std.autodiff.grad` vs central finite differences
//! (`1e-3`), `with device(gpu)` execution, `std.safetensors` round-trip, and
//! compile-time shape rejection.

use smith::lower;
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "nn_rms_norm_exact_reference_1d_2d_3d",
        nn_rms_norm_exact_reference_1d_2d_3d,
    ),
    (
        "nn_swiglu_exact_reference_1d_2d_3d",
        nn_swiglu_exact_reference_1d_2d_3d,
    ),
    (
        "nn_rms_norm_autodiff_grad_1d_2d_3d",
        nn_rms_norm_autodiff_grad_1d_2d_3d,
    ),
    (
        "nn_swiglu_autodiff_grad_1d_2d",
        nn_swiglu_autodiff_grad_1d_2d,
    ),
    (
        "nn_swiglu_autodiff_grad_3d",
        nn_swiglu_autodiff_grad_3d,
    ),
    (
        "nn_rms_norm_and_swiglu_gpu_device_scope",
        nn_rms_norm_and_swiglu_gpu_device_scope,
    ),
    (
        "nn_rms_norm_and_swiglu_safetensors_roundtrip",
        nn_rms_norm_and_swiglu_safetensors_roundtrip,
    ),
    (
        "nn_rms_norm_and_swiglu_reject_mismatched_shapes",
        nn_rms_norm_and_swiglu_reject_mismatched_shapes,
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

fn ref_rms_norm(w: &[f64], x: &[f64], eps: f64) -> Vec<f64> {
    let ms = x.iter().map(|v| v * v).sum::<f64>() / (x.len() as f64);
    let inv = 1.0 / (ms + eps).sqrt();
    w.iter().zip(x.iter()).map(|(wi, xi)| wi * xi * inv).collect()
}

fn ref_silu(z: f64) -> f64 {
    z / (1.0 + (-z).exp())
}

fn ref_swiglu(
    gw: &[&[f64]],
    gb: &[f64],
    uw: &[&[f64]],
    ub: &[f64],
    dw: &[&[f64]],
    db: &[f64],
    x: &[f64],
) -> Vec<f64> {
    let h = gw.len();
    let mut hid = vec![0.0; h];
    for j in 0..h {
        let g: f64 = gw[j].iter().zip(x.iter()).map(|(a, b)| a * b).sum::<f64>() + gb[j];
        let u: f64 = uw[j].iter().zip(x.iter()).map(|(a, b)| a * b).sum::<f64>() + ub[j];
        hid[j] = ref_silu(g) * u;
    }
    let out_d = dw.len();
    let mut out = vec![0.0; out_d];
    for o in 0..out_d {
        out[o] = dw[o].iter().zip(hid.iter()).map(|(a, b)| a * b).sum::<f64>() + db[o];
    }
    out
}

fn nn_rms_norm_exact_reference_1d_2d_3d() {
    let source = r#"use std.console (Console, print)
use std.nn.norm (RMSNorm, init_rms as rms_norm_init, rms_norm)

fn main() <Console, Alloc> {
  // Unit init check
  n_unit: RMSNorm[3] = rms_norm_init()
  print("{n_unit.weight[0]}")
  print("{n_unit.weight[2]}")

  // Learned weight RMSNorm
  n: RMSNorm[3] = RMSNorm(weight: [1.5, 0.5, -2.0])

  // 1D: [3]f32 (default eps = 1e-5)
  x1: [3]f32 = [1.0, -2.0, 3.0]
  y1 = rms_norm(n, x1)
  print("{y1[0]}")
  print("{y1[1]}")
  print("{y1[2]}")

  // 1D with custom eps = 0.25
  y1_eps = rms_norm(n, x1, eps: 0.25)
  print("{y1_eps[0]}")

  // 2D: [2, 3]f32
  x2: [2, 3]f32 = [
    [1.0, -2.0, 3.0],
    [-0.5, 0.25, 1.5],
  ]
  y2 = rms_norm(n, x2)
  print("{y2[0, 0]}")
  print("{y2[1, 0]}")
  print("{y2[1, 1]}")
  print("{y2[1, 2]}")

  // 3D: [2, 2, 3]f32
  x3: [2, 2, 3]f32 = [
    [
      [1.0, -2.0, 3.0],
      [-0.5, 0.25, 1.5],
    ],
    [
      [0.1, 0.2, -0.3],
      [2.0, 2.0, -1.0],
    ],
  ]
  y3 = rms_norm(n, x3)
  print("{y3[1, 0, 0]}")
  print("{y3[1, 0, 2]}")
  print("{y3[1, 1, 1]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 13);
    assert_close(vals[0], 1.0, 0.0, "rms_norm_init weight[0]");
    assert_close(vals[1], 1.0, 0.0, "rms_norm_init weight[2]");

    let w = [1.5, 0.5, -2.0];
    let r1 = ref_rms_norm(&w, &[1.0, -2.0, 3.0], 1e-5);
    assert_close(vals[2], r1[0], 1e-5, "1D y1[0]");
    assert_close(vals[3], r1[1], 1e-5, "1D y1[1]");
    assert_close(vals[4], r1[2], 1e-5, "1D y1[2]");

    let r1_eps = ref_rms_norm(&w, &[1.0, -2.0, 3.0], 0.25);
    assert_close(vals[5], r1_eps[0], 1e-5, "1D custom eps y1_eps[0]");

    let r2_1 = ref_rms_norm(&w, &[-0.5, 0.25, 1.5], 1e-5);
    assert_close(vals[6], r1[0], 1e-5, "2D y2[0,0]");
    assert_close(vals[7], r2_1[0], 1e-5, "2D y2[1,0]");
    assert_close(vals[8], r2_1[1], 1e-5, "2D y2[1,1]");
    assert_close(vals[9], r2_1[2], 1e-5, "2D y2[1,2]");

    let r3_10 = ref_rms_norm(&w, &[0.1, 0.2, -0.3], 1e-5);
    let r3_11 = ref_rms_norm(&w, &[2.0, 2.0, -1.0], 1e-5);
    assert_close(vals[10], r3_10[0], 1e-5, "3D y3[1,0,0]");
    assert_close(vals[11], r3_10[2], 1e-5, "3D y3[1,0,2]");
    assert_close(vals[12], r3_11[1], 1e-5, "3D y3[1,1,1]");
}

fn nn_swiglu_exact_reference_1d_2d_3d() {
    let source = r#"use std.console (Console, print)
use std.nn.linear (Linear)
use std.nn.swiglu (SwiGLU, apply as swiglu, init as swiglu_init)
use std.random (seeded)

fn main() <Console, Alloc> {
  // Deterministic init and zero biases
  b_a: SwiGLU[2, 3] = swiglu_init(seeded(7))
  b_b: SwiGLU[2, 3] = swiglu_init(seeded(7))
  print("{b_a.gate.weight[0, 1] - b_b.gate.weight[0, 1]}")
  print("{b_a.gate.bias[0]}")
  print("{b_a.up.bias[1]}")
  print("{b_a.down.bias[0]}")

  // Explicit SwiGLU[2, 3]
  blk: SwiGLU[2, 3] = SwiGLU(
    gate: Linear(
      weight: [[0.5, -0.25], [-0.3, 0.8], [0.4, 0.6]],
      bias: [0.1, -0.2, 0.05],
    ),
    up: Linear(
      weight: [[-0.4, 0.7], [0.2, -0.5], [0.9, -0.1]],
      bias: [-0.05, 0.15, 0.0],
    ),
    down: Linear(
      weight: [[0.6, -0.4, 0.3], [-0.2, 0.5, 0.7]],
      bias: [0.25, -0.1],
    ),
  )

  // 1D: [2]f32
  x1: [2]f32 = [1.2, -0.8]
  y1 = swiglu(blk, x1)
  print("{y1[0]}")
  print("{y1[1]}")

  // 2D: [2, 2]f32
  x2: [2, 2]f32 = [
    [1.2, -0.8],
    [-0.5, 1.5],
  ]
  y2 = swiglu(blk, x2)
  print("{y2[0, 0]}")
  print("{y2[1, 0]}")
  print("{y2[1, 1]}")

  // 3D: [2, 2, 2]f32
  x3: [2, 2, 2]f32 = [
    [[1.2, -0.8], [-0.5, 1.5]],
    [[0.3, 0.4], [-1.1, -0.6]],
  ]
  y3 = swiglu(blk, x3)
  print("{y3[1, 0, 0]}")
  print("{y3[1, 0, 1]}")
  print("{y3[1, 1, 0]}")
  print("{y3[1, 1, 1]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 13);
    assert_close(vals[0], 0.0, 0.0, "swiglu_init determinism");
    assert_close(vals[1], 0.0, 0.0, "swiglu_init gate zero bias");
    assert_close(vals[2], 0.0, 0.0, "swiglu_init up zero bias");
    assert_close(vals[3], 0.0, 0.0, "swiglu_init down zero bias");

    let gw: [&[f64]; 3] = [&[0.5, -0.25], &[-0.3, 0.8], &[0.4, 0.6]];
    let gb = [0.1, -0.2, 0.05];
    let uw: [&[f64]; 3] = [&[-0.4, 0.7], &[0.2, -0.5], &[0.9, -0.1]];
    let ub = [-0.05, 0.15, 0.0];
    let dw: [&[f64]; 2] = [&[0.6, -0.4, 0.3], &[-0.2, 0.5, 0.7]];
    let db = [0.25, -0.1];

    let r1 = ref_swiglu(&gw, &gb, &uw, &ub, &dw, &db, &[1.2, -0.8]);
    let r2 = ref_swiglu(&gw, &gb, &uw, &ub, &dw, &db, &[-0.5, 1.5]);
    let r3_10 = ref_swiglu(&gw, &gb, &uw, &ub, &dw, &db, &[0.3, 0.4]);
    let r3_11 = ref_swiglu(&gw, &gb, &uw, &ub, &dw, &db, &[-1.1, -0.6]);

    assert_close(vals[4], r1[0], 1e-5, "1D y1[0]");
    assert_close(vals[5], r1[1], 1e-5, "1D y1[1]");
    assert_close(vals[6], r1[0], 1e-5, "2D y2[0,0]");
    assert_close(vals[7], r2[0], 1e-5, "2D y2[1,0]");
    assert_close(vals[8], r2[1], 1e-5, "2D y2[1,1]");
    assert_close(vals[9], r3_10[0], 1e-5, "3D y3[1,0,0]");
    assert_close(vals[10], r3_10[1], 1e-5, "3D y3[1,0,1]");
    assert_close(vals[11], r3_11[0], 1e-5, "3D y3[1,1,0]");
    assert_close(vals[12], r3_11[1], 1e-5, "3D y3[1,1,1]");
}

fn nn_rms_norm_autodiff_grad_1d_2d_3d() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn.norm (RMSNorm, rms_norm)

fn loss_1d_x(x: [3]f32, n: RMSNorm[3]) -> f32 {
  y = rms_norm(n, x)
  y[0] * 1.1 + y[1] * (-0.7) + y[2] * 0.5
}

fn loss_1d_w(n: RMSNorm[3], x: [3]f32) -> f32 {
  y = rms_norm(n, x)
  y[0] * 1.1 + y[1] * (-0.7) + y[2] * 0.5
}

fn loss_2d_x(x: [2, 3]f32, n: RMSNorm[3]) -> f32 {
  y = rms_norm(n, x)
  sum(for b, c { y[b, c] * y[b, c] * float(b + 1) + y[b, c] * float(c + 1) * 0.25 })
}

fn loss_2d_w(n: RMSNorm[3], x: [2, 3]f32) -> f32 {
  y = rms_norm(n, x)
  sum(for b, c { y[b, c] * y[b, c] * float(b + 1) + y[b, c] * float(c + 1) * 0.25 })
}

fn loss_3d_x(x: [2, 2, 3]f32, n: RMSNorm[3]) -> f32 {
  y = rms_norm(n, x)
  sum(for b, t, c { y[b, t, c] * float(b * 3 + t + c + 1) * 0.15 })
}

fn loss_3d_w(n: RMSNorm[3], x: [2, 2, 3]f32) -> f32 {
  y = rms_norm(n, x)
  sum(for b, t, c { y[b, t, c] * float(b * 3 + t + c + 1) * 0.15 })
}

fn main() <Console, Alloc> {
  h: f32 = 0.001
  n: RMSNorm[3] = RMSNorm(weight: [1.2, 0.8, -0.6])
  n_p: RMSNorm[3] = RMSNorm(weight: [1.2 + h, 0.8, -0.6])
  n_m: RMSNorm[3] = RMSNorm(weight: [1.2 - h, 0.8, -0.6])

  // 1D
  x1: [3]f32 = [0.6, -1.1, 0.9]
  gx1 = grad(loss_1d_x)(x1, n)
  gw1 = grad(loss_1d_w)(n, x1)
  fd_1x = (loss_1d_x([0.6 + h, -1.1, 0.9], n) - loss_1d_x([0.6 - h, -1.1, 0.9], n)) / (2.0 * h)
  fd_1w = (loss_1d_w(n_p, x1) - loss_1d_w(n_m, x1)) / (2.0 * h)
  print("{gx1[0]}")
  print("{fd_1x}")
  print("{gw1.weight[0]}")
  print("{fd_1w}")

  // 2D
  x2: [2, 3]f32 = [[0.6, -1.1, 0.9], [-0.4, 0.7, 1.3]]
  gx2 = grad(loss_2d_x)(x2, n)
  gw2 = grad(loss_2d_w)(n, x2)
  x2_p: [2, 3]f32 = [[0.6, -1.1, 0.9], [-0.4, 0.7 + h, 1.3]]
  x2_m: [2, 3]f32 = [[0.6, -1.1, 0.9], [-0.4, 0.7 - h, 1.3]]
  fd_2x = (loss_2d_x(x2_p, n) - loss_2d_x(x2_m, n)) / (2.0 * h)
  fd_2w = (loss_2d_w(n_p, x2) - loss_2d_w(n_m, x2)) / (2.0 * h)
  print("{gx2[1, 1]}")
  print("{fd_2x}")
  print("{gw2.weight[0]}")
  print("{fd_2w}")

  // 3D
  x3: [2, 2, 3]f32 = [
    [[0.6, -1.1, 0.9], [-0.4, 0.7, 1.3]],
    [[0.5, 0.8, -0.3], [-1.0, 0.2, 0.6]],
  ]
  gx3 = grad(loss_3d_x)(x3, n)
  gw3 = grad(loss_3d_w)(n, x3)
  x3_p: [2, 2, 3]f32 = for b, t, c {
    if b == 1 and t == 0 and c == 2 { x3[b, t, c] + h } else { x3[b, t, c] }
  }
  x3_m: [2, 2, 3]f32 = for b, t, c {
    if b == 1 and t == 0 and c == 2 { x3[b, t, c] - h } else { x3[b, t, c] }
  }
  fd_3x = (loss_3d_x(x3_p, n) - loss_3d_x(x3_m, n)) / (2.0 * h)
  fd_3w = (loss_3d_w(n_p, x3) - loss_3d_w(n_m, x3)) / (2.0 * h)
  print("{gx3[1, 0, 2]}")
  print("{fd_3x}")
  print("{gw3.weight[0]}")
  print("{fd_3w}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 12);
    assert_close(vals[0], vals[1], 1e-3, "1D rms_norm grad x vs fd");
    assert_close(vals[2], vals[3], 1e-3, "1D rms_norm grad weight vs fd");
    assert_close(vals[4], vals[5], 1e-3, "2D rms_norm grad x vs fd");
    assert_close(vals[6], vals[7], 1e-3, "2D rms_norm grad weight vs fd");
    assert_close(vals[8], vals[9], 1e-3, "3D rms_norm grad x vs fd");
    assert_close(vals[10], vals[11], 1e-3, "3D rms_norm grad weight vs fd");
}

fn nn_swiglu_autodiff_grad_1d_2d() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn.linear (Linear)
use std.nn.swiglu (SwiGLU, apply as swiglu)

fn make_blk() -> SwiGLU[2, 2] {
  SwiGLU(
    gate: Linear(
      weight: [[0.5, -0.25], [-0.3, 0.6]],
      bias: [0.1, -0.15],
    ),
    up: Linear(
      weight: [[-0.4, 0.5], [0.2, -0.45]],
      bias: [-0.05, 0.1],
    ),
    down: Linear(
      weight: [[0.5, -0.35], [-0.2, 0.45]],
      bias: [0.2, -0.1],
    ),
  )
}

fn loss_1d_x(x: [2]f32, blk: SwiGLU[2, 2]) -> f32 {
  y = swiglu(blk, x)
  y[0] * 1.2 + y[1] * (-0.8)
}

fn loss_1d_w(blk: SwiGLU[2, 2], x: [2]f32) -> f32 {
  y = swiglu(blk, x)
  y[0] * 1.2 + y[1] * (-0.8)
}

fn loss_2d_x(x: [2, 2]f32, blk: SwiGLU[2, 2]) -> f32 {
  y = swiglu(blk, x)
  sum(for b, c { y[b, c] * float(b + c + 1) * 0.4 })
}

fn loss_2d_w(blk: SwiGLU[2, 2], x: [2, 2]f32) -> f32 {
  y = swiglu(blk, x)
  sum(for b, c { y[b, c] * float(b + c + 1) * 0.4 })
}

fn bump_gate(blk: SwiGLU[2, 2], delta: f32) -> SwiGLU[2, 2] {
  SwiGLU(
    gate: Linear(
      weight: for r, c {
        if r == 0 and c == 1 { blk.gate.weight[r, c] + delta } else { blk.gate.weight[r, c] }
      },
      bias: blk.gate.bias,
    ),
    up: blk.up,
    down: blk.down,
  )
}

fn bump_down(blk: SwiGLU[2, 2], delta: f32) -> SwiGLU[2, 2] {
  SwiGLU(
    gate: blk.gate,
    up: blk.up,
    down: Linear(
      weight: for r, c {
        if r == 1 and c == 0 { blk.down.weight[r, c] + delta } else { blk.down.weight[r, c] }
      },
      bias: blk.down.bias,
    ),
  )
}

fn main() <Console, Alloc> {
  h: f32 = 0.001
  blk = make_blk()
  blk_gp = bump_gate(blk, h)
  blk_gm = bump_gate(blk, -h)
  blk_dp = bump_down(blk, h)
  blk_dm = bump_down(blk, -h)

  // 1D
  x1: [2]f32 = [0.8, -0.6]
  gx1 = grad(loss_1d_x)(x1, blk)
  gw1 = grad(loss_1d_w)(blk, x1)
  fd_1x = (loss_1d_x([0.8 + h, -0.6], blk) - loss_1d_x([0.8 - h, -0.6], blk)) / (2.0 * h)
  fd_1g = (loss_1d_w(blk_gp, x1) - loss_1d_w(blk_gm, x1)) / (2.0 * h)
  fd_1d = (loss_1d_w(blk_dp, x1) - loss_1d_w(blk_dm, x1)) / (2.0 * h)
  print("{gx1[0]}")
  print("{fd_1x}")
  print("{gw1.gate.weight[0, 1]}")
  print("{fd_1g}")
  print("{gw1.down.weight[1, 0]}")
  print("{fd_1d}")

  // 2D
  x2: [2, 2]f32 = [[0.8, -0.6], [-0.4, 0.9]]
  gx2 = grad(loss_2d_x)(x2, blk)
  gw2 = grad(loss_2d_w)(blk, x2)
  x2_p: [2, 2]f32 = [[0.8, -0.6], [-0.4, 0.9 + h]]
  x2_m: [2, 2]f32 = [[0.8, -0.6], [-0.4, 0.9 - h]]
  fd_2x = (loss_2d_x(x2_p, blk) - loss_2d_x(x2_m, blk)) / (2.0 * h)
  fd_2g = (loss_2d_w(blk_gp, x2) - loss_2d_w(blk_gm, x2)) / (2.0 * h)
  print("{gx2[1, 1]}")
  print("{fd_2x}")
  print("{gw2.gate.weight[0, 1]}")
  print("{fd_2g}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 10);
    assert_close(vals[0], vals[1], 1e-3, "1D swiglu grad x vs fd");
    assert_close(vals[2], vals[3], 1e-3, "1D swiglu grad gate.weight vs fd");
    assert_close(vals[4], vals[5], 1e-3, "1D swiglu grad down.weight vs fd");
    assert_close(vals[6], vals[7], 1e-3, "2D swiglu grad x vs fd");
    assert_close(vals[8], vals[9], 1e-3, "2D swiglu grad gate.weight vs fd");
}

fn nn_swiglu_autodiff_grad_3d() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn.linear (Linear)
use std.nn.swiglu (SwiGLU, apply as swiglu)

fn make_blk() -> SwiGLU[2, 2] {
  SwiGLU(
    gate: Linear(
      weight: [[0.5, -0.25], [-0.3, 0.6]],
      bias: [0.1, -0.15],
    ),
    up: Linear(
      weight: [[-0.4, 0.5], [0.2, -0.45]],
      bias: [-0.05, 0.1],
    ),
    down: Linear(
      weight: [[0.5, -0.35], [-0.2, 0.45]],
      bias: [0.2, -0.1],
    ),
  )
}

fn loss_3d_x(x: [1, 2, 2]f32, blk: SwiGLU[2, 2]) -> f32 {
  y = swiglu(blk, x)
  sum(for b, t, c { y[b, t, c] * float(b * 2 + t + c + 1) * 0.2 })
}

fn loss_3d_w(blk: SwiGLU[2, 2], x: [1, 2, 2]f32) -> f32 {
  y = swiglu(blk, x)
  sum(for b, t, c { y[b, t, c] * float(b * 2 + t + c + 1) * 0.2 })
}

fn bump_down(blk: SwiGLU[2, 2], delta: f32) -> SwiGLU[2, 2] {
  SwiGLU(
    gate: blk.gate,
    up: blk.up,
    down: Linear(
      weight: for r, c {
        if r == 1 and c == 0 { blk.down.weight[r, c] + delta } else { blk.down.weight[r, c] }
      },
      bias: blk.down.bias,
    ),
  )
}

fn main() <Console, Alloc> {
  h: f32 = 0.001
  blk = make_blk()
  blk_dp = bump_down(blk, h)
  blk_dm = bump_down(blk, -h)

  x3: [1, 2, 2]f32 = [[[0.8, -0.6], [-0.4, 0.9]]]
  gx3 = grad(loss_3d_x)(x3, blk)
  gw3 = grad(loss_3d_w)(blk, x3)
  x3_p: [1, 2, 2]f32 = for b, t, c {
    if t == 1 and c == 0 { x3[b, t, c] + h } else { x3[b, t, c] }
  }
  x3_m: [1, 2, 2]f32 = for b, t, c {
    if t == 1 and c == 0 { x3[b, t, c] - h } else { x3[b, t, c] }
  }
  fd_3x = (loss_3d_x(x3_p, blk) - loss_3d_x(x3_m, blk)) / (2.0 * h)
  fd_3d = (loss_3d_w(blk_dp, x3) - loss_3d_w(blk_dm, x3)) / (2.0 * h)
  print("{gx3[0, 1, 0]}")
  print("{fd_3x}")
  print("{gw3.down.weight[1, 0]}")
  print("{fd_3d}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], vals[1], 1e-3, "3D swiglu grad x vs fd");
    assert_close(vals[2], vals[3], 1e-3, "3D swiglu grad down.weight vs fd");
}

fn nn_rms_norm_and_swiglu_gpu_device_scope() {
    let source = r#"use std.console (Console, print)
use std.gpu
use std.nn.norm (RMSNorm, init_rms as rms_norm_init, rms_norm)
use std.nn.swiglu (SwiGLU, apply as swiglu, init as swiglu_init)
use std.random (seeded)

fn block_forward_cpu(n: RMSNorm[4], blk: SwiGLU[4, 6], x: [2, 3, 4]f32) -> [2, 3, 4]f32 {
  h = rms_norm(n, x)
  swiglu(blk, h)
}

fn block_forward_gpu(n: RMSNorm[4], blk: SwiGLU[4, 6], x: [2, 3, 4]f32) -> [2, 3, 4]f32 <Gpu> {
  with device(gpu)
  h = rms_norm(n, x)
  swiglu(blk, h)
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  n: RMSNorm[4] = rms_norm_init()
  blk: SwiGLU[4, 6] = swiglu_init(seeded(19))
  x: [2, 3, 4]f32 = for b, t, c { float(b * 6 + t * 2 + c) * 0.25 - 0.75 }
  y_cpu = block_forward_cpu(n, blk, x)
  y_gpu = block_forward_gpu(n, blk, x)
  mut max_diff: f32 = 0.0
  loop b in 0..2 {
    loop t in 0..3 {
      loop c in 0..4 {
        d = y_cpu[b, t, c] - y_gpu[b, t, c]
        ad = if d < 0.0 { -d } else { d }
        if ad > max_diff {
          max_diff = ad
        }
      }
    }
  }
  print("{max_diff}")
  print("{y_gpu[1, 2, 3]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 2);
    assert_close(vals[0], 0.0, 1e-5, "GPU vs CPU max diff");
    assert!(vals[1].is_finite(), "GPU output must be finite");
}

fn nn_rms_norm_and_swiglu_safetensors_roundtrip() {
    let source = r#"use std.console (Console, print)
use std.fs (memory)
use std.nn.norm (RMSNorm, rms_norm)
use std.nn.swiglu (SwiGLU, apply as swiglu, init as swiglu_init)
use std.random (seeded)
use std.safetensors

struct FfnBlock {
  norm: RMSNorm[3]
  ffn: SwiGLU[3, 4]
}

fn forward(m: FfnBlock, x: [2, 3]f32) -> [2, 3]f32 {
  h = rms_norm(m.norm, x)
  swiglu(m.ffn, h)
}

fn main() <Console, Alloc> {
  m = FfnBlock(
    norm: RMSNorm(weight: [1.25, -0.5, 0.875]),
    ffn: swiglu_init(seeded(42)),
  )
  ok = memory([]) {
    match safetensors.save("ffn.safetensors", m) {
      .ok(_) {
        match safetensors.load[FfnBlock]("ffn.safetensors") {
          .ok(loaded) {
            mut same = true
            loop c in 0..3 {
              if m.norm.weight[c] != loaded.norm.weight[c] { same = false }
            }
            loop r in 0..4 {
              loop c in 0..3 {
                if m.ffn.gate.weight[r, c] != loaded.ffn.gate.weight[r, c] { same = false }
                if m.ffn.up.weight[r, c] != loaded.ffn.up.weight[r, c] { same = false }
              }
            }
            loop r in 0..3 {
              loop c in 0..4 {
                if m.ffn.down.weight[r, c] != loaded.ffn.down.weight[r, c] { same = false }
              }
            }
            x: [2, 3]f32 = [[0.5, -1.25, 2.0], [-0.75, 0.25, 1.5]]
            y1 = forward(m, x)
            y2 = forward(loaded, x)
            loop b in 0..2 {
              loop c in 0..3 {
                if y1[b, c] != y2[b, c] { same = false }
              }
            }
            same
          }
          .err(_) { false }
        }
      }
      .err(_) { false }
    }
  }
  print("{ok}")
}
"#;
    assert_eq!(eval_output(source).trim(), "true");
}

fn nn_rms_norm_and_swiglu_reject_mismatched_shapes() {
    let bad_rms = r#"use std.nn.norm (RMSNorm, init_rms as rms_norm_init, rms_norm)

fn main() {
  n: RMSNorm[4] = rms_norm_init()
  x: [2, 3]f32 = for a, b { 1.0 }
  _ = rms_norm(n, x)
}
"#;
    let err = smith::check(bad_rms.as_bytes()).expect_err("mismatched RMSNorm dim must fail");
    assert!(
        err.iter().any(|e| e.message.contains("dimension")),
        "expected dimension error, got: {err:?}"
    );

    let bad_swiglu = r#"use std.nn.swiglu (SwiGLU, apply as swiglu, init as swiglu_init)
use std.random (seeded)

fn main() {
  blk: SwiGLU[4, 6] = swiglu_init(seeded(1))
  x: [2, 3]f32 = for a, b { 1.0 }
  _ = swiglu(blk, x)
}
"#;
    let err = smith::check(bad_swiglu.as_bytes()).expect_err("mismatched SwiGLU dim must fail");
    assert!(
        err.iter().any(|e| e.message.contains("dimension")),
        "expected dimension error, got: {err:?}"
    );
}
