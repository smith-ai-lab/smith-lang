//! Tests for `std.nn.ssm` (ZOH discretization, `ssm_step`, differentiable `scan`,
//! Mamba-style `SelectiveSsm` with `apply_step` / `apply_sequence`, sequence
//! memory training via `std.autodiff` + `std.optim`, and `with device(gpu)` /
//! `std.gpu.Buffer` compatibility).

use smith::lower;
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "ssm_discretize_zoh_and_softplus_forward_and_grad",
        ssm_discretize_zoh_and_softplus_forward_and_grad,
    ),
    (
        "ssm_step_matches_scan_and_apply_step_matches_apply_sequence",
        ssm_step_matches_scan_and_apply_step_matches_apply_sequence,
    ),
    (
        "ssm_scan_handles_zero_negative_a_bar_and_t1",
        ssm_scan_handles_zero_negative_a_bar_and_t1,
    ),
    (
        "ssm_scan_grad_wrt_a_bar_matches_finite_diff",
        ssm_scan_grad_wrt_a_bar_matches_finite_diff,
    ),
    (
        "ssm_selective_trains_delayed_copy_via_autodiff_and_optim",
        ssm_selective_trains_delayed_copy_via_autodiff_and_optim,
    ),
    (
        "ssm_typechecks_and_runs_in_gpu_device_scope_and_buffer",
        ssm_typechecks_and_runs_in_gpu_device_scope_and_buffer,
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

fn ssm_discretize_zoh_and_softplus_forward_and_grad() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.float (exp)
use std.nn.ssm (discretize_zoh, softplus)

fn zoh_obj(a: [2]f32, dt: f32) -> f32 {
  b: [2]f32 = [1.5, -0.5]
  (ab, bb) = discretize_zoh(a, b, dt)
  ab[0] + ab[1] + bb[0] + bb[1]
}

fn sp_obj(x: f32) -> f32 {
  softplus(x)
}

fn main() <Console, Alloc> {
  a: [2]f32 = [-1.0, 0.0]
  b: [2]f32 = [2.0, -3.0]
  (ab, bb) = discretize_zoh(a, b, 0.5)
  neg_half: f32 = -0.5
  print("{ab[0] - exp(neg_half)}")
  print("{ab[1]}")
  print("{bb[0]}")
  print("{bb[1]}")

  // Smooth & differentiable at a = 0 without 0/0 NaN:
  // d/da_j (exp(dt * a_j)) at a_1 = 0 is dt * exp(0) = 0.25.
  g_a = grad(zoh_obj)([-1.0, 0.0], 0.25)
  neg_q: f32 = -0.25
  print("{g_a[0] - 0.25 * exp(neg_q)}")
  print("{g_a[1]}")

  // Softplus numerical stability and autodiff derivative against finite diff.
  print("{softplus(0.0)}")
  print("{softplus(30.0)}")
  print("{softplus(-30.0)}")
  x0: f32 = 0.75
  h: f32 = 0.001
  g_sp = grad(sp_obj)(x0)
  fd_sp = (sp_obj(x0 + h) - sp_obj(x0 - h)) / (2.0 * h)
  print("{g_sp}")
  print("{fd_sp}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 11);
    assert_close(vals[0], 0.0, 1e-6, "a_bar[0] == exp(-0.5)");
    assert_close(vals[1], 1.0, 1e-6, "a_bar[1] == exp(0) == 1.0");
    assert_close(vals[2], 1.0, 1e-6, "b_bar[0] == 0.5 * 2.0");
    assert_close(vals[3], -1.5, 1e-6, "b_bar[1] == 0.5 * -3.0");
    assert_close(vals[4], 0.0, 1e-6, "grad zoh at a=-1");
    assert_close(vals[5], 0.25, 1e-6, "grad zoh at a=0 is dt (no NaN)");
    assert_close(vals[6], 2.0_f64.ln(), 1e-5, "softplus(0) == ln(2)");
    assert_close(vals[7], 30.0, 1e-5, "softplus(30) == 30");
    assert!(vals[8].is_finite() && vals[8] >= 0.0 && vals[8] < 1e-10);
    assert_close(vals[9], vals[10], 5e-3, "grad(softplus) vs fd");
}

fn ssm_step_matches_scan_and_apply_step_matches_apply_sequence() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.random (seeded)
use std.nn.ssm (
  SelectiveSsm,
  apply_sequence,
  apply_step,
  init_selective_ssm,
  init_state,
  scan,
  ssm_step,
)

fn scan_loss(
  c_vec: [2]f32,
  h0: [1, 2]f32,
  xs: [2, 1]f32,
  a_bar: [1, 2]f32,
  b_bar: [1, 2]f32,
  d_skip: [1]f32,
) -> f32 {
  (ys, _) = scan(h0, xs, a_bar, b_bar, c_vec, d_skip)
  ys[1, 0]
}

fn main() <Console, Alloc> {
  // 1. Verify ssm_step step-by-step matches scan.
  h0: [2, 2]f32 = [[0.1, -0.2], [0.3, 0.4]]
  xs: [4, 2]f32 = [
    [1.0, -0.5],
    [0.25, 0.75],
    [-0.5, 1.0],
    [0.8, -0.3],
  ]
  a_bar: [2, 2]f32 = [[0.85, 0.6], [0.9, 0.7]]
  b_bar: [2, 2]f32 = [[0.2, -0.15], [0.35, 0.25]]
  c_vec: [2]f32 = [0.6, -0.4]
  d_skip: [2]f32 = [0.5, 1.0]

  (ys_scan, hf_scan) = scan(h0, xs, a_bar, b_bar, c_vec, d_skip)

  mut h_cur = h0
  mut max_y_diff: f32 = 0.0
  loop k in 0..4 {
    x_k: [2]f32 = [xs[k, 0], xs[k, 1]]
    (y_k, h_next) = ssm_step(h_cur, x_k, a_bar, b_bar, c_vec, d_skip)
    h_cur = h_next
    loop c in 0..2 {
      d = y_k[c] - ys_scan[k, c]
      ad = if d < 0.0 { -d } else { d }
      if ad > max_y_diff {
        max_y_diff = ad
      }
    }
  }
  mut max_h_diff: f32 = 0.0
  loop c in 0..2 {
    loop j in 0..2 {
      d = h_cur[c, j] - hf_scan[c, j]
      ad = if d < 0.0 { -d } else { d }
      if ad > max_h_diff {
        max_h_diff = ad
      }
    }
  }
  print("{max_y_diff}")
  print("{max_h_diff}")

  // 2. Verify apply_step step-by-step matches apply_sequence on SelectiveSsm.
  m1: SelectiveSsm[2, 2] = init_selective_ssm(seeded(42))
  m2: SelectiveSsm[2, 2] = init_selective_ssm(seeded(42))
  m3: SelectiveSsm[2, 2] = init_selective_ssm(seeded(99))
  print("{m1.b_proj.weight[0, 0] - m2.b_proj.weight[0, 0]}")
  print("{m1.b_proj.weight[0, 0] - m3.b_proj.weight[0, 0]}")

  (ys_seq, hf_seq) = apply_sequence(m1, h0, xs)

  mut hs_cur = h0
  mut max_sy_diff: f32 = 0.0
  loop k in 0..4 {
    x_k: [2]f32 = [xs[k, 0], xs[k, 1]]
    (y_k, h_next) = apply_step(m1, hs_cur, x_k)
    hs_cur = h_next
    loop c in 0..2 {
      d = y_k[c] - ys_seq[k, c]
      ad = if d < 0.0 { -d } else { d }
      if ad > max_sy_diff {
        max_sy_diff = ad
      }
    }
  }
  mut max_sh_diff: f32 = 0.0
  loop c in 0..2 {
    loop j in 0..2 {
      d = hs_cur[c, j] - hf_seq[c, j]
      ad = if d < 0.0 { -d } else { d }
      if ad > max_sh_diff {
        max_sh_diff = ad
      }
    }
  }
  print("{max_sy_diff}")
  print("{max_sh_diff}")

  // 3. Verify scan is differentiable via std.autodiff.grad.
  sh0: [1, 2]f32 = init_state()
  sxs: [2, 1]f32 = [[1.0], [-0.5]]
  sab: [1, 2]f32 = [[0.8, 0.5]]
  sbb: [1, 2]f32 = [[0.3, -0.2]]
  sds: [1]f32 = [0.5]
  eps: f32 = 0.001
  g_scan = grad(scan_loss)(c_vec, sh0, sxs, sab, sbb, sds)
  fd_0 = (scan_loss([c_vec[0] + eps, c_vec[1]], sh0, sxs, sab, sbb, sds) - scan_loss([c_vec[0] - eps, c_vec[1]], sh0, sxs, sab, sbb, sds)) / (2.0 * eps)
  print("{g_scan[0]}")
  print("{fd_0}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 8);
    assert_close(vals[0], 0.0, 1e-6, "ssm_step vs scan max y diff");
    assert_close(vals[1], 0.0, 1e-6, "ssm_step vs scan max h diff");
    assert_close(vals[2], 0.0, 0.0, "init_selective_ssm deterministic");
    assert!(
        vals[3].abs() > 1e-6,
        "different seeds should produce different weights, got {}",
        vals[3]
    );
    assert_close(vals[4], 0.0, 1e-6, "apply_step vs apply_sequence max y diff");
    assert_close(vals[5], 0.0, 1e-6, "apply_step vs apply_sequence max h diff");
    assert_close(vals[6], vals[7], 5e-3, "grad(scan) vs finite diff");
}

fn ssm_scan_handles_zero_negative_a_bar_and_t1() {
    let source = r#"use std.console (Console, print)
use std.nn.ssm (scan, ssm_step)

fn main() <Console, Alloc> {
  // 1. Parity for a_bar == 0.0 and a_bar < 0.0 (both ys and h_final).
  h0: [2, 2]f32 = [[0.2, -0.3], [0.4, -0.1]]
  xs: [4, 2]f32 = [
    [1.0, -0.5],
    [0.25, 0.75],
    [-0.5, 1.0],
    [0.8, -0.3],
  ]
  a_bar: [2, 2]f32 = [[0.0, -0.5], [-0.25, 0.0]]
  b_bar: [2, 2]f32 = [[0.3, -0.2], [0.4, 0.15]]
  c_vec: [2]f32 = [0.7, -0.4]
  d_skip: [2]f32 = [0.5, -0.25]

  (ys_scan, hf_scan) = scan(h0, xs, a_bar, b_bar, c_vec, d_skip)

  mut h_cur = h0
  mut y_diff_sum: f32 = 0.0
  loop k in 0..4 {
    x_k: [2]f32 = [xs[k, 0], xs[k, 1]]
    (y_k, h_next) = ssm_step(h_cur, x_k, a_bar, b_bar, c_vec, d_skip)
    h_cur = h_next
    loop c in 0..2 {
      d = y_k[c] - ys_scan[k, c]
      ad = if d < 0.0 { -d } else { d }
      y_diff_sum = y_diff_sum + ad
    }
  }
  mut h_diff_sum: f32 = 0.0
  loop c in 0..2 {
    loop j in 0..2 {
      d = h_cur[c, j] - hf_scan[c, j]
      ad = if d < 0.0 { -d } else { d }
      h_diff_sum = h_diff_sum + ad
    }
  }
  print("{y_diff_sum}")
  print("{h_diff_sum}")

  // 2. Parity for t == 1 with a_bar == 0.0 and a_bar < 0.0.
  xs1: [1, 2]f32 = [[1.25, -0.75]]
  (ys1_scan, hf1_scan) = scan(h0, xs1, a_bar, b_bar, c_vec, d_skip)
  (y1_step, h1_step) = ssm_step(h0, [xs1[0, 0], xs1[0, 1]], a_bar, b_bar, c_vec, d_skip)
  mut y1_diff_sum: f32 = 0.0
  loop c in 0..2 {
    d = y1_step[c] - ys1_scan[0, c]
    ad = if d < 0.0 { -d } else { d }
    y1_diff_sum = y1_diff_sum + ad
  }
  mut h1_diff_sum: f32 = 0.0
  loop c in 0..2 {
    loop j in 0..2 {
      d = h1_step[c, j] - hf1_scan[c, j]
      ad = if d < 0.0 { -d } else { d }
      h1_diff_sum = h1_diff_sum + ad
    }
  }
  print("{y1_diff_sum}")
  print("{h1_diff_sum}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    for (i, v) in vals.iter().enumerate() {
        assert!(v.is_finite(), "output[{i}] must be finite, got {v}");
    }
    assert_close(vals[0], 0.0, 1e-6, "scan vs ssm_step (a_bar<=0) y diff");
    assert_close(vals[1], 0.0, 1e-6, "scan vs ssm_step (a_bar<=0) h diff");
    assert_close(vals[2], 0.0, 1e-6, "scan vs ssm_step (t==1) y diff");
    assert_close(vals[3], 0.0, 1e-6, "scan vs ssm_step (t==1) h diff");
}

fn ssm_scan_grad_wrt_a_bar_matches_finite_diff() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn.ssm (scan)

fn scan_a_bar_loss(
  a_bar: [1, 3]f32,
  h0: [1, 3]f32,
  xs: [2, 1]f32,
  b_bar: [1, 3]f32,
  c_vec: [3]f32,
  d_skip: [1]f32,
) -> f32 {
  (ys, hf) = scan(h0, xs, a_bar, b_bar, c_vec, d_skip)
  ys[0, 0] + ys[1, 0] + 0.5 * (hf[0, 0] + hf[0, 1] + hf[0, 2])
}

fn main() <Console, Alloc> {
  // grad(scan) w.r.t. a_bar for a_bar > 0.0, a_bar == 0.0, and a_bar < 0.0.
  gh0: [1, 3]f32 = [[0.4, -0.3, 0.25]]
  gxs: [2, 1]f32 = [[1.0], [-0.5]]
  gab: [1, 3]f32 = [[0.7, 0.0, -0.5]]
  gbb: [1, 3]f32 = [[0.3, 0.6, -0.4]]
  gc: [3]f32 = [0.8, -0.5, 0.6]
  gd: [1]f32 = [0.2]
  eps: f32 = 0.001

  g_ab = grad(scan_a_bar_loss)(gab, gh0, gxs, gbb, gc, gd)

  p0 = scan_a_bar_loss([[gab[0, 0] + eps, gab[0, 1], gab[0, 2]]], gh0, gxs, gbb, gc, gd)
  m0 = scan_a_bar_loss([[gab[0, 0] - eps, gab[0, 1], gab[0, 2]]], gh0, gxs, gbb, gc, gd)
  fd0 = (p0 - m0) / (2.0 * eps)
  p1 = scan_a_bar_loss([[gab[0, 0], gab[0, 1] + eps, gab[0, 2]]], gh0, gxs, gbb, gc, gd)
  m1 = scan_a_bar_loss([[gab[0, 0], gab[0, 1] - eps, gab[0, 2]]], gh0, gxs, gbb, gc, gd)
  fd1 = (p1 - m1) / (2.0 * eps)
  p2 = scan_a_bar_loss([[gab[0, 0], gab[0, 1], gab[0, 2] + eps]], gh0, gxs, gbb, gc, gd)
  m2 = scan_a_bar_loss([[gab[0, 0], gab[0, 1], gab[0, 2] - eps]], gh0, gxs, gbb, gc, gd)
  fd2 = (p2 - m2) / (2.0 * eps)

  print("{g_ab[0, 0]}")
  print("{fd0}")
  print("{g_ab[0, 1]}")
  print("{fd1}")
  print("{g_ab[0, 2]}")
  print("{fd2}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 6);
    for (i, v) in vals.iter().enumerate() {
        assert!(v.is_finite(), "output[{i}] must be finite, got {v}");
    }
    assert_close(vals[0], vals[1], 5e-3, "grad(scan) w.r.t. a_bar > 0 vs fd");
    assert_close(vals[2], vals[3], 5e-3, "grad(scan) w.r.t. a_bar == 0 vs fd");
    assert_close(vals[4], vals[5], 5e-3, "grad(scan) w.r.t. a_bar < 0 vs fd");
}

fn ssm_selective_trains_delayed_copy_via_autodiff_and_optim() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.nn (Linear)
use std.optim (adam_update, init_adam)
use std.random (seeded)
use std.nn.ssm (SelectiveSsm, apply_sequence, init_selective_ssm, init_state)

// Delayed-copy sequence memory task:
// Input carries signal `s` at t = 0 followed by a silent zero step at t = 1;
// the output at t = 1 must recall `s` purely from the recurrent hidden state
// (since x[1] = 0, the skip connection contributes 0).
fn seq_loss(m: SelectiveSsm[1, 1], h0: [1, 1]f32, xs: [2, 1]f32, target: f32) -> f32 {
  (ys, _) = apply_sequence(m, h0, xs)
  (ys[1, 0] - target) ^ 2
}

fn dataset_loss(m: SelectiveSsm[1, 1], h0: [1, 1]f32) -> f32 {
  x0: [2, 1]f32 = [[1.0], [0.0]]
  x1: [2, 1]f32 = [[-1.0], [0.0]]
  (seq_loss(m, h0, x0, 1.0) + seq_loss(m, h0, x1, -1.0)) / 2.0
}

fn main() <Console, Alloc> {
  h0: [1, 1]f32 = init_state()
  signals: [2]f32 = [1.0, -1.0]
  mut model: SelectiveSsm[1, 1] = init_selective_ssm(seeded(11))
  dt_check: Linear[1, 1] = model.dt_proj
  _ = dt_check
  init_loss = dataset_loss(model, h0)
  mut opt = init_adam(model, 0.2, 0.9, 0.999, 0.00000001, 0.0)
  loop _ in 0..25 {
    loop k in 0..2 {
      s = signals[k]
      xs: [2, 1]f32 = [[s], [0.0]]
      (_, g) = value_and_grad(model) { m -> seq_loss(m, h0, xs, s) }
      (next_opt, next_model) = adam_update(opt, model, g)
      opt = next_opt
      model = next_model
    }
  }
  final_loss = dataset_loss(model, h0)
  print("{init_loss}")
  print("{final_loss}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 2);
    let init_loss = vals[0];
    let final_loss = vals[1];
    assert!(
        init_loss.is_finite() && final_loss.is_finite(),
        "losses must be finite: init={init_loss}, final={final_loss}"
    );
    assert!(
        final_loss < 0.08 && final_loss < init_loss * 0.10,
        "SelectiveSsm should learn delayed-copy memory via autodiff + Adam: init={init_loss}, final={final_loss}"
    );
}

fn ssm_typechecks_and_runs_in_gpu_device_scope_and_buffer() {
    let source = r#"use std.console (Console, print)
use std.gpu
use std.random (seeded)
use std.nn.ssm (
  SelectiveSsm,
  apply_sequence,
  apply_step,
  discretize_zoh,
  init_selective_ssm,
  init_state,
  scan,
  ssm_step,
)

fn run_ssm_in_device(seed: u64) -> f32 <Gpu> {
  with device(gpu)
  a: [2]f32 = [-1.0, -2.0]
  b: [2]f32 = [0.5, -0.25]
  (ab1, bb1) = discretize_zoh(a, b, 0.2)
  a_bar: [2, 2]f32 = [[ab1[0], ab1[1]], [ab1[0], ab1[1]]]
  b_bar: [2, 2]f32 = [[bb1[0], bb1[1]], [bb1[0], bb1[1]]]
  c_vec: [2]f32 = [0.4, 0.6]
  d_skip: [2]f32 = [1.0, 1.0]
  h0: [2, 2]f32 = init_state()
  xs: [2, 2]f32 = [[1.0, -0.5], [0.25, 0.75]]
  (ys_scan, _) = scan(h0, xs, a_bar, b_bar, c_vec, d_skip)
  (y_one, _) = ssm_step(h0, [1.0, -0.5], a_bar, b_bar, c_vec, d_skip)

  m: SelectiveSsm[2, 2] = init_selective_ssm(seeded(seed))
  (ys_sel, _) = apply_sequence(m, h0, xs)
  (y_sel_one, _) = apply_step(m, h0, [1.0, -0.5])

  ys_scan[1, 0] + y_one[0] + ys_sel[1, 0] + y_sel_one[0]
}

fn run_ssm_with_buffer(seed: u64) -> f32 <Gpu> {
  init_model: SelectiveSsm[2, 2] = init_selective_ssm(seeded(seed))
  xs: [2, 2]f32 = [[1.0, -0.5], [0.25, 0.75]]
  mut buf: gpu.Buffer[SelectiveSsm[2, 2]] = gpu.upload(init_model)
  res = gpu.run(mut buf) { m ->
    h0: [2, 2]f32 = init_state()
    (ys, _) = apply_sequence(m, h0, xs)
    (m, ys[1, 0])
  }
  _ = gpu.download(take buf)
  res
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  cpu_m: SelectiveSsm[2, 2] = init_selective_ssm(seeded(19))
  cpu_h0: [2, 2]f32 = init_state()
  cpu_xs: [2, 2]f32 = [[1.0, -0.5], [0.25, 0.75]]
  (cpu_ys, _) = apply_sequence(cpu_m, cpu_h0, cpu_xs)

  a = run_ssm_in_device(19)
  b = run_ssm_with_buffer(19)
  print("{a}")
  print("{b}")
  print("{cpu_ys[1, 0]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 3);
    assert!(vals[0].is_finite(), "device output must be finite: {}", vals[0]);
    assert!(vals[1].is_finite(), "buffer output must be finite: {}", vals[1]);
    assert_close(vals[1], vals[2], 1e-6, "gpu.Buffer output matches CPU");
}
