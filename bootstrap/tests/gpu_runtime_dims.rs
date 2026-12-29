//! Runtime-valued dependent array dimensions inside `with device(gpu)`:
//! - Parameterized MSL and SPIR-V kernel emission taking runtime `(h, w)` extents
//!   and runtime `total_elements` for `[h, w, 3]f32` elementwise `for`, `map`,
//!   arithmetic ops, and `sum`/`mean` reductions.
//! - Compile-time constant GPU kernels retain static-extent optimizations
//!   (including 16x16 tiled GEMM).
//! - Native `with device(gpu)` matches `with gpu.cpu()` across standalone
//!   `smith build` executables, `smith run`, and `smith test` for non-power-of-two
//!   sizes (`37x53`, `48x64`) and seeded random `(h, w)` dimensions.

use std::process::Command;

use smith::target::Target;
use smith::target::msl::validate_msl;
use smith::target::spirv::validate_spirv;
use smith::{compile, emit_gpu_kernels, emit_gpu_msl_kernels, lower, scalar};

use crate::Test;
use crate::clock::output_within;
use crate::executable;
use crate::generate::{self, Gen};
use crate::scratch;

pub const ONCE: &[Test] = &[
    (
        "gpu_runtime_dims_msl_and_spirv_parameterized_and_static_gemm",
        msl_and_spirv_parameterized_and_static_gemm,
    ),
    (
        "gpu_runtime_dims_evaluator_parity",
        evaluator_parity_seeded_shapes,
    ),
    (
        "gpu_runtime_dims_edge_cases_spirv_msl_and_evaluator",
        edge_cases_spirv_msl_and_evaluator,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "gpu_runtime_dims_native_build_parity",
        native_build_parity,
    ),
    (
        "gpu_runtime_dims_smith_run_parity",
        smith_run_parity,
    ),
    (
        "gpu_runtime_dims_smith_test_parity",
        smith_test_parity,
    ),
    (
        "gpu_runtime_dims_edge_cases_native_parity",
        edge_cases_native_parity,
    ),
];

const KERNEL_INSPECTION_SOURCE: &str = r#"use std.console (Console, print)
use std.gpu

fn elementwise_gpu(h: Pos, w: Pos, a: [h, w, 3]f32, gain: f32) -> [h, w, 3]f32 <Gpu> {
  with device(gpu)
  for i, j, c { a[i, j, c] * gain + float(i + j + c) * 0.25 }
}

fn sum_for_gpu(h: Pos, w: Pos, a: [h, w, 3]f32) -> f32 <Gpu> {
  with device(gpu)
  sum(for i, j, c { a[i, j, c] * 0.5 })
}

fn mean_direct_gpu(h: Pos, w: Pos, a: [h, w, 3]f32) -> f32 <Gpu> {
  with device(gpu)
  mean(a)
}

fn add_and_map_gpu(h: Pos, w: Pos, a: [h, w, 3]f32, b: [h, w, 3]f32) -> f32 <Gpu> {
  with device(gpu)
  c = a + b
  d = map({ x -> x * 0.5 }, c)
  sum(d)
}

fn static_gemm_16(a: [16, 16]f32, b: [16, 16]f32) -> [16, 16]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  h: Pos = 3
  w: Pos = 5
  a: [h, w, 3]f32 = for i, j, c { float(i + j + c) * 0.1 }
  b: [h, w, 3]f32 = for i, j, c { float(c + 1) * 0.5 }
  ew = elementwise_gpu(h, w, a, 2.0)
  s1 = sum_for_gpu(h, w, ew)
  m1 = mean_direct_gpu(h, w, ew)
  s2 = add_and_map_gpu(h, w, a, b)
  m: [16, 16]f32 = for i, j { if i == j { 1.0 } else { 0.0 } }
  g = static_gemm_16(m, m)
  print("{s1} {m1} {s2} {g[0, 0]}")
}
"#;

const WORKLOAD_BODY: &str = r#"use std.console (Console, print)
use std.gpu

fn run_shape(h: Pos, w: Pos) -> (f32, f32, f32, f32) <Gpu> {
  a: [h, w, 3]f32 = for i, j, c { float(((i % 17) * 3 + (j % 17) * 5 + c) % 17) * 0.125 }
  with device(gpu)
  scaled: [h, w, 3]f32 = for i, j, c { a[i, j, c] * 2.0 + float(c) * 0.5 }
  s_fused = sum(for i, j, c { scaled[i, j, c] * 0.5 })
  m_direct = mean(scaled)
  (s_fused, m_direct, scaled[0, 0, 0], scaled[h - 1, w - 1, 2])
}
"#;

fn parse_f32_lines(text: &str) -> Vec<Vec<f32>> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            l.split_whitespace()
                .map(|w| w.parse::<f32>().unwrap_or_else(|e| panic!("bad float `{w}`: {e}")))
                .collect()
        })
        .collect()
}

fn assert_lines_close(got: &[Vec<f32>], want: &[Vec<f32>], tol: f32, label: &str) {
    assert_eq!(got.len(), want.len(), "{label}: line count mismatch: {got:?} vs {want:?}");
    for (li, (g, w)) in got.iter().zip(want.iter()).enumerate() {
        assert_eq!(g.len(), w.len(), "{label} line {li}: value count mismatch");
        for (vi, (&gv, &wv)) in g.iter().zip(w.iter()).enumerate() {
            let scale = wv.abs().max(1.0);
            assert!(
                (gv - wv).abs() <= tol * scale,
                "{label} line {li} col {vi}: got {gv}, want {wv} (diff {}, tol {})",
                (gv - wv).abs(),
                tol * scale
            );
        }
    }
}

/// Verifies both SPIR-V and MSL emit valid parameterized kernels for runtime
/// `(h, w)` arrays while retaining static 16x16 tiled GEMM for constant shapes.
fn msl_and_spirv_parameterized_and_static_gemm() {
    let spirv_kernels = emit_gpu_kernels(KERNEL_INSPECTION_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V emission failed: {e:?}"));
    let msl_kernels = emit_gpu_msl_kernels(KERNEL_INSPECTION_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("MSL emission failed: {e:?}"));

    assert_eq!(
        spirv_kernels.len(),
        msl_kernels.len(),
        "SPIR-V and MSL must emit the same number of kernels"
    );

    let mut dyn_elem_count = 0usize;
    let mut dyn_red_count = 0usize;
    let mut static_gemm_count = 0usize;

    for (spv, msl) in spirv_kernels.iter().zip(msl_kernels.iter()) {
        validate_spirv(&spv.words)
            .unwrap_or_else(|e| panic!("SPIR-V invalid for {}: {e}", spv.spec.name));
        let summary = validate_msl(msl.source())
            .unwrap_or_else(|e| panic!("MSL invalid for {}: {e}\n{}", msl.spec.name, msl.source()));
        assert!(
            !msl.source().contains("ulong*") && !msl.source().contains("long*"),
            "Metal forbids 64-bit integer buffer pointee types in {}:\n{}",
            msl.spec.name,
            msl.source()
        );

        if spv.spec.dynamic_total_binding.is_some() {
            assert_eq!(spv.spec.total_elements, 0);
            assert!(
                msl.source().contains("const uint total_elements = in_buf_"),
                "dynamic MSL kernel {} must read runtime total_elements:\n{}",
                msl.spec.name,
                msl.source()
            );
            if spv.spec.reduction == smith::target::spirv::ReductionKind::None {
                dyn_elem_count += 1;
                assert!(
                    msl.source().contains("if (gid >= total_elements)"),
                    "dynamic elementwise MSL kernel must guard gid >= total_elements:\n{}",
                    msl.source()
                );
            } else {
                dyn_red_count += 1;
                assert!(
                    msl.source().contains("idx < total_elements"),
                    "dynamic reduction MSL kernel must loop idx < total_elements:\n{}",
                    msl.source()
                );
            }
        } else if spv.spec.gemm.is_some() {
            static_gemm_count += 1;
            assert!(
                summary.is_tiled_gemm,
                "static 16x16 matmul must keep tiled GEMM in MSL:\n{}",
                msl.source()
            );
        }
    }

    assert!(
        dyn_elem_count >= 3,
        "expected >= 3 dynamic elementwise kernels (for, +, map), got {dyn_elem_count}"
    );
    assert!(
        dyn_red_count >= 3,
        "expected >= 3 dynamic reduction kernels (sum(for), mean, sum), got {dyn_red_count}"
    );
    assert_eq!(
        static_gemm_count, 1,
        "static 16x16 matmul must retain tiled GEMM optimization"
    );
}

/// Evaluator parity over seeded runtime `(h, w)` shapes under `with gpu.cpu()`
/// compared against a plain CPU implementation with no `device(gpu)`.
fn evaluator_parity_seeded_shapes() {
    generate::check(
        0x1833_0001,
        2,
        |g: &mut Gen| {
            let h = 1 + g.below(7);
            let w = 1 + g.below(8);
            (h, w)
        },
        |&(h, w)| {
            let cpu_only = format!(
                "use std.console (Console, print)\n\
                 fn run_cpu(h: Pos, w: Pos) -> (f32, f32, f32, f32) {{\n\
                 \x20 a: [h, w, 3]f32 = for i, j, c {{ float(((i % 17) * 3 + (j % 17) * 5 + c) % 17) * 0.125 }}\n\
                 \x20 scaled: [h, w, 3]f32 = for i, j, c {{ a[i, j, c] * 2.0 + float(c) * 0.5 }}\n\
                 \x20 s_fused = sum(for i, j, c {{ scaled[i, j, c] * 0.5 }})\n\
                 \x20 m_direct = mean(scaled)\n\
                 \x20 (s_fused, m_direct, scaled[0, 0, 0], scaled[h - 1, w - 1, 2])\n\
                 }}\n\
                 fn main() <Console, Alloc> {{\n\
                 \x20 (a1, b1, c1, d1) = run_cpu({h}, {w})\n\
                 \x20 print(\"{{a1}} {{b1}} {{c1}} {{d1}}\")\n\
                 }}\n"
            );
            let gpu_handled = format!(
                "{WORKLOAD_BODY}\n\
                 fn main() <Console, Alloc> {{\n\
                 \x20 with gpu.cpu()\n\
                 \x20 (a1, b1, c1, d1) = run_shape({h}, {w})\n\
                 \x20 print(\"{{a1}} {{b1}} {{c1}} {{d1}}\")\n\
                 }}\n"
            );

            let p_cpu = lower(cpu_only.as_bytes()).unwrap_or_else(|e| panic!("cpu lower: {e:?}"));
            let p_gpu =
                lower(gpu_handled.as_bytes()).unwrap_or_else(|e| panic!("gpu lower: {e:?}"));
            assert!(p_gpu.uses_gpu(), "expected uses_gpu() to be true");
            let r_cpu = scalar::run(&p_cpu);
            let r_gpu = scalar::run(&p_gpu);
            assert_eq!(r_cpu.status, 0);
            assert_eq!(r_gpu.status, 0);
            let got = parse_f32_lines(&String::from_utf8(r_gpu.stdout).unwrap());
            let want = parse_f32_lines(&String::from_utf8(r_cpu.stdout).unwrap());
            assert_lines_close(&got, &want, 1e-4, "evaluator parity");
        },
    );
}

/// Standalone `smith build` executable parity between `with device(gpu)` and
/// `with gpu.cpu()` across non-power-of-two sizes (`37x53`, `48x64`) and a
/// seeded random `(h, w)`.
fn native_build_parity() {
    let Some(host) = Target::host() else {
        eprintln!("skipping gpu_runtime_dims_native_build_parity: unknown host");
        return;
    };
    let seeded = std::cell::Cell::new((13usize, 19usize));
    generate::check(
        0x1833_0002,
        1,
        |g: &mut Gen| (5 + g.below(29), 7 + g.below(31)),
        |&(h, w)| {
            seeded.set((h, w));
        },
    );
    let (rh, rw) = seeded.get();

    let src = format!(
        "{WORKLOAD_BODY}\n\
         fn run_shape_cpu(h: Pos, w: Pos) -> (f32, f32, f32, f32) {{\n\
         \x20 with gpu.cpu()\n\
         \x20 run_shape(h, w)\n\
         }}\n\
         fn main() <Gpu, Console, Alloc> {{\n\
         \x20 (c1a, c1b, c1c, c1d) = run_shape_cpu(37, 53)\n\
         \x20 (c2a, c2b, c2c, c2d) = run_shape_cpu(48, 64)\n\
         \x20 (c3a, c3b, c3c, c3d) = run_shape_cpu({rh}, {rw})\n\
         \x20 print(\"{{c1a}} {{c1b}} {{c1c}} {{c1d}}\")\n\
         \x20 print(\"{{c2a}} {{c2b}} {{c2c}} {{c2d}}\")\n\
         \x20 print(\"{{c3a}} {{c3b}} {{c3c}} {{c3d}}\")\n\
         \x20 if gpu.available() {{\n\
         \x20   (g1a, g1b, g1c, g1d) = run_shape(37, 53)\n\
         \x20   (g2a, g2b, g2c, g2d) = run_shape(48, 64)\n\
         \x20   (g3a, g3b, g3c, g3d) = run_shape({rh}, {rw})\n\
         \x20   print(\"{{g1a}} {{g1b}} {{g1c}} {{g1d}}\")\n\
         \x20   print(\"{{g2a}} {{g2b}} {{g2c}} {{g2d}}\")\n\
         \x20   print(\"{{g3a}} {{g3b}} {{g3c}} {{g3d}}\")\n\
         \x20 }}\n\
         }}\n"
    );

    let exe = scratch::path(&host.executable_name("gpu_dyn_build"));
    executable::write(&exe, &compile(src.as_bytes(), host).expect("compile standalone"));
    let mut cmd = Command::new(&exe);
    let out = output_within(&mut cmd, true).expect("run standalone exe");
    assert!(
        out.status.success(),
        "standalone exe failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows = parse_f32_lines(&String::from_utf8(out.stdout).unwrap());
    assert!(rows.len() == 3 || rows.len() == 6, "unexpected row count: {}", rows.len());
    if rows.len() == 6 {
        assert_lines_close(&rows[3..6], &rows[0..3], 1e-3, "standalone build gpu vs cpu");
    } else {
        eprintln!("skipping live GPU execution in native_build_parity: no GPU device");
    }
}

/// `smith run` parity between `with device(gpu)` and `with gpu.cpu()` on
/// non-power-of-two runtime dimensions (`37x53`).
fn smith_run_parity() {
    if Target::host().is_none() {
        eprintln!("skipping gpu_runtime_dims_smith_run_parity: unknown host");
        return;
    }
    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let work_dir = scratch::path("gpu_dyn_run_cli");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let run_file = work_dir.join("gpu_dyn_run.smith");
    let run_src = format!(
        "{WORKLOAD_BODY}\n\
         fn run_shape_cpu(h: Pos, w: Pos) -> (f32, f32, f32, f32) {{\n\
         \x20 with gpu.cpu()\n\
         \x20 run_shape(h, w)\n\
         }}\n\
         fn main() <Gpu, Console, Alloc> {{\n\
         \x20 (ca, cb, cc, cd) = run_shape_cpu(37, 53)\n\
         \x20 print(\"{{ca}} {{cb}} {{cc}} {{cd}}\")\n\
         \x20 if gpu.available() {{\n\
         \x20   (ga, gb, gc, gd) = run_shape(37, 53)\n\
         \x20   print(\"{{ga}} {{gb}} {{gc}} {{gd}}\")\n\
         \x20 }}\n\
         }}\n"
    );
    std::fs::write(&run_file, run_src).expect("write run file");
    let mut run_cmd = Command::new(smith_bin);
    run_cmd.current_dir(&work_dir).arg("run").arg("gpu_dyn_run.smith");
    let run_out = output_within(&mut run_cmd, true).expect("smith run");
    assert!(
        run_out.status.success(),
        "smith run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_rows = parse_f32_lines(&String::from_utf8(run_out.stdout).unwrap());
    assert!(run_rows.len() == 1 || run_rows.len() == 2);
    if run_rows.len() == 2 {
        assert_lines_close(&run_rows[1..2], &run_rows[0..1], 1e-3, "smith run gpu vs cpu");
    }
}

/// `smith test` parity between `with device(gpu)` and `with gpu.cpu()` on
/// non-power-of-two runtime dimensions (`48x64`).
fn smith_test_parity() {
    if Target::host().is_none() {
        eprintln!("skipping gpu_runtime_dims_smith_test_parity: unknown host");
        return;
    }
    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let work_dir = scratch::path("gpu_dyn_test_cli");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let test_file = work_dir.join("gpu_dyn_test.smith");
    let test_src = format!(
        "use std.test (Failed, expect)\n\
         {WORKLOAD_BODY}\n\
         fn close_enough(a: f32, b: f32) -> bool {{\n\
         \x20 diff = if a >= b {{ a - b }} else {{ b - a }}\n\
         \x20 scale = if b >= 0.0 {{ b }} else {{ -b }}\n\
         \x20 diff <= scale * 0.001 + 0.01\n\
         }}\n\
         fn run_shape_cpu(h: Pos, w: Pos) -> (f32, f32, f32, f32) {{\n\
         \x20 with gpu.cpu()\n\
         \x20 run_shape(h, w)\n\
         }}\n\
         fn test_runtime_dims_gpu_matches_cpu() -> Result[(), Failed] <Gpu, Alloc> {{\n\
         \x20 (ca, cb, cc, cd) = run_shape_cpu(48, 64)\n\
         \x20 if gpu.available() {{\n\
         \x20   (ga, gb, gc, gd) = run_shape(48, 64)\n\
         \x20   try expect {{ close_enough(ga, ca) }}\n\
         \x20   try expect {{ close_enough(gb, cb) }}\n\
         \x20   try expect {{ close_enough(gc, cc) }}\n\
         \x20   try expect {{ close_enough(gd, cd) }}\n\
         \x20 }} else {{\n\
         \x20   try expect {{ ca > 0.0 }}\n\
         \x20 }}\n\
         }}\n"
    );
    std::fs::write(&test_file, test_src).expect("write test file");
    let mut test_cmd = Command::new(smith_bin);
    test_cmd.current_dir(&work_dir).arg("test").arg("gpu_dyn_test.smith");
    let test_out = output_within(&mut test_cmd, true).expect("smith test");
    assert!(
        test_out.status.success(),
        "smith test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&test_out.stdout),
        String::from_utf8_lossy(&test_out.stderr)
    );
}

const EDGE_CASES_BODY: &str = r#"use std.console (Console, print)
use std.gpu

fn zero_len_ops(n: Nat, gain: f32, bias: f32) -> f32 <Gpu, Alloc> {
  with device(gpu)
  a: [n]f32 = for i { float(i) * 0.5 + 1.0 }
  b: [n]f32 = for i { float(i) * 0.25 }
  c = a + b
  d = map({ x -> x * gain + bias }, c)
  sum(d)
}

fn narrow_u8_ops(h: Pos, w: Pos, img: [h, w, 3]u8) -> [h, w, 3]u8 <Gpu, Alloc> {
  with device(gpu)
  bumped: [h, w, 3]u8 = for y, x, c {
    v = img[y, x, c]
    if v < 200 { v + 5 } else { v }
  }
  map({ px -> if px < 220 { px + 3 } else { px } }, bumped)
}

fn narrow_bool_ops(h: Pos, w: Pos, mask: [h, w]bool) -> [h, w]bool <Gpu, Alloc> {
  with device(gpu)
  for y, x { not mask[y, x] }
}

fn narrow_i16_ops(h: Pos, w: Pos, grid: [h, w]i16) -> [h, w]i16 <Gpu, Alloc> {
  with device(gpu)
  for y, x {
    v = grid[y, x]
    if v > -1000 and v < 1000 { v - 7 } else { v }
  }
}

fn run_edge_cases() -> (f32, f32, u8, u8, bool, bool, i16, i16) <Gpu, Alloc> {
  z0 = zero_len_ops(0, 2.0, 1.5)
  z7 = zero_len_ops(7, 2.0, 1.5)
  h: Pos = 4
  w: Pos = 7
  img: [h, w, 3]u8 = for y, x, c {
    if (y + x + c) % 3 == 0 { 10 } else if (y + x + c) % 3 == 1 { 50 } else { 210 }
  }
  img_out = narrow_u8_ops(h, w, img)
  mask: [h, w]bool = for y, x { (y + x) % 2 == 0 }
  mask_out = narrow_bool_ops(h, w, mask)
  grid: [h, w]i16 = for y, x {
    if (y + x) % 2 == 0 { 12 } else { -20 }
  }
  grid_out = narrow_i16_ops(h, w, grid)
  (z0, z7, img_out[0, 0, 0], img_out[h - 1, w - 1, 2], mask_out[0, 0], mask_out[h - 1, w - 1], grid_out[0, 0], grid_out[h - 1, w - 1])
}
"#;

/// Validates SPIR-V & MSL emission and evaluator execution for:
/// - runtime zero-length dimensions (`n = 0`) across `for`, `a + b`, `map`, `sum`
/// - `map` with a capturing lambda (`{ x -> x * gain + bias }`)
/// - narrow-element runtime-dimensioned arrays (`[h, w, 3]u8`, `[h, w]bool`, `[h, w]i16`)
fn edge_cases_spirv_msl_and_evaluator() {
    let src = format!(
        "{EDGE_CASES_BODY}\n\
         fn main() <Console, Alloc> {{\n\
         \x20 with gpu.cpu()\n\
         \x20 (z0, z7, u0, u1, b0, b1, s0, s1) = run_edge_cases()\n\
         \x20 print(\"{{z0}} {{z7}} {{u0}} {{u1}} {{b0}} {{b1}} {{s0}} {{s1}}\")\n\
         }}\n"
    );

    let spirv_kernels =
        emit_gpu_kernels(src.as_bytes()).expect("emit SPIR-V kernels for edge cases");
    assert!(
        spirv_kernels.len() >= 8,
        "expected >= 8 GPU kernels across edge cases, got {}",
        spirv_kernels.len()
    );
    for spv in &spirv_kernels {
        validate_spirv(&spv.words)
            .unwrap_or_else(|e| panic!("invalid SPIR-V for `{}`: {e}", spv.spec.name));
    }

    let msl_kernels =
        emit_gpu_msl_kernels(src.as_bytes()).expect("emit MSL kernels for edge cases");
    assert_eq!(msl_kernels.len(), spirv_kernels.len());
    for msl in &msl_kernels {
        validate_msl(msl.source())
            .unwrap_or_else(|e| panic!("invalid MSL for `{}`: {e}\n{}", msl.spec.name, msl.source()));
    }

    let program = lower(src.as_bytes()).expect("lower edge cases");
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "evaluator exited with status {}", out.status);
    let stdout = String::from_utf8(out.stdout).expect("utf-8 stdout");
    let line = stdout.trim();
    // z0 = 0.0
    // z7 = sum_{i=0..6} ((0.75*i + 1.0) * 2.0 + 1.5) = sum_{i=0..6} (1.5*i + 3.5) = 1.5*21 + 24.5 = 56.0
    // img[0,0,0] = 10 -> +5 -> +3 = 18
    // img[3,6,2]: (3+6+2)%3 == 2 -> 210 -> 210 -> +3 = 213
    // mask[0,0] = true -> false; mask[3,6] = false -> true
    // grid[0,0] = 12 -> 5; grid[3,6] = -20 -> -27
    assert_eq!(line, "0.0 56.0 18 213 false true 5 -27");
}

/// Live GPU (`with device(gpu)`) vs `with gpu.cpu()` parity for runtime
/// zero-length dimensions (`n = 0`), capturing `map` lambdas, and narrow
/// element runtime-dimensioned arrays (`u8`, `bool`, `i16`).
fn edge_cases_native_parity() {
    let Some(target) = Target::host() else {
        eprintln!("skipping gpu_runtime_dims_edge_cases_native_parity: unknown host");
        return;
    };
    let src = format!(
        "{EDGE_CASES_BODY}\n\
         fn run_cpu() -> (f32, f32, u8, u8, bool, bool, i16, i16) <Alloc> {{\n\
         \x20 with gpu.cpu()\n\
         \x20 run_edge_cases()\n\
         }}\n\
         fn main() <Console, Gpu, Alloc> {{\n\
         \x20 (cz0, cz7, cu0, cu1, cb0, cb1, cs0, cs1) = run_cpu()\n\
         \x20 print(\"{{cz0}} {{cz7}} {{cu0}} {{cu1}} {{cb0}} {{cb1}} {{cs0}} {{cs1}}\")\n\
         \x20 if gpu.available() {{\n\
         \x20   (gz0, gz7, gu0, gu1, gb0, gb1, gs0, gs1) = run_edge_cases()\n\
         \x20   print(\"{{gz0}} {{gz7}} {{gu0}} {{gu1}} {{gb0}} {{gb1}} {{gs0}} {{gs1}}\")\n\
         \x20 }}\n\
         }}\n"
    );

    let bin = compile(src.as_bytes(), target).expect("compile edge cases native executable");
    let exe_path = scratch::path("gpu_runtime_dims_edge_cases_native");
    executable::write(&exe_path, &bin);
    let mut cmd = Command::new(&exe_path);
    let out = output_within(&mut cmd, true).expect("run edge cases native executable");
    assert!(
        out.status.success(),
        "edge cases native executable failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("utf-8 stdout");
    let lines: Vec<&str> = stdout.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(
        lines.len() == 1 || lines.len() == 2,
        "expected 1 (CPU-only) or 2 (CPU + GPU) lines, got {lines:?}"
    );
    assert_eq!(lines[0].trim(), "0.0 56.0 18 213 false true 5 -27");
    if lines.len() == 2 {
        assert_eq!(
            lines[1].trim(),
            lines[0].trim(),
            "GPU output diverged from CPU output"
        );
    }
}

