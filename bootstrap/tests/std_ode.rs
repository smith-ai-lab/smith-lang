//! Tests for `std.ode` (Euler, Heun, RK4, fixed_point, and Flow Matching helpers),
//! including analytic accuracy comparisons, fixed-point convergence, autodiff
//! compatibility (including fixed-step Neural ODE and Flow Matching), end-to-end
//! 2D Flow Matching training and sampling, and `with device(gpu)` / `gpu.Buffer`.

use smith::lower;
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "ode_integrators_decay_and_harmonic_oscillator",
        ode_integrators_decay_and_harmonic_oscillator,
    ),
    (
        "ode_fixed_point_converges_on_contractive_maps",
        ode_fixed_point_converges_on_contractive_maps,
    ),
    (
        "ode_flow_matching_trains_and_transports_2d_points",
        ode_flow_matching_trains_and_transports_2d_points,
    ),
    (
        "ode_typechecks_and_runs_in_gpu_device_scope",
        ode_typechecks_and_runs_in_gpu_device_scope,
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

fn ode_integrators_decay_and_harmonic_oscillator() {
    let source = r#"use std.console (Console, print)
use std.ode (euler, heun, rk4)

struct Phase {
  pos: f32
  vel: f32
}

fn decay_deriv(y: f32, _t: f32) -> f32 {
  -y
}

fn main() <Console, Alloc> {
  // 1. Scalar exponential decay dy/dt = -y, y(0) = 1 => y(1) = exp(-1)
  // Loop path (steps = 20 > 16)
  y0_s: f32 = 1.0
  e_decay = euler(y0_s, 0.0, 1.0, 20, decay_deriv)
  h_decay = heun(y0_s, 0.0, 1.0, 20, decay_deriv)
  r_decay = rk4(y0_s, 0.0, 1.0, 20, decay_deriv)
  print("{e_decay}")
  print("{h_decay}")
  print("{r_decay}")

  // Unrolled path (steps = 10 <= 16)
  r_decay_small = rk4(y0_s, 0.0, 1.0, 10) { y, _ -> -y }
  print("{r_decay_small}")

  // 2. 2D harmonic oscillator dy/dt = [y[1], -y[0]], y(0) = [1, 0] => [cos(1), -sin(1)]
  y0: [2]f32 = [1.0, 0.0]
  e_osc = euler(y0, 0.0, 1.0, 20) { y, _ -> [y[1], -y[0]] }
  h_osc = heun(y0, 0.0, 1.0, 20) { y, _ -> [y[1], -y[0]] }
  r_osc = rk4(y0, 0.0, 1.0, 20) { y, _ -> [y[1], -y[0]] }
  print("{e_osc[0]}")
  print("{e_osc[1]}")
  print("{h_osc[0]}")
  print("{h_osc[1]}")
  print("{r_osc[0]}")
  print("{r_osc[1]}")

  // 3. Struct state with RK4
  p0 = Phase(pos: 1.0, vel: 0.0)
  p1 = rk4(p0, 0.0, 1.0, 20) { p, _ -> Phase(pos: p.vel, vel: -p.pos) }
  print("{p1.pos}")
  print("{p1.vel}")

  // 4. Time-dependent ODE dy/dt = 2*t, y(0) = 0 => y(1) = 1
  z0_s: f32 = 0.0
  t_dep = rk4(z0_s, 0.0, 1.0, 8) { _y, t -> 2.0 * t }
  print("{t_dep}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 13);

    let exact_decay = (-1.0_f64).exp();
    let err_e_decay = (vals[0] - exact_decay).abs();
    let err_h_decay = (vals[1] - exact_decay).abs();
    let err_r_decay = (vals[2] - exact_decay).abs();
    assert!(
        err_r_decay < 1e-6,
        "RK4 decay error too large: {err_r_decay}"
    );
    assert!(
        err_r_decay < err_h_decay && err_h_decay < err_e_decay,
        "expected RK4 < Heun < Euler error on decay: rk4={err_r_decay}, heun={err_h_decay}, euler={err_e_decay}"
    );
    assert_close(vals[3], exact_decay, 1e-5, "unrolled rk4 decay");

    let exact_cos = 1.0_f64.cos();
    let exact_neg_sin = -(1.0_f64.sin());
    let err_e_osc = (vals[4] - exact_cos).hypot(vals[5] - exact_neg_sin);
    let err_h_osc = (vals[6] - exact_cos).hypot(vals[7] - exact_neg_sin);
    let err_r_osc = (vals[8] - exact_cos).hypot(vals[9] - exact_neg_sin);
    assert!(
        err_r_osc < 1e-5,
        "RK4 harmonic oscillator error too large: {err_r_osc}"
    );
    assert!(
        err_r_osc < err_h_osc && err_h_osc < err_e_osc,
        "expected RK4 < Heun < Euler error on oscillator: rk4={err_r_osc}, heun={err_h_osc}, euler={err_e_osc}"
    );

    assert_close(vals[10], exact_cos, 1e-5, "struct Phase pos");
    assert_close(vals[11], exact_neg_sin, 1e-5, "struct Phase vel");
    assert_close(vals[12], 1.0, 1e-5, "time-dependent dy/dt = 2t");
}

fn ode_fixed_point_converges_on_contractive_maps() {
    let source = r#"use std.console (Console, print)
use std.ode (fixed_point)

struct PairState {
  a: f32
  b: f32
}

fn main() <Console, Alloc> {
  // 1. Scalar contractive map z -> 0.5 * z + 1.0 has unique fixed point z* = 2.0
  z0_s: f32 = 0.0
  z_scalar = fixed_point(z0_s, 100, 0.00001) { z -> 0.5 * z + 1.0 }
  print("{z_scalar}")

  // 2. 2D vector contractive map z -> [0.5 * z[0] + 1.0, 0.25 * z[1] - 0.75] => [2.0, -1.0]
  z0: [2]f32 = [0.0, 0.0]
  z_vec = fixed_point(z0, 100, 0.00001) { z -> [0.5 * z[0] + 1.0, 0.25 * z[1] - 0.75] }
  print("{z_vec[0]}")
  print("{z_vec[1]}")

  // 3. Struct contractive map
  s0 = PairState(a: -5.0, b: 10.0)
  s_fp = fixed_point(s0, 100, 0.00001) { s -> PairState(a: 0.5 * s.a + 1.5, b: 0.4 * s.b - 1.2) }
  print("{s_fp.a}")
  print("{s_fp.b}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 5);
    assert_close(vals[0], 2.0, 2e-5, "scalar fixed_point");
    assert_close(vals[1], 2.0, 2e-5, "2D fixed_point[0]");
    assert_close(vals[2], -1.0, 2e-5, "2D fixed_point[1]");
    assert_close(vals[3], 3.0, 2e-5, "struct fixed_point.a");
    assert_close(vals[4], -2.0, 2e-5, "struct fixed_point.b");
}

fn ode_flow_matching_trains_and_transports_2d_points() {
    let source = r#"use std.autodiff (grad, value_and_grad)
use std.console (Console, print)
use std.nn (Linear, apply, init_linear, mse, tanh)
use std.ode (euler, flow_interpolate, flow_sample, flow_target, rk4)
use std.optim (adam_update, init_adam)
use std.random (seeded, split)

// 1. Autodiff through flow_interpolate, flow_target, and fixed-step euler/rk4
fn flow_ad_obj(x0: [2]f32, x1: [2]f32, t: f32) -> f32 {
  xt = flow_interpolate(x0, x1, t)
  ut = flow_target(x0, x1)
  xt[0] * xt[0] + xt[1] * xt[1] + ut[0] * 0.5
}

fn neural_ode_obj(a: f32) -> f32 {
  // dy/dt = a * y, y(0) = 1 => y(1) = exp(a); d/da y(1) = exp(a)
  y0: f32 = 1.0
  rk4(y0, 0.0, 1.0, 2) { y, _ -> a * y }
}

fn euler_ode_obj(a: f32) -> f32 {
  y0: f32 = 1.0
  euler(y0, 0.0, 1.0, 4) { y, _ -> a * y }
}

// 2. Tiny 2D Flow Matching velocity network: takes [x0, x1, t] -> [vx, vy]
struct VelocityNet {
  l1: Linear[3, 4]
  l2: Linear[4, 2]
}

fn init_vel_net(seed: u64) -> VelocityNet {
  (k1, k2) = split(seeded(seed))
  VelocityNet(l1: init_linear(take k1), l2: init_linear(take k2))
}

fn velocity(net: VelocityNet, x: [2]f32, t: f32) -> [2]f32 {
  inp: [3]f32 = [x[0], x[1], t]
  h0 = apply(net.l1, inp)
  h = for i { tanh(h0[i]) }
  apply(net.l2, h)
}

fn fm_pair_loss(net: VelocityNet, x0: [2]f32, x1: [2]f32, t: f32) -> f32 {
  xt = flow_interpolate(x0, x1, t)
  target = flow_target(x0, x1)
  pred = velocity(net, xt, t)
  mse(pred, target)
}

fn fm_batch_loss(net: VelocityNet, t: f32) -> f32 {
  // Transport 2D source points near the origin to 2 target clusters
  s0: [2]f32 = [-0.5, -0.5]
  s1: [2]f32 = [0.5, 0.5]
  d0: [2]f32 = [2.0, -1.0]
  d1: [2]f32 = [-2.0, 1.5]
  (fm_pair_loss(net, s0, d0, t) + fm_pair_loss(net, s1, d1, t)) / 2.0
}

fn fm_val_and_grad(net: VelocityNet, t: f32) -> (f32, VelocityNet) {
  s0: [2]f32 = [-0.5, -0.5]
  s1: [2]f32 = [0.5, 0.5]
  d0: [2]f32 = [2.0, -1.0]
  d1: [2]f32 = [-2.0, 1.5]
  xt0 = flow_interpolate(s0, d0, t)
  u0 = flow_target(s0, d0)
  xt1 = flow_interpolate(s1, d1, t)
  u1 = flow_target(s1, d1)
  value_and_grad(net) { m ->
    (mse(velocity(m, xt0, t), u0) + mse(velocity(m, xt1, t), u1)) / 2.0
  }
}

fn main() <Console, Alloc> {
  // Check autodiff on flow_interpolate + flow_target
  p0: [2]f32 = [1.0, 2.0]
  p1: [2]f32 = [3.0, -1.0]
  t_ad: f32 = 0.25
  g_fm = grad(flow_ad_obj)(p0, p1, t_ad)
  // xt = 0.75*x0 + 0.25*x1 = [1.5, 1.25], ut = x1 - x0
  // d/dx0[0] = 2 * 1.5 * 0.75 - 0.5 = 1.75
  // d/dx0[1] = 2 * 1.25 * 0.75 = 1.875
  print("{g_fm[0]}")
  print("{g_fm[1]}")

  // Check autodiff through fixed-step rk4 and euler (Neural ODE)
  a: f32 = 0.5
  h: f32 = 0.001
  g_rk4 = grad(neural_ode_obj)(a)
  fd_rk4 = (neural_ode_obj(a + h) - neural_ode_obj(a - h)) / (2.0 * h)
  g_eul = grad(euler_ode_obj)(a)
  fd_eul = (euler_ode_obj(a + h) - euler_ode_obj(a - h)) / (2.0 * h)
  print("{g_rk4}")
  print("{fd_rk4}")
  print("{g_eul}")
  print("{fd_eul}")

  // Train 2D Flow Matching velocity model with Adam
  mut net = init_vel_net(17)
  init_loss = (fm_batch_loss(net, 0.25) + fm_batch_loss(net, 0.75)) / 2.0
  mut opt = init_adam(net, 0.1, 0.9, 0.999, 0.00000001, 0.0)
  loop step in 0..80 {
    t: f32 = if step % 2 == 0 { 0.25 } else { 0.75 }
    (_, g) = fm_val_and_grad(net, t)
    (next_opt, next_net) = adam_update(opt, net, g)
    opt = next_opt
    net = next_net
  }
  final_loss = (fm_batch_loss(net, 0.25) + fm_batch_loss(net, 0.75)) / 2.0
  print("{init_loss}")
  print("{final_loss}")

  // Sample trajectories from source points using flow_sample
  src0: [2]f32 = [-0.5, -0.5]
  src1: [2]f32 = [0.5, 0.5]
  gen0 = flow_sample(src0, 6) { x, t -> velocity(net, x, t) }
  gen1 = flow_sample(src1, 6) { x, t -> velocity(net, x, t) }
  print("{gen0[0]}")
  print("{gen0[1]}")
  print("{gen1[0]}")
  print("{gen1[1]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 12);
    assert_close(vals[0], 1.75, 1e-4, "grad(flow_ad_obj)[0]");
    assert_close(vals[1], 1.875, 1e-4, "grad(flow_ad_obj)[1]");
    assert_close(vals[2], vals[3], 5e-3, "grad(rk4) vs finite diff");
    assert_close(vals[4], vals[5], 5e-3, "grad(euler) vs finite diff");

    let init_loss = vals[6];
    let final_loss = vals[7];
    assert!(
        final_loss < 0.05 && final_loss < init_loss * 0.05,
        "Flow Matching loss should converge: init={init_loss}, final={final_loss}"
    );
    assert_close(vals[8], 2.0, 0.25, "flow_sample gen0[0]");
    assert_close(vals[9], -1.0, 0.25, "flow_sample gen0[1]");
    assert_close(vals[10], -2.0, 0.25, "flow_sample gen1[0]");
    assert_close(vals[11], 1.5, 0.25, "flow_sample gen1[1]");
}

fn ode_typechecks_and_runs_in_gpu_device_scope() {
    let source = r#"use std.console (Console, print)
use std.gpu
use std.ode (euler, fixed_point, flow_interpolate, flow_sample, flow_target, heun, rk4)

fn solve_on_gpu(y0: [2]f32) -> [2]f32 <Gpu> {
  with device(gpu)
  a = euler(y0, 0.0, 0.5, 10) { y, _ -> [y[1], -y[0]] }
  b = heun(a, 0.5, 1.0, 10) { y, _ -> [y[1], -y[0]] }
  c = rk4(y0, 0.0, 1.0, 20) { y, _ -> [y[1], -y[0]] }
  mid = flow_interpolate(b, c, 0.5)
  tgt = flow_target(y0, mid)
  fp = fixed_point(tgt, 50, 0.0001) { z -> [0.5 * z[0] + 1.0, 0.5 * z[1] - 0.5] }
  flow_sample(fp, 8) { x, _ -> [-x[0], -x[1]] }
}

fn solve_with_buffer(y0: [2]f32) -> [2]f32 <Gpu> {
  mut buf: gpu.Buffer[[2]f32] = gpu.upload(y0)
  _ = gpu.run(mut buf) { y ->
    next = rk4(y, 0.0, 1.0, 20) { s, _ -> [s[1], -s[0]] }
    (next, next[0])
  }
  gpu.download(take buf)
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  r1 = solve_on_gpu([1.0, 0.0])
  r2 = solve_with_buffer([1.0, 0.0])
  print("{r1[0]}")
  print("{r1[1]}")
  print("{r2[0]}")
  print("{r2[1]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    assert!(vals[0].is_finite() && vals[1].is_finite());
    assert_close(vals[2], 1.0_f64.cos(), 1e-5, "gpu.Buffer rk4 cos(1)");
    assert_close(vals[3], -(1.0_f64.sin()), 1e-5, "gpu.Buffer rk4 -sin(1)");
}
