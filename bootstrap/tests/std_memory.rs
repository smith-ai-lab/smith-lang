//! Tests for adaptive-compute predictive coding (`std.nn.pc.settle_until`),
//! fast-weight online memory (`std.nn.memory.Titans` and `std.nn.memory.Delta`),
//! and non-collapsing continuous representation helpers (`std.nn.ema_update`,
//! `std.nn.variance_loss`, `std.nn.covariance_loss`, `std.nn.vicreg_loss`),
//! including `std.autodiff.grad` and `with device(gpu)` compatibility.

use smith::lower;
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "pc_settle_until_adaptive_compute_and_max_steps",
        pc_settle_until_adaptive_compute_and_max_steps,
    ),
    (
        "memory_titans_memorizes_recalls_and_forgets_under_decay",
        memory_titans_memorizes_recalls_and_forgets_under_decay,
    ),
    (
        "memory_delta_overwrites_stale_key_and_decays",
        memory_delta_overwrites_stale_key_and_decays,
    ),
    (
        "nn_ema_update_on_nested_multi_layer_struct",
        nn_ema_update_on_nested_multi_layer_struct,
    ),
    (
        "nn_vicreg_anti_collapse_autodiff_and_gpu",
        nn_vicreg_anti_collapse_autodiff_and_gpu,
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

fn pc_settle_until_adaptive_compute_and_max_steps() {
    let source = r#"use std.console (Console, print)
use std.nn.pc (PcNet, forward, init_pc_net, init_state, settle_until, total_energy)
use std.random (seeded)

fn main() <Console, Alloc> {
  model: PcNet[2, 4, 1] = init_pc_net(seeded(17))
  x: [2]f32 = [1.0, -0.5]
  s0 = init_state(model, x)
  base_pred = forward(model, x)

  // Low-error target: already matches forward equilibrium -> stops in 0 steps.
  easy_target: [1]f32 = [base_pred[0] + 0.01]
  easy = settle_until(model, s0, x, easy_target, state_lr: 0.2, tol: 0.005, max_steps: 40)

  // Slightly perturbed target: settles in a few steps.
  mild_target: [1]f32 = [base_pred[0] + 0.15]
  mild = settle_until(model, s0, x, mild_target, state_lr: 0.25, tol: 0.005, max_steps: 40)

  // High-error target: requires many more relaxation steps.
  hard_target: [1]f32 = [base_pred[0] + 2.5]
  hard = settle_until(model, s0, x, hard_target, state_lr: 0.1, tol: 0.005, max_steps: 40)

  // Strict max_steps cap is respected even when energy remains above tol.
  capped = settle_until(model, s0, x, hard_target, state_lr: 0.1, tol: 0.00001, max_steps: 3)

  // Reported energy matches total_energy on the returned state.
  check_e = total_energy(model, hard.state, x, hard_target)

  print("{easy.steps}")
  print("{easy.energy}")
  print("{mild.steps}")
  print("{mild.energy}")
  print("{hard.steps}")
  print("{hard.energy}")
  print("{capped.steps}")
  print("{hard.energy - check_e}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 8);
    let easy_steps = vals[0];
    let easy_energy = vals[1];
    let mild_steps = vals[2];
    let hard_steps = vals[4];
    let capped_steps = vals[6];
    let energy_diff = vals[7];

    assert_close(easy_steps, 0.0, 0.0, "easy input stops in 0 steps");
    assert!(easy_energy <= 0.005, "easy energy={easy_energy}");
    assert!(
        mild_steps < hard_steps,
        "low-error input should take fewer steps than high-error input: mild={mild_steps}, hard={hard_steps}"
    );
    assert_close(capped_steps, 3.0, 0.0, "respects max_steps=3");
    assert_close(energy_diff, 0.0, 1e-6, "returned energy matches total_energy");
}

fn memory_titans_memorizes_recalls_and_forgets_under_decay() {
    let source = r#"use std.console (Console, print)
use std.nn
use std.nn.memory
use std.random (seeded)

fn main() <Console, Alloc> {
  mut mem: memory.Titans[4, 2] = memory.titans(seeded(11))
  k1: [4]f32 = [1.0, 0.0, 0.0, 0.0]
  v1: [2]f32 = [0.8, -0.6]
  k2: [4]f32 = [0.0, 1.0, 0.0, 0.0]
  v2: [2]f32 = [-0.5, 0.9]

  err_before = nn.mse(memory.titans_query(mem, k1), v1) + nn.mse(memory.titans_query(mem, k2), v2)

  // Memorize both surprising key-value pairs online.
  loop _ in 0..25 {
    (m1, _) = memory.titans_step(mem, k1, v1, k1, lr: 0.08, momentum: 0.7, decay: 0.002)
    (m2, _) = memory.titans_step(m1, k2, v2, k2, lr: 0.08, momentum: 0.7, decay: 0.002)
    mem = m2
  }
  q1 = memory.titans_query(mem, k1)
  q2 = memory.titans_query(mem, k2)
  err_after = nn.mse(q1, v1) + nn.mse(q2, v2)
  mag_before_decay = q1[0] * q1[0] + q1[1] * q1[1]

  // Apply strong weight decay with zero-surprise zero-key steps -> forgets stale memory.
  zero_k: [4]f32 = [0.0, 0.0, 0.0, 0.0]
  zero_v: [2]f32 = [0.0, 0.0]
  loop _ in 0..20 {
    (m_next, _) = memory.titans_step(mem, zero_k, zero_v, k1, lr: 0.0, momentum: 0.0, decay: 0.15)
    mem = m_next
  }
  q1_decayed = memory.titans_query(mem, k1)
  mag_after_decay = q1_decayed[0] * q1_decayed[0] + q1_decayed[1] * q1_decayed[1]

  print("{err_before}")
  print("{err_after}")
  print("{mag_before_decay}")
  print("{mag_after_decay}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    let err_before = vals[0];
    let err_after = vals[1];
    let mag_before = vals[2];
    let mag_after = vals[3];
    assert!(
        err_after < 0.02 && err_after < err_before * 0.05,
        "Titans should memorize and recall surprising pairs online: before={err_before}, after={err_after}"
    );
    assert!(
        mag_after < mag_before * 0.1,
        "Titans should forget under weight decay: before={mag_before}, after={mag_after}"
    );
}

fn memory_delta_overwrites_stale_key_and_decays() {
    let source = r#"use std.console (Console, print)
use std.nn (mse)
use std.nn.memory

fn main() <Console, Alloc> {
  mut mem: memory.Delta[4, 2] = memory.delta()
  k1: [4]f32 = [1.0, 0.0, 0.0, 0.0]
  k2: [4]f32 = [0.0, 1.0, 0.0, 0.0]
  v1_old: [2]f32 = [1.0, -1.0]
  v1_new: [2]f32 = [-0.5, 0.75]
  v2: [2]f32 = [0.4, 0.8]

  // Store initial associations for k1 and k2.
  (m1, r1) = memory.delta_step(mem, k1, v1_old, k1, beta: 1.0, decay: 0.0)
  (m2, r2) = memory.delta_step(m1, k2, v2, k2, beta: 1.0, decay: 0.0)
  err_init = mse(r1, v1_old) + mse(r2, v2)

  // Overwrite k1 with v1_new: error-correcting delta rule cleanly erases v1_old!
  (m3, r1_new) = memory.delta_step(m2, k1, v1_new, k1, beta: 1.0, decay: 0.0)
  r2_preserved = memory.delta_query(m3, k2)
  err_overwrite = mse(r1_new, v1_new)
  err_k2_preserved = mse(r2_preserved, v2)

  // Verify decay shrinks stale associations over time.
  mut m_dec = m3
  k3: [4]f32 = [0.0, 0.0, 1.0, 0.0]
  v3: [2]f32 = [0.0, 0.0]
  loop _ in 0..15 {
    (mn, _) = memory.delta_step(m_dec, k3, v3, k1, beta: 0.0, decay: 0.15)
    m_dec = mn
  }
  r1_dec = memory.delta_query(m_dec, k1)
  mag_before = r1_new[0] * r1_new[0] + r1_new[1] * r1_new[1]
  mag_after = r1_dec[0] * r1_dec[0] + r1_dec[1] * r1_dec[1]

  print("{err_init}")
  print("{err_overwrite}")
  print("{err_k2_preserved}")
  print("{mag_before}")
  print("{mag_after}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 5);
    assert_close(vals[0], 0.0, 1e-6, "initial exact write/recall");
    assert_close(vals[1], 0.0, 1e-6, "delta overwrite cleanly erases stale value");
    assert_close(vals[2], 0.0, 1e-6, "orthogonal key preserved on overwrite");
    assert!(
        vals[4] < vals[3] * 0.05,
        "Delta memory should decay stale entries: before={}, after={}",
        vals[3],
        vals[4]
    );
}

fn nn_ema_update_on_nested_multi_layer_struct() {
    let source = r#"use std.console (Console, print)
use std.nn
use std.nn (Linear, init_linear)
use std.random (seeded, split)

struct Encoder {
  l1: Linear[4, 8]
  l2: Linear[8, 4]
}

fn init_encoder(seed: u64) -> Encoder {
  (k1, k2) = split(seeded(seed))
  Encoder(
    l1: init_linear(take k1),
    l2: init_linear(take k2),
  )
}

fn main() <Console, Alloc> {
  target = init_encoder(1)
  online = init_encoder(2)
  decay: f32 = 0.9
  updated = nn.ema_update(target, online, decay)

  exp_w1 = decay * target.l1.weight[3, 2] + (1.0 - decay) * online.l1.weight[3, 2]
  exp_b1 = decay * target.l1.bias[5] + (1.0 - decay) * online.l1.bias[5]
  exp_w2 = decay * target.l2.weight[1, 6] + (1.0 - decay) * online.l2.weight[1, 6]
  exp_b2 = decay * target.l2.bias[2] + (1.0 - decay) * online.l2.bias[2]

  print("{updated.l1.weight[3, 2] - exp_w1}")
  print("{updated.l1.bias[5] - exp_b1}")
  print("{updated.l2.weight[1, 6] - exp_w2}")
  print("{updated.l2.bias[2] - exp_b2}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], 0.0, 1e-6, "l1.weight EMA");
    assert_close(vals[1], 0.0, 1e-6, "l1.bias EMA");
    assert_close(vals[2], 0.0, 1e-6, "l2.weight EMA");
    assert_close(vals[3], 0.0, 1e-6, "l2.bias EMA");
}

fn nn_vicreg_anti_collapse_autodiff_and_gpu() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.gpu
use std.nn (Linear, covariance_loss, ema_update, init_linear, variance_loss, vicreg_loss)
use std.nn.memory (Delta, Titans, delta, delta_step, titans, titans_step)
use std.nn.pc (PcNet, init_pc_net, init_state, settle_until)
use std.random (seeded, split)

fn vicreg_obj(pair: ([2, 2]f32, [2, 2]f32)) -> f32 {
  (zp, zt) = pair
  vicreg_loss(zp, zt)
}

fn gpu_check(seed: u64) -> f32 <Gpu> {
  with device(gpu)
  (k_a, k_b) = split(seeded(seed))
  (k1, k2) = split(take k_a)
  (k3, k4) = split(take k_b)

  z_a: [4, 2]f32 = [
    [1.0, 1.0],
    [1.0, -1.0],
    [-1.0, 1.0],
    [-1.0, -1.0],
  ]
  z_b: [4, 2]f32 = [
    [0.9, 1.1],
    [1.1, -0.9],
    [-0.9, 1.1],
    [-1.1, -0.9],
  ]
  loss = vicreg_loss(z_a, z_b)

  l_t: Linear[2, 2] = init_linear(take k1)
  l_o: Linear[2, 2] = init_linear(take k2)
  l_ema = ema_update(l_t, l_o, 0.99)

  // Also verify std.nn.pc.settle_until and std.nn.memory in with device(gpu).
  m_pc: PcNet[2, 3, 1] = init_pc_net(take k3)
  s_pc = init_state(m_pc, [1.0, 0.0])
  res_pc = settle_until(m_pc, s_pc, [1.0, 0.0], [0.5], max_steps: 4)

  m_titans: Titans[2, 1] = titans(take k4)
  (_, q_t) = titans_step(m_titans, [1.0, 0.0], [0.5], [1.0, 0.0])
  m_delta: Delta[2, 1] = delta()
  (_, q_d) = delta_step(m_delta, [1.0, 0.0], [0.5], [1.0, 0.0])

  loss + l_ema.weight[0, 0] * 0.0 + res_pc.energy * 0.0 + q_t[0] * 0.0 + q_d[0] * 0.0
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  // 1. Spread, decorrelated batch (each dim has std = 1.0, off-diag cov = 0.0).
  spread: [4, 2]f32 = [
    [1.0, 1.0],
    [1.0, -1.0],
    [-1.0, 1.0],
    [-1.0, -1.0],
  ]
  // 2. Collapsed constant batch (std = 0.0 -> high variance penalty).
  collapsed: [4, 2]f32 = [
    [0.5, 0.5],
    [0.5, 0.5],
    [0.5, 0.5],
    [0.5, 0.5],
  ]
  // 3. Correlated batch (dim 1 == dim 0 -> non-zero off-diagonal covariance).
  correlated: [4, 2]f32 = [
    [1.0, 1.0],
    [1.0, 1.0],
    [-1.0, -1.0],
    [-1.0, -1.0],
  ]

  v_spread = variance_loss(spread)
  v_collapsed = variance_loss(collapsed)
  c_spread = covariance_loss(spread)
  c_corr = covariance_loss(correlated)
  vic_spread = vicreg_loss(spread, spread)
  vic_collapsed = vicreg_loss(collapsed, collapsed)

  // 4. Autodiff gradient check against finite differences on vicreg_loss.
  z_target: [2, 2]f32 = [
    [1.0, 0.5],
    [-1.0, -0.5],
  ]
  z_pred: [2, 2]f32 = [
    [0.4, 0.2],
    [-0.5, -0.3],
  ]
  (g, _) = grad(vicreg_obj)((z_pred, z_target))
  eps: f32 = 0.001
  z_plus: [2, 2]f32 = [
    [0.4 + eps, 0.2],
    [-0.5, -0.3],
  ]
  z_minus: [2, 2]f32 = [
    [0.4 - eps, 0.2],
    [-0.5, -0.3],
  ]
  fd = (vicreg_obj((z_plus, z_target)) - vicreg_obj((z_minus, z_target))) / (2.0 * eps)

  gpu_loss = gpu_check(5)

  print("{v_spread}")
  print("{v_collapsed}")
  print("{c_spread}")
  print("{c_corr}")
  print("{vic_spread}")
  print("{vic_collapsed}")
  print("{g[0, 0]}")
  print("{fd}")
  print("{gpu_loss}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 9);
    let v_spread = vals[0];
    let v_collapsed = vals[1];
    let c_spread = vals[2];
    let c_corr = vals[3];
    let vic_spread = vals[4];
    let vic_collapsed = vals[5];
    let g00 = vals[6];
    let fd00 = vals[7];
    let gpu_loss = vals[8];

    assert_close(v_spread, 0.0, 1e-4, "spread variance_loss ~ 0");
    assert!(
        v_collapsed > 0.9,
        "collapsed variance_loss should be near 1.0, got {v_collapsed}"
    );
    assert_close(c_spread, 0.0, 1e-6, "decorrelated covariance_loss == 0");
    assert_close(c_corr, 1.0, 1e-5, "correlated covariance_loss == 1.0");
    assert!(
        vic_collapsed > vic_spread + 40.0,
        "collapsed vicreg_loss should be much higher than spread: collapsed={vic_collapsed}, spread={vic_spread}"
    );
    assert!(
        g00.is_finite() && g00.abs() > 0.1,
        "vicreg_loss gradient should be finite and non-zero: {g00}"
    );
    assert_close(g00, fd00, 5e-2, "vicreg_loss grad matches finite difference");
    assert!(gpu_loss.is_finite() && gpu_loss >= 0.0, "gpu_loss={gpu_loss}");
}
