//! Tests for `std.nn` (Linear, Norm, activations, losses) and `std.optim`
//! (stateless SGD, stateful Sgd with momentum/weight decay, stateful Adam/AdamW),
//! including autodiff compatibility, end-to-end MLP convergence on XOR, and
//! `with device(gpu)` / `std.gpu.Buffer` compatibility.

use smith::lower;
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    ("nn_linear_init_and_apply", nn_linear_init_and_apply),
    (
        "nn_norm_activations_and_losses_forward_and_grad",
        nn_norm_activations_and_losses_forward_and_grad,
    ),
    (
        "optim_sgd_and_adam_on_generic_model_structs",
        optim_sgd_and_adam_on_generic_model_structs,
    ),
    (
        "end_to_end_mlp_converges_xor_with_sgd_and_adam",
        end_to_end_mlp_converges_xor_with_sgd_and_adam,
    ),
    (
        "nn_and_optim_typecheck_and_run_in_gpu_device_scope",
        nn_and_optim_typecheck_and_run_in_gpu_device_scope,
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

fn nn_linear_init_and_apply() {
    let source = r#"use std.console (Console, print)
use std.nn (Linear, apply, init_linear, init_linear_xavier, linear)
use std.random (seeded)

fn main() <Console, Alloc> {
  l: Linear[3, 2] = Linear(
    weight: [[1.0, 2.0, 3.0], [-1.0, 0.5, 2.0]],
    bias: [0.25, -0.5],
  )
  x: [3]f32 = [2.0, -1.0, 4.0]
  y1 = linear(l, x)
  y2 = apply(l, x)
  print("{y1[0]}")
  print("{y1[1]}")
  print("{y2[0]}")
  print("{y2[1]}")

  a: Linear[2, 2] = init_linear(seeded(42))
  b: Linear[2, 2] = init_linear(seeded(42))
  c: Linear[2, 2] = init_linear(seeded(99))
  xv: Linear[2, 2] = init_linear_xavier(seeded(42))
  print("{a.weight[0, 0] - b.weight[0, 0]}")
  print("{a.weight[1, 1] - b.weight[1, 1]}")
  print("{a.bias[0]}")
  print("{a.bias[1]}")
  print("{a.weight[0, 0] - c.weight[0, 0]}")
  print("{xv.bias[0]}")
  print("{xv.weight[0, 0]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 11);
    // row 0: 1*2 + 2*(-1) + 3*4 + 0.25 = 12.25
    // row 1: -1*2 + 0.5*(-1) + 2*4 - 0.5 = 5.0
    assert_close(vals[0], 12.25, 1e-5, "linear[0]");
    assert_close(vals[1], 5.0, 1e-5, "linear[1]");
    assert_close(vals[2], 12.25, 1e-5, "apply[0]");
    assert_close(vals[3], 5.0, 1e-5, "apply[1]");
    // Deterministic init from same seed
    assert_close(vals[4], 0.0, 0.0, "same seed weight[0,0] diff");
    assert_close(vals[5], 0.0, 0.0, "same seed weight[1,3] diff");
    // Zero bias
    assert_close(vals[6], 0.0, 0.0, "bias[0]");
    assert_close(vals[7], 0.0, 0.0, "bias[1]");
    // Different seed produces different weight
    assert!(
        vals[8].abs() > 1e-6,
        "different seeds should produce different weights, got diff {}",
        vals[8]
    );
    assert_close(vals[9], 0.0, 0.0, "xavier bias[0]");
    assert!(vals[10].is_finite() && vals[10].abs() > 1e-6);
}

fn nn_norm_activations_and_losses_forward_and_grad() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn (
  Norm,
  cross_entropy,
  gelu,
  init_norm,
  layer_norm,
  mse,
  one_hot,
  relu,
  rms_norm,
  sigmoid,
  silu,
  softmax,
  tanh,
)

fn act_sum(x: f32) -> f32 {
  relu(x) + sigmoid(x) + silu(x) + tanh(x) + gelu(x)
}

fn ln_obj(x: [3]f32) -> f32 {
  n: Norm[3] = init_norm()
  y = layer_norm(n, x)
  y[0] * 1.0 + y[1] * 2.0 + y[2] * 3.0
}

fn rms_obj(x: [3]f32) -> f32 {
  g: [3]f32 = [1.0, 1.0, 1.0]
  y = rms_norm(g, x)
  y[0] * 1.0 + y[1] * 2.0 + y[2] * 3.0
}

fn ce_obj(logits: [3]f32, target: [3]f32) -> f32 {
  cross_entropy(logits, target)
}

fn mse_obj(pred: [3]f32) -> f32 {
  mse(pred, [1.0, 0.0, -1.0])
}

fn main() <Console, Alloc> {
  // Forward checks
  print("{relu(-2.0)}")
  print("{relu(3.5)}")
  print("{sigmoid(0.0)}")
  print("{silu(0.0)}")
  print("{tanh(0.0)}")
  print("{gelu(0.0)}")

  probs = softmax([1.0, 2.0, 3.0])
  print("{sum(probs)}")

  n: Norm[3] = init_norm()
  ln_out = layer_norm(n, [1.0, 2.0, 3.0])
  print("{mean(ln_out)}")

  // Autodiff checks against finite differences
  x0: f32 = 0.75
  h: f32 = 0.001
  g_act = grad(act_sum)(x0)
  fd_act = (act_sum(x0 + h) - act_sum(x0 - h)) / (2.0 * h)
  print("{g_act}")
  print("{fd_act}")

  v: [3]f32 = [0.5, -1.0, 1.5]
  g_ln = grad(ln_obj)(v)
  fd_ln0 = (ln_obj([0.5 + h, -1.0, 1.5]) - ln_obj([0.5 - h, -1.0, 1.5])) / (2.0 * h)
  print("{g_ln[0]}")
  print("{fd_ln0}")

  g_rms = grad(rms_obj)(v)
  fd_rms0 = (rms_obj([0.5 + h, -1.0, 1.5]) - rms_obj([0.5 - h, -1.0, 1.5])) / (2.0 * h)
  print("{g_rms[0]}")
  print("{fd_rms0}")

  logits: [3]f32 = [0.2, 1.5, -0.7]
  target: [3]f32 = one_hot(1)
  g_ce = grad(ce_obj)(logits, target)
  p_ce = softmax(logits)
  // Exact gradient of cross_entropy(logits, one_hot(1)) is softmax(logits) - one_hot(1)
  print("{g_ce[0] - p_ce[0]}")
  print("{g_ce[1] - (p_ce[1] - 1.0)}")
  print("{g_ce[2] - p_ce[2]}")

  g_mse = grad(mse_obj)(v)
  // d/dv0 mean((v - [1,0,-1])^2) = 2*(0.5 - 1.0)/3 = -1/3
  print("{g_mse[0]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 18);
    assert_close(vals[0], 0.0, 1e-6, "relu(-2)");
    assert_close(vals[1], 3.5, 1e-6, "relu(3.5)");
    assert_close(vals[2], 0.5, 1e-6, "sigmoid(0)");
    assert_close(vals[3], 0.0, 1e-6, "silu(0)");
    assert_close(vals[4], 0.0, 1e-6, "tanh(0)");
    assert_close(vals[5], 0.0, 1e-6, "gelu(0)");
    assert_close(vals[6], 1.0, 1e-5, "sum(softmax)");
    assert_close(vals[7], 0.0, 1e-5, "mean(layer_norm)");
    assert_close(vals[8], vals[9], 5e-3, "grad(act_sum) vs fd");
    assert_close(vals[10], vals[11], 5e-3, "grad(layer_norm) vs fd");
    assert_close(vals[12], vals[13], 5e-3, "grad(rms_norm) vs fd");
    assert_close(vals[14], 0.0, 1e-5, "grad(ce)[0] == softmax[0]");
    assert_close(vals[15], 0.0, 1e-5, "grad(ce)[1] == softmax[1] - 1");
    assert_close(vals[16], 0.0, 1e-5, "grad(ce)[2] == softmax[2]");
    assert_close(vals[17], -1.0 / 3.0, 1e-5, "grad(mse)[0]");
}

fn optim_sgd_and_adam_on_generic_model_structs() {
    let source = r#"use std.console (Console, print)
use std.nn (Linear, Norm)
use std.optim (Adam, Sgd, adam_update, init_adam, init_sgd, sgd_step, sgd_update, zeros_like)

struct TinyModel {
  l: Linear[2, 1]
  n: Norm[2]
}

fn main() <Console, Alloc> {
  m = TinyModel(
    l: Linear(weight: [[2.0, -4.0]], bias: [1.0]),
    n: Norm(gain: [1.0, 1.0], bias: [0.0, 0.0]),
  )
  g = TinyModel(
    l: Linear(weight: [[-1.0, 2.0]], bias: [0.5]),
    n: Norm(gain: [0.25, -0.5], bias: [0.1, -0.2]),
  )

  z = zeros_like(m)
  print("{z.l.weight[0, 0]}")
  print("{z.n.gain[1]}")

  // Stateless SGD: m - 0.1 * g
  m1 = sgd_step(m, g, 0.1)
  print("{m1.l.weight[0, 0]}")
  print("{m1.l.bias[0]}")
  print("{m1.n.gain[0]}")

  // Stateful SGD with momentum=0.9, weight_decay=0.1
  opt_s0: Sgd[TinyModel] = init_sgd(m, 0.1, 0.9, 0.1)
  (opt_s1, ms1) = sgd_update(opt_s0, m, g)
  // eff_g for weight[0,0] = -1.0 + 0.1 * 2.0 = -0.8
  // v1 = -0.8, p1 = 2.0 - 0.1 * (-0.8) = 2.08
  print("{opt_s1.velocity.l.weight[0, 0]}")
  print("{ms1.l.weight[0, 0]}")

  // Stateful Adam with weight_decay=0.01 (AdamW)
  opt_a0: Adam[TinyModel] = init_adam(m, 0.1, 0.9, 0.999, 0.00000001, 0.01)
  (opt_a1, ma1) = adam_update(opt_a0, m, g)
  // Step 1 with g = -1.0: m_hat = -1.0, v_hat = 1.0, step_dir ≈ -1.0,
  // decoupled wd = 0.01 * 2.0 = 0.02 => new_p ≈ 2.0 - 0.1 * (-1.0 + 0.02) = 2.098
  print("{opt_a1.step}")
  print("{ma1.l.weight[0, 0]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 9);
    assert_close(vals[0], 0.0, 0.0, "zeros_like weight");
    assert_close(vals[1], 0.0, 0.0, "zeros_like gain");
    assert_close(vals[2], 2.1, 1e-5, "sgd_step weight[0,0]");
    assert_close(vals[3], 0.95, 1e-5, "sgd_step bias[0]");
    assert_close(vals[4], 0.975, 1e-5, "sgd_step gain[0]");
    assert_close(vals[5], -0.8, 1e-5, "Sgd velocity");
    assert_close(vals[6], 2.08, 1e-5, "Sgd updated weight");
    assert_close(vals[7], 1.0, 0.0, "Adam step count");
    assert_close(vals[8], 2.098, 1e-4, "AdamW updated weight");
}

fn end_to_end_mlp_converges_xor_with_sgd_and_adam() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.nn (Linear, apply, init_linear, mse, tanh)
use std.optim (adam_update, init_adam, init_sgd, sgd_step, sgd_update)
use std.random (seeded, split)

struct XorMlp {
  l1: Linear[2, 4]
  l2: Linear[4, 1]
}

fn forward(m: XorMlp, x: [2]f32) -> [1]f32 {
  h0 = apply(m.l1, x)
  h = for i { tanh(h0[i]) }
  apply(m.l2, h)
}

fn xor_loss(m: XorMlp) -> f32 {
  x0: [2]f32 = [0.0, 0.0]
  x1: [2]f32 = [0.0, 1.0]
  x2: [2]f32 = [1.0, 0.0]
  x3: [2]f32 = [1.0, 1.0]
  y0: [1]f32 = [0.0]
  y1: [1]f32 = [1.0]
  l0 = mse(forward(m, x0), y0)
  l1 = mse(forward(m, x1), y1)
  l2 = mse(forward(m, x2), y1)
  l3 = mse(forward(m, x3), y0)
  (l0 + l1 + l2 + l3) / 4.0
}

fn xor_val_and_grad(m: XorMlp) -> (f32, XorMlp) {
  value_and_grad(m) { net -> xor_loss(net) }
}

fn init_mlp(seed: u64) -> XorMlp {
  (k1, k2) = split(seeded(seed))
  XorMlp(l1: init_linear(take k1), l2: init_linear(take k2))
}

fn main() <Console, Alloc> {
  // 1. Train with Adam
  mut m_adam = init_mlp(7)
  init_loss_adam = xor_loss(m_adam)
  mut opt_adam = init_adam(m_adam, 0.1, 0.9, 0.999, 0.00000001, 0.0)
  loop _ in 0..60 {
    (_, g) = xor_val_and_grad(m_adam)
    (next_opt, next_m) = adam_update(opt_adam, m_adam, g)
    opt_adam = next_opt
    m_adam = next_m
  }
  final_loss_adam = xor_loss(m_adam)
  print("{init_loss_adam}")
  print("{final_loss_adam}")
  print("{forward(m_adam, [0.0, 0.0])[0]}")
  print("{forward(m_adam, [0.0, 1.0])[0]}")
  print("{forward(m_adam, [1.0, 0.0])[0]}")
  print("{forward(m_adam, [1.0, 1.0])[0]}")

  // 2. Train with stateful SGD + momentum
  mut m_sgd = init_mlp(7)
  init_loss_sgd = xor_loss(m_sgd)
  mut opt_sgd = init_sgd(m_sgd, 0.15, 0.85, 0.0)
  loop _ in 0..60 {
    (_, g) = xor_val_and_grad(m_sgd)
    (next_opt, next_m) = sgd_update(opt_sgd, m_sgd, g)
    opt_sgd = next_opt
    m_sgd = next_m
  }
  final_loss_sgd = xor_loss(m_sgd)
  print("{init_loss_sgd}")
  print("{final_loss_sgd}")

  // 3. Stateless sgd_step reduces loss monotonically on 5 steps
  mut m_stateless = init_mlp(7)
  l_before = xor_loss(m_stateless)
  loop _ in 0..5 {
    (_, g) = xor_val_and_grad(m_stateless)
    m_stateless = sgd_step(m_stateless, g, 0.2)
  }
  l_after = xor_loss(m_stateless)
  print("{l_before}")
  print("{l_after}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 10);
    let init_adam = vals[0];
    let final_adam = vals[1];
    assert!(
        final_adam < 0.02 && final_adam < init_adam * 0.1,
        "Adam should converge on XOR: init={init_adam}, final={final_adam}"
    );
    assert_close(vals[2], 0.0, 0.2, "Adam XOR(0,0)");
    assert_close(vals[3], 1.0, 0.2, "Adam XOR(0,1)");
    assert_close(vals[4], 1.0, 0.2, "Adam XOR(1,0)");
    assert_close(vals[5], 0.0, 0.2, "Adam XOR(1,1)");

    let init_sgd = vals[6];
    let final_sgd = vals[7];
    assert!(
        final_sgd < 0.05 && final_sgd < init_sgd * 0.2,
        "SGD+momentum should converge on XOR: init={init_sgd}, final={final_sgd}"
    );

    let l_before = vals[8];
    let l_after = vals[9];
    assert!(
        l_after < l_before,
        "stateless sgd_step should reduce loss: before={l_before}, after={l_after}"
    );
}

fn nn_and_optim_typecheck_and_run_in_gpu_device_scope() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.gpu
use std.nn (Linear, Norm, apply, gelu, init_linear, init_norm, layer_norm, mse)
use std.optim (adam_update, init_adam, sgd_step)
use std.random (seeded, split)

struct Net {
  l1: Linear[2, 2]
  n1: Norm[2]
  l2: Linear[2, 1]
}

fn forward(net: Net, x: [2]f32) -> [1]f32 {
  h0 = apply(net.l1, x)
  h1 = layer_norm(net.n1, h0)
  h2 = for i { gelu(h1[i]) }
  apply(net.l2, h2)
}

fn sample_loss(net: Net) -> f32 {
  x: [2]f32 = [1.0, -1.0]
  target: [1]f32 = [0.5]
  mse(forward(net, x), target)
}

fn train_in_device(seed: u64) -> f32 <Gpu> {
  with device(gpu)
  (k1, k2) = split(seeded(seed))
  mut net = Net(
    l1: init_linear(take k1),
    n1: init_norm(),
    l2: init_linear(take k2),
  )
  mut opt = init_adam(net, 0.05, 0.9, 0.999, 0.00000001, 0.0)
  (_, g0) = value_and_grad(net) { m -> sample_loss(m) }
  net = sgd_step(net, g0, 0.01)
  (loss, g1) = value_and_grad(net) { m -> sample_loss(m) }
  (_, next_net) = adam_update(opt, net, g1)
  sample_loss(next_net) + loss * 0.0
}

fn train_with_buffer(seed: u64) -> f32 <Gpu> {
  (k1, k2) = split(seeded(seed))
  init_net = Net(
    l1: init_linear(take k1),
    n1: init_norm(),
    l2: init_linear(take k2),
  )
  mut buf: gpu.Buffer[Net] = gpu.upload(init_net)
  loss = gpu.run(mut buf) { m ->
    (l, g) = value_and_grad(m) { net -> sample_loss(net) }
    (sgd_step(m, g, 0.05), l)
  }
  final_net = gpu.download(take buf)
  sample_loss(final_net) + loss * 0.0
}

fn main() <Console, Gpu, Alloc> {
  a = train_in_device(11)
  b = train_with_buffer(11)
  print("{a}")
  print("{b}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 2);
    assert!(vals[0].is_finite() && vals[0] >= 0.0);
    assert!(vals[1].is_finite() && vals[1] >= 0.0);
}
