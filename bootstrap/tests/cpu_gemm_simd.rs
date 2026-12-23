//! Tests for CPU GEMM SIMD tiled FMA microkernels (x86-64 AVX2+FMA and
//! ARM64 NEON+FMLA) and outer-tile multi-threading across `f32`, `f64`,
//! transposed (`a_trans`, `b_trans`), batched 3D, and edge-tile shapes.

use smith::scalar::{Op, System};
use smith::target::Target;
use smith::{compile, lower, scalar};

use crate::Test;
use crate::targets::{build, fingerprinting, record, run, runnable};

pub const ONCE: &[Test] = &[
    (
        "cpu_gemm_f32_and_f64_transposed_and_batched_match_evaluator",
        cpu_gemm_f32_and_f64_transposed_and_batched_match_evaluator,
    ),
    (
        "cpu_gemm_large_f64_and_batched_emit_parallel_for_and_compile_all_targets",
        cpu_gemm_large_f64_and_batched_emit_parallel_for_and_compile_all_targets,
    ),
    (
        "arm64_sme_emits_standard_armv9_fmopa_and_runtime_probe_without_external_blas",
        arm64_sme_emits_standard_armv9_fmopa_and_runtime_probe_without_external_blas,
    ),
];

pub const MACHINE: &[Test] = &[(
    "cpu_gemm_simd_microkernels_match_reference_across_shapes_and_transposes",
    cpu_gemm_simd_microkernels_match_reference_across_shapes_and_transposes,
)];

fn parse_f64s(stdout: &str) -> Vec<f64> {
    stdout
        .split_whitespace()
        .map(|tok| {
            tok.parse::<f64>()
                .unwrap_or_else(|e| panic!("bad float {tok:?}: {e}"))
        })
        .collect()
}

fn assert_close(actual: &[f64], expected: &[f64], tol: f64, context: &str) {
    assert_eq!(
        actual.len(),
        expected.len(),
        "{context}: length mismatch ({} vs {})",
        actual.len(),
        expected.len()
    );
    for (i, (&a, &e)) in actual.iter().zip(expected).enumerate() {
        let diff = (a - e).abs();
        let scale = e.abs().max(1.0);
        assert!(
            diff <= tol * scale,
            "{context}: element {i} mismatch: actual={a}, expected={e}, diff={diff}"
        );
    }
}

/// Verifies `f32` and `f64` 2D GEMM (all 4 transpose combinations, self-multiply,
/// and edge shapes `1×1×1`, `3×5×7`) and 3D batched GEMM (including broadcast 2D
/// operand) lower to `<gemm_f32_rows>` / `<gemm_f64_rows>`, pass `scalar::check`
/// before and after `scalar::unroll_program`, match the scalar evaluator, and
/// compile cleanly for every target in `Target::ALL`.
fn cpu_gemm_f32_and_f64_transposed_and_batched_match_evaluator() {
    let source = r#"use std.console (Console, print)

fn main() <Console, Alloc> {
  // 1x1x1 f32 and f64
  a1: [1, 1]f32 = for i, j { 3.5 }
  b1: [1, 1]f32 = for i, j { -2.25 }
  c1 = for i, j { sum(for k { a1[i, k] * b1[k, j] }) }

  da1: [1, 1]f64 = for i, j { 3.5 }
  db1: [1, 1]f64 = for i, j { -2.25 }
  dc1 = for i, j { sum(for k { da1[i, k] * db1[k, j] }) }

  // 3x5 @ 5x7 f32: NN, TN, NT, TT
  a35: [3, 5]f32 = for i, k { float((i * 7 + k * 3 + 1) % 11) * 0.25 - 1.0 }
  at53: [5, 3]f32 = for k, i { float((i * 7 + k * 3 + 1) % 11) * 0.25 - 1.0 }
  b57: [5, 7]f32 = for k, j { float((k * 5 + j * 2 + 1) % 13) * 0.125 - 0.5 }
  bt75: [7, 5]f32 = for j, k { float((k * 5 + j * 2 + 1) % 13) * 0.125 - 0.5 }

  c_nn = for i, j { sum(for k { a35[i, k] * b57[k, j] }) }
  c_tn = for i, j { sum(for k { at53[k, i] * b57[k, j] }) }
  c_nt = for i, j { sum(for k { a35[i, k] * bt75[j, k] }) }
  c_tt = for i, j { sum(for k { at53[k, i] * bt75[j, k] }) }

  // 3x5 @ 5x7 f64: NN, NT
  da35: [3, 5]f64 = for i, k { float((i * 7 + k * 3 + 1) % 11) * 0.25 - 1.0 }
  db57: [5, 7]f64 = for k, j { float((k * 5 + j * 2 + 1) % 13) * 0.125 - 0.5 }
  dbt75: [7, 5]f64 = for j, k { float((k * 5 + j * 2 + 1) % 13) * 0.125 - 0.5 }
  dc_nn = for i, j { sum(for k { da35[i, k] * db57[k, j] }) }
  dc_nt = for i, j { sum(for k { da35[i, k] * dbt75[j, k] }) }

  // Self-multiply A @ A and A @ A^T
  s5: [5, 5]f32 = for i, j { float((i * 3 + j + 1) % 7) * 0.25 }
  s_aa = for i, j { sum(for k { s5[i, k] * s5[k, j] }) }
  s_aat = for i, j { sum(for k { s5[i, k] * s5[j, k] }) }

  // Batched 3D f32 and f64 (including broadcast 2D B)
  ba: [2, 3, 5]f32 = for b, i, k { float((b * 11 + i * 5 + k * 2 + 1) % 13) * 0.25 - 1.0 }
  bb: [2, 5, 4]f32 = for b, k, j { float((b * 7 + k * 3 + j + 1) % 11) * 0.25 - 0.75 }
  bc = for b, i, j { sum(for k { ba[b, i, k] * bb[b, k, j] }) }
  bc_bcast = for b, i, j { sum(for k { ba[b, i, k] * b57[k, j] }) }

  dba: [2, 3, 5]f64 = for b, i, k { float((b * 11 + i * 5 + k * 2 + 1) % 13) * 0.25 - 1.0 }
  dbbt: [2, 4, 5]f64 = for b, j, k { float((b * 7 + k * 3 + j + 1) % 11) * 0.25 - 0.75 }
  dbc = for b, i, j { sum(for k { dba[b, i, k] * dbbt[b, j, k] }) }

  print("{c1[0, 0]} {dc1[0, 0]} {c_nn[0, 0]} {c_nn[2, 6]} {c_tn[0, 0]} {c_tn[2, 6]} {c_nt[0, 0]} {c_nt[2, 6]} {c_tt[0, 0]} {c_tt[2, 6]} {dc_nn[0, 0]} {dc_nn[2, 6]} {dc_nt[0, 0]} {dc_nt[2, 6]} {s_aa[1, 3]} {s_aat[1, 3]} {bc[0, 0, 0]} {bc[1, 2, 3]} {bc_bcast[1, 2, 6]} {dbc[0, 0, 0]} {dbc[1, 2, 3]}")
}
"#;
    let raw_prog = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let prog = scalar::passes(&raw_prog);
    scalar::check(&prog).expect("scalar GEMM program must be well-formed");

    let has_f32_gemm = prog.functions.iter().any(|f| f.name == "<gemm_f32_rows>");
    let has_f64_gemm = prog.functions.iter().any(|f| f.name == "<gemm_f64_rows>");
    assert!(has_f32_gemm, "expected <gemm_f32_rows> runtime kernel");
    assert!(has_f64_gemm, "expected <gemm_f64_rows> runtime kernel");

    let unrolled = scalar::unroll_program(&prog);
    scalar::check(&unrolled).expect("unrolled SIMD GEMM program must be well-formed");

    let scalar_out = scalar::run(&prog);
    let simd_out = scalar::run(&unrolled);
    assert_eq!(scalar_out.status, 0);
    assert_eq!(simd_out.status, 0);

    let scalar_vals = parse_f64s(std::str::from_utf8(&scalar_out.stdout).unwrap());
    let simd_vals = parse_f64s(std::str::from_utf8(&simd_out.stdout).unwrap());
    assert_close(&simd_vals, &scalar_vals, 1e-5, "SIMD IR vs scalar IR");

    // Verify all 4 transpose variants agree with each other.
    assert_close(&scalar_vals[2..4], &scalar_vals[4..6], 1e-5, "NN vs TN");
    assert_close(&scalar_vals[2..4], &scalar_vals[6..8], 1e-5, "NN vs NT");
    assert_close(&scalar_vals[2..4], &scalar_vals[8..10], 1e-5, "NN vs TT");
    assert_close(
        &scalar_vals[10..12],
        &scalar_vals[12..14],
        1e-12,
        "f64 NN vs NT",
    );
    assert_close(
        &scalar_vals[16..18],
        &scalar_vals[19..21],
        1e-5,
        "batched f32 vs f64",
    );

    for &target in Target::ALL {
        let bytes = compile(source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("compile failed for {target:?}: {e:?}"));
        assert!(!bytes.is_empty(), "empty output for {target:?}");
    }
}

/// Verifies that small CPU GEMMs (`64×64`) stay single-threaded with zero
/// `System::ParallelFor` dispatch, while medium/large 2D `f64`/`f32` GEMMs and
/// 3D batched GEMMs emit `System::ParallelFor` with work-proportional
/// `max_threads` caps and compile cleanly across all targets.
fn cpu_gemm_large_f64_and_batched_emit_parallel_for_and_compile_all_targets() {
    let small_source = r#"use std.console (Console, print)

fn main() <Console, Alloc> {
  a: [64, 64]f32 = for i, j { float((i * 3 + j) % 11) * 0.0625 }
  b: [64, 64]f32 = for i, j { float((i + j * 5) % 13) * 0.0625 }
  c = for i, j { sum(for k { a[i, k] * b[k, j] }) }
  print("{c[0, 0]} {c[63, 63]}")
}
"#;
    let small_prog = lower(small_source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let small_par = small_prog
        .functions
        .iter()
        .flat_map(|f| &f.blocks)
        .flat_map(|b| &b.instructions)
        .filter(|i| {
            matches!(
                i.op,
                Op::System {
                    call: System::ParallelFor { .. },
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        small_par, 0,
        "expected [64, 64]f32 GEMM to run single-threaded without System::ParallelFor, got {small_par}"
    );
    assert!(
        !small_prog.functions.iter().any(|f| f.name == "<parallel_for>"),
        "expected [64, 64]f32 GEMM not to pull in <parallel_for> runtime"
    );

    let source = r#"use std.console (Console, print)

fn main() <Console, Alloc> {
  a: [256, 256]f64 = for i, j { float((i * 3 + j) % 11) * 0.0625 }
  b: [256, 256]f64 = for i, j { float((i + j * 5) % 13) * 0.0625 }
  c = for i, j { sum(for k { a[i, k] * b[k, j] }) }

  ba: [4, 164, 164]f32 = for t, i, k { float((t + i * 3 + k) % 7) * 0.125 }
  bb: [4, 164, 164]f32 = for t, k, j { float((t + k + j * 5) % 9) * 0.125 }
  bc = for t, i, j { sum(for k { ba[t, i, k] * bb[t, k, j] }) }

  la: [1024, 1024]f32 = for i, j { float((i + j) % 7) * 0.0625 }
  lb: [1024, 1024]f32 = for i, j { float((i * 3 + j) % 5) * 0.0625 }
  lc = for i, j { sum(for k { la[i, k] * lb[k, j] }) }

  print("{c[0, 0]} {c[255, 255]} {bc[0, 0, 0]} {bc[3, 163, 163]} {lc[0, 0]} {lc[1023, 1023]}")
}
"#;
    let prog = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    scalar::check(&prog).expect("lowered ParallelFor GEMM program must be well-formed");
    let mut par_max_threads = Vec::new();
    for f in &prog.functions {
        for b in &f.blocks {
            for inst in &b.instructions {
                if let Op::System {
                    call: System::ParallelFor { .. },
                    args,
                } = &inst.op
                {
                    let mt_val = args[2];
                    let mt = b
                        .instructions
                        .iter()
                        .find_map(|def| match (&def.results[..], &def.op) {
                            ([r], Op::Constant(scalar::Constant::Int(v))) if *r == mt_val => {
                                Some(*v)
                            }
                            _ => None,
                        })
                        .expect("ParallelFor max_threads arg should be a constant");
                    par_max_threads.push(mt);
                }
            }
        }
    }
    assert_eq!(
        par_max_threads,
        vec![8, 4, 32],
        "expected work-proportional max_threads [8, 4, 32] for [256,256]f64, [4,164,164]f32, and [1024,1024]f32"
    );

    for &target in Target::ALL {
        let bytes = compile(source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("compile failed for {target:?}: {e:?}"));
        assert!(
            bytes.len() <= 100_000,
            "executable for {target:?} unexpectedly large: {} bytes (limit 100000)",
            bytes.len()
        );
    }
}

fn contains_u32_le(bytes: &[u8], word: u32) -> bool {
    let needle = word.to_le_bytes();
    bytes.windows(4).any(|w| w == needle)
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Verifies that Linux ARM64 and macOS ARM64 GEMM executables emit standard
/// ARMv9 SME instructions (`smstart`, `zero {za}`, `fmopa za0.s`, `fmopa za0.d`,
/// `smstop`) with runtime feature probes and zero external BLAS/Accelerate
/// linkage, while Windows ARM64 and freestanding ARM64 stay on the NEON fallback.
fn arm64_sme_emits_standard_armv9_fmopa_and_runtime_probe_without_external_blas() {
    let source = r#"use std.console (Console, print)

fn main() <Console, Alloc> {
  a: [5, 5]f32 = for i, k { float(i + k + 1) }
  b: [5, 5]f32 = for k, j { float(k + j + 1) }
  c = for i, j { sum(for k { a[i, k] * b[k, j] }) }

  da: [5, 5]f64 = for i, k { float(i + k + 1) }
  db: [5, 5]f64 = for k, j { float(k + j + 1) }
  dc = for i, j { sum(for k { da[i, k] * db[k, j] }) }

  print("{c[0, 0]} {dc[0, 0]}")
}
"#;
    const SMSTART: u32 = 0xd503_477f;
    const SMSTOP: u32 = 0xd503_467f;
    const ZERO_ZA: u32 = 0xc008_00ff;
    const FMOPA_ZA0_S: u32 = 0x8082_4000;
    const FMOPA_ZA0_D: u32 = 0x80c2_4000;
    const ST1W_ZA0V_S: u32 = 0xe0bf_8020;
    const ST1D_ZA0V_D: u32 = 0xe0ff_8020;
    const SUB_SP_X15: u32 = 0xcb2f_63ff;

    for &target in Target::ALL {
        let name = target.name();
        if !name.contains("arm64") && !name.contains("aarch64") {
            continue;
        }
        let bytes = compile(source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("compile failed for {target:?}: {e:?}"));

        assert!(
            !contains_bytes(&bytes, b"Accelerate"),
            "{target:?} must not link Accelerate"
        );
        assert!(
            !contains_bytes(&bytes, b"cblas"),
            "{target:?} must not link BLAS"
        );

        if name.starts_with("linux") || name.starts_with("macos") {
            assert!(
                contains_u32_le(&bytes, SMSTART),
                "{target:?} missing smstart"
            );
            assert!(contains_u32_le(&bytes, SMSTOP), "{target:?} missing smstop");
            assert!(
                contains_u32_le(&bytes, ZERO_ZA),
                "{target:?} missing zero {{za}}"
            );
            assert!(
                contains_u32_le(&bytes, FMOPA_ZA0_S),
                "{target:?} missing fmopa za0.s"
            );
            assert!(
                contains_u32_le(&bytes, FMOPA_ZA0_D),
                "{target:?} missing fmopa za0.d"
            );
            assert!(
                contains_u32_le(&bytes, ST1W_ZA0V_S),
                "{target:?} missing vectorized st1w za0v.s transpose pack"
            );
            assert!(
                contains_u32_le(&bytes, ST1D_ZA0V_D),
                "{target:?} missing vectorized st1d za0v.d transpose pack"
            );
            assert!(
                contains_u32_le(&bytes, SUB_SP_X15),
                "{target:?} missing dynamic stack-resident SME pack reservation"
            );
            if name.starts_with("macos") {
                assert!(
                    contains_bytes(&bytes, b"_sysctlbyname\0"),
                    "{target:?} missing _sysctlbyname import"
                );
                assert!(
                    contains_bytes(&bytes, b"_pthread_create\0"),
                    "{target:?} missing _pthread_create import"
                );
                assert!(
                    contains_bytes(&bytes, b"_pthread_detach\0"),
                    "{target:?} missing _pthread_detach import"
                );
                assert!(
                    contains_bytes(&bytes, b"___ulock_wait\0"),
                    "{target:?} missing ___ulock_wait import"
                );
                assert!(
                    contains_bytes(&bytes, b"___ulock_wake\0"),
                    "{target:?} missing ___ulock_wake import"
                );
            }
        } else {
            assert!(
                !contains_u32_le(&bytes, SMSTART),
                "{target:?} should fall back to NEON without emitting smstart"
            );
        }
    }
}

/// Runs native executables (and the Linux ARM64 binary under `qemu-aarch64`
/// across both NEON fallback `-cpu cortex-a53` and ARMv9 SME `fmopa` at
/// `SVL=128/256/512` bits when installed) across aligned (`64×64` NN/TN/NT/TT,
/// `256×256` NN single-`kc` fast path), unaligned/edge (`1×1`, `3×5×7`,
/// `17×19×23`, `17×135×19` multi-`kc`, `65×65×65`, `127×129×65`), transposed
/// (`NN`, `TN`, `NT`, `TT`), batched 3D, `f32`/`f64`, and callee-saved
/// `D8..D15` preservation across GEMM calls.
fn cpu_gemm_simd_microkernels_match_reference_across_shapes_and_transposes() {
    let source = r#"use std.console (Console, print)

fn gemm_f32_17(a: [17, 23]f32, b: [23, 19]f32) -> [17, 19]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_f32_17_tn(at: [23, 17]f32, b: [23, 19]f32) -> [17, 19]f32 {
  for i, j { sum(for k { at[k, i] * b[k, j] }) }
}

fn gemm_f32_17_nt(a: [17, 23]f32, bt: [19, 23]f32) -> [17, 19]f32 {
  for i, j { sum(for k { a[i, k] * bt[j, k] }) }
}

fn gemm_f32_17_tt(at: [23, 17]f32, bt: [19, 23]f32) -> [17, 19]f32 {
  for i, j { sum(for k { at[k, i] * bt[j, k] }) }
}

fn gemm_f64_17_nt(a: [17, 23]f64, bt: [19, 23]f64) -> [17, 19]f64 {
  for i, j { sum(for k { a[i, k] * bt[j, k] }) }
}

fn gemm_f32_64_nn(a: [64, 64]f32, b: [64, 64]f32) -> [64, 64]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_f32_64_tn(at: [64, 64]f32, b: [64, 64]f32) -> [64, 64]f32 {
  for i, j { sum(for k { at[k, i] * b[k, j] }) }
}

fn gemm_f32_64_nt(a: [64, 64]f32, bt: [64, 64]f32) -> [64, 64]f32 {
  for i, j { sum(for k { a[i, k] * bt[j, k] }) }
}

fn gemm_f32_64_tt(at: [64, 64]f32, bt: [64, 64]f32) -> [64, 64]f32 {
  for i, j { sum(for k { at[k, i] * bt[j, k] }) }
}

fn gemm_f32_256(a: [256, 256]f32, b: [256, 256]f32) -> [256, 256]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_f32_k135(a: [17, 135]f32, b: [135, 19]f32) -> [17, 19]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_f64_k135(a: [17, 135]f64, b: [135, 19]f64) -> [17, 19]f64 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_f32_127(a: [127, 65]f32, b: [65, 129]f32) -> [127, 129]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_f64_65(a: [65, 65]f64, b: [65, 65]f64) -> [65, 65]f64 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_batch_f32(a: [3, 17, 23]f32, bt: [3, 19, 23]f32) -> [3, 17, 19]f32 {
  for b, i, j { sum(for k { a[b, i, k] * bt[b, j, k] }) }
}

fn main() <Console, Alloc> {
  // Keep live f64 values across GEMM calls to verify D8..D15 preservation.
  keep1: f64 = 123.456
  keep2: f64 = -789.125

  a17: [17, 23]f32 = for i, k { float((i * 11 + k * 5 + 3) % 19) * 0.125 - 1.0 }
  at17: [23, 17]f32 = for k, i { float((i * 11 + k * 5 + 3) % 19) * 0.125 - 1.0 }
  b17: [23, 19]f32 = for k, j { float((k * 7 + j * 3 + 1) % 17) * 0.125 - 0.75 }
  bt17: [19, 23]f32 = for j, k { float((k * 7 + j * 3 + 1) % 17) * 0.125 - 0.75 }

  c17_nn = gemm_f32_17(a17, b17)
  c17_tn = gemm_f32_17_tn(at17, b17)
  c17_nt = gemm_f32_17_nt(a17, bt17)
  c17_tt = gemm_f32_17_tt(at17, bt17)

  da17: [17, 23]f64 = for i, k { float((i * 11 + k * 5 + 3) % 19) * 0.125 - 1.0 }
  dbt17: [19, 23]f64 = for j, k { float((k * 7 + j * 3 + 1) % 17) * 0.125 - 0.75 }
  dc17_nt = gemm_f64_17_nt(da17, dbt17)

  // 64x64 f32 across all 4 transpose combinations (L1-resident small fast path).
  a64: [64, 64]f32 = for i, k { float((i * 7 + k * 3 + 1) % 19) * 0.0625 - 0.5 }
  at64: [64, 64]f32 = for k, i { float((i * 7 + k * 3 + 1) % 19) * 0.0625 - 0.5 }
  b64: [64, 64]f32 = for k, j { float((k * 5 + j * 11 + 2) % 17) * 0.0625 - 0.5 }
  bt64: [64, 64]f32 = for j, k { float((k * 5 + j * 11 + 2) % 17) * 0.0625 - 0.5 }
  c64_nn = gemm_f32_64_nn(a64, b64)
  c64_tn = gemm_f32_64_tn(at64, b64)
  c64_nt = gemm_f32_64_nt(a64, bt64)
  c64_tt = gemm_f32_64_tt(at64, bt64)

  // 256x256 f32 (single-kc 32 KB panel fast path + multithreaded dispatch).
  a256: [256, 256]f32 = for i, k { float((i * 7 + k * 3 + 1) % 19) * 0.0625 - 0.5 }
  b256: [256, 256]f32 = for k, j { float((k * 5 + j * 11 + 2) % 17) * 0.0625 - 0.5 }
  c256 = gemm_f32_256(a256, b256)

  // Multi-kc (K = 135 > 128) exercises partial-C ZA reload and accumulation.
  ak135: [17, 135]f32 = for i, k { float((i * 7 + k * 3 + 1) % 17) * 0.0625 - 0.5 }
  bk135: [135, 19]f32 = for k, j { float((k * 5 + j * 11 + 2) % 13) * 0.0625 - 0.25 }
  ck135 = gemm_f32_k135(ak135, bk135)

  dak135: [17, 135]f64 = for i, k { float((i * 7 + k * 3 + 1) % 17) * 0.0625 - 0.5 }
  dbk135: [135, 19]f64 = for k, j { float((k * 5 + j * 11 + 2) % 13) * 0.0625 - 0.25 }
  dck135 = gemm_f64_k135(dak135, dbk135)

  a127: [127, 65]f32 = for i, k { float((i * 5 + k * 7 + 1) % 23) * 0.0625 - 0.5 }
  b127: [65, 129]f32 = for k, j { float((k * 13 + j * 3 + 2) % 19) * 0.0625 - 0.5 }
  c127_1 = gemm_f32_127(a127, b127)
  c127_2 = gemm_f32_127(a127, b127)

  da65: [65, 65]f64 = for i, k { float((i * 7 + k * 3 + 1) % 17) * 0.0625 - 0.5 }
  db65: [65, 65]f64 = for k, j { float((k * 5 + j * 11 + 2) % 13) * 0.0625 - 0.25 }
  dc65 = gemm_f64_65(da65, db65)

  ba: [3, 17, 23]f32 = for b, i, k { float((b * 13 + i * 7 + k * 3 + 1) % 19) * 0.125 - 1.0 }
  bbt: [3, 19, 23]f32 = for b, j, k { float((b * 11 + k * 5 + j * 2 + 1) % 17) * 0.125 - 0.75 }
  bc = gemm_batch_f32(ba, bbt)

  print("{c17_nn[0, 0]} {c17_nn[16, 18]} {c17_tn[0, 0]} {c17_tn[16, 18]} {c17_nt[0, 0]} {c17_nt[16, 18]} {c17_tt[0, 0]} {c17_tt[16, 18]} {dc17_nt[0, 0]} {dc17_nt[16, 18]} {ck135[0, 0]} {ck135[16, 18]} {dck135[0, 0]} {dck135[16, 18]} {c127_1[0, 0]} {c127_1[63, 64]} {c127_1[126, 128]} {c127_2[0, 0]} {c127_2[63, 64]} {c127_2[126, 128]} {dc65[0, 0]} {dc65[32, 33]} {dc65[64, 64]} {bc[0, 0, 0]} {bc[2, 16, 18]} {keep1} {keep2} {c64_nn[0, 0]} {c64_nn[63, 63]} {c64_tn[0, 0]} {c64_tn[63, 63]} {c64_nt[0, 0]} {c64_nt[63, 63]} {c64_tt[0, 0]} {c64_tt[63, 63]} {c256[0, 0]} {c256[128, 129]} {c256[255, 255]}")
}
"#;

    let a17 = |i: usize, k: usize| (((i * 11 + k * 5 + 3) % 19) as f64) * 0.125 - 1.0;
    let b17 = |k: usize, j: usize| (((k * 7 + j * 3 + 1) % 17) as f64) * 0.125 - 0.75;
    let g17 = |i: usize, j: usize| -> f64 { (0..23).map(|k| a17(i, k) * b17(k, j)).sum() };

    let a64 = |i: usize, k: usize| (((i * 7 + k * 3 + 1) % 19) as f64) * 0.0625 - 0.5;
    let b64 = |k: usize, j: usize| (((k * 5 + j * 11 + 2) % 17) as f64) * 0.0625 - 0.5;
    let g64 = |i: usize, j: usize| -> f64 { (0..64).map(|k| a64(i, k) * b64(k, j)).sum() };
    let g256 = |i: usize, j: usize| -> f64 { (0..256).map(|k| a64(i, k) * b64(k, j)).sum() };

    let ak135 = |i: usize, k: usize| (((i * 7 + k * 3 + 1) % 17) as f64) * 0.0625 - 0.5;
    let bk135 = |k: usize, j: usize| (((k * 5 + j * 11 + 2) % 13) as f64) * 0.0625 - 0.25;
    let gk135 = |i: usize, j: usize| -> f64 { (0..135).map(|k| ak135(i, k) * bk135(k, j)).sum() };

    let a127 = |i: usize, k: usize| (((i * 5 + k * 7 + 1) % 23) as f64) * 0.0625 - 0.5;
    let b127 = |k: usize, j: usize| (((k * 13 + j * 3 + 2) % 19) as f64) * 0.0625 - 0.5;
    let g127 = |i: usize, j: usize| -> f64 { (0..65).map(|k| a127(i, k) * b127(k, j)).sum() };

    let a65 = |i: usize, k: usize| (((i * 7 + k * 3 + 1) % 17) as f64) * 0.0625 - 0.5;
    let b65 = |k: usize, j: usize| (((k * 5 + j * 11 + 2) % 13) as f64) * 0.0625 - 0.25;
    let g65 = |i: usize, j: usize| -> f64 { (0..65).map(|k| a65(i, k) * b65(k, j)).sum() };

    let gbatch = |b: usize, i: usize, j: usize| -> f64 {
        (0..23)
            .map(|k| {
                let av = (((b * 13 + i * 7 + k * 3 + 1) % 19) as f64) * 0.125 - 1.0;
                let bv = (((b * 11 + k * 5 + j * 2 + 1) % 17) as f64) * 0.125 - 0.75;
                av * bv
            })
            .sum()
    };

    let expected = vec![
        g17(0, 0),
        g17(16, 18),
        g17(0, 0),
        g17(16, 18),
        g17(0, 0),
        g17(16, 18),
        g17(0, 0),
        g17(16, 18),
        g17(0, 0),
        g17(16, 18),
        gk135(0, 0),
        gk135(16, 18),
        gk135(0, 0),
        gk135(16, 18),
        g127(0, 0),
        g127(63, 64),
        g127(126, 128),
        g127(0, 0),
        g127(63, 64),
        g127(126, 128),
        g65(0, 0),
        g65(32, 33),
        g65(64, 64),
        gbatch(0, 0, 0),
        gbatch(2, 16, 18),
        123.456,
        -789.125,
        g64(0, 0),
        g64(63, 63),
        g64(0, 0),
        g64(63, 63),
        g64(0, 0),
        g64(63, 63),
        g64(0, 0),
        g64(63, 63),
        g256(0, 0),
        g256(128, 129),
        g256(255, 255),
    ];

    let check_output = |stdout: &str, label: &str| {
        let actual = parse_f64s(stdout);
        assert_close(&actual, &expected, 1e-4, label);
        // f64 outputs must be accurate to f64 precision.
        assert_close(
            &actual[8..10],
            &expected[8..10],
            1e-12,
            &format!("{label} f64 17x19"),
        );
        assert_close(
            &actual[12..14],
            &expected[12..14],
            1e-12,
            &format!("{label} f64 17x135x19"),
        );
        assert_close(
            &actual[20..23],
            &expected[20..23],
            1e-12,
            &format!("{label} f64 65x65"),
        );
        // Callee-saved D8..D15 values must be preserved exactly across GEMM calls.
        assert_eq!(actual[25], 123.456, "{label}: keep1 preserved");
        assert_eq!(actual[26], -789.125, "{label}: keep2 preserved");
        // Repeated multi-threaded runs must be bit-for-bit identical.
        assert_eq!(actual[14], actual[17], "{label}: repeat 127x129 (0,0)");
        assert_eq!(actual[15], actual[18], "{label}: repeat 127x129 (63,64)");
        assert_eq!(actual[16], actual[19], "{label}: repeat 127x129 (126,128)");
        // All 4 transpose variants of 64x64 must agree.
        assert_close(&actual[27..29], &actual[29..31], 1e-5, &format!("{label} 64x64 NN vs TN"));
        assert_close(&actual[27..29], &actual[31..33], 1e-5, &format!("{label} 64x64 NN vs NT"));
        assert_close(&actual[27..29], &actual[33..35], 1e-5, &format!("{label} 64x64 NN vs TT"));
    };

    for target in runnable() {
        let bytes = build(source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("compile failed for {target:?}: {e:?}"));
        record(target, &[&bytes]);
        if fingerprinting() {
            continue;
        }
        let out = run(&bytes);
        assert_eq!(out.status, 0, "non-zero exit for {target:?}");
        let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
        check_output(&stdout, &format!("target {target:?}"));
    }

    // Also verify Linux ARM64 binary under `qemu-aarch64` across both the NEON
    // fallback (`cortex-a53`) and ARMv9 SME `fmopa` (`SVL=128/256/512` bits).
    if !fingerprinting()
        && std::process::Command::new("qemu-aarch64")
            .arg("--version")
            .output()
            .is_ok()
        && let Some(arm64_target) = Target::ALL
            .iter()
            .copied()
            .find(|t| t.name().starts_with("linux") && t.name().ends_with("arm64"))
    {
        let bytes = build(source.as_bytes(), arm64_target)
            .unwrap_or_else(|e| panic!("compile failed for {arm64_target:?}: {e:?}"));
        let dir = crate::scratch::path("cpu_gemm_arm64");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("program");
        crate::executable::write(&path, &bytes);
        for (cpu, label) in [
            ("cortex-a53", "qemu-aarch64 NEON fallback (cortex-a53)"),
            (
                "max,sme128=on,sme256=off,sme512=off",
                "qemu-aarch64 SME fmopa (SVL=128)",
            ),
            ("max", "qemu-aarch64 SME fmopa (SVL=256)"),
            ("max,sme512=on", "qemu-aarch64 SME fmopa (SVL=512 / M4)"),
        ] {
            let mut cmd = std::process::Command::new("qemu-aarch64");
            cmd.arg("-cpu").arg(cpu).arg(&path);
            let output = crate::clock::output_within(&mut cmd, true).unwrap();
            assert_eq!(
                output.status.code(),
                Some(0),
                "{label} exited with {:?}: {}",
                output.status.code(),
                String::from_utf8_lossy(&output.stderr)
            );
            let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
            check_output(&stdout, label);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
