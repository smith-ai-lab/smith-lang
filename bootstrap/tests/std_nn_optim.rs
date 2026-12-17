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
    (
        "nn_softmax_and_cross_entropy_stay_finite_on_extreme_logits",
        nn_softmax_and_cross_entropy_stay_finite_on_extreme_logits,
    ),
    (
        "gpu_helper_calling_code_fn_accepts_pure_and_rejects_alloc",
        gpu_helper_calling_code_fn_accepts_pure_and_rejects_alloc,
    ),
    (
        "optim_scales_to_large_linear_layers_via_for_comprehensions",
        optim_scales_to_large_linear_layers_via_for_comprehensions,
    ),
    (
        "optim_muon_newton_schulz_semi_orthogonal",
        optim_muon_newton_schulz_semi_orthogonal,
    ),
    (
        "optim_muon_step_on_nested_model_struct",
        optim_muon_step_on_nested_model_struct,
    ),
    (
        "optim_muon_mlp_converges_xor",
        optim_muon_mlp_converges_xor,
    ),
    (
        "optim_muon_typechecks_and_runs_in_gpu_device_scope",
        optim_muon_typechecks_and_runs_in_gpu_device_scope,
    ),
    (
        "optim_muon_edge_cases_ns_steps_3d_and_non_float_fields",
        optim_muon_edge_cases_ns_steps_3d_and_non_float_fields,
    ),
    (
        "nn_functional_norms_and_call_trait_with_autodiff",
        nn_functional_norms_and_call_trait_with_autodiff,
    ),
    (
        "optim_keyword_defaults_and_runtime_f32_hyperparameters",
        optim_keyword_defaults_and_runtime_f32_hyperparameters,
    ),
    (
        "nn_f64_mse_linear_norms_ema_patchify_and_autodiff",
        nn_f64_mse_linear_norms_ema_patchify_and_autodiff,
    ),
    (
        "optim_f64_sgd_adam_muon_and_autodiff",
        optim_f64_sgd_adam_muon_and_autodiff,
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
use std.nn.linear (Linear, init as init_linear, init_xavier as init_linear_xavier)
use std.random (seeded)

fn main() <Console, Alloc> {
  l: Linear[3, 2] = Linear(
    weight: [[1.0, 2.0, 3.0], [-1.0, 0.5, 2.0]],
    bias: [0.25, -0.5],
  )
  x: [3]f32 = [2.0, -1.0, 4.0]
  y1 = l(x)
  y2 = l(x)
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
  cross_entropy,
  gelu,
  mse,
  one_hot,
  relu,
  sigmoid,
  silu,
  softmax,
  tanh,
)
use std.nn.norm (LayerNorm as Norm, RMSNorm, init_layer as init_norm, init_rms as rms_norm_init, layer_norm, rms_norm)

fn act_sum(x: f32) -> f32 {
  relu(x) + sigmoid(x) + silu(x) + tanh(x) + gelu(x)
}

fn ln_obj(x: [3]f32) -> f32 {
  n: Norm[3] = init_norm()
  y = layer_norm(n, x)
  y[0] * 1.0 + y[1] * 2.0 + y[2] * 3.0
}

fn rms_obj(x: [3]f32) -> f32 {
  n: RMSNorm[3] = rms_norm_init()
  y = rms_norm(n, x)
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
use std.nn.linear (Linear)
use std.nn.norm (LayerNorm as Norm)
use std.optim (sgd as sgd_step, zeros_like)
use std.optim.adam (Adam, init as init_adam, step as adam_update)
use std.optim.sgd (Sgd, init as init_sgd, step as sgd_update)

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
  opt_s0: Sgd[TinyModel, f32] = init_sgd(m, 0.1, 0.9, 0.1)
  (opt_s1, ms1) = sgd_update(opt_s0, m, g)
  // eff_g for weight[0,0] = -1.0 + 0.1 * 2.0 = -0.8
  // v1 = -0.8, p1 = 2.0 - 0.1 * (-0.8) = 2.08
  print("{opt_s1.velocity.l.weight[0, 0]}")
  print("{ms1.l.weight[0, 0]}")

  // Stateful Adam with weight_decay=0.01 (AdamW)
  opt_a0: Adam[TinyModel, f32] = init_adam(m, 0.1, 0.9, 0.999, 0.00000001, 0.01)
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
use std.nn (mse, tanh)
use std.nn.linear (Linear, init as init_linear)
use std.optim (sgd as sgd_step)
use std.optim.adam (init as init_adam, step as adam_update)
use std.optim.sgd (init as init_sgd, step as sgd_update)
use std.random (seeded, split)

struct XorMlp {
  l1: Linear[2, 4]
  l2: Linear[4, 1]
}

fn forward(m: XorMlp, x: [2]f32) -> [1]f32 {
  h0 = m.l1(x)
  h = for i { tanh(h0[i]) }
  m.l2(h)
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
use std.nn (gelu, mse)
use std.nn.linear (Linear, init as init_linear)
use std.nn.norm (LayerNorm as Norm, init_layer as init_norm, layer_norm)
use std.optim (sgd as sgd_step)
use std.optim.adam (init as init_adam, step as adam_update)
use std.random (seeded, split)

struct Net {
  l1: Linear[2, 2]
  n1: Norm[2]
  l2: Linear[2, 1]
}

fn forward(net: Net, x: [2]f32) -> [1]f32 {
  h0 = net.l1(x)
  h1 = layer_norm(net.n1, h0)
  h2 = for i { gelu(h1[i]) }
  net.l2(h2)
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

fn main() <Console, Alloc> {
  with gpu.cpu()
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

fn nn_softmax_and_cross_entropy_stay_finite_on_extreme_logits() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn (cross_entropy, log_softmax, one_hot, softmax)

fn sm_obj3(x: [3]f32) -> f32 {
  p = softmax(x)
  p[0] + 2.0 * p[1] + 3.0 * p[2]
}

fn lsm_obj3(x: [3]f32) -> f32 {
  lp = log_softmax(x)
  lp[0] + lp[1] + lp[2]
}

fn ce_obj3(x: [3]f32, target: [3]f32) -> f32 {
  cross_entropy(x, target)
}

fn sm_obj2(x: [2]f32) -> f32 {
  p = softmax(x)
  p[0] + 2.0 * p[1]
}

fn ce_obj2(x: [2]f32, target: [2]f32) -> f32 {
  cross_entropy(x, target)
}

fn main() <Console, Alloc> {
  big: [3]f32 = [0.0, 0.0, 150.0]
  t3: [3]f32 = one_hot(2)
  p_big = softmax(big)
  lp_big = log_softmax(big)
  ce_big = cross_entropy(big, t3)
  g_sm_big = grad(sm_obj3)(big)
  g_lsm_big = grad(lsm_obj3)(big)
  g_ce_big = grad(ce_obj3)(big, t3)

  print("{p_big[0]}")
  print("{p_big[2]}")
  print("{lp_big[2]}")
  print("{ce_big}")
  print("{g_sm_big[2]}")
  print("{g_lsm_big[2]}")
  print("{g_ce_big[2]}")

  neg: [2]f32 = [-200.0, 0.0]
  t2: [2]f32 = one_hot(1)
  p_neg = softmax(neg)
  lp_neg = log_softmax(neg)
  ce_neg = cross_entropy(neg, t2)
  g_sm_neg = grad(sm_obj2)(neg)
  g_ce_neg = grad(ce_obj2)(neg, t2)

  print("{p_neg[0]}")
  print("{p_neg[1]}")
  print("{lp_neg[1]}")
  print("{ce_neg}")
  print("{g_sm_neg[1]}")
  print("{g_ce_neg[1]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 13);
    for (i, v) in vals.iter().enumerate() {
        assert!(v.is_finite(), "output[{i}] must be finite, got {v}");
    }
    // For [0.0, 0.0, 150.0]: softmax ≈ [0, 0, 1], log_softmax[2] ≈ 0, ce ≈ 0
    assert_close(vals[0], 0.0, 1e-6, "softmax([0,0,150])[0]");
    assert_close(vals[1], 1.0, 1e-6, "softmax([0,0,150])[2]");
    assert_close(vals[2], 0.0, 1e-6, "log_softmax([0,0,150])[2]");
    assert_close(vals[3], 0.0, 1e-6, "cross_entropy([0,0,150], one_hot(2))");
    assert_close(vals[4], 0.0, 1e-5, "grad(sm_obj3)[2]");
    assert_close(vals[5], -2.0, 1e-5, "grad(lsm_obj3)[2]");
    assert_close(vals[6], 0.0, 1e-5, "grad(ce_obj3)[2]");

    // For [-200.0, 0.0]: softmax ≈ [0, 1], log_softmax[1] ≈ 0, ce ≈ 0
    assert_close(vals[7], 0.0, 1e-6, "softmax([-200,0])[0]");
    assert_close(vals[8], 1.0, 1e-6, "softmax([-200,0])[1]");
    assert_close(vals[9], 0.0, 1e-6, "log_softmax([-200,0])[1]");
    assert_close(vals[10], 0.0, 1e-6, "cross_entropy([-200,0], one_hot(1))");
    assert_close(vals[11], 0.0, 1e-5, "grad(sm_obj2)[1]");
    assert_close(vals[12], 0.0, 1e-5, "grad(ce_obj2)[1]");
}

fn gpu_helper_calling_code_fn_accepts_pure_and_rejects_alloc() {
    // Positive: helper function called from `with device(gpu)` invokes
    // `value_and_grad`, `sgd_step`, and `adam_update`.
    let positive = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.gpu
use std.nn (mse)
use std.nn.linear (Linear, init as init_linear)
use std.optim (sgd as sgd_step)
use std.optim.adam (init as init_adam, step as adam_update)
use std.random (seeded)

fn loss(l: Linear[2, 1]) -> f32 {
  mse(l([1.0, -1.0]), [0.5])
}

fn train_helper(l0: Linear[2, 1]) -> f32 {
  mut opt = init_adam(l0, 0.05, 0.9, 0.999, 0.00000001, 0.0)
  (_, g0) = value_and_grad(l0) { m -> loss(m) }
  l1 = sgd_step(l0, g0, 0.05)
  (_, g1) = value_and_grad(l1) { m -> loss(m) }
  (_, l2) = adam_update(opt, l1, g1)
  loss(l2)
}

fn run_on_gpu(seed: u64) -> f32 <Gpu> {
  with device(gpu)
  l0: Linear[2, 1] = init_linear(seeded(seed))
  train_helper(l0)
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  v = run_on_gpu(13)
  print("{v}")
}
"#;
    let vals = parse_floats(&eval_output(positive));
    assert_eq!(vals.len(), 1);
    assert!(vals[0].is_finite() && vals[0] >= 0.0);

    // Negative: a `Code` function whose spliced expansion allocates a `List`
    // must still be rejected inside `with device(gpu)` after splicing.
    let negative = r#"use std.gpu

fn make_list_code(x: Code[f32]) -> Code[f32] {
  code {
    xs: List[f32] = [run(x)]
    xs[0]
  }
}

fn bad_helper(x: f32) -> f32 <Alloc> {
  make_list_code(x)
}

fn bad_gpu(x: f32) -> f32 <Gpu, Alloc> {
  with device(gpu)
  bad_helper(x)
}

fn main() <Gpu, Alloc> {
  _ = bad_gpu(1.0)
}
"#;
    let res = smith::check(negative.as_bytes());
    assert!(
        res.is_err(),
        "expected GPU checker to reject Code function expanding to List/Alloc inside `with device(gpu)`"
    );
}

fn optim_scales_to_large_linear_layers_via_for_comprehensions() {
    // Compile-time scalability: Linear[64, 64] (4096 weights) expands in O(1)
    // AST size via `for` comprehensions without hitting the code step limit.
    let large_check = r#"use std.nn.linear (Linear)
use std.optim (sgd as sgd_step, zeros_like)
use std.optim.adam (init as init_adam, step as adam_update)
use std.optim.sgd (init as init_sgd, step as sgd_update)

fn main() {
  l: Linear[64, 64] = Linear(
    weight: for r, c { 1.0 },
    bias: for _ { 0.5 },
  )
  g: Linear[64, 64] = Linear(
    weight: for r, c { 0.25 },
    bias: for _ { -0.5 },
  )
  _ = zeros_like(l)
  _ = sgd_step(l, g, 0.1)
  opt_s = init_sgd(l, 0.1, 0.9, 0.01)
  _ = sgd_update(opt_s, l, g)
  opt_a = init_adam(l, 0.01, 0.9, 0.999, 0.00000001, 0.01)
  _ = adam_update(opt_a, l, g)
}
"#;
    let check_res = smith::check(large_check.as_bytes());
    assert!(
        check_res.is_ok(),
        "Linear[64, 64] optimizer ops should typecheck cleanly: {check_res:?}"
    );

    // Runtime execution check on Linear[16, 16] via the scalar interpreter.
    let source = r#"use std.console (Console, print)
use std.nn.linear (Linear)
use std.optim (sgd as sgd_step, zeros_like)
use std.optim.adam (init as init_adam, step as adam_update)
use std.optim.sgd (init as init_sgd, step as sgd_update)

fn main() <Console, Alloc> {
  l: Linear[16, 16] = Linear(
    weight: for r, c { 1.0 },
    bias: for _ { 0.5 },
  )
  g: Linear[16, 16] = Linear(
    weight: for r, c { 0.25 },
    bias: for _ { -0.5 },
  )
  z = zeros_like(l)
  l1 = sgd_step(l, g, 0.1)
  opt_s = init_sgd(l, 0.1, 0.9, 0.01)
  (_, l2) = sgd_update(opt_s, l, g)
  opt_a = init_adam(l, 0.01, 0.9, 0.999, 0.00000001, 0.01)
  (opt_a1, l3) = adam_update(opt_a, l, g)
  print("{z.weight[15, 15]}")
  print("{l1.weight[15, 15]}")
  print("{l2.weight[15, 15]}")
  print("{opt_a1.step}")
  print("{l3.weight[15, 15]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 5);
    assert_close(vals[0], 0.0, 0.0, "zeros_like[15,15]");
    assert_close(vals[1], 0.975, 1e-5, "sgd_step[15,15]");
    // eff_g = 0.25 + 0.01 * 1.0 = 0.26, p1 = 1.0 - 0.1 * 0.26 = 0.974
    assert_close(vals[2], 0.974, 1e-5, "sgd_update[15,15]");
    assert_close(vals[3], 1.0, 0.0, "adam_update step");
    // Step 1 AdamW: p1 ≈ 1.0 - 0.01 * (1.0 + 0.01 * 1.0) = 0.9899
    assert_close(vals[4], 0.9899, 1e-4, "adam_update[15,15]");
}

fn optim_muon_newton_schulz_semi_orthogonal() {
    let source = r#"use std.console (Console, print)
use std.optim
use std.optim.muon

fn main() <Console, Alloc> {
  // 1. Square [4, 4]f32
  g4: [4, 4]f32 = [
    [1.0, 0.2, -0.3, 0.4],
    [-0.5, 1.2, 0.1, -0.2],
    [0.3, -0.4, 0.9, 0.5],
    [0.1, 0.6, -0.2, 1.1],
  ]
  u4 = muon.newton_schulz(g4)
  u4_explicit = muon.newton_schulz(g4, 5)
  p4: [4, 4]f32 = for i, j { sum(for k { u4[i, k] * u4[j, k] }) }
  mut max_diag4: f32 = 0.0
  mut max_off4: f32 = 0.0
  loop i in 0..4 {
    loop j in 0..4 {
      d = if i == j { p4[i, j] - 1.0 } else { p4[i, j] }
      ad = if d < 0.0 { -d } else { d }
      if i == j {
        if ad > max_diag4 { max_diag4 = ad }
      } else {
        if ad > max_off4 { max_off4 = ad }
      }
    }
  }
  print("{max_diag4}")
  print("{max_off4}")
  print("{u4[0, 0] - u4_explicit[0, 0]}")

  // 2. Wide [3, 6]f32 -> U @ U^T ≈ I_3
  g36: [3, 6]f32 = [
    [1.0, -0.5, 0.2, 0.8, -0.3, 0.4],
    [0.3, 1.1, -0.6, 0.1, 0.9, -0.2],
    [-0.4, 0.2, 1.2, -0.5, 0.3, 0.7],
  ]
  u36 = muon.newton_schulz(g36)
  p36: [3, 3]f32 = for i, j { sum(for k { u36[i, k] * u36[j, k] }) }
  mut max_diag36: f32 = 0.0
  mut max_off36: f32 = 0.0
  loop i in 0..3 {
    loop j in 0..3 {
      d = if i == j { p36[i, j] - 1.0 } else { p36[i, j] }
      ad = if d < 0.0 { -d } else { d }
      if i == j {
        if ad > max_diag36 { max_diag36 = ad }
      } else {
        if ad > max_off36 { max_off36 = ad }
      }
    }
  }
  print("{max_diag36}")
  print("{max_off36}")

  // 3. Tall [6, 3]f32 (transpose of g36) -> U^T @ U ≈ I_3 and U63 == U36^T
  g63: [6, 3]f32 = for r, c { g36[c, r] }
  u63 = muon.newton_schulz(g63)
  p63: [3, 3]f32 = for i, j { sum(for k { u63[k, i] * u63[k, j] }) }
  mut max_diag63: f32 = 0.0
  mut max_off63: f32 = 0.0
  loop i in 0..3 {
    loop j in 0..3 {
      d = if i == j { p63[i, j] - 1.0 } else { p63[i, j] }
      ad = if d < 0.0 { -d } else { d }
      if i == j {
        if ad > max_diag63 { max_diag63 = ad }
      } else {
        if ad > max_off63 { max_off63 = ad }
      }
    }
  }
  mut max_t_diff: f32 = 0.0
  loop r in 0..6 {
    loop c in 0..3 {
      d = u63[r, c] - u36[c, r]
      ad = if d < 0.0 { -d } else { d }
      if ad > max_t_diff { max_t_diff = ad }
    }
  }
  print("{max_diag63}")
  print("{max_off63}")
  print("{max_t_diff}")

  // 4. Zero matrix [3, 3]f32 stays finite and zero
  z3: [3, 3]f32 = for r, c { 0.0 }
  uz = muon.newton_schulz(z3)
  print("{sum(for r, c { uz[r, c] * uz[r, c] })}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 9);
    for (i, v) in vals.iter().enumerate() {
        assert!(v.is_finite(), "output[{i}] must be finite, got {v}");
    }
    // Quintic Muon polynomial maps singular values into ~[0.7, 1.15] in 5 steps.
    assert!(vals[0] < 0.45, "4x4 diag err too large: {}", vals[0]);
    assert!(vals[1] < 0.30, "4x4 off-diag err too large: {}", vals[1]);
    assert_close(vals[2], 0.0, 1e-6, "default vs explicit steps=5");
    assert!(vals[3] < 0.30, "3x6 diag err too large: {}", vals[3]);
    assert!(vals[4] < 0.30, "3x6 off-diag err too large: {}", vals[4]);
    assert!(vals[5] < 0.30, "6x3 diag err too large: {}", vals[5]);
    assert!(vals[6] < 0.30, "6x3 off-diag err too large: {}", vals[6]);
    assert_close(vals[7], 0.0, 1e-5, "transpose equivariance U63 == U36^T");
    assert_close(vals[8], 0.0, 1e-12, "zero matrix stays zero");
}

fn optim_muon_step_on_nested_model_struct() {
    let source = r#"use std.console (Console, print)
use std.float (sqrt)
use std.nn.linear (Linear)
use std.nn.norm (LayerNorm as Norm, init_layer as init_norm)
use std.optim
use std.optim.muon

struct NestedModel {
  l1: Linear[3, 2]
  l2: Linear[2, 4]
  n: Norm[4]
  rms_gain: [3]f32
  scale: f32
}

fn step_nested(
  opt: muon.Muon[NestedModel, f32],
  m: NestedModel,
  g: NestedModel,
) -> (muon.Muon[NestedModel, f32], NestedModel) {
  muon.step(opt, m, g)
}

fn main() <Console, Alloc> {
  m = NestedModel(
    l1: Linear(weight: [[1.0, 2.0, -1.0], [0.5, -0.5, 1.5]], bias: [0.1, -0.2]),
    l2: Linear(
      weight: [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.5], [0.2, -0.3]],
      bias: [0.0, 0.0, 0.0, 0.0],
    ),
    n: init_norm(),
    rms_gain: [1.0, 1.0, 1.0],
    scale: 2.0,
  )
  g = NestedModel(
    l1: Linear(weight: [[0.5, -0.2, 0.1], [-0.3, 0.4, -0.5]], bias: [0.5, -0.5]),
    l2: Linear(
      weight: [[0.1, -0.2], [0.3, 0.4], [-0.5, 0.1], [0.2, -0.1]],
      bias: [0.1, -0.1, 0.2, -0.2],
    ),
    n: Norm(gain: [0.25, -0.25, 0.5, -0.5], bias: [0.1, -0.1, 0.2, -0.2]),
    rms_gain: [-0.5, 0.5, -0.25],
    scale: -1.0,
  )

  // Step 1 with weight_decay=0.01, lr=0.05, momentum=0.9, adam_lr=0.1
  opt0: muon.Muon[NestedModel, f32] = muon.init(m, 0.05, 0.9, 0.01, adam_lr: 0.1)
  (opt1, m1) = step_nested(opt0, m, g)

  // Reference 2D updates using newton_schulz directly
  // l1.weight is [2, 3] (wide): rms_scale = sqrt(max(1.0, 2/3)) = 1.0
  // Step 1 Nesterov: m1 = g, u = g + 0.9 * g = 1.9 * g (same direction as g)
  lr: f32 = 0.05
  wd: f32 = 0.01
  u1: [2, 3]f32 = for r, c { 1.9 * g.l1.weight[r, c] }
  orth1 = muon.newton_schulz(u1, 5)
  exp_w1_00 = m.l1.weight[0, 0] - lr * orth1[0, 0] - lr * wd * m.l1.weight[0, 0]

  // l2.weight is [4, 2] (tall): rms_scale = sqrt(max(1.0, 4/2)) = sqrt(2.0)
  u2: [4, 2]f32 = for r, c { 1.9 * g.l2.weight[r, c] }
  orth2 = muon.newton_schulz(u2, 5)
  two: f32 = 2.0
  rms2 = sqrt(two)
  exp_w2_00 = m.l2.weight[0, 0] - lr * rms2 * orth2[0, 0] - lr * wd * m.l2.weight[0, 0]

  print("{opt1.step}")
  print("{m1.l1.weight[0, 0] - exp_w1_00}")
  print("{m1.l2.weight[0, 0] - exp_w2_00}")
  print("{opt1.m.l1.weight[0, 0]}")
  print("{opt1.v.l1.weight[0, 0]}")

  // 1D / scalar AdamW fallback checks (step 1 with adam_lr=0.1, wd=0.01):
  // scale: p=2.0, g=-1.0 => m_hat=-1, v_hat=1 => p1 ≈ 2.0 - 0.1*(-1.0 + 0.01*2.0) = 2.098
  // l1.bias[0]: p=0.1, g=0.5 => p1 ≈ 0.1 - 0.1*(1.0 + 0.01*0.1) = -0.0001
  // n.gain[0]: p=1.0, g=0.25 => p1 ≈ 1.0 - 0.1*(1.0 + 0.01*1.0) = 0.899
  // rms_gain[0]: p=1.0, g=-0.5 => p1 ≈ 1.0 - 0.1*(-1.0 + 0.01*1.0) = 1.099
  print("{m1.scale}")
  print("{m1.l1.bias[0]}")
  print("{m1.n.gain[0]}")
  print("{m1.rms_gain[0]}")

  // Also test nesterov=false on step 2
  opt_no_nest = muon.init(m, 0.05, 0.9, 0.0, nesterov: false)
  (opt_nn1, _) = step_nested(opt_no_nest, m, g)
  (opt_nn2, _) = step_nested(opt_nn1, m, g)
  print("{opt_nn2.step}")
  print("{opt_nn2.m.l1.weight[0, 0]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 11);
    assert_close(vals[0], 1.0, 0.0, "muon step count");
    assert_close(vals[1], 0.0, 1e-5, "wide 2D weight matches newton_schulz ref");
    assert_close(
        vals[2],
        0.0,
        1e-5,
        "tall 2D weight matches newton_schulz + sqrt(M/N) ref",
    );
    assert_close(vals[3], 0.5, 1e-6, "2D momentum buffer m1 == g");
    assert_close(vals[4], 0.0, 0.0, "2D v buffer remains 0.0");
    assert_close(vals[5], 2.098, 1e-4, "scalar AdamW fallback");
    assert_close(vals[6], -0.0001, 1e-4, "1D Linear.bias AdamW fallback");
    assert_close(vals[7], 0.899, 1e-4, "1D Norm.gain AdamW fallback");
    assert_close(vals[8], 1.099, 1e-4, "1D rms_gain AdamW fallback");
    assert_close(vals[9], 2.0, 0.0, "nesterov=false step 2 count");
    // Step 2 momentum: 0.9 * 0.5 + 0.5 = 0.95
    assert_close(vals[10], 0.95, 1e-5, "step 2 momentum accumulation");
}

fn optim_muon_mlp_converges_xor() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.nn (mse, tanh)
use std.nn.linear (Linear, init as init_linear)
use std.optim
use std.optim.muon
use std.random (seeded, split)

struct XorMlp {
  l1: Linear[2, 4]
  l2: Linear[4, 1]
}

fn forward(m: XorMlp, x: [2]f32) -> [1]f32 {
  h0 = m.l1(x)
  h = for i { tanh(h0[i]) }
  m.l2(h)
}

fn xor_loss(m: XorMlp) -> f32 {
  l0 = mse(forward(m, [0.0, 0.0]), [0.0])
  l1 = mse(forward(m, [0.0, 1.0]), [1.0])
  l2 = mse(forward(m, [1.0, 0.0]), [1.0])
  l3 = mse(forward(m, [1.0, 1.0]), [0.0])
  (l0 + l1 + l2 + l3) / 4.0
}

fn xor_muon_step(opt: muon.Muon[XorMlp, f32], m: XorMlp) -> (muon.Muon[XorMlp, f32], XorMlp) {
  (_, g) = value_and_grad(m) { net -> xor_loss(net) }
  muon.step(opt, m, g)
}

fn main() <Console, Alloc> {
  (k1, k2) = split(seeded(7))
  mut net = XorMlp(l1: init_linear(take k1), l2: init_linear(take k2))
  mut opt = muon.init(net, 0.08, 0.85, 0.0, adam_lr: 0.08)

  l0 = xor_loss(net)
  mut l10: f32 = 0.0
  mut l20: f32 = 0.0
  loop step in 0..35 {
    (next_opt, next_net) = xor_muon_step(opt, net)
    opt = next_opt
    net = next_net
    if step == 9 { l10 = xor_loss(net) }
    if step == 19 { l20 = xor_loss(net) }
  }
  l35 = xor_loss(net)

  print("{l0}")
  print("{l10}")
  print("{l20}")
  print("{l35}")
  print("{forward(net, [0.0, 0.0])[0]}")
  print("{forward(net, [0.0, 1.0])[0]}")
  print("{forward(net, [1.0, 0.0])[0]}")
  print("{forward(net, [1.0, 1.0])[0]}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 8);
    let (l0, l10, l20, l35) = (vals[0], vals[1], vals[2], vals[3]);
    assert!(
        l0 > l10 && l10 > l20 && l20 > l35,
        "Muon loss should decrease monotonically across checkpoints: l0={l0}, l10={l10}, l20={l20}, l35={l35}"
    );
    assert!(
        l35 < 0.02 && l35 < l0 * 0.1,
        "Muon should converge on XOR: init={l0}, final={l35}"
    );
    assert_close(vals[4], 0.0, 0.2, "Muon XOR(0,0)");
    assert_close(vals[5], 1.0, 0.2, "Muon XOR(0,1)");
    assert_close(vals[6], 1.0, 0.2, "Muon XOR(1,0)");
    assert_close(vals[7], 0.0, 0.2, "Muon XOR(1,1)");
}

fn optim_muon_typechecks_and_runs_in_gpu_device_scope() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.gpu
use std.nn (gelu, mse)
use std.nn.linear (Linear, init as init_linear)
use std.nn.norm (LayerNorm as Norm, init_layer as init_norm, layer_norm)
use std.optim
use std.optim.muon
use std.random (seeded, split)

struct Net {
  l1: Linear[2, 2]
  n1: Norm[2]
  l2: Linear[2, 1]
}

fn forward(net: Net, x: [2]f32) -> [1]f32 {
  h0 = net.l1(x)
  h1 = layer_norm(net.n1, h0)
  h2 = for i { gelu(h1[i]) }
  net.l2(h2)
}

fn sample_loss(net: Net) -> f32 {
  mse(forward(net, [1.0, -1.0]), [0.5])
}

fn train_muon_in_device(seed: u64) -> f32 <Gpu> {
  with device(gpu)
  (k1, k2) = split(seeded(seed))
  net = Net(
    l1: init_linear(take k1),
    n1: init_norm(),
    l2: init_linear(take k2),
  )
  opt = muon.init(net, 0.05, 0.9, 0.01, adam_lr: 0.01)
  (_, g) = value_and_grad(net) { m -> sample_loss(m) }
  (_, next_net) = muon.step(opt, net, g)
  u = muon.newton_schulz(next_net.l1.weight)
  sample_loss(next_net) + u[0, 0] * 0.0
}

fn train_muon_with_buffer(seed: u64) -> f32 <Gpu> {
  (k1, k2) = split(seeded(seed))
  init_net = Net(
    l1: init_linear(take k1),
    n1: init_norm(),
    l2: init_linear(take k2),
  )
  mut buf: gpu.Buffer[Net] = gpu.upload(init_net)
  loss = gpu.run(mut buf) { m ->
    opt = muon.init(m, 0.05, 0.9, 0.0, adam_lr: 0.01)
    (l, g) = value_and_grad(m) { net -> sample_loss(net) }
    (_, next_m) = muon.step(opt, m, g)
    (next_m, l)
  }
  final_net = gpu.download(take buf)
  sample_loss(final_net) + loss * 0.0
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  a = train_muon_in_device(11)
  b = train_muon_with_buffer(11)
  print("{a}")
  print("{b}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 2);
    assert!(vals[0].is_finite() && vals[0] >= 0.0);
    assert!(vals[1].is_finite() && vals[1] >= 0.0);
}

fn optim_muon_edge_cases_ns_steps_3d_and_non_float_fields() {
    let source = r#"use std.console (Console, print)
use std.optim
use std.optim.muon

struct MixedModel {
  weight: [2, 3]f32
  conv_w: [2, 2, 2]f32
  id: u64
  count: i32
  flag: bool
  tag: str
}

fn main() <Console, Alloc> {
  // 1. newton_schulz with steps == 0 returns Frobenius-normalized matrix
  g23: [2, 3]f32 = [[3.0, 4.0, 0.0], [0.0, 0.0, 0.0]]
  u0_wide = muon.newton_schulz(g23, 0)
  // ||g23||_F = 5.0 => u0_wide[0, 0] ≈ 3/5 = 0.6, u0_wide[0, 1] ≈ 4/5 = 0.8
  print("{u0_wide[0, 0]}")
  print("{u0_wide[0, 1]}")

  g32: [3, 2]f32 = [[3.0, 0.0], [4.0, 0.0], [0.0, 0.0]]
  u0_tall = muon.newton_schulz(g32, 0)
  print("{u0_tall[0, 0]}")
  print("{u0_tall[1, 0]}")

  // 2. MixedModel with 2D matrix, 3D tensor, and non-float primitive fields
  m = MixedModel(
    weight: [[1.0, -0.5, 0.25], [0.5, 1.5, -1.0]],
    conv_w: [
      [[1.0, 2.0], [3.0, 4.0]],
      [[-1.0, -2.0], [-3.0, -4.0]],
    ],
    id: 42,
    count: -7,
    flag: true,
    tag: "keep",
  )
  g = MixedModel(
    weight: [[1.0, 0.01, 0.0], [0.0, 0.02, 0.01]],
    conv_w: [
      [[0.5, -0.5], [0.25, -0.25]],
      [[-0.5, 0.5], [-0.25, 0.25]],
    ],
    id: 999,
    count: 123,
    flag: false,
    tag: "drop",
  )

  // Test ns_steps = 7 (> 5) vs ns_steps = 5 vs ns_steps = 0
  opt7 = muon.init(m, 0.1, 0.9, 0.0, ns_steps: 7, adam_lr: 0.1)
  (opt7_1, m7) = muon.step(opt7, m, g)

  opt5 = muon.init(m, 0.1, 0.9, 0.0, ns_steps: 5, adam_lr: 0.1)
  (_, m5) = muon.step(opt5, m, g)

  opt0 = muon.init(m, 0.1, 0.9, 0.0, ns_steps: 0, adam_lr: 0.1)
  (_, m0) = muon.step(opt0, m, g)

  // Reference: step 1 Nesterov u = 1.9 * g.weight
  u: [2, 3]f32 = for r, c { 1.9 * g.weight[r, c] }
  orth7 = muon.newton_schulz(u, 7)
  orth0 = muon.newton_schulz(u, 0)
  exp7_11 = m.weight[1, 1] - 0.1 * orth7[1, 1]
  exp0_11 = m.weight[1, 1] - 0.1 * orth0[1, 1]

  print("{m7.weight[1, 1] - exp7_11}")
  print("{m7.weight[1, 1] - m5.weight[1, 1]}")
  print("{m0.weight[1, 1] - exp0_11}")

  // 3D conv_w uses AdamW fallback: step 1, p=1.0, g=0.5, adam_lr=0.1, wd=0 => p1 ≈ 0.9
  print("{m7.conv_w[0, 0, 0]}")
  print("{m7.conv_w[0, 0, 1]}")

  // Non-float fields preserved untouched across muon_step
  flag_ok = if m7.flag { 1 } else { 0 }
  tag_ok = if m7.tag == "keep" { 1 } else { 0 }
  print("{m7.id}")
  print("{m7.count}")
  print("{flag_ok}")
  print("{tag_ok}")
  print("{opt7_1.step}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 14);
    assert_close(vals[0], 0.6, 1e-5, "newton_schulz(g23, 0)[0,0]");
    assert_close(vals[1], 0.8, 1e-5, "newton_schulz(g23, 0)[0,1]");
    assert_close(vals[2], 0.6, 1e-5, "newton_schulz(g32, 0)[0,0]");
    assert_close(vals[3], 0.8, 1e-5, "newton_schulz(g32, 0)[1,0]");
    assert_close(
        vals[4],
        0.0,
        1e-5,
        "muon_step(ns_steps=7) matches newton_schulz(7)",
    );
    assert!(
        vals[5].abs() > 1e-5,
        "muon_step(ns_steps=7) must differ from ns_steps=5 (got diff {})",
        vals[5]
    );
    assert_close(
        vals[6],
        0.0,
        1e-5,
        "muon_step(ns_steps=0) matches newton_schulz(0)",
    );
    assert_close(vals[7], 0.9, 1e-4, "3D conv_w[0,0,0] AdamW fallback");
    assert_close(vals[8], 2.1, 1e-4, "3D conv_w[0,0,1] AdamW fallback");
    assert_close(vals[9], 42.0, 0.0, "u64 field preserved untouched");
    assert_close(vals[10], -7.0, 0.0, "i32 field preserved untouched");
    assert_close(vals[11], 1.0, 0.0, "bool field preserved untouched");
    assert_close(vals[12], 1.0, 0.0, "str field preserved untouched");
    assert_close(vals[13], 1.0, 0.0, "opt step count");
}

fn nn_functional_norms_and_call_trait_with_autodiff() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.nn (l1_norm, l2_norm, rms_norm)
use std.nn.delta
use std.nn.linear
use std.nn.linear (Linear)
use std.nn.norm
use std.nn.pc
use std.nn.swiglu
use std.nn.titans
use std.random (seeded, split)

fn main() <Console, Alloc> {
  // 1. Functional l2_norm, l1_norm, and stateless rms_norm on 1D and 2D arrays
  v: [2]f32 = [3.0, -4.0]
  print("{l2_norm(v)}")
  print("{l1_norm(v)}")

  m2: [2, 2]f32 = [[3.0, 0.0], [0.0, -4.0]]
  print("{l2_norm(m2)}")
  print("{l1_norm(m2)}")

  rn1 = rms_norm(v)
  // mean(v^2) = (9 + 16)/2 = 12.5, rms = sqrt(12.5 + 1e-5) ≈ 3.535535
  print("{rn1[0]}")
  print("{rn1[1]}")

  rn2 = rms_norm(m2, eps: 0.0)
  print("{rn2[0, 0]}")
  print("{rn2[1, 1]}")

  // Autodiff through l2_norm and l1_norm
  (_, g_l2) = value_and_grad(v) { x -> l2_norm(x) }
  (_, g_l1) = value_and_grad(v) { x -> l1_norm(x) }
  print("{g_l2[0]}")
  print("{g_l2[1]}")
  print("{g_l1[0]}")
  print("{g_l1[1]}")

  // 2. Call trait on Linear, LayerNorm, RMSNorm, SwiGLU, PcNet, Titans, Delta
  (k1, kr1) = split(seeded(11))
  (k2, kr2) = split(take kr1)
  (k3, k4) = split(take kr2)

  w: linear.Linear[2, 2] = linear.init(take k1)
  ln_l: norm.LayerNorm[2] = norm.init_layer()
  rms_l: norm.RMSNorm[2] = norm.init_rms()
  ffn: swiglu.SwiGLU[2, 3] = swiglu.init(take k2)
  net: pc.PcNet[2, 3, 2] = pc.init(take k3)
  tmem: titans.Titans[2, 2] = titans.init(take k4)
  dmem: delta.Delta[2, 2] = delta.init()

  // Verify Call matches explicit functions and differentiates via value_and_grad
  (_, gw) = value_and_grad(w) { l -> l2_norm(l(v)) }
  print("{gw.weight[0, 0] == gw.weight[0, 0]}")
  print("{ln_l(v)[0] == norm.layer_norm(ln_l, v)[0]}")
  print("{rms_l(v)[0] == norm.rms_norm(rms_l, v)[0]}")
  print("{ffn(v)[0] == swiglu.apply(ffn, v)[0]}")
  print("{net(v)[0] == pc.forward(net, v)[0]}")
  print("{tmem(v)[0] == titans.query(tmem, v)[0]}")
  print("{dmem(v)[0] == delta.query(dmem, v)[0]}")

  // 3. titans.update and delta.update without dummy query match step
  t_upd = titans.update(tmem, v, [1.0, -1.0], lr: 0.08, momentum: 0.5, decay: 0.02)
  (t_stp, t_out) = titans.step(tmem, v, [1.0, -1.0], v, lr: 0.08, momentum: 0.5, decay: 0.02)
  print("{t_upd(v)[0] == t_out[0] and t_upd.w1[0, 0] == t_stp.w1[0, 0]}")

  d_upd = delta.update(dmem, v, [1.0, -1.0], beta: 0.25, decay: 0.05)
  (d_stp, d_out) = delta.step(dmem, v, [1.0, -1.0], v, beta: 0.25, decay: 0.05)
  print("{d_upd(v)[0] == d_out[0] and d_upd.state[0, 0] == d_stp.state[0, 0]}")
}
"#;
    let out = eval_output(source);
    let lines: Vec<&str> = out.lines().map(|l| l.trim()).collect();
    assert_eq!(lines.len(), 21, "output:\n{out}");
    let f = |i: usize| lines[i].parse::<f64>().expect("float");
    assert_close(f(0), 5.0, 1e-5, "l2_norm 1D");
    assert_close(f(1), 7.0, 1e-5, "l1_norm 1D");
    assert_close(f(2), 5.0, 1e-5, "l2_norm 2D");
    assert_close(f(3), 7.0, 1e-5, "l1_norm 2D");
    assert_close(f(4), 3.0 / 12.50001_f64.sqrt(), 1e-4, "stateless rms_norm 1D [0]");
    assert_close(f(5), -4.0 / 12.50001_f64.sqrt(), 1e-4, "stateless rms_norm 1D [1]");
    assert_close(f(6), 2.0_f64.sqrt(), 1e-4, "stateless rms_norm 2D [0,0]");
    assert_close(f(7), -2.0_f64.sqrt(), 1e-4, "stateless rms_norm 2D [1,1]");
    assert_close(f(8), 0.6, 1e-5, "d/dv[0] l2_norm");
    assert_close(f(9), -0.8, 1e-5, "d/dv[1] l2_norm");
    assert_close(f(10), 1.0, 1e-5, "d/dv[0] l1_norm");
    assert_close(f(11), -1.0, 1e-5, "d/dv[1] l1_norm");
    for (idx, line) in lines[12..].iter().enumerate() {
        assert_eq!(*line, "true", "boolean check #{idx} failed in:\n{out}");
    }
}

fn optim_keyword_defaults_and_runtime_f32_hyperparameters() {
    let source = r#"use std.console (Console, print)
use std.nn.linear
use std.optim
use std.optim.adam
use std.optim.muon
use std.optim.sgd

fn make_lr(scale: f32) -> f32 {
  0.05 * scale
}

fn main() <Console, Alloc> {
  m: linear.Linear[2, 2] = linear.Linear(
    weight: [[1.0, 2.0], [3.0, 4.0]],
    bias: [0.5, -0.5],
  )
  g: linear.Linear[2, 2] = linear.Linear(
    weight: [[1.0, 0.0], [0.0, 1.0]],
    bias: [1.0, -1.0],
  )
  rt_lr = make_lr(2.0)

  // 1. Stateless optim.sgd with default lr (0.01) and runtime lr (0.1)
  m_def = optim.sgd(m, g)
  m_rt = optim.sgd(m, g, lr: rt_lr)
  print("{m_def.weight[0, 0]}")
  print("{m_rt.weight[0, 0]}")

  // 2. Stateful sgd.init with keyword defaults and runtime lr
  s_opt = sgd.init(m, lr: rt_lr, momentum: 0.5)
  (s_opt2, m_s) = sgd.step(s_opt, m, g)
  print("{m_s.weight[0, 0]}")
  print("{s_opt2.lr}")

  // 3. Stateful adam.init with defaults and runtime lr
  a_opt = adam.init(m, lr: rt_lr)
  (a_opt2, m_a) = adam.step(a_opt, m, g)
  print("{a_opt2.step}")
  print("{m_a.weight[0, 0] < m.weight[0, 0]}")

  // 4. Stateful muon.init with defaults and runtime lr
  mu_opt = muon.init(m, lr: rt_lr, adam_lr: rt_lr)
  (mu_opt2, m_mu) = muon.step(mu_opt, m, g)
  print("{mu_opt2.step}")
  print("{m_mu.weight[0, 0] != m.weight[0, 0]}")
}
"#;
    let out = eval_output(source);
    let lines: Vec<&str> = out.lines().map(|l| l.trim()).collect();
    assert_eq!(lines.len(), 8, "output:\n{out}");
    let f = |i: usize| lines[i].parse::<f64>().expect("float");
    assert_close(f(0), 0.99, 1e-5, "optim.sgd default lr=0.01");
    assert_close(f(1), 0.90, 1e-5, "optim.sgd runtime lr=0.1");
    assert_close(f(2), 0.90, 1e-5, "sgd.step runtime lr=0.1");
    assert_close(f(3), 0.10, 1e-5, "sgd.init stored runtime lr");
    assert_close(f(4), 1.0, 0.0, "adam.step count");
    assert_eq!(lines[5], "true", "adam.step moved weight");
    assert_close(f(6), 1.0, 0.0, "muon.step count");
    assert_eq!(lines[7], "true", "muon.step moved weight");
}

fn nn_f64_mse_linear_norms_ema_patchify_and_autodiff() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.nn (ema_update, l1_norm, l2_norm, mse, patchify, rms_norm, unpatchify)
use std.nn.linear
use std.nn.linear (LinearF64)
use std.random (seeded, split)

fn main() <Console, Alloc> {
  // 1. mse in f64 beyond f32 precision (~7 digits):
  // diffs = [1e-9, -3e-9] => mse = (1e-18 + 9e-18) / 2 = 5e-18 (f32 would give 0.0)
  p64: [2]f64 = [1.000000001, 1.999999997]
  t64: [2]f64 = [1.0, 2.0]
  l64 = mse(p64, t64)
  print("{l64 * 1000000000000000000.0}")

  // 2D mse in f64 and 1D mse in f32
  p2d: [2, 2]f64 = [[1.0, 2.0], [3.0, 4.0]]
  t2d: [2, 2]f64 = [[1.0, 1.0], [3.0, 2.0]]
  print("{mse(p2d, t2d)}")
  p32: [2]f32 = [1.0, 3.0]
  t32: [2]f32 = [2.0, 1.0]
  print("{mse(p32, t32)}")

  // 2. Autodiff through mse in f64 + comparisons on Code[F] result
  (loss_ad, g_p) = value_and_grad(p64) { x -> mse(x, t64) }
  print("{loss_ad > 0.0 and g_p[0] == g_p[0]}")
  print("{g_p[0] * 1000000000.0}")
  print("{g_p[1] * 1000000000.0}")

  // 3. LinearF64 init, init_xavier, Call, and autodiff with mse
  (k1, k2) = split(seeded(7))
  w_k: linear.LinearF64[2, 2] = linear.init(take k1)
  w_x: linear.LinearF64[2, 2] = linear.init_xavier(take k2)
  print("{w_k.bias[0] == 0.0 and w_x.bias[1] == 0.0 and w_k.weight[0, 0] != w_x.weight[0, 0]}")

  l_fixed: LinearF64[2, 2] = LinearF64(
    weight: [[2.0, -1.0], [0.5, 3.0]],
    bias: [0.25, -0.5],
  )
  x_in: [2]f64 = [1.0, 2.0]
  y_out = l_fixed(x_in)
  print("{y_out[0]}")
  print("{y_out[1]}")
  (_, g_lin) = value_and_grad(l_fixed) { layer -> mse(layer(x_in), [1.0, 2.0]) }
  print("{g_lin.bias[0]}")
  print("{g_lin.weight[0, 1]}")

  // 4. Functional norms, rms_norm, ema_update, patchify/unpatchify in f64
  v64: [2]f64 = [3.0, -4.0]
  print("{l2_norm(v64)}")
  print("{l1_norm(v64)}")
  rn = rms_norm(v64, eps: 0.0)
  print("{rn[0]}")
  t_ema: [2]f64 = [10.0, 20.0]
  o_ema: [2]f64 = [0.0, 10.0]
  e_out = ema_update(t_ema, o_ema, 0.9)
  print("{e_out[0]}")
  img: [2, 2, 1]f64 = [[[1.0], [2.0]], [[3.0], [4.0]]]
  patches: [1, 4]f64 = patchify(img, 2)
  recon: [2, 2, 1]f64 = unpatchify(patches, 2)
  print("{recon[1, 1, 0]}")
}
"#;
    let out = eval_output(source);
    let lines: Vec<&str> = out.lines().map(|l| l.trim()).collect();
    assert_eq!(lines.len(), 16, "output:\n{out}");
    let f = |i: usize| lines[i].parse::<f64>().expect("float");
    assert_close(f(0), 5.0, 1e-4, "f64 mse * 1e18 (precision beyond f32)");
    assert_close(f(1), 1.25, 1e-12, "f64 2D mse");
    assert_close(f(2), 2.5, 1e-6, "f32 1D mse");
    assert_eq!(lines[3], "true", "f64 mse autodiff comparison");
    // d/dx0 ((x0 - 1)^2 + (x1 - 2)^2)/2 = (x0 - 1) = 1e-9; d/dx1 = -3e-9
    assert_close(f(4), 1.0, 1e-4, "f64 mse grad[0] * 1e9");
    assert_close(f(5), -3.0, 1e-4, "f64 mse grad[1] * 1e9");
    assert_eq!(lines[6], "true", "LinearF64 init & init_xavier");
    // [2*1 - 1*2 + 0.25, 0.5*1 + 3*2 - 0.5] = [0.25, 6.0]
    assert_close(f(7), 0.25, 1e-12, "LinearF64 Call y[0]");
    assert_close(f(8), 6.0, 1e-12, "LinearF64 Call y[1]");
    // mse([0.25, 6.0], [1.0, 2.0]) => d/db0 = (0.25 - 1.0) = -0.75, d/dw[0,1] = -0.75 * 2.0 = -1.5
    assert_close(f(9), -0.75, 1e-12, "LinearF64 grad bias[0]");
    assert_close(f(10), -1.5, 1e-12, "LinearF64 grad weight[0,1]");
    assert_close(f(11), 5.0, 1e-12, "l2_norm f64");
    assert_close(f(12), 7.0, 1e-12, "l1_norm f64");
    assert_close(f(13), 3.0 / 12.5_f64.sqrt(), 1e-12, "rms_norm f64");
    assert_close(f(14), 9.0, 1e-12, "ema_update f64");
    assert_close(f(15), 4.0, 1e-12, "patchify/unpatchify f64 roundtrip");
}

fn optim_f64_sgd_adam_muon_and_autodiff() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.nn (mse)
use std.nn.linear (LinearF64)
use std.optim
use std.optim.adam
use std.optim.muon
use std.optim.sgd

struct ModelF64 {
  layer: LinearF64[2, 2]
  scale: f64
}

fn model_loss(m: ModelF64) -> f64 {
  x: [2]f64 = [1.0, -1.0]
  y = m.layer(x)
  scaled: [2]f64 = for i { y[i] * m.scale }
  mse(scaled, [1.0, -1.0])
}

fn make_lr64(x: f64) -> f64 {
  x * 0.5
}

fn main() <Console, Alloc> {
  m0 = ModelF64(
    layer: LinearF64(weight: [[1.0, 0.0], [0.0, 1.0]], bias: [0.0, 0.0]),
    scale: 1.0,
  )
  g0 = ModelF64(
    layer: LinearF64(weight: [[1.0, 0.0], [0.0, -1.0]], bias: [1.0, -1.0]),
    scale: 1.0,
  )

  // 1. zeros_like and stateless optim.sgd in f64 (including f64 precision lr)
  z = optim.zeros_like(m0)
  print("{z.layer.weight[0, 0] == 0.0 and z.scale == 0.0}")
  m_def = optim.sgd(m0, g0)
  print("{m_def.layer.weight[0, 0]}")
  tiny_lr: f64 = make_lr64(0.0000000002)
  m_tiny = optim.sgd(m0, g0, lr: tiny_lr)
  print("{(1.0 - m_tiny.scale) * 10000000000.0}")

  // 2. Stateful sgd.init / sgd.step in f64
  s_opt0: sgd.Sgd[ModelF64, f64] = sgd.init(m0, lr: 0.1, momentum: 0.9, weight_decay: 0.1)
  (s_opt1, m_s1) = sgd.step(s_opt0, m0, g0)
  // eff_g = 1.0 + 0.1 * 1.0 = 1.1 => p1 = 1.0 - 0.1 * 1.1 = 0.89
  print("{m_s1.layer.weight[0, 0]}")
  print("{s_opt1.velocity.scale}")

  // 3. Stateful adam.init / adam.step with autodiff in f64
  mut m_a = ModelF64(
    layer: LinearF64(weight: [[0.2, 0.3], [-0.4, 0.1]], bias: [0.1, -0.2]),
    scale: 0.5,
  )
  l_start = model_loss(m_a)
  mut a_opt: adam.Adam[ModelF64, f64] = adam.init(m_a, lr: 0.1)
  loop _ in 0..5 {
    (_, ga) = value_and_grad(m_a) { net -> model_loss(net) }
    (next_opt, next_m) = adam.step(a_opt, m_a, ga)
    a_opt = next_opt
    m_a = next_m
  }
  l_end = model_loss(m_a)
  print("{a_opt.step}")
  print("{l_end < l_start}")

  // 4. Stateful muon.init / muon.step in f64
  mu_opt0: muon.Muon[ModelF64, f64] = muon.init(m0, lr: 0.05, adam_lr: 0.05, ns_steps: 3)
  (mu_opt1, m_mu1) = muon.step(mu_opt0, m0, g0)
  print("{mu_opt1.step}")
  print("{m_mu1.layer.weight[0, 0] != m0.layer.weight[0, 0] and m_mu1.scale < m0.scale}")
}
"#;
    let out = eval_output(source);
    let lines: Vec<&str> = out.lines().map(|l| l.trim()).collect();
    assert_eq!(lines.len(), 9, "output:\n{out}");
    let f = |i: usize| lines[i].parse::<f64>().expect("float");
    assert_eq!(lines[0], "true", "zeros_like f64");
    assert_close(f(1), 0.99, 1e-12, "optim.sgd f64 default lr=0.01");
    assert_close(f(2), 1.0, 1e-4, "optim.sgd f64 precision 1e-10 step");
    assert_close(f(3), 0.89, 1e-12, "sgd.step f64 weight");
    assert_close(f(4), 1.1, 1e-12, "sgd.step f64 velocity");
    assert_close(f(5), 5.0, 0.0, "adam.step f64 count");
    assert_eq!(lines[6], "true", "adam.step f64 reduced loss");
    assert_close(f(7), 1.0, 0.0, "muon.step f64 count");
    assert_eq!(lines[8], "true", "muon.step f64 updated 2D and scalar params");
}

