//! Tests for generalized N-dimensional `std.nn` sensory primitives:
//! `Conv[W, B]`, `conv_init`, `conv` (with `stride` and `pad`),
//! `patchify`, and `unpatchify` across 1D audio, 2D images, and 3D video
//! tubelets — including exact numerical checks, `std.autodiff.grad` vs central
//! finite differences, `with device(gpu)` execution, and compile-time shape
//! rejection.

use smith::lower;
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "nn_patchify_unpatchify_roundtrip_1d_2d_3d",
        nn_patchify_unpatchify_roundtrip_1d_2d_3d,
    ),
    (
        "nn_conv_exact_numerical_1d_2d_3d",
        nn_conv_exact_numerical_1d_2d_3d,
    ),
    (
        "nn_conv_autodiff_grad_1d_2d_3d",
        nn_conv_autodiff_grad_1d_2d_3d,
    ),
    (
        "nn_conv_and_patchify_run_in_gpu_device_scope",
        nn_conv_and_patchify_run_in_gpu_device_scope,
    ),
    (
        "nn_conv_and_patchify_reject_invalid_shapes_at_compile_time",
        nn_conv_and_patchify_reject_invalid_shapes_at_compile_time,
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

fn nn_patchify_unpatchify_roundtrip_1d_2d_3d() {
    let source = r#"use std.console (Console, print)
use std.nn (patchify, unpatchify)

fn main() <Console, Alloc> {
  // 1D audio: [8, 2]f32 with patch=2 -> [4, 4]f32 -> [8, 2]f32
  x1: [8, 2]f32 = for t, c { float(t * 10 + c) + 0.25 }
  p1: [4, 4]f32 = patchify(x1, 2)
  r1: [8, 2]f32 = unpatchify(p1, 2)
  r1_nested: [8, 2]f32 = unpatchify(patchify(x1, 2), 2)
  mut eq1: Nat = 1
  loop t in 0..8 {
    loop c in 0..2 {
      if r1[t, c] != x1[t, c] or r1_nested[t, c] != x1[t, c] {
        eq1 = 0
      }
    }
  }
  print("{eq1}")
  // Patch 1 covers t=2,3: [x1[2,0], x1[2,1], x1[3,0], x1[3,1]]
  print("{p1[1, 0]}")
  print("{p1[1, 3]}")

  // 2D image: [4, 6, 3]f32 with patch=2 -> [6, 12]f32 -> [4, 6, 3]f32
  x2: [4, 6, 3]f32 = for h, w, c { float(h * 100 + w * 10 + c) + 0.5 }
  p2: [6, 12]f32 = patchify(x2, 2)
  r2: [4, 6, 3]f32 = unpatchify(p2, 2)
  mut eq2: Nat = 1
  loop h in 0..4 {
    loop w in 0..6 {
      loop c in 0..3 {
        if r2[h, w, c] != x2[h, w, c] {
          eq2 = 0
        }
      }
    }
  }
  print("{eq2}")
  // Patch 4 is grid (bh=1, bw=1) -> h in {2,3}, w in {2,3}
  // q=0 -> (dh=0, dw=0, c=0) => x2[2, 2, 0] = 220.5
  // q=11 -> (dh=1, dw=1, c=2) => x2[3, 3, 2] = 332.5
  print("{p2[4, 0]}")
  print("{p2[4, 11]}")

  // 3D video tubelets: [4, 4, 4, 2]f32 with patch=2 -> [8, 16]f32 -> [4, 4, 4, 2]f32
  x3: [4, 4, 4, 2]f32 = for t, h, w, c { float(t * 1000 + h * 100 + w * 10 + c) + 0.125 }
  p3: [8, 16]f32 = patchify(x3, 2)
  r3: [4, 4, 4, 2]f32 = unpatchify(p3, 2)
  mut eq3: Nat = 1
  loop t in 0..4 {
    loop h in 0..4 {
      loop w in 0..4 {
        loop c in 0..2 {
          if r3[t, h, w, c] != x3[t, h, w, c] {
            eq3 = 0
          }
        }
      }
    }
  }
  print("{eq3}")
  // Patch 7 is grid (bt=1, bh=1, bw=1) -> t,h,w in {2,3}
  // q=0 => x3[2, 2, 2, 0] = 2220.125; q=15 => x3[3, 3, 3, 1] = 3331.125
  print("{p3[7, 0]}")
  print("{p3[7, 15]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 9);
    assert_close(vals[0], 1.0, 0.0, "1D roundtrip bit-for-bit");
    assert_close(vals[1], 20.25, 0.0, "1D p1[1, 0]");
    assert_close(vals[2], 31.25, 0.0, "1D p1[1, 3]");
    assert_close(vals[3], 1.0, 0.0, "2D roundtrip bit-for-bit");
    assert_close(vals[4], 220.5, 0.0, "2D p2[4, 0]");
    assert_close(vals[5], 332.5, 0.0, "2D p2[4, 11]");
    assert_close(vals[6], 1.0, 0.0, "3D roundtrip bit-for-bit");
    assert_close(vals[7], 2220.125, 0.0, "3D p3[7, 0]");
    assert_close(vals[8], 3331.125, 0.0, "3D p3[7, 15]");
}

fn nn_conv_exact_numerical_1d_2d_3d() {
    let source = r#"use std.console (Console, print)
use std.nn.conv (Conv, apply as conv, init as conv_init)
use std.random (seeded)

fn main() <Console, Alloc> {
  // 1D conv: input [4, 2]f32, weight [2, 2, 2]f32, bias [2]f32 -> [3, 2]f32
  x1: [4, 2]f32 = [
    [1.0, 2.0],
    [3.0, 4.0],
    [5.0, 6.0],
    [7.0, 8.0],
  ]
  l1: Conv[[2, 2, 2]f32, [2]f32] = Conv(
    weight: [
      [[1.0, 0.5], [-1.0, 2.0]],
      [[0.0, 1.0], [1.0, -0.5]],
    ],
    bias: [0.25, -0.5],
  )
  y1: [3, 2]f32 = conv(l1, x1)
  // o=0, oc=0: (1*1 + 0.5*3) + (-1*2 + 2*4) + 0.25 = 2.5 + 6.0 + 0.25 = 8.75
  // o=1, oc=1: (0*3 + 1*5) + (1*4 - 0.5*6) - 0.5 = 5.0 + 1.0 - 0.5 = 5.5
  print("{y1[0, 0]}")
  print("{y1[1, 1]}")

  // 2D conv with stride=2, pad=1:
  // input [4, 4, 1]f32 (all values h*4 + w + 1), weight [1, 1, 3, 3]f32 (all 1.0), bias [0.5]
  // padded [6, 6, 1]f32, out_h = (4+2-3)/2 + 1 = 2, out_w = 2 -> [2, 2, 1]f32
  x2: [4, 4, 1]f32 = for h, w, ch { float(h * 4 + w + 1) }
  l2: Conv[[1, 1, 3, 3]f32, [1]f32] = Conv(
    weight: for a, b, c, d { 1.0 },
    bias: [0.5],
  )
  y2: [2, 2, 1]f32 = conv(l2, x2, stride: 2, pad: 1)
  // o=(0,0) covers padded [0..3, 0..3] = input [0..2, 0..2] = 1+2 + 5+6 = 14 + 0.5 = 14.5
  // o=(1,1) covers padded [2..5, 2..5] = input [1..4, 1..4] = (6+7+8)+(10+11+12)+(14+15+16) = 99 + 0.5 = 99.5
  print("{y2[0, 0, 0]}")
  print("{y2[1, 1, 0]}")

  // 3D conv: input [3, 3, 3, 1]f32, weight [1, 1, 2, 2, 2]f32 (all 1.0), bias [1.0]
  // out shape: [2, 2, 2, 1]f32
  x3: [3, 3, 3, 1]f32 = for t, h, w, ch { float(t + h + w) }
  l3: Conv[[1, 1, 2, 2, 2]f32, [1]f32] = Conv(
    weight: for a, b, c, d, e { 1.0 },
    bias: [1.0],
  )
  y3: [2, 2, 2, 1]f32 = conv(l3, x3)
  // o=(0,0,0): sum_{t,h,w in {0,1}} (t+h+w) = 0+1+1+2+1+2+2+3 = 12, + bias 1 = 13.0
  // o=(1,1,1): sum_{t,h,w in {1,2}} (t+h+w) = 12 + 8*3 = 36, + bias 1 = 37.0
  print("{y3[0, 0, 0, 0]}")
  print("{y3[1, 1, 1, 0]}")

  // conv_init determinism and zero bias for 1D, 2D, 3D
  c1a: Conv[[2, 2, 3]f32, [2]f32] = conv_init(seeded(7))
  c1b: Conv[[2, 2, 3]f32, [2]f32] = conv_init(seeded(7))
  c2: Conv[[2, 3, 2, 2]f32, [2]f32] = conv_init(seeded(11))
  c3: Conv[[2, 1, 2, 2, 2]f32, [2]f32] = conv_init(seeded(19))
  print("{c1a.weight[0, 1, 2] - c1b.weight[0, 1, 2]}")
  print("{c1a.bias[0]}")
  print("{c2.bias[1]}")
  print("{c3.bias[0]}")
  print("{c3.weight[1, 0, 1, 1, 1]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 11);
    assert_close(vals[0], 8.75, 1e-5, "1D conv y1[0, 0]");
    assert_close(vals[1], 5.5, 1e-5, "1D conv y1[1, 1]");
    assert_close(vals[2], 14.5, 1e-5, "2D conv stride=2 pad=1 y2[0, 0, 0]");
    assert_close(vals[3], 99.5, 1e-5, "2D conv stride=2 pad=1 y2[1, 1, 0]");
    assert_close(vals[4], 13.0, 1e-5, "3D conv y3[0, 0, 0, 0]");
    assert_close(vals[5], 37.0, 1e-5, "3D conv y3[1, 1, 1, 0]");
    assert_close(vals[6], 0.0, 0.0, "conv_init same seed diff");
    assert_close(vals[7], 0.0, 0.0, "1D conv_init zero bias");
    assert_close(vals[8], 0.0, 0.0, "2D conv_init zero bias");
    assert_close(vals[9], 0.0, 0.0, "3D conv_init zero bias");
    assert!(vals[10].is_finite() && vals[10].abs() > 1e-6);
}

fn nn_conv_autodiff_grad_1d_2d_3d() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn.conv (Conv, apply as conv)

fn loss_1d_w(l: Conv[[1, 1, 2]f32, [1]f32], x: [3, 1]f32) -> f32 {
  y: [2, 1]f32 = conv(l, x)
  y[0, 0] * 1.5 + y[1, 0] * (-2.0)
}

fn loss_1d_x(x: [3, 1]f32, l: Conv[[1, 1, 2]f32, [1]f32]) -> f32 {
  y: [2, 1]f32 = conv(l, x)
  y[0, 0] * 1.5 + y[1, 0] * (-2.0)
}

fn loss_2d_w(l: Conv[[1, 1, 2, 2]f32, [1]f32], x: [2, 2, 1]f32) -> f32 {
  y: [2, 2, 1]f32 = conv(l, x, stride: 2, pad: 1)
  sum(for r, c, ch { y[r, c, ch] * y[r, c, ch] })
}

fn loss_2d_x(x: [2, 2, 1]f32, l: Conv[[1, 1, 2, 2]f32, [1]f32]) -> f32 {
  y: [2, 2, 1]f32 = conv(l, x, stride: 2, pad: 1)
  sum(for r, c, ch { y[r, c, ch] * y[r, c, ch] })
}

fn loss_3d_w(l: Conv[[1, 1, 2, 2, 2]f32, [1]f32], x: [2, 2, 2, 1]f32) -> f32 {
  y: [1, 1, 1, 1]f32 = conv(l, x)
  y[0, 0, 0, 0] * y[0, 0, 0, 0]
}

fn main() <Console, Alloc> {
  h: f32 = 0.001

  // 1D grad w.r.t. layer and input
  l1: Conv[[1, 1, 2]f32, [1]f32] = Conv(weight: [[[0.5, -1.2]]], bias: [0.3])
  x1: [3, 1]f32 = [[1.0], [2.0], [3.0]]
  gl1 = grad(loss_1d_w)(l1, x1)
  gx1 = grad(loss_1d_x)(x1, l1)
  l1_p: Conv[[1, 1, 2]f32, [1]f32] = Conv(weight: [[[0.5 + h, -1.2]]], bias: [0.3])
  l1_m: Conv[[1, 1, 2]f32, [1]f32] = Conv(weight: [[[0.5 - h, -1.2]]], bias: [0.3])
  fd_1d_w = (loss_1d_w(l1_p, x1) - loss_1d_w(l1_m, x1)) / (2.0 * h)
  x1_p: [3, 1]f32 = [[1.0], [2.0 + h], [3.0]]
  x1_m: [3, 1]f32 = [[1.0], [2.0 - h], [3.0]]
  fd_1d_x = (loss_1d_x(x1_p, l1) - loss_1d_x(x1_m, l1)) / (2.0 * h)
  print("{gl1.weight[0, 0, 0]}")
  print("{fd_1d_w}")
  print("{gl1.bias[0]}")
  print("{gx1[1, 0]}")
  print("{fd_1d_x}")

  // 2D grad with stride=2, pad=1 w.r.t. layer and input
  l2: Conv[[1, 1, 2, 2]f32, [1]f32] = Conv(
    weight: [[[[0.4, -0.3], [0.7, 0.2]]]],
    bias: [0.1],
  )
  x2: [2, 2, 1]f32 = for r, c, ch { float(r * 2 + c) * 0.25 + 0.1 }
  gl2 = grad(loss_2d_w)(l2, x2)
  gx2 = grad(loss_2d_x)(x2, l2)
  l2_p: Conv[[1, 1, 2, 2]f32, [1]f32] = Conv(
    weight: [[[[0.4 + h, -0.3], [0.7, 0.2]]]],
    bias: [0.1],
  )
  l2_m: Conv[[1, 1, 2, 2]f32, [1]f32] = Conv(
    weight: [[[[0.4 - h, -0.3], [0.7, 0.2]]]],
    bias: [0.1],
  )
  fd_2d_w = (loss_2d_w(l2_p, x2) - loss_2d_w(l2_m, x2)) / (2.0 * h)
  x2_p: [2, 2, 1]f32 = for r, c, ch { if r == 1 and c == 1 { x2[r, c, ch] + h } else { x2[r, c, ch] } }
  x2_m: [2, 2, 1]f32 = for r, c, ch { if r == 1 and c == 1 { x2[r, c, ch] - h } else { x2[r, c, ch] } }
  fd_2d_x = (loss_2d_x(x2_p, l2) - loss_2d_x(x2_m, l2)) / (2.0 * h)
  print("{gl2.weight[0, 0, 0, 0]}")
  print("{fd_2d_w}")
  print("{gx2[1, 1, 0]}")
  print("{fd_2d_x}")

  // 3D grad w.r.t. layer
  l3: Conv[[1, 1, 2, 2, 2]f32, [1]f32] = Conv(
    weight: for oc, ic, t, r, c { float(t + r + c) * 0.1 + 0.2 },
    bias: [-0.25],
  )
  x3: [2, 2, 2, 1]f32 = for t, r, c, ch { float(t * 4 + r * 2 + c + 1) * 0.1 }
  gl3 = grad(loss_3d_w)(l3, x3)
  l3_p: Conv[[1, 1, 2, 2, 2]f32, [1]f32] = Conv(
    weight: for oc, ic, t, r, c {
      if t == 1 and r == 0 and c == 1 { l3.weight[oc, ic, t, r, c] + h } else { l3.weight[oc, ic, t, r, c] }
    },
    bias: [-0.25],
  )
  l3_m: Conv[[1, 1, 2, 2, 2]f32, [1]f32] = Conv(
    weight: for oc, ic, t, r, c {
      if t == 1 and r == 0 and c == 1 { l3.weight[oc, ic, t, r, c] - h } else { l3.weight[oc, ic, t, r, c] }
    },
    bias: [-0.25],
  )
  fd_3d_w = (loss_3d_w(l3_p, x3) - loss_3d_w(l3_m, x3)) / (2.0 * h)
  print("{gl3.weight[0, 0, 1, 0, 1]}")
  print("{fd_3d_w}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 11);
    assert_close(vals[0], vals[1], 1e-2, "1D grad weight vs fd");
    assert_close(vals[2], -0.5, 1e-5, "1D grad bias (1.5 - 2.0)");
    assert_close(vals[3], vals[4], 1e-2, "1D grad input vs fd");
    assert_close(vals[5], vals[6], 1e-2, "2D grad weight (stride=2, pad=1) vs fd");
    assert_close(vals[7], vals[8], 1e-2, "2D grad input (stride=2, pad=1) vs fd");
    assert_close(vals[9], vals[10], 1e-2, "3D grad weight vs fd");
}

fn nn_conv_and_patchify_run_in_gpu_device_scope() {
    let source = r#"use std.console (Console, print)
use std.gpu
use std.nn (patchify, unpatchify)
use std.nn.conv (Conv, apply as conv, init as conv_init)
use std.random (seeded)

fn gpu_sensory(seed: u64) -> (f32, f32, f32) <Gpu> {
  with device(gpu)
  x2: [4, 4, 2]f32 = for h, w, c { float(h * 4 + w + c) * 0.5 }
  p2: [4, 8]f32 = patchify(x2, 2)
  r2: [4, 4, 2]f32 = unpatchify(p2, 2)
  layer: Conv[[2, 2, 3, 3]f32, [2]f32] = conv_init(seeded(seed))
  y2: [2, 2, 2]f32 = conv(layer, r2, stride: 2, pad: 1)
  (r2[3, 3, 1], p2[3, 7], y2[0, 0, 0])
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  (a, b, c) = gpu_sensory(42)
  print("{a}")
  print("{b}")
  print("{c}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 3);
    // x2[3, 3, 1] = (3*4 + 3 + 1) * 0.5 = 8.0
    assert_close(vals[0], 8.0, 0.0, "gpu unpatchify[3,3,1]");
    assert_close(vals[1], 8.0, 0.0, "gpu patchify[3,7]");
    assert!(vals[2].is_finite(), "gpu conv output must be finite");
}

fn nn_conv_and_patchify_reject_invalid_shapes_at_compile_time() {
    let bad_channels = r#"use std.nn.conv (Conv, apply as conv)

fn main() {
  l: Conv[[2, 3, 2]f32, [2]f32] = Conv(weight: for a, b, c { 0.0 }, bias: [0.0, 0.0])
  x: [4, 2]f32 = for a, b { 1.0 }
  _ = conv(l, x)
}
"#;
    let err = smith::check(bad_channels.as_bytes()).expect_err("channel mismatch must fail");
    assert!(
        err.iter().any(|e| e.message.contains("channel")),
        "expected channel error, got: {err:?}"
    );

    let bad_bias = r#"use std.nn.conv (Conv, apply as conv)

fn main() {
  l: Conv[[2, 1, 2]f32, [3]f32] = Conv(weight: for a, b, c { 0.0 }, bias: [0.0, 0.0, 0.0])
  x: [4, 1]f32 = for a, b { 1.0 }
  _ = conv(l, x)
}
"#;
    let err = smith::check(bad_bias.as_bytes()).expect_err("bias mismatch must fail");
    assert!(
        err.iter().any(|e| e.message.contains("bias")),
        "expected bias error, got: {err:?}"
    );

    let bad_kernel = r#"use std.nn.conv (Conv, apply as conv)

fn main() {
  l: Conv[[1, 1, 5]f32, [1]f32] = Conv(weight: for a, b, c { 0.0 }, bias: [0.0])
  x: [3, 1]f32 = for a, b { 1.0 }
  _ = conv(l, x)
}
"#;
    let err = smith::check(bad_kernel.as_bytes()).expect_err("kernel > input must fail");
    assert!(
        err.iter().any(|e| e.message.contains("kernel")),
        "expected kernel size error, got: {err:?}"
    );

    let bad_patch = r#"use std.nn (patchify)

fn main() {
  x: [5, 4, 2]f32 = for a, b, c { 1.0 }
  _ = patchify(x, 2)
}
"#;
    let err = smith::check(bad_patch.as_bytes()).expect_err("non-divisible patchify must fail");
    assert!(
        err.iter().any(|e| e.message.contains("divisible")),
        "expected divisibility error, got: {err:?}"
    );

    let bad_unpatch = r#"use std.nn (patchify, unpatchify)

fn main() {
  x: [4, 4, 2]f32 = for a, b, c { 1.0 }
  p: [4, 8]f32 = patchify(x, 2)
  _: [6, 4, 2]f32 = unpatchify(p, 2)
}
"#;
    let err = smith::check(bad_unpatch.as_bytes()).expect_err("mismatched unpatchify must fail");
    assert!(
        err.iter().any(|e| e.message.contains("shape")),
        "expected shape mismatch error, got: {err:?}"
    );
}
