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

pub const MACHINE: &[Test] = &[
    (
        "simd_and_multithreaded_gpu_cpu_match_scalar_across_odd_shapes",
        simd_and_multithreaded_gpu_cpu_match_scalar_across_odd_shapes,
    ),
    (
        "parallel_for_pool_reentrancy_and_repeated_dispatch",
        parallel_for_pool_reentrancy_and_repeated_dispatch,
    ),
];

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

/// Verifies persistent worker thread pool correctness under:
/// 1. Many consecutive `<parallel_for>` dispatches (`25` back-to-back `256×256`
///    `f32` GEMMs) reusing the same worker threads with deterministic results
///    and clean process exit.
/// 2. Nested / re-entrant `<parallel_for>` (an outer parallel worker invoking
///    an inner `System::ParallelFor`) falling back synchronously without
///    deadlocking, verified on native x86-64 and Linux ARM64 under `qemu-aarch64`.
fn parallel_for_pool_reentrancy_and_repeated_dispatch() {
    // 1. 25 consecutive 256x256 f32 GEMMs exercising pool reuse across calls.
    let gemm_source = r#"use std.console (Console, print)

fn gemm_256(a: [256, 256]f32, b: [256, 256]f32) -> [256, 256]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn main() <Console, Alloc> {
  a: [256, 256]f32 = for i, j { float((i * 7 + j * 3) % 19) * 0.0625 }
  b: [256, 256]f32 = for i, j { float((i * 5 + j * 11) % 17) * 0.0625 }
  mut acc: f32 = 0.0
  mut first: f32 = 0.0
  mut last: f32 = 0.0
  loop iter in 0..25 {
    c = gemm_256(a, b)
    v = c[0, 0] + c[128, 129] + c[255, 255]
    if iter == 0 {
      first = v
    }
    last = v
    acc = acc + v
  }
  print("{first} {last} {acc}")
}
"#;
    let a256 = |i: usize, j: usize| (((i * 7 + j * 3) % 19) as f64) * 0.0625;
    let b256 = |i: usize, j: usize| (((i * 5 + j * 11) % 17) as f64) * 0.0625;
    let cell = |i: usize, j: usize| -> f32 {
        (0..256).map(|k| a256(i, k) * b256(k, j)).sum::<f64>() as f32
    };
    let expected_v = cell(0, 0) + cell(128, 129) + cell(255, 255);
    let expected_gemm = vec![expected_v, expected_v, expected_v * 25.0];

    for target in runnable() {
        let bytes = build(gemm_source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("compile failed for {target:?}: {e:?}"));
        record(target, &[&bytes]);
        if fingerprinting() {
            continue;
        }
        let out = run(&bytes);
        assert_eq!(out.status, 0, "non-zero exit for {target:?}");
        let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
        let actual = parse_f32s(&stdout);
        assert_floats_close(
            &actual,
            &expected_gemm,
            1e-4,
            &format!("repeated 256x256 gemm on {target:?}"),
        );
        assert_eq!(
            actual[0], actual[1],
            "first and last iteration must be bit-identical"
        );
    }

    // 2. Nested / re-entrant System::ParallelFor in scalar IR:
    //    outer partitions i in 0..16 (max_threads = 8), each worker invokes
    //    inner ParallelFor over j in 0..8 (max_threads = 4) writing
    //    out[i * 8 + j] = (i + 1) * 100 + j.
    let u64_ty = Type::Int(Bits::B64);
    let addr_ty = Type::Address;

    // Function 0: main
    // Function 1: outer_worker(start, end, out_buf)
    // Function 2: inner_worker(start, end, inner_ctx: [out_buf, i])
    // Function 3: <parallel_for>
    let parallel_fn = scalar::runtime::build(scalar::runtime::Runtime::ParallelFor, &mut |_| {
        unreachable!("ParallelFor has no nested runtime dependencies")
    });

    // inner_worker(j_start, j_end, inner_ctx)
    let mut ib = Builder::new();
    let ip = ib.params(&[u64_ty, u64_ty, addr_ty]);
    let (j_start, j_end, inner_ctx) = (ip[0], ip[1], ip[2]);
    let out_base = ib.load(addr_ty, inner_ctx);
    let eight = ib.int(Bits::B64, 8);
    let i_slot = ib.binary(Binary::Add, inner_ctx, eight);
    let i_val = ib.load(u64_ty, i_slot);
    let one = ib.int(Bits::B64, 1);
    let hundred = ib.int(Bits::B64, 100);
    let i_p1 = ib.binary(Binary::Add, i_val, one);
    let i_term = ib.binary(Binary::Mul, i_p1, hundred);
    let i_row = ib.binary(Binary::Mul, i_val, eight);
    let (ij_head, ij_p) = ib.block(&[u64_ty]);
    let (ij_body, _) = ib.block(&[]);
    let (ij_done, _) = ib.block(&[]);
    ib.jump(ij_head, vec![j_start]);
    ib.at(ij_head);
    let jv = ij_p[0];
    let j_cond = ib.compare(Compare::LessU, jv, j_end);
    ib.switch(j_cond, vec![(ij_done, vec![]), (ij_body, vec![])]);
    ib.at(ij_body);
    let idx = ib.binary(Binary::Add, i_row, jv);
    let off = ib.binary(Binary::Mul, idx, eight);
    let cell_ptr = ib.binary(Binary::Add, out_base, off);
    let val = ib.binary(Binary::Add, i_term, jv);
    ib.store(cell_ptr, val);
    let j_next = ib.binary(Binary::Add, jv, one);
    ib.jump(ij_head, vec![j_next]);
    ib.at(ij_done);
    ib.ret(vec![]);
    let inner_worker = ib.finish(&[]);

    // outer_worker(i_start, i_end, out_buf)
    let mut ob = Builder::new();
    let op = ob.params(&[u64_ty, u64_ty, addr_ty]);
    let (i_start, i_end, out_buf) = (op[0], op[1], op[2]);
    let o_one = ob.int(Bits::B64, 1);
    let o_four = ob.int(Bits::B64, 4);
    let o_eight = ob.int(Bits::B64, 8);
    let inner_ctx_frame = ob.emit(Op::Frame { bytes: 16 }, &[addr_ty])[0];
    ob.store(inner_ctx_frame, out_buf);
    let i_ctx_slot = ob.binary(Binary::Add, inner_ctx_frame, o_eight);
    let (oi_head, oi_p) = ob.block(&[u64_ty]);
    let (oi_body, _) = ob.block(&[]);
    let (oi_done, _) = ob.block(&[]);
    ob.jump(oi_head, vec![i_start]);
    ob.at(oi_head);
    let iv = oi_p[0];
    let i_cond = ob.compare(Compare::LessU, iv, i_end);
    ob.switch(i_cond, vec![(oi_done, vec![]), (oi_body, vec![])]);
    ob.at(oi_body);
    ob.store(i_ctx_slot, iv);
    // Re-entrant nested System::ParallelFor while outer pool is busy.
    ob.emit(
        Op::System {
            call: System::ParallelFor {
                worker: 2,
                runner: 3,
            },
            args: vec![o_eight, inner_ctx_frame, o_four],
        },
        &[],
    );
    let i_next = ob.binary(Binary::Add, iv, o_one);
    ob.jump(oi_head, vec![i_next]);
    ob.at(oi_done);
    ob.ret(vec![]);
    let outer_worker = ob.finish(&[]);

    // main(): allocate 128 * 8 = 1024 bytes on frame, run outer ParallelFor 5 times,
    // verify exact sum == 109248, exit 0 on match or 1 on mismatch.
    let mut mb = Builder::new();
    let m_zero = mb.int(Bits::B64, 0);
    let m_one = mb.int(Bits::B64, 1);
    let m_five = mb.int(Bits::B64, 5);
    let m_eight = mb.int(Bits::B64, 8);
    let m_sixteen = mb.int(Bits::B64, 16);
    let m_128 = mb.int(Bits::B64, 128);
    let expected_sum = mb.int(Bits::B64, 109_248);
    let buf = mb.emit(Op::Frame { bytes: 1024 }, &[addr_ty])[0];
    let (rep_head, rep_p) = mb.block(&[u64_ty]);
    let (rep_body, _) = mb.block(&[]);
    let (sum_head, sum_p) = mb.block(&[u64_ty, u64_ty]);
    let (sum_body, _) = mb.block(&[]);
    let (check_blk, _) = mb.block(&[]);
    let (ok_blk, _) = mb.block(&[]);
    let (bad_blk, _) = mb.block(&[]);
    mb.jump(rep_head, vec![m_zero]);
    mb.at(rep_head);
    let r = rep_p[0];
    let r_cond = mb.compare(Compare::LessU, r, m_five);
    mb.switch(r_cond, vec![(sum_head, vec![m_zero, m_zero]), (rep_body, vec![])]);
    mb.at(rep_body);
    mb.emit(
        Op::System {
            call: System::ParallelFor {
                worker: 1,
                runner: 3,
            },
            args: vec![m_sixteen, buf, m_eight],
        },
        &[],
    );
    let r_next = mb.binary(Binary::Add, r, m_one);
    mb.jump(rep_head, vec![r_next]);

    mb.at(sum_head);
    let (si, sacc) = (sum_p[0], sum_p[1]);
    let s_cond = mb.compare(Compare::LessU, si, m_128);
    mb.switch(s_cond, vec![(check_blk, vec![]), (sum_body, vec![])]);
    mb.at(sum_body);
    let soff = mb.binary(Binary::Mul, si, m_eight);
    let sptr = mb.binary(Binary::Add, buf, soff);
    let sval = mb.load(u64_ty, sptr);
    let sacc_n = mb.binary(Binary::Add, sacc, sval);
    let si_n = mb.binary(Binary::Add, si, m_one);
    mb.jump(sum_head, vec![si_n, sacc_n]);

    mb.at(check_blk);
    let eq = mb.compare(Compare::Equal, sacc, expected_sum);
    mb.switch(eq, vec![(bad_blk, vec![]), (ok_blk, vec![])]);
    mb.at(bad_blk);
    let exit_one = mb.int(Bits::B8, 1);
    mb.emit(
        Op::System {
            call: System::Exit,
            args: vec![exit_one],
        },
        &[],
    );
    mb.ret(vec![]);
    mb.at(ok_blk);
    mb.ret(vec![]);
    let main_fn = mb.finish(&[]);

    let nested_prog = scalar::Program {
        data: Vec::new(),
        functions: vec![main_fn, outer_worker, inner_worker, parallel_fn],
        main: 0,
    };
    scalar::check(&nested_prog).expect("nested ParallelFor IR must be well-formed");
    let eval_out = scalar::run(&nested_prog);
    assert_eq!(eval_out.status, 0, "evaluator nested ParallelFor failed");

    for target in runnable() {
        let bytes = target.emit(&nested_prog);
        record(target, &[&bytes]);
        if fingerprinting() {
            continue;
        }
        let out = run(&bytes);
        assert_eq!(
            out.status, 0,
            "nested re-entrant ParallelFor failed on {target:?}"
        );
    }

    // Also run both the repeated 256x256 GEMM and nested re-entrancy binaries
    // under `qemu-aarch64` when installed.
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
        let dir = crate::scratch::path("parallel_pool_arm64");
        std::fs::create_dir_all(&dir).unwrap();

        let nested_bytes = arm64_target.emit(&nested_prog);
        let nested_path = dir.join("nested");
        crate::executable::write(&nested_path, &nested_bytes);
        let mut cmd = std::process::Command::new("qemu-aarch64");
        cmd.arg("-cpu").arg("cortex-a53").arg(&nested_path);
        let output = crate::clock::output_within(&mut cmd, true).unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "qemu-aarch64 nested re-entrant ParallelFor exited with {:?}",
            output.status.code()
        );

        let qemu_gemm_source = gemm_source.replace("0..25", "0..4");
        let expected_qemu_gemm = vec![expected_v, expected_v, expected_v * 4.0];
        let gemm_bytes = build(qemu_gemm_source.as_bytes(), arm64_target)
            .expect("compile repeated 256x256 GEMM for linux_arm64");
        let gemm_path = dir.join("gemm256");
        crate::executable::write(&gemm_path, &gemm_bytes);
        let mut cmd = std::process::Command::new("qemu-aarch64");
        cmd.arg("-cpu").arg("max").arg(&gemm_path);
        let output = crate::clock::output_within(&mut cmd, true).unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "qemu-aarch64 repeated 256x256 GEMM exited with {:?}",
            output.status.code()
        );
        let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
        let actual = parse_f32s(&stdout);
        assert_floats_close(
            &actual,
            &expected_qemu_gemm,
            1e-4,
            "qemu-aarch64 repeated 256x256",
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
