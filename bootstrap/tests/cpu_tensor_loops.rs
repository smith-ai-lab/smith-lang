//! Large fixed-size tensor `for` comprehensions and `sum(for ...)` reductions
//! stay as tight loops on CPU targets (with SIMD SAXPY for 2D float GEMM)
//! instead of unrolling per-element loads, stores, and additions.

use std::path::PathBuf;

use smith::target::Target;
use smith::{compile, lower, scalar};

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "large_tensor_for_and_reductions_match_reference",
        large_tensor_for_and_reductions_match_reference,
    ),
    (
        "ml_benchmark_executables_stay_compact_without_unrolling",
        ml_benchmark_executables_stay_compact_without_unrolling,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "cpu_gemm_and_simd_saxpy_match_reference_in_every_executable",
        cpu_gemm_and_simd_saxpy_match_reference_in_every_executable,
    ),
    (
        "pc_settle_cpu_executable_matches_evaluator",
        pc_settle_cpu_executable_matches_evaluator,
    ),
];

fn eval_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout).expect("utf8 stdout")
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("bootstrap parent is repo root")
        .to_path_buf()
}

/// Verifies large boxed 1D arrays, copy-on-write element assignment, `sum`/`mean`
/// reduction loops, and standard + transposed 2D GEMM contractions against exact
/// reference values.
fn large_tensor_for_and_reductions_match_reference() {
    let source = r#"use std.console (Console, print)

fn gemm(a: [5, 7]f32, b: [7, 11]f32) -> [5, 11]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_at(a: [7, 5]f32, b: [7, 11]f32) -> [5, 11]f32 {
  for i, j { sum(for k { a[k, i] * b[k, j] }) }
}

fn main() <Console, Alloc> {
  v: [40]f32 = for i { float(i) * 0.25 }
  mut w = v
  w[17] = 100.0
  print("{v[17]} {w[17]}")
  print("{sum(v)} {mean(v)}")
  print("{sum(for i { v[i] * 2.0 })}")

  a: [5, 7]f32 = for i, k { float(i * 3 + k + 1) * 0.5 }
  at: [7, 5]f32 = for k, i { float(i * 3 + k + 1) * 0.5 }
  b: [7, 11]f32 = for k, j { float(k * 2 + j + 1) * 0.25 }
  c1 = gemm(a, b)
  c2 = gemm_at(at, b)
  print("{c1[0, 0]} {c1[4, 10]} {c2[0, 0]} {c2[4, 10]}")
}
"#;
    let out = eval_stdout(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "unexpected output:\n{out}");

    // Copy-on-write: mutating w[17] must not modify v[17].
    assert_eq!(lines[0], "4.25 100.0");

    // sum(0..40) * 0.25 = 780 * 0.25 = 195.0, mean = 195.0 / 40 = 4.875.
    assert_eq!(lines[1], "195.0 4.875");
    assert_eq!(lines[2], "390.0");

    // Reference GEMM at (0, 0) and (4, 10).
    let ref_cell = |i: usize, j: usize| -> f32 {
        let mut acc = 0.0f32;
        for k in 0..7 {
            let av = ((i * 3 + k + 1) as f32) * 0.5;
            let bv = ((k * 2 + j + 1) as f32) * 0.25;
            acc += av * bv;
        }
        acc
    };
    let expected_00 = ref_cell(0, 0);
    let expected_410 = ref_cell(4, 10);
    let parts: Vec<f32> = lines[3]
        .split_whitespace()
        .map(|s| s.parse::<f32>().expect("f32"))
        .collect();
    assert_eq!(parts.len(), 4);
    assert!((parts[0] - expected_00).abs() < 1e-4, "{parts:?} vs {expected_00}");
    assert!((parts[1] - expected_410).abs() < 1e-4, "{parts:?} vs {expected_410}");
    assert!((parts[2] - expected_00).abs() < 1e-4, "{parts:?} vs {expected_00}");
    assert!((parts[3] - expected_410).abs() < 1e-4, "{parts:?} vs {expected_410}");
}

/// Ensures the ML benchmark programs stay compact on CPU (no multi-MB unrolling).
fn ml_benchmark_executables_stay_compact_without_unrolling() {
    let ml_dir = repo_root().join("measure/ml/smith");

    let gemm_f32 = std::fs::read(ml_dir.join("gemm_f32_cpu.smith")).expect("gemm_f32_cpu.smith");
    let gemm_f32_bin = compile(&gemm_f32, Target::LinuxX64).expect("compile gemm_f32_cpu");
    assert!(
        gemm_f32_bin.len() < 250 * 1024,
        "gemm_f32_cpu executable too large: {} bytes (limit 250 KB)",
        gemm_f32_bin.len()
    );

    let gemm_f16 = std::fs::read(ml_dir.join("gemm_f16_gpu.smith")).expect("gemm_f16_gpu.smith");
    let gemm_f16_bin = compile(&gemm_f16, Target::LinuxX64).expect("compile gemm_f16_gpu");
    assert!(
        gemm_f16_bin.len() < 350 * 1024,
        "gemm_f16_gpu executable too large: {} bytes (limit 350 KB)",
        gemm_f16_bin.len()
    );

    let pc_settle = std::fs::read(ml_dir.join("pc_settle_cpu.smith")).expect("pc_settle_cpu.smith");
    let pc_settle_bin = compile(&pc_settle, Target::LinuxX64).expect("compile pc_settle_cpu");
    assert!(
        pc_settle_bin.len() < 250 * 1024,
        "pc_settle_cpu executable too large: {} bytes (limit 250 KB)",
        pc_settle_bin.len()
    );
}

/// Exercises the 2x4-wide SIMD SAXPY vectorizer (aligned 16x16 and non-aligned
/// 7x13 with scalar tail, plus transposed A) on every runnable native target.
fn cpu_gemm_and_simd_saxpy_match_reference_in_every_executable() {
    let source = r#"use std.console (Console, print)

fn gemm16(a: [16, 16]f32, b: [16, 16]f32) -> [16, 16]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_odd(a: [7, 9]f32, b: [9, 13]f32) -> [7, 13]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn main() <Console, Alloc> {
  a16: [16, 16]f32 = for i, k { float((i * 5 + k * 3) % 16) * 0.125 }
  b16: [16, 16]f32 = for k, j { float((k * 7 + j * 2) % 16) * 0.125 }
  c16 = gemm16(a16, b16)

  ao: [7, 9]f32 = for i, k { float(i + k + 1) * 0.25 }
  bo: [9, 13]f32 = for k, j { float(k * 2 + j + 1) * 0.25 }
  co = gemm_odd(ao, bo)

  s16 = sum(for i, j { c16[i, j] })
  so = sum(for i, j { co[i, j] })
  print("{s16} {so}")
}
"#;
    let expected = eval_stdout(source);
    let outcome = scalar::Outcome {
        stdout: expected.into_bytes(),
        status: 0,
    };
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}

/// Verifies a Predictive Coding settle_until + updates + sgd_step program with
/// boxed matrices matches the evaluator on every runnable native target.
fn pc_settle_cpu_executable_matches_evaluator() {
    let source = r#"use std.console (Console, print)
use std.nn.pc (PcNet, init_pc_net, init_state, settle_until, updates)
use std.optim (sgd_step)
use std.random (seeded)

fn main() <Console, Alloc> {
  model: PcNet[18, 18, 9] = init_pc_net(seeded(7))
  input: [18]f32 = for i { (float((i * 7 + 3) % 19) - 9.0) * 0.05 }
  target: [9]f32 = for i { (float((i * 5 + 1) % 13) - 6.0) * 0.05 }
  state = init_state(model, input)
  settled = settle_until(model, state, input, target, state_lr: 0.1, tol: 0.0001, max_steps: 2)
  g = updates(model, settled.state, input, target)
  next_model = sgd_step(model, g, 0.01)
  print("{settled.steps} {settled.energy} {next_model.w1[0, 0]}")
}
"#;
    let expected = eval_stdout(source);
    let outcome = scalar::Outcome {
        stdout: expected.into_bytes(),
        status: 0,
    };
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}
