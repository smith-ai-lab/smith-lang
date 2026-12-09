//! Tests for `std.nn` 2D vision primitives: `patchify`, `unpatchify`,
//! `Conv2d`, `conv2d_init`, and `conv2d`, including exact round-trip recovery,
//! hand-computed convolution reference values across strides and padding,
//! compile-time shape checking, `std.autodiff.grad` vs finite differences,
//! and `with device(gpu)` compatibility.

use smith::{check, lower};
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "std_nn_patchify_unpatchify_round_trip",
        std_nn_patchify_unpatchify_round_trip,
    ),
    (
        "std_nn_conv2d_init_and_forward_reference",
        std_nn_conv2d_init_and_forward_reference,
    ),
    (
        "std_nn_conv2d_grad_matches_finite_differences",
        std_nn_conv2d_grad_matches_finite_differences,
    ),
    (
        "std_nn_patchify_and_conv2d_in_gpu_device_scope",
        std_nn_patchify_and_conv2d_in_gpu_device_scope,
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

fn std_nn_patchify_unpatchify_round_trip() {
    let source = r#"use std.console (Console, print)
use std.nn (patchify, unpatchify)

fn main() <Console, Alloc> {
  // 4x4x3 frame with unique values per (r, c, ch)
  img: [4, 4, 3]f32 = for r, c, ch {
    float(r * 100 + c * 10 + ch) + 0.25
  }
  patches: [4, 12]f32 = patchify[2, 2, 2, 3](img)
  rebuilt: [4, 4, 3]f32 = unpatchify[2, 2, 2, 3](patches)

  // Check patch layout:
  // patch 0 = top-left (r in 0..2, c in 0..2): elem (1, 1, 2) is at k = (1*2+1)*3+2 = 11
  // patch 1 = top-right (r in 0..2, c in 2..4): elem (0, 2, 1) is at k = 1
  // patch 3 = bottom-right (r in 2..4, c in 2..4): elem (3, 3, 2) is at k = 11
  print("{patches[0, 11]}")
  print("{patches[1, 1]}")
  print("{patches[3, 11]}")

  // Exact bit-for-bit round-trip error for 4x4x3
  err_sq = sum(for r, c, ch { (rebuilt[r, c, ch] - img[r, c, ch]) ^ 2 })
  print("{err_sq}")

  // Non-square 4x6x2 frame with 2x2 patches (ph=2, pw=3, p=2, c=2 -> [6, 8]f32)
  rect: [4, 6, 2]f32 = for r, c, ch {
    float(r * 20 + c * 3 + ch) - 1.5
  }
  rect_patches: [6, 8]f32 = patchify[2, 3, 2, 2](rect)
  rect_rebuilt: [4, 6, 2]f32 = unpatchify[2, 3, 2, 2](rect_patches)
  err_rect = sum(for r, c, ch { (rect_rebuilt[r, c, ch] - rect[r, c, ch]) ^ 2 })
  print("{err_rect}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 5);
    // img[1, 1, 2] = 112.25
    assert_close(vals[0], 112.25, 0.0, "patches[0, 11]");
    // img[0, 2, 1] = 21.25
    assert_close(vals[1], 21.25, 0.0, "patches[1, 1]");
    // img[3, 3, 2] = 332.25
    assert_close(vals[2], 332.25, 0.0, "patches[3, 11]");
    // Exact round-trip recovery
    assert_close(vals[3], 0.0, 0.0, "4x4x3 round-trip squared error");
    assert_close(vals[4], 0.0, 0.0, "4x6x2 round-trip squared error");

    // Static shape mismatch must be refused at compile time.
    let bad_shape = r#"use std.nn (patchify)

fn bad(img: [5, 4, 3]f32) -> [4, 12]f32 {
  patchify[2, 2, 2, 3](img)
}
"#;
    assert!(
        check(bad_shape.as_bytes()).is_err(),
        "expected compile-time shape mismatch for 5x4x3 into patchify[2, 2, 2, 3]"
    );
}

fn std_nn_conv2d_init_and_forward_reference() {
    let source = r#"use std.console (Console, print)
use std.nn (Conv2d, conv2d, conv2d_init)
use std.random (seeded)

fn main() <Console, Alloc> {
  // 1. Deterministic initialization and zero bias
  a: Conv2d[1, 2, 2, 2] = conv2d_init(seeded(42))
  b: Conv2d[1, 2, 2, 2] = conv2d_init(seeded(42))
  c: Conv2d[1, 2, 2, 2] = conv2d_init(seeded(99))
  print("{a.weight[0, 0, 0, 0] - b.weight[0, 0, 0, 0]}")
  print("{a.weight[1, 0, 1, 1] - b.weight[1, 0, 1, 1]}")
  print("{a.bias[0]}")
  print("{a.bias[1]}")
  print("{a.weight[0, 0, 0, 0] - c.weight[0, 0, 0, 0]}")

  // 2. Hand-computed Conv2d with stride=1, pad=0 (default args)
  // input: [3, 3, 1] with values [[1, 2, 3], [4, 5, 6], [7, 8, 9]]
  // weight: [1, 1, 2, 2] with values [[1, 0], [0, -1]], bias: [0.5]
  // output [2, 2, 1]:
  //   (0,0): 1*1 + (-1)*5 + 0.5 = -3.5
  //   (1,1): 1*5 + (-1)*9 + 0.5 = -3.5
  img3: [3, 3, 1]f32 = for r, col, ch { float(r * 3 + col + 1) }
  k2: Conv2d[1, 1, 2, 2] = Conv2d(
    weight: for oc, ic, ky, kx {
      if ky == 0 and kx == 0 { 1.0 } else if ky == 1 and kx == 1 { -1.0 } else { 0.0 }
    },
    bias: [0.5],
  )
  out_s1: [2, 2, 1]f32 = conv2d(k2, img3, stride: 1, pad: 0)
  print("{out_s1[0, 0, 0]}")
  print("{out_s1[1, 1, 0]}")

  // 3. Stride=2, pad=0 on [4, 4, 1] with 2x2 sum kernel -> [2, 2, 1]
  // img4[r, col, 0] = r * 4 + col + 1 (1..16)
  // (0,0): 1+2+5+6 = 14
  // (0,1): 3+4+7+8 = 22
  // (1,0): 9+10+13+14 = 46
  // (1,1): 11+12+15+16 = 54
  img4: [4, 4, 1]f32 = for r, col, ch { float(r * 4 + col + 1) }
  sum_k: Conv2d[1, 1, 2, 2] = Conv2d(
    weight: for oc, ic, ky, kx { 1.0 },
    bias: [0.0],
  )
  out_s2: [2, 2, 1]f32 = conv2d(sum_k, img4, stride: 2, pad: 0)
  print("{out_s2[0, 0, 0]}")
  print("{out_s2[0, 1, 0]}")
  print("{out_s2[1, 0, 0]}")
  print("{out_s2[1, 1, 0]}")

  // 4. Stride=1, pad=1 on [3, 3, 1] with 3x3 ones kernel + bias 1.0 -> [3, 3, 1]
  // (0,0): 1+2+4+5 + 1 = 13
  // (1,1): 1+2+3+4+5+6+7+8+9 + 1 = 46
  // (2,2): 5+6+8+9 + 1 = 29
  ones3: Conv2d[1, 1, 3, 3] = Conv2d(
    weight: for oc, ic, ky, kx { 1.0 },
    bias: [1.0],
  )
  out_p1: [3, 3, 1]f32 = conv2d(ones3, img3, stride: 1, pad: 1)
  print("{out_p1[0, 0, 0]}")
  print("{out_p1[1, 1, 0]}")
  print("{out_p1[2, 2, 0]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 14);
    assert_close(vals[0], 0.0, 0.0, "same seed weight[0,0,0,0] diff");
    assert_close(vals[1], 0.0, 0.0, "same seed weight[1,1,2,2] diff");
    assert_close(vals[2], 0.0, 0.0, "bias[0]");
    assert_close(vals[3], 0.0, 0.0, "bias[1]");
    assert!(vals[4].abs() > 1e-6, "different seeds must produce different weights");
    assert_close(vals[5], -3.5, 1e-5, "out_s1[0,0,0]");
    assert_close(vals[6], -3.5, 1e-5, "out_s1[1,1,0]");
    assert_close(vals[7], 14.0, 1e-5, "out_s2[0,0,0]");
    assert_close(vals[8], 22.0, 1e-5, "out_s2[0,1,0]");
    assert_close(vals[9], 46.0, 1e-5, "out_s2[1,0,0]");
    assert_close(vals[10], 54.0, 1e-5, "out_s2[1,1,0]");
    assert_close(vals[11], 13.0, 1e-5, "out_p1[0,0,0]");
    assert_close(vals[12], 46.0, 1e-5, "out_p1[1,1,0]");
    assert_close(vals[13], 29.0, 1e-5, "out_p1[2,2,0]");

    // Static output shape check must refuse wrong output dimensions.
    let bad_out = r#"use std.nn (Conv2d, conv2d)

fn bad(layer: Conv2d[1, 1, 2, 2], img: [4, 4, 1]f32) -> [3, 3, 1]f32 {
  conv2d(layer, img, stride: 2, pad: 0)
}
"#;
    assert!(
        check(bad_out.as_bytes()).is_err(),
        "expected compile-time rejection when output spatial size does not match stride/pad"
    );
}

fn std_nn_conv2d_grad_matches_finite_differences() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn (Conv2d, conv2d)

fn loss_wrt_layer(layer: Conv2d[1, 1, 2, 2], img: [3, 3, 1]f32) -> f32 {
  y: [2, 2, 1]f32 = conv2d(layer, img, stride: 1, pad: 0)
  sum(for r, c, oc { y[r, c, oc] * y[r, c, oc] })
}

fn loss_wrt_input_padded(img: [2, 2, 1]f32, layer: Conv2d[1, 1, 2, 2]) -> f32 {
  y: [3, 3, 1]f32 = conv2d(layer, img, stride: 1, pad: 1)
  sum(for r, c, oc { y[r, c, oc] * y[r, c, oc] })
}

g_layer: fn(Conv2d[1, 1, 2, 2], [3, 3, 1]f32) -> Conv2d[1, 1, 2, 2] = grad(loss_wrt_layer)
g_input: fn([2, 2, 1]f32, Conv2d[1, 1, 2, 2]) -> [2, 2, 1]f32 = grad(loss_wrt_input_padded)

fn main() <Console, Alloc> {
  layer: Conv2d[1, 1, 2, 2] = Conv2d(
    weight: for oc, ic, ky, kx { float(ky * 2 + kx + 1) * 0.25 },
    bias: [0.1],
  )
  img3: [3, 3, 1]f32 = for r, c, ch { float(r * 3 + c + 1) * 0.2 }

  gl = g_layer(layer, img3)
  eps: f32 = 0.001

  // Finite difference for weight[0, 0, 0, 1]
  mut wp_w = layer.weight
  wp_w[0, 0, 0, 1] = layer.weight[0, 0, 0, 1] + eps
  wp: Conv2d[1, 1, 2, 2] = Conv2d(weight: wp_w, bias: layer.bias)
  mut wm_w = layer.weight
  wm_w[0, 0, 0, 1] = layer.weight[0, 0, 0, 1] - eps
  wm: Conv2d[1, 1, 2, 2] = Conv2d(weight: wm_w, bias: layer.bias)
  fd_w = (loss_wrt_layer(wp, img3) - loss_wrt_layer(wm, img3)) / (2.0 * eps)

  // Finite difference for bias[0]
  mut bp_b = layer.bias
  bp_b[0] = layer.bias[0] + eps
  bp: Conv2d[1, 1, 2, 2] = Conv2d(weight: layer.weight, bias: bp_b)
  mut bm_b = layer.bias
  bm_b[0] = layer.bias[0] - eps
  bm: Conv2d[1, 1, 2, 2] = Conv2d(weight: layer.weight, bias: bm_b)
  fd_b = (loss_wrt_layer(bp, img3) - loss_wrt_layer(bm, img3)) / (2.0 * eps)

  print("{gl.weight[0, 0, 0, 1]}")
  print("{fd_w}")
  print("{gl.bias[0]}")
  print("{fd_b}")

  // Input gradient with pad=1
  img2: [2, 2, 1]f32 = for r, c, ch { float(r * 2 + c + 1) * 0.3 }
  gi = g_input(img2, layer)
  mut ip = img2
  ip[1, 0, 0] = img2[1, 0, 0] + eps
  mut im = img2
  im[1, 0, 0] = img2[1, 0, 0] - eps
  fd_i = (loss_wrt_input_padded(ip, layer) - loss_wrt_input_padded(im, layer)) / (2.0 * eps)

  print("{gi[1, 0, 0]}")
  print("{fd_i}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 6);
    assert_close(vals[0], vals[1], 1e-2, "dL/dweight[0,0,0,1] vs finite diff");
    assert_close(vals[2], vals[3], 1e-2, "dL/dbias[0] vs finite diff");
    assert_close(vals[4], vals[5], 1e-2, "dL/dinput[1,0,0] (pad=1) vs finite diff");
}

fn std_nn_patchify_and_conv2d_in_gpu_device_scope() {
    let source = r#"use std.console (Console, print)
use std.nn (Conv2d, conv2d, patchify, unpatchify)

fn run_on_gpu(
  img: [4, 4, 1]f32,
  layer: Conv2d[1, 1, 2, 2],
) -> ([4, 4, 1]f32, [2, 2, 1]f32) <Gpu> {
  with device(gpu)
  patches: [4, 4]f32 = patchify[2, 2, 2, 1](img)
  rebuilt: [4, 4, 1]f32 = unpatchify[2, 2, 2, 1](patches)
  conv_out: [2, 2, 1]f32 = conv2d(layer, img, stride: 2, pad: 0)
  (rebuilt, conv_out)
}

fn main() <Console, Gpu, Alloc> {
  img: [4, 4, 1]f32 = for r, c, ch { float(r * 4 + c + 1) }
  layer: Conv2d[1, 1, 2, 2] = Conv2d(
    weight: for oc, ic, ky, kx { 1.0 },
    bias: [0.5],
  )
  (rebuilt, conv_out) = run_on_gpu(img, layer)
  err = sum(for r, c, ch { (rebuilt[r, c, ch] - img[r, c, ch]) ^ 2 })
  print("{err}")
  print("{conv_out[0, 0, 0]}")
  print("{conv_out[1, 1, 0]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 3);
    assert_close(vals[0], 0.0, 0.0, "GPU patchify/unpatchify round-trip error");
    assert_close(vals[1], 14.5, 1e-5, "GPU conv2d[0,0,0]");
    assert_close(vals[2], 54.5, 1e-5, "GPU conv2d[1,1,0]");
}
