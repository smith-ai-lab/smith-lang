//! Tests for `std.nn.pc` (Hebbian/Oja local synaptic rules, continuous Incremental
//! Predictive Coding `tick`, settle-then-update `infer` + `updates` composable
//! with `std.optim`, and `with device(gpu)` / `std.gpu.Buffer` compatibility).

use smith::lower;
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "pc_hebbian_and_oja_converge_to_principal_direction",
        pc_hebbian_and_oja_converge_to_principal_direction,
    ),
    (
        "pc_infer_reduces_total_energy_monotonically",
        pc_infer_reduces_total_energy_monotonically,
    ),
    (
        "pc_continuous_ipc_tick_learns_online_without_backprop",
        pc_continuous_ipc_tick_learns_online_without_backprop,
    ),
    (
        "pc_settle_then_update_with_optim_learns_without_backprop",
        pc_settle_then_update_with_optim_learns_without_backprop,
    ),
    (
        "pc_typechecks_and_runs_in_gpu_device_scope_and_buffer",
        pc_typechecks_and_runs_in_gpu_device_scope_and_buffer,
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

fn pc_hebbian_and_oja_converge_to_principal_direction() {
    let source = r#"use std.console (Console, print)
use std.float (sqrt)
use std.nn (Linear, linear)
use std.nn.pc (hebbian, hebbian_step, oja, oja_step)

fn main() <Console, Alloc> {
  // Exact formula checks for hebbian and oja.
  l0: Linear[2, 1] = Linear(weight: [[0.5, -0.5]], bias: [0.0])
  x0: [2]f32 = [2.0, -1.0]
  y0 = linear(l0, x0)
  // y0[0] = 0.5*2.0 + (-0.5)*(-1.0) = 1.5
  h = hebbian(x0, y0)
  o = oja(l0, x0, y0)
  l_h = hebbian_step(l0, x0, y0, 0.1)
  print("{h.weight[0, 0]}")
  print("{h.weight[0, 1]}")
  print("{h.bias[0]}")
  // oja[0,0] = 1.5*2.0 - 1.5*1.5*0.5 = 3.0 - 1.125 = 1.875
  print("{o.weight[0, 0]}")
  print("{l_h.weight[0, 0]}")

  // Synthetic zero-mean 2D dataset with principal axis v = (0.8, 0.6) (unit norm)
  // and minor orthogonal axis (-0.6, 0.8) with much smaller variance.
  xs: [4, 2]f32 = [
    [1.48, 1.36],
    [1.72, 1.04],
    [-1.48, -1.36],
    [-1.72, -1.04],
  ]

  // Start far from (0.8, 0.6) with a large initial norm to verify stabilization.
  mut w: Linear[2, 1] = Linear(weight: [[-0.2, 1.8]], bias: [0.0])
  loop _ in 0..40 {
    loop k in 0..4 {
      x: [2]f32 = [xs[k, 0], xs[k, 1]]
      y = linear(w, x)
      w = oja_step(w, x, y, 0.04)
    }
  }
  w0 = w.weight[0, 0]
  w1 = w.weight[0, 1]
  norm = sqrt(w0 * w0 + w1 * w1)
  align = w0 * 0.8 + w1 * 0.6
  print("{norm}")
  print("{align}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 7);
    assert_close(vals[0], 3.0, 1e-5, "hebbian[0,0]");
    assert_close(vals[1], -1.5, 1e-5, "hebbian[0,1]");
    assert_close(vals[2], 0.0, 1e-6, "hebbian bias");
    assert_close(vals[3], 1.875, 1e-5, "oja[0,0]");
    assert_close(vals[4], 0.8, 1e-5, "hebbian_step[0,0]");

    let norm = vals[5];
    let align = vals[6].abs();
    assert!(
        (norm - 1.0).abs() < 0.08,
        "Oja weight norm should stabilize near 1.0 without blowup, got {norm}"
    );
    assert!(
        align > 0.98,
        "Oja weight should align with principal eigenvector (0.8, 0.6), got |dot|={align}"
    );
}

fn pc_infer_reduces_total_energy_monotonically() {
    let source = r#"use std.console (Console, print)
use std.nn.pc (PcNet, infer, init_pc_net, total_energy)
use std.random (seeded)

fn main() <Console, Alloc> {
  model: PcNet[2, 4, 1] = init_pc_net(seeded(17))
  x: [2]f32 = [1.0, -0.5]
  y: [1]f32 = [1.0]

  s0 = infer(model, x, y, 0, 0.1)
  s1 = infer(model, x, y, 1, 0.1)
  s2 = infer(model, x, y, 2, 0.1)
  s5 = infer(model, x, y, 5, 0.1)
  s10 = infer(model, x, y, 10, 0.1)

  print("{total_energy(model, s0, x, y)}")
  print("{total_energy(model, s1, x, y)}")
  print("{total_energy(model, s2, x, y)}")
  print("{total_energy(model, s5, x, y)}")
  print("{total_energy(model, s10, x, y)}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 5);
    for (i, v) in vals.iter().enumerate() {
        assert!(v.is_finite() && *v >= 0.0, "energy[{i}] invalid: {v}");
    }
    assert!(
        vals[0] > vals[1] && vals[1] > vals[2] && vals[2] > vals[3] && vals[3] > vals[4],
        "infer must reduce total energy monotonically: {vals:?}"
    );
}

fn pc_continuous_ipc_tick_learns_online_without_backprop() {
    let source = r#"use std.console (Console, print)
use std.nn (mse)
use std.nn.pc (PcNet, forward, init_pc_net, init_state, tick, total_energy)
use std.random (seeded)

fn dataset_loss(m: PcNet[2, 4, 1]) -> f32 {
  l0 = mse(forward(m, [0.0, 0.0]), [0.0])
  l1 = mse(forward(m, [0.0, 1.0]), [1.0])
  l2 = mse(forward(m, [1.0, 0.0]), [1.0])
  l3 = mse(forward(m, [1.0, 1.0]), [0.0])
  (l0 + l1 + l2 + l3) / 4.0
}

fn main() <Console, Alloc> {
  // 1. Verify w_lr = 0.0 performs pure inference without modifying model weights.
  mut m_infer: PcNet[2, 4, 1] = init_pc_net(seeded(23))
  w_before = m_infer.w1[0, 0]
  mut s_infer = init_state(m_infer, [1.0, 0.0])
  e_before = total_energy(m_infer, s_infer, [1.0, 0.0], [1.0])
  _ = tick(mut s_infer, mut m_infer, [1.0, 0.0], [1.0], 0.1, 0.0)
  e_after = total_energy(m_infer, s_infer, [1.0, 0.0], [1.0])
  print("{m_infer.w1[0, 0] - w_before}")
  print("{e_before}")
  print("{e_after}")

  // 2. Continuous pause-free iPC online learning over an XOR stream using ONLY `tick`.
  xs: [4, 2]f32 = [
    [0.0, 0.0],
    [0.0, 1.0],
    [1.0, 0.0],
    [1.0, 1.0],
  ]
  ys: [4, 1]f32 = [
    [0.0],
    [1.0],
    [1.0],
    [0.0],
  ]

  mut model: PcNet[2, 4, 1] = init_pc_net(seeded(7))
  init_loss = dataset_loss(model)
  mut state = init_state(model, [0.0, 0.0])

  loop _ in 0..60 {
    loop k in 0..4 {
      x: [2]f32 = [xs[k, 0], xs[k, 1]]
      y: [1]f32 = [ys[k, 0]]
      state = init_state(model, x)
      // Simultaneous fast state relaxation and slow weight update in each tick.
      loop _ in 0..4 {
        _ = tick(mut state, mut model, x, y, 0.3, 0.08)
      }
    }
  }
  final_loss = dataset_loss(model)
  print("{init_loss}")
  print("{final_loss}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 5);
    assert_close(vals[0], 0.0, 0.0, "w_lr=0 leaves weights unchanged");
    assert!(
        vals[2] < vals[1],
        "tick with w_lr=0 should still reduce energy: before={}, after={}",
        vals[1],
        vals[2]
    );
    let init_loss = vals[3];
    let final_loss = vals[4];
    assert!(
        final_loss < 0.12 && final_loss < init_loss * 0.35,
        "continuous iPC tick should learn XOR online without backprop: init={init_loss}, final={final_loss}"
    );
}

fn pc_settle_then_update_with_optim_learns_without_backprop() {
    let source = r#"use std.console (Console, print)
use std.nn (mse)
use std.optim (adam_update, init_adam, sgd_step)
use std.nn.pc (PcNet, forward, infer, init_pc_net, updates)
use std.random (seeded)

fn dataset_loss(m: PcNet[2, 4, 1]) -> f32 {
  l0 = mse(forward(m, [0.0, 0.0]), [0.0])
  l1 = mse(forward(m, [0.0, 1.0]), [1.0])
  l2 = mse(forward(m, [1.0, 0.0]), [1.0])
  l3 = mse(forward(m, [1.0, 1.0]), [0.0])
  (l0 + l1 + l2 + l3) / 4.0
}

fn main() <Console, Alloc> {
  xs: [4, 2]f32 = [
    [0.0, 0.0],
    [0.0, 1.0],
    [1.0, 0.0],
    [1.0, 1.0],
  ]
  ys: [4, 1]f32 = [
    [0.0],
    [1.0],
    [1.0],
    [0.0],
  ]

  // 1. Settle-then-update composed with std.optim.adam_update (no autodiff!).
  mut m_adam: PcNet[2, 4, 1] = init_pc_net(seeded(7))
  init_adam_loss = dataset_loss(m_adam)
  mut opt = init_adam(m_adam, 0.08, 0.9, 0.999, 0.00000001, 0.0)
  loop _ in 0..45 {
    loop k in 0..4 {
      x: [2]f32 = [xs[k, 0], xs[k, 1]]
      y: [1]f32 = [ys[k, 0]]
      settled = infer(m_adam, x, y, 8, 0.25)
      grads = updates(m_adam, settled, x, y)
      (next_opt, next_m) = adam_update(opt, m_adam, grads)
      opt = next_opt
      m_adam = next_m
    }
  }
  final_adam_loss = dataset_loss(m_adam)
  print("{init_adam_loss}")
  print("{final_adam_loss}")

  // 2. Settle-then-update composed with std.optim.sgd_step on a single sample.
  mut m_sgd: PcNet[2, 4, 1] = init_pc_net(seeded(11))
  x_s: [2]f32 = [1.0, -0.5]
  y_s: [1]f32 = [0.75]
  l_before = mse(forward(m_sgd, x_s), y_s)
  loop _ in 0..10 {
    st = infer(m_sgd, x_s, y_s, 8, 0.2)
    g = updates(m_sgd, st, x_s, y_s)
    m_sgd = sgd_step(m_sgd, g, 0.1)
  }
  l_after = mse(forward(m_sgd, x_s), y_s)
  print("{l_before}")
  print("{l_after}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    let init_adam = vals[0];
    let final_adam = vals[1];
    assert!(
        final_adam < 0.05 && final_adam < init_adam * 0.2,
        "PC infer + updates + Adam should converge on XOR without backprop: init={init_adam}, final={final_adam}"
    );
    assert!(
        vals[3] < vals[2] * 0.2,
        "PC infer + updates + sgd_step should reduce loss: before={}, after={}",
        vals[2],
        vals[3]
    );
}

fn pc_typechecks_and_runs_in_gpu_device_scope_and_buffer() {
    let source = r#"use std.console (Console, print)
use std.gpu
use std.nn (Linear, linear)
use std.optim (sgd_step)
use std.nn.pc (PcNet, PcState, infer, init_pc_net, init_state, oja, oja_step, tick, updates)
use std.random (seeded)

fn run_pc_in_device(seed: u64) -> f32 <Gpu> {
  with device(gpu)
  x: [2]f32 = [1.0, -0.5]
  y: [1]f32 = [0.8]

  // Oja local rule on GPU
  l0: Linear[2, 1] = Linear(weight: [[0.6, 0.8]], bias: [0.0])
  y0 = linear(l0, x)
  _ = oja(l0, x, y0)
  l1 = oja_step(l0, x, y0, 0.05)

  // Continuous iPC tick on GPU
  mut model: PcNet[2, 3, 1] = init_pc_net(seeded(seed))
  mut state: PcState[3, 1] = init_state(model, x)
  e_tick = tick(mut state, mut model, x, y, 0.2, 0.05)

  // Settle-then-update on GPU
  settled = infer(model, x, y, 4, 0.2)
  g = updates(model, settled, x, y)
  m2 = sgd_step(model, g, 0.05)

  e_tick + m2.b2[0] * 0.0 + l1.weight[0, 0] * 0.0
}

fn run_pc_with_buffer(seed: u64) -> f32 <Gpu> {
  x: [2]f32 = [1.0, -0.5]
  y: [1]f32 = [0.8]
  init_model: PcNet[2, 3, 1] = init_pc_net(seeded(seed))
  mut buf: gpu.Buffer[PcNet[2, 3, 1]] = gpu.upload(init_model)
  e = gpu.run(mut buf) { m ->
    mut net = m
    mut st = init_state(net, x)
    e0 = tick(mut st, mut net, x, y, 0.2, 0.05)
    (net, e0)
  }
  _ = gpu.download(take buf)
  e
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  a = run_pc_in_device(19)
  b = run_pc_with_buffer(19)
  print("{a}")
  print("{b}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 2);
    assert!(vals[0].is_finite() && vals[0] >= 0.0, "device energy={}", vals[0]);
    assert!(vals[1].is_finite() && vals[1] >= 0.0, "buffer energy={}", vals[1]);
}
