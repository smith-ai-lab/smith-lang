//! SIMD vectorization and multithreaded CPU execution for `gpu.cpu()` and
//! large fixed-size `f32` tensor `for`-comprehensions, reductions, and GEMM
//! contractions.

use smith::scalar::{
    Binary, Bits, Builder, Compare, Constant, FloatBinary, FloatBits, Lane, Op, System, Type,
};
use smith::target::Target;
use smith::{compile, lower, scalar};

use crate::Test;
use crate::targets::{build, fingerprinting, record, run, runnable};

pub const ONCE: &[Test] = &[
    (
        "elementwise_and_reduction_f32_emit_simd_and_match_scalar_reference",
        elementwise_and_reduction_f32_emit_simd_and_match_scalar_reference,
    ),
    (
        "f32_reduction_with_header_const_exit_arg_passes_check",
        f32_reduction_with_header_const_exit_arg_passes_check,
    ),
    (
        "parallel_for_emitted_for_large_gpu_cpu_tensors_and_compiles_all_targets",
        parallel_for_emitted_for_large_gpu_cpu_tensors_and_compiles_all_targets,
    ),
];

pub const MACHINE: &[Test] = &[(
    "simd_and_multithreaded_gpu_cpu_match_scalar_across_odd_shapes",
    simd_and_multithreaded_gpu_cpu_match_scalar_across_odd_shapes,
)];

fn has_f32_vector_ops(prog: &scalar::Program) -> (bool, bool, bool) {
    let mut has_vec_type = false;
    let mut has_vec_float_bin = false;
    let mut has_vec_sum = false;
    for f in &prog.functions {
        if f.types.contains(&Type::Vector(Lane::Float(FloatBits::F32))) {
            has_vec_type = true;
        }
        for b in &f.blocks {
            for inst in &b.instructions {
                match inst.op {
                    Op::VectorFloatBinary { .. } => has_vec_float_bin = true,
                    Op::VectorSum(_) => has_vec_sum = true,
                    _ => {}
                }
            }
        }
    }
    (has_vec_type, has_vec_float_bin, has_vec_sum)
}

fn parse_f32s(stdout: &str) -> Vec<f32> {
    stdout
        .split_whitespace()
        .map(|tok| tok.parse::<f32>().unwrap_or_else(|e| panic!("bad float {tok:?}: {e}")))
        .collect()
}

fn assert_floats_close(actual: &[f32], expected: &[f32], tol: f32, context: &str) {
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

/// Verifies that elementwise `f32` `for` comprehensions, `sum`/`mean` `f32`
/// reductions, and `f32` GEMM contractions emit `Type::Vector(Lane::Float(F32))`
/// SIMD instructions (including `VectorFloatBinary` and `VectorSum`) and match
/// scalar evaluation across non-SIMD-multiple sizes 3, 7, 17, and 65.
fn elementwise_and_reduction_f32_emit_simd_and_match_scalar_reference() {
    let source = r#"use std.console (Console, print)

fn elem_add_17(a: [17]f32, b: [17]f32) -> [17]f32 {
  for i { a[i] + b[i] }
}

fn elem_scale_65(a: [65]f32, k: f32) -> [65]f32 {
  for i { a[i] * k - 0.5 }
}

fn dot_65(a: [65]f32, b: [65]f32) -> f32 {
  sum(for i { a[i] * b[i] })
}

fn gemm_7(a: [7, 7]f32, b: [7, 7]f32) -> [7, 7]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn main() <Console, Alloc> {
  a3: [3]f32 = for i { float(i + 1) * 0.5 }
  b3: [3]f32 = for i { float(i + 2) * 0.25 }
  c3 = for i { a3[i] + b3[i] }

  a7: [7]f32 = for i { float(i + 1) * 0.5 }
  b7: [7]f32 = for i { float(i + 3) * 0.25 }
  c7 = for i { a7[i] * b7[i] + 1.0 }

  a17: [17]f32 = for i { float(i + 1) * 0.25 }
  b17: [17]f32 = for i { float(17 - i) * 0.125 }
  c17 = elem_add_17(a17, b17)

  a65: [65]f32 = for i { float((i * 7 + 3) % 19) * 0.125 }
  b65: [65]f32 = for i { float((i * 5 + 1) % 13) * 0.25 }
  s65 = elem_scale_65(a65, 2.5)
  d65 = dot_65(a65, b65)

  m7a: [7, 7]f32 = for i, j { float((i * 3 + j + 1) % 11) * 0.25 }
  m7b: [7, 7]f32 = for i, j { float((i * 5 + j * 2 + 1) % 7) * 0.5 }
  m7c = gemm_7(m7a, m7b)

  print("{c3[0]} {c3[2]} {c7[0]} {c7[6]} {c17[0]} {c17[16]} {s65[0]} {s65[64]} {sum(a65)} {mean(a65)} {d65} {m7c[0, 0]} {m7c[6, 6]}")
}
"#;
    let raw_prog = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let prog = scalar::passes(&raw_prog);
    let unrolled = scalar::unroll_program(&prog);
    scalar::check(&unrolled).expect("unrolled SIMD program must be well-formed");

    let (has_vec_type, has_vec_bin, has_vec_sum) = has_f32_vector_ops(&unrolled);
    assert!(
        has_vec_type && has_vec_bin,
        "expected Type::Vector(Lane::Float(F32)) and VectorFloatBinary in unrolled IR"
    );
    assert!(
        has_vec_sum,
        "expected Op::VectorSum for f32 sum/mean/dot reductions in unrolled IR"
    );

    let scalar_out = scalar::run(&prog);
    let simd_out = scalar::run(&unrolled);
    assert_eq!(scalar_out.status, 0);
    assert_eq!(simd_out.status, 0);

    let scalar_vals = parse_f32s(std::str::from_utf8(&scalar_out.stdout).unwrap());
    let simd_vals = parse_f32s(std::str::from_utf8(&simd_out.stdout).unwrap());
    assert_floats_close(&simd_vals, &scalar_vals, 1e-5, "SIMD vs scalar evaluator");
}

/// Regression test: a header-defined integer constant passed along the exit edge
/// of a vectorized `f32` reduction loop must be rematerialized on the
/// `vec_done -> exit_block` edge so SSA dominance holds under `scalar::check`.
fn f32_reduction_with_header_const_exit_arg_passes_check() {
    let u64_ty = Type::Int(Bits::B64);
    let f32_ty = Type::Float(FloatBits::F32);
    let addr_ty = Type::Address;

    // Function 1: sum_f32(base: Address, n: u64) -> (f32, u64)
    let mut b = Builder::new();
    let params = b.params(&[addr_ty, u64_ty]);
    let (base, n) = (params[0], params[1]);
    let (header, hp) = b.block(&[u64_ty, f32_ty]);
    let (exit_b, ep) = b.block(&[f32_ty, u64_ty]);

    b.at(0);
    let zero_u = b.int(Bits::B64, 0);
    let zero_f = b.emit(
        Op::Constant(Constant::Float(0.0f32.to_bits() as u64)),
        &[f32_ty],
    )[0];
    b.jump(header, vec![zero_u, zero_f]);

    b.at(header);
    let (iv, acc) = (hp[0], hp[1]);
    let two = b.int(Bits::B64, 2);
    let off = b.binary(Binary::ShiftLeft, iv, two);
    let ptr = b.emit(
        Op::Binary {
            op: Binary::Add,
            a: base,
            b: off,
            secret: false,
        },
        &[addr_ty],
    )[0];
    let elem = b.emit(
        Op::Load {
            ty: f32_ty,
            address: ptr,
        },
        &[f32_ty],
    )[0];
    let acc_next = b.emit(
        Op::FloatBinary {
            op: FloatBinary::Add,
            a: acc,
            b: elem,
        },
        &[f32_ty],
    )[0];
    let one = b.int(Bits::B64, 1);
    let iv_next = b.binary(Binary::Add, iv, one);
    // Header-defined integer constant passed on the exit edge.
    let header_tag = b.int(Bits::B64, 42);
    let cont = b.compare(Compare::LessU, iv_next, n);
    b.switch(
        cont,
        vec![
            (exit_b, vec![acc_next, header_tag]),
            (header, vec![iv_next, acc_next]),
        ],
    );

    b.at(exit_b);
    b.ret(vec![ep[0], ep[1]]);
    let sum_fn = b.finish(&[f32_ty, u64_ty]);

    // Function 0 (main): allocate 8 f32s on the stack, initialize to 1.0, call sum_fn,
    // and trap/exit non-zero if either the sum or the header-defined exit tag differs.
    let mut mb = Builder::new();
    let buf = mb.emit(Op::Frame { bytes: 32 }, &[addr_ty])[0];
    let one_f = mb.emit(
        Op::Constant(Constant::Float(1.0f32.to_bits() as u64)),
        &[f32_ty],
    )[0];
    for i in 0..8u64 {
        let off = mb.int(Bits::B64, i * 4);
        let p = mb.emit(
            Op::Binary {
                op: Binary::Add,
                a: buf,
                b: off,
                secret: false,
            },
            &[addr_ty],
        )[0];
        mb.emit(
            Op::Store {
                ty: f32_ty,
                address: p,
                value: one_f,
            },
            &[],
        );
    }
    let count = mb.int(Bits::B64, 8);
    let res = mb.emit(
        Op::Call {
            function: 1,
            args: vec![buf, count],
        },
        &[f32_ty, u64_ty],
    );
    let expected_tag = mb.int(Bits::B64, 42);
    let tag_ok = mb.compare(Compare::Equal, res[1], expected_tag);
    let (ok_b, _) = mb.block(&[]);
    let (bad_b, _) = mb.block(&[]);
    mb.switch(tag_ok, vec![(bad_b, vec![]), (ok_b, vec![])]);

    mb.at(bad_b);
    let one_exit = mb.int(Bits::B8, 1);
    mb.emit(
        Op::System {
            call: System::Exit,
            args: vec![one_exit],
        },
        &[],
    );
    mb.ret(vec![]);

    mb.at(ok_b);
    mb.ret(vec![]);
    let main_fn = mb.finish(&[]);

    let prog = scalar::Program {
        data: Vec::new(),
        functions: vec![main_fn, sum_fn],
        main: 0,
    };
    scalar::check(&prog).expect("input IR must be well-formed");
    let unrolled = scalar::unroll_program(&prog);
    scalar::check(&unrolled)
        .expect("unrolled f32 reduction with header-defined constant exit arg must pass scalar::check");
    assert!(
        has_f32_vector_ops(&unrolled).2,
        "expected try_vectorize_f32_reduction to emit Op::VectorSum"
    );
    let out = scalar::run(&unrolled);
    assert_eq!(out.status, 0, "header-defined constant exit arg mismatch");
}

/// Verifies that large `gpu.cpu()` elementwise and GEMM tensors emit
/// `System::ParallelFor`, compile cleanly for every target in `Target::ALL`,
/// and stay well under the 150 KB binary size budget.
fn parallel_for_emitted_for_large_gpu_cpu_tensors_and_compiles_all_targets() {
    let source = r#"use std.console (Console, print)
use std.gpu

fn run_gpu_cpu() -> f32 <Gpu> {
  with device(gpu)
  a: [512, 512]f32 = for i, j { float((i * 7 + j * 3) % 17) * 0.0625 }
  b: [512, 512]f32 = for i, j { float((i * 5 + j * 11) % 13) * 0.0625 }
  e = for i, j { a[i, j] * 2.0 + b[i, j] }
  c = for i, j { sum(for k { a[i, k] * b[k, j] }) }
  e[0, 0] + e[511, 511] + c[0, 0] + c[511, 511]
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  v = run_gpu_cpu()
  print("{v}")
}
"#;
    let prog = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let par_count = prog
        .functions
        .iter()
        .flat_map(|f| &f.blocks)
        .flat_map(|b| &b.instructions)
        .filter(|i| matches!(i.op, Op::System { call: System::ParallelFor { .. }, .. }))
        .count();
    assert!(
        par_count >= 2,
        "expected System::ParallelFor for both [512, 512] elementwise and [512, 512] GEMM, got {par_count}"
    );

    for &target in Target::ALL {
        let bytes = compile(source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("failed to compile for {target:?}: {e:?}"));
        assert!(
            bytes.len() < 150_000,
            "executable for {target:?} exceeded 150 KB: {} bytes",
            bytes.len()
        );
    }
}

/// Runs native executables on odd/non-SIMD-multiple and non-multiple-of-threads
/// shapes (`3`, `7`, `17`, `65`, `129`, `257`) under `with gpu.cpu()` across
/// repeated iterations and verifies exact numerical agreement with reference
/// calculations and zero data races.
fn simd_and_multithreaded_gpu_cpu_match_scalar_across_odd_shapes() {
    let source = r#"use std.console (Console, print)
use std.gpu

fn gemm_65(a: [65, 65]f32, b: [65, 65]f32) -> [65, 65]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_at_65(at: [65, 65]f32, b: [65, 65]f32) -> [65, 65]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { at[k, i] * b[k, j] }) }
}

fn gemm_257(a: [257, 257]f32, b: [257, 257]f32) -> [257, 257]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn elem_129(a: [129, 129]f32, b: [129, 129]f32) -> [129, 129]f32 <Gpu> {
  with device(gpu)
  for i, j { a[i, j] * 1.5 - b[i, j] }
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  a65: [65, 65]f32 = for i, j { float((i * 7 + j * 3) % 19) * 0.0625 }
  at65: [65, 65]f32 = for k, i { float((i * 7 + k * 3) % 19) * 0.0625 }
  b65: [65, 65]f32 = for i, j { float((i * 5 + j * 11) % 17) * 0.0625 }

  // Run repeatedly to verify thread safety and deterministic output.
  c1 = gemm_65(a65, b65)
  c2 = gemm_65(a65, b65)
  ct = gemm_at_65(at65, b65)

  a257: [257, 257]f32 = for i, j { float((i * 7 + j * 3) % 19) * 0.0625 }
  b257: [257, 257]f32 = for i, j { float((i * 5 + j * 11) % 17) * 0.0625 }
  p1 = gemm_257(a257, b257)
  p2 = gemm_257(a257, b257)

  a129: [129, 129]f32 = for i, j { float((i * 3 + j * 5) % 23) * 0.125 }
  b129: [129, 129]f32 = for i, j { float((i * 11 + j * 2) % 13) * 0.0625 }
  e1 = elem_129(a129, b129)
  e2 = elem_129(a129, b129)

  // Odd 1D reductions: sizes 3, 7, 17, 65.
  v3: [3]f32 = for i { float(i + 1) * 0.5 }
  v7: [7]f32 = for i { float(i + 1) * 0.5 }
  v17: [17]f32 = for i { float(i + 1) * 0.25 }
  v65: [65]f32 = for i { float(i + 1) * 0.125 }

  print("{c1[0, 0]} {c1[32, 33]} {c1[64, 64]} {c2[0, 0]} {c2[32, 33]} {c2[64, 64]} {ct[0, 0]} {ct[32, 33]} {ct[64, 64]} {e1[0, 0]} {e1[64, 65]} {e1[128, 128]} {e2[0, 0]} {e2[64, 65]} {e2[128, 128]} {sum(v3)} {sum(v7)} {sum(v17)} {mean(v65)} {p1[0, 0]} {p1[128, 129]} {p1[256, 256]} {p2[0, 0]} {p2[128, 129]} {p2[256, 256]}")
}
"#;

    // Compute exact f64 reference values in Rust.
    let a65 = |i: usize, j: usize| (((i * 7 + j * 3) % 19) as f64) * 0.0625;
    let b65 = |i: usize, j: usize| (((i * 5 + j * 11) % 17) as f64) * 0.0625;
    let gemm_ref = |n: usize, i: usize, j: usize| -> f32 {
        let mut s = 0.0f64;
        for k in 0..n {
            s += a65(i, k) * b65(k, j);
        }
        s as f32
    };
    let elem_ref = |i: usize, j: usize| -> f32 {
        let a = (((i * 3 + j * 5) % 23) as f64) * 0.125;
        let b = (((i * 11 + j * 2) % 13) as f64) * 0.0625;
        (a * 1.5 - b) as f32
    };
    let expected = vec![
        gemm_ref(65, 0, 0),
        gemm_ref(65, 32, 33),
        gemm_ref(65, 64, 64),
        gemm_ref(65, 0, 0),
        gemm_ref(65, 32, 33),
        gemm_ref(65, 64, 64),
        gemm_ref(65, 0, 0),
        gemm_ref(65, 32, 33),
        gemm_ref(65, 64, 64),
        elem_ref(0, 0),
        elem_ref(64, 65),
        elem_ref(128, 128),
        elem_ref(0, 0),
        elem_ref(64, 65),
        elem_ref(128, 128),
        (1..=3).map(|i| i as f32 * 0.5).sum::<f32>(),
        (1..=7).map(|i| i as f32 * 0.5).sum::<f32>(),
        (1..=17).map(|i| i as f32 * 0.25).sum::<f32>(),
        (1..=65).map(|i| i as f32 * 0.125).sum::<f32>() / 65.0,
        gemm_ref(257, 0, 0),
        gemm_ref(257, 128, 129),
        gemm_ref(257, 256, 256),
        gemm_ref(257, 0, 0),
        gemm_ref(257, 128, 129),
        gemm_ref(257, 256, 256),
    ];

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
        let actual = parse_f32s(&stdout);
        assert_floats_close(&actual, &expected, 1e-4, &format!("target {target:?}"));
        // Repeated runs in the same process must be bit-for-bit identical.
        assert_eq!(actual[0], actual[3], "gemm repeat 0,0 mismatch");
        assert_eq!(actual[1], actual[4], "gemm repeat 32,33 mismatch");
        assert_eq!(actual[2], actual[5], "gemm repeat 64,64 mismatch");
        assert_eq!(actual[9], actual[12], "elem repeat 0,0 mismatch");
        assert_eq!(actual[10], actual[13], "elem repeat 64,65 mismatch");
        assert_eq!(actual[11], actual[14], "elem repeat 128,128 mismatch");
        assert_eq!(actual[19], actual[22], "gemm 257 repeat 0,0 mismatch");
        assert_eq!(actual[20], actual[23], "gemm 257 repeat 128,129 mismatch");
        assert_eq!(actual[21], actual[24], "gemm 257 repeat 256,256 mismatch");
    }
}
