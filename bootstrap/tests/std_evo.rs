//! Tests for `std.nn.evo`: whole-struct crossover (`crossover_lerp`,
//! `crossover_uniform`) and Gaussian `mutate` via `Code[T]`, Git Re-Basin
//! neuron alignment (`align_neurons`, `permute_rows`, `permute_vec`,
//! `permute_cols`), and deterministic selection (`tournament_select`,
//! `best_index`, `top_k`).

use smith::lower;
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "evo_crossover_lerp_nested_struct",
        evo_crossover_lerp_nested_struct,
    ),
    (
        "evo_crossover_uniform_parent_membership_and_determinism",
        evo_crossover_uniform_parent_membership_and_determinism,
    ),
    (
        "evo_mutate_identity_perturbation_and_determinism",
        evo_mutate_identity_perturbation_and_determinism,
    ),
    (
        "evo_align_neurons_recovers_permutation_and_midpoint_interpolation",
        evo_align_neurons_recovers_permutation_and_midpoint_interpolation,
    ),
    (
        "evo_selection_and_end_to_end_evolution_loop",
        evo_selection_and_end_to_end_evolution_loop,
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

fn evo_crossover_lerp_nested_struct() {
    let source = r#"use std.console (Console, print)
use std.nn.evo
use std.nn.linear (Linear, init as init_linear)
use std.random (seeded, split)

struct Agent {
  enc: Linear[4, 6]
  head: Linear[6, 2]
}

fn init_agent(seed: u64) -> Agent {
  (k1, k2) = split(seeded(seed))
  Agent(
    enc: init_linear(take k1),
    head: init_linear(take k2),
  )
}

fn max_diff(a: Agent, b: Agent) -> f32 {
  mut top: f32 = 0.0
  loop r in 0..6 {
    loop c in 0..4 {
      d = a.enc.weight[r, c] - b.enc.weight[r, c]
      ad = if d < 0.0 { -d } else { d }
      if ad > top { top = ad }
    }
    db = a.enc.bias[r] - b.enc.bias[r]
    adb = if db < 0.0 { -db } else { db }
    if adb > top { top = adb }
  }
  loop r in 0..2 {
    loop c in 0..6 {
      d = a.head.weight[r, c] - b.head.weight[r, c]
      ad = if d < 0.0 { -d } else { d }
      if ad > top { top = ad }
    }
    db = a.head.bias[r] - b.head.bias[r]
    adb = if db < 0.0 { -db } else { db }
    if adb > top { top = adb }
  }
  top
}

fn main() <Console, Alloc> {
  a = init_agent(11)
  b = init_agent(29)

  c0 = evo.crossover_lerp(a, b, 0.0)
  c5 = evo.crossover_lerp(a, b, 0.5)
  c1 = evo.crossover_lerp(a, b, 1.0)

  d0 = max_diff(c0, a)
  d1 = max_diff(c1, b)

  exp_enc = 0.5 * a.enc.weight[2, 3] + 0.5 * b.enc.weight[2, 3]
  exp_head = 0.5 * a.head.weight[1, 4] + 0.5 * b.head.weight[1, 4]
  d5_enc = c5.enc.weight[2, 3] - exp_enc
  d5_head = c5.head.weight[1, 4] - exp_head

  print("{d0}")
  print("{d1}")
  print("{d5_enc}")
  print("{d5_head}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], 0.0, 0.0, "crossover_lerp(a, b, 0.0) == a");
    assert_close(vals[1], 0.0, 0.0, "crossover_lerp(a, b, 1.0) == b");
    assert_close(vals[2], 0.0, 1e-6, "crossover_lerp 0.5 enc.weight");
    assert_close(vals[3], 0.0, 1e-6, "crossover_lerp 0.5 head.weight");
}

fn evo_crossover_uniform_parent_membership_and_determinism() {
    let source = r#"use std.console (Console, print)
use std.nn.evo
use std.nn.linear (Linear, init as init_linear)
use std.random (seeded, split)

struct Agent {
  enc: Linear[4, 6]
  head: Linear[6, 2]
}

fn init_agent(seed: u64) -> Agent {
  (k1, k2) = split(seeded(seed))
  Agent(
    enc: init_linear(take k1),
    head: init_linear(take k2),
  )
}

fn main() <Console, Alloc> {
  a = init_agent(101)
  b = init_agent(202)
  (k_run, _) = split(seeded(77))
  child1 = evo.crossover_uniform(a, b, k_run)
  (k_run2, _) = split(seeded(77))
  child2 = evo.crossover_uniform(a, b, k_run2)

  mut invalid: f32 = 0.0
  mut from_a: f32 = 0.0
  mut from_b: f32 = 0.0
  mut mismatch: f32 = 0.0

  loop r in 0..6 {
    loop c in 0..4 {
      v = child1.enc.weight[r, c]
      if v != child2.enc.weight[r, c] { mismatch = mismatch + 1.0 }
      if v == a.enc.weight[r, c] {
        from_a = from_a + 1.0
      } else if v == b.enc.weight[r, c] {
        from_b = from_b + 1.0
      } else {
        invalid = invalid + 1.0
      }
    }
  }
  loop r in 0..2 {
    loop c in 0..6 {
      v = child1.head.weight[r, c]
      if v != child2.head.weight[r, c] { mismatch = mismatch + 1.0 }
      if v == a.head.weight[r, c] {
        from_a = from_a + 1.0
      } else if v == b.head.weight[r, c] {
        from_b = from_b + 1.0
      } else {
        invalid = invalid + 1.0
      }
    }
  }

  print("{invalid}")
  print("{mismatch}")
  print("{from_a}")
  print("{from_b}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], 0.0, 0.0, "every element comes from a or b");
    assert_close(vals[1], 0.0, 0.0, "deterministic for same key");
    assert!(vals[2] > 0.0, "expected some elements from parent a");
    assert!(vals[3] > 0.0, "expected some elements from parent b");
}

fn evo_mutate_identity_perturbation_and_determinism() {
    let source = r#"use std.console (Console, print)
use std.nn.evo
use std.nn.linear (Linear, init as init_linear)
use std.random (seeded, split)

struct Agent {
  enc: Linear[4, 6]
  head: Linear[6, 2]
}

fn init_agent(seed: u64) -> Agent {
  (k1, k2) = split(seeded(seed))
  Agent(
    enc: init_linear(take k1),
    head: init_linear(take k2),
  )
}

fn main() <Console, Alloc> {
  m = init_agent(5)
  id = evo.mutate(m, 0.0, 0.25, seeded(99))
  p1 = evo.mutate(m, 1.0, 0.1, seeded(99))
  p2 = evo.mutate(m, 1.0, 0.1, seeded(99))
  p3 = evo.mutate(m, 1.0, 0.1, seeded(100))

  mut id_diff: f32 = 0.0
  mut det_diff: f32 = 0.0
  mut changed_count: f32 = 0.0
  mut key_diff_count: f32 = 0.0
  mut sum_abs_delta: f32 = 0.0

  loop r in 0..6 {
    loop c in 0..4 {
      d0 = id.enc.weight[r, c] - m.enc.weight[r, c]
      id_diff = id_diff + (if d0 < 0.0 { -d0 } else { d0 })
      dd = p1.enc.weight[r, c] - p2.enc.weight[r, c]
      det_diff = det_diff + (if dd < 0.0 { -dd } else { dd })
      delta = p1.enc.weight[r, c] - m.enc.weight[r, c]
      ad = if delta < 0.0 { -delta } else { delta }
      sum_abs_delta = sum_abs_delta + ad
      if ad > 0.0 { changed_count = changed_count + 1.0 }
      if p1.enc.weight[r, c] != p3.enc.weight[r, c] { key_diff_count = key_diff_count + 1.0 }
    }
  }
  loop r in 0..2 {
    loop c in 0..6 {
      d0 = id.head.weight[r, c] - m.head.weight[r, c]
      id_diff = id_diff + (if d0 < 0.0 { -d0 } else { d0 })
      dd = p1.head.weight[r, c] - p2.head.weight[r, c]
      det_diff = det_diff + (if dd < 0.0 { -dd } else { dd })
      delta = p1.head.weight[r, c] - m.head.weight[r, c]
      ad = if delta < 0.0 { -delta } else { delta }
      sum_abs_delta = sum_abs_delta + ad
      if ad > 0.0 { changed_count = changed_count + 1.0 }
      if p1.head.weight[r, c] != p3.head.weight[r, c] { key_diff_count = key_diff_count + 1.0 }
    }
  }

  print("{id_diff}")
  print("{det_diff}")
  print("{changed_count}")
  print("{key_diff_count}")
  print("{sum_abs_delta}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 5);
    assert_close(vals[0], 0.0, 0.0, "rate=0.0 is exact identity");
    assert_close(vals[1], 0.0, 0.0, "mutate is deterministic for same key");
    assert_close(vals[2], 36.0, 0.0, "rate=1.0 perturbs all 36 weights");
    assert!(vals[3] > 30.0, "different keys produce different mutations");
    assert!(
        vals[4].is_finite() && vals[4] > 0.5 && vals[4] < 20.0,
        "perturbation magnitude should be finite and reasonable, got {}",
        vals[4]
    );
}

fn evo_align_neurons_recovers_permutation_and_midpoint_interpolation() {
    let source = r#"use std.console (Console, print)
use std.nn.evo
use std.nn (mse, relu)
use std.nn.linear (Linear, init as init_linear)
use std.random (seeded, split)

struct Agent {
  enc: Linear[4, 6]
  head: Linear[6, 2]
}

fn init_agent(seed: u64) -> Agent {
  (k1, k2) = split(seeded(seed))
  enc0: Linear[4, 6] = init_linear(take k1)
  head0: Linear[6, 2] = init_linear(take k2)
  Agent(
    enc: Linear(
      weight: enc0.weight,
      bias: [0.1, -0.2, 0.3, -0.4, 0.5, -0.6],
    ),
    head: head0,
  )
}

fn forward(a: Agent, x: [4]f32) -> [2]f32 {
  h0 = a.enc(x)
  h1 = for i { relu(h0[i]) }
  a.head(h1)
}

fn main() <Console, Alloc> {
  parent_a = init_agent(13)

  // Construct parent_b as a permuted copy of parent_a.
  p: [6]Nat = [3, 0, 5, 1, 4, 2]
  parent_b = Agent(
    enc: Linear(
      weight: evo.permute_rows(parent_a.enc.weight, p),
      bias: evo.permute_vec(parent_a.enc.bias, p),
    ),
    head: Linear(
      weight: evo.permute_cols(parent_a.head.weight, p),
      bias: parent_a.head.bias,
    ),
  )

  x: [4]f32 = [1.0, -0.5, 0.75, -1.25]
  ya = forward(parent_a, x)
  yb = forward(parent_b, x)
  equiv_loss = mse(ya, yb)

  // Naive midpoint interpolation suffers a permutation barrier.
  naive_mid = evo.crossover_lerp(parent_a, parent_b, 0.5)
  naive_loss = mse(ya, forward(naive_mid, x))

  // Align parent_b back to parent_a using align_neurons.
  inv_p = evo.align_neurons(parent_a.enc.weight, parent_b.enc.weight)
  aligned_b = Agent(
    enc: Linear(
      weight: evo.permute_rows(parent_b.enc.weight, inv_p),
      bias: evo.permute_vec(parent_b.enc.bias, inv_p),
    ),
    head: Linear(
      weight: evo.permute_cols(parent_b.head.weight, inv_p),
      bias: parent_b.head.bias,
    ),
  )

  aligned_mid = evo.crossover_lerp(parent_a, aligned_b, 0.5)
  aligned_loss = mse(ya, forward(aligned_mid, x))

  // Check exact weight recovery after alignment.
  mut max_err: f32 = 0.0
  loop r in 0..6 {
    loop c in 0..4 {
      d = parent_a.enc.weight[r, c] - aligned_b.enc.weight[r, c]
      ad = if d < 0.0 { -d } else { d }
      if ad > max_err { max_err = ad }
    }
  }

  print("{equiv_loss}")
  print("{naive_loss}")
  print("{aligned_loss}")
  print("{max_err}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 4);
    assert_close(vals[0], 0.0, 1e-6, "permuted copy is functionally identical");
    assert!(
        vals[1] > 1e-3,
        "naive midpoint should have high permutation barrier loss, got {}",
        vals[1]
    );
    assert_close(vals[2], 0.0, 1e-6, "aligned midpoint has zero loss barrier");
    assert_close(vals[3], 0.0, 1e-6, "exact neuron permutation recovered");
}

fn evo_selection_and_end_to_end_evolution_loop() {
    let source = r#"use std.console (Console, print)
use std.nn.evo
use std.nn (mse, relu)
use std.nn.linear (Linear, init as init_linear)
use std.random (seeded, split)

struct Agent {
  enc: Linear[2, 4]
  head: Linear[4, 1]
}

fn init_agent(seed: u64) -> Agent {
  (k1, k2) = split(seeded(seed))
  Agent(
    enc: init_linear(take k1),
    head: init_linear(take k2),
  )
}

fn forward(a: Agent, x: [2]f32) -> [1]f32 {
  h0 = a.enc(x)
  h1 = for i { relu(h0[i]) }
  a.head(h1)
}

fn fitness(a: Agent) -> f32 {
  l0 = mse(forward(a, [1.0, 0.0]), [1.0])
  l1 = mse(forward(a, [0.0, 1.0]), [-1.0])
  l2 = mse(forward(a, [1.0, 1.0]), [0.0])
  -(l0 + l1 + l2) / 3.0
}

fn main() <Console, Alloc> {
  // Check best_index, top_k, and tournament_select directly.
  scores: [5]f32 = [-4.0, -0.5, -2.0, -0.1, -3.0]
  bi = evo.best_index(scores)
  tk: [2]Nat = evo.top_k(scores)
  ts1 = evo.tournament_select(scores, 4, seeded(12))
  ts2 = evo.tournament_select(scores, 4, seeded(12))

  // End-to-end evolutionary loop over a population of 6 agents for 12 generations.
  mut pop: [6]Agent = [
    init_agent(1),
    init_agent(2),
    init_agent(3),
    init_agent(4),
    init_agent(5),
    init_agent(6),
  ]
  mut fits: [6]f32 = for i { fitness(pop[i]) }
  init_best = fits[evo.best_index(fits)]

  mut key = seeded(42)
  loop _ in 0..12 {
    elite_idx = evo.best_index(fits)
    elite = pop[elite_idx]
    mut next_pop = pop
    next_pop[0] = elite
    loop slot in 1..6 {
      (k_sel1, r1) = split(take key)
      (k_sel2, r2) = split(take r1)
      (k_cross, r3) = split(take r2)
      (k_mut, r4) = split(take r3)
      key = r4

      pa = pop[evo.tournament_select(fits, 3, take k_sel1)]
      pb = pop[evo.tournament_select(fits, 3, take k_sel2)]
      child = if slot % 2 == 0 {
        evo.crossover_lerp(pa, pb, 0.5)
      } else {
        evo.crossover_uniform(pa, pb, k_cross)
      }
      next_pop[slot] = evo.mutate(child, 0.6, 0.25, k_mut)
    }
    pop = next_pop
    fits = for i { fitness(pop[i]) }
  }
  final_best = fits[evo.best_index(fits)]

  print("{bi}")
  print("{tk[0]}")
  print("{tk[1]}")
  print("{ts1}")
  print("{ts2}")
  print("{init_best}")
  print("{final_best}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 7);
    assert_close(vals[0], 3.0, 0.0, "best_index picks index 3 (-0.1)");
    assert_close(vals[1], 3.0, 0.0, "top_k[0] is index 3");
    assert_close(vals[2], 1.0, 0.0, "top_k[1] is index 1");
    assert_close(vals[3], vals[4], 0.0, "tournament_select is deterministic");
    assert!(
        vals[6] > vals[5],
        "expected evolution to strictly improve best fitness: init={}, final={}",
        vals[5],
        vals[6]
    );
}
