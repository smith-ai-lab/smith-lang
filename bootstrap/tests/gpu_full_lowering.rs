//! Full device-legal GPU lowering tests (issue #1691):
//! - `measure/ml/smith/pc_settle_gpu.smith`, `gemm_f16_gpu.smith`, and
//!   `transformer_titans_gpu.smith` emit valid MSL and SPIR-V kernels.
//! - `gemm_f16_gpu.smith` emits the `half`/`f16` tiled GEMM kernel with `f32` accumulation.
//! - Non-lowerable code inside `with device(gpu)`, `gpu.run`, or `gpu.run_f16`
//!   fails compilation with a clear diagnostic rather than silently falling back to CPU.
//! - Pure fixed-size functions with structs, `for`, reductions, `loop`, `if`/`match`,
//!   and helper calls validate in MSL + SPIR-V and match CPU results.

use smith::target::msl;
use smith::target::spirv::{self, ElementType};
use smith::{emit_gpu_kernels, emit_gpu_msl_kernels, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "gpu_pc_settle_benchmark_emits_valid_msl_and_spirv_kernels",
        gpu_pc_settle_benchmark_emits_valid_msl_and_spirv_kernels,
    ),
    (
        "gpu_gemm_f16_benchmark_emits_f16_tiled_gemm_msl_and_spirv",
        gpu_gemm_f16_benchmark_emits_f16_tiled_gemm_msl_and_spirv,
    ),
    (
        "gpu_transformer_titans_benchmark_emits_valid_msl_and_spirv_kernels",
        gpu_transformer_titans_benchmark_emits_valid_msl_and_spirv_kernels,
    ),
    (
        "gpu_non_lowerable_code_is_compile_error_never_silent_cpu_fallback",
        gpu_non_lowerable_code_is_compile_error_never_silent_cpu_fallback,
    ),
    (
        "gpu_full_device_subset_structs_loops_match_helpers_match_cpu",
        gpu_full_device_subset_structs_loops_match_helpers_match_cpu,
    ),
];

fn read_ml_benchmark(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../measure/ml/smith")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
}

fn gpu_pc_settle_benchmark_emits_valid_msl_and_spirv_kernels() {
    let src = read_ml_benchmark("pc_settle_gpu.smith");
    let spirv_kernels = emit_gpu_kernels(&src)
        .unwrap_or_else(|e| panic!("pc_settle_gpu.smith SPIR-V failed: {e:?}"));
    let msl_kernels = emit_gpu_msl_kernels(&src)
        .unwrap_or_else(|e| panic!("pc_settle_gpu.smith MSL failed: {e:?}"));

    assert!(
        !spirv_kernels.is_empty(),
        "pc_settle_gpu.smith must emit real SPIR-V GPU kernels (not fall back to CPU)"
    );
    assert_eq!(
        spirv_kernels.len(),
        msl_kernels.len(),
        "SPIR-V and MSL kernel counts must match"
    );
    for k in &spirv_kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("validate_spirv failed for {}: {err}", k.spec.name));
    }
    for k in &msl_kernels {
        msl::validate_msl(&k.source)
            .unwrap_or_else(|err| panic!("validate_msl failed for {}: {err}", k.spec.name));
    }
}

fn gpu_gemm_f16_benchmark_emits_f16_tiled_gemm_msl_and_spirv() {
    let src = read_ml_benchmark("gemm_f16_gpu.smith");
    let spirv_kernels = emit_gpu_kernels(&src)
        .unwrap_or_else(|e| panic!("gemm_f16_gpu.smith SPIR-V failed: {e:?}"));
    let msl_kernels = emit_gpu_msl_kernels(&src)
        .unwrap_or_else(|e| panic!("gemm_f16_gpu.smith MSL failed: {e:?}"));

    assert!(
        !spirv_kernels.is_empty(),
        "gemm_f16_gpu.smith must emit real SPIR-V GPU kernels"
    );
    assert_eq!(spirv_kernels.len(), msl_kernels.len());

    let mut found_f16_gemm_spirv = false;
    for k in &spirv_kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("validate_spirv failed for {}: {err}", k.spec.name));
        if k.spec.gemm.is_some() && k.spec.output.element == ElementType::F16 {
            found_f16_gemm_spirv = true;
            assert!(
                k.spec.inputs.iter().all(|b| b.element == ElementType::F16),
                "f16 tiled GEMM inputs must use ElementType::F16"
            );
        }
    }
    assert!(
        found_f16_gemm_spirv,
        "gemm_f16_gpu.smith must emit an f16 tiled GEMM SPIR-V kernel; got: {:?}",
        spirv_kernels
            .iter()
            .map(|k| (
                &k.spec.name,
                k.spec.gemm.is_some(),
                k.spec.output.element,
                k.spec.inputs.iter().map(|i| (&i.name, i.element)).collect::<Vec<_>>()
            ))
            .collect::<Vec<_>>()
    );

    let mut found_f16_gemm_msl = false;
    for k in &msl_kernels {
        msl::validate_msl(&k.source)
            .unwrap_or_else(|err| panic!("validate_msl failed for {}: {err}", k.spec.name));
        if k.spec.gemm.is_some() && k.spec.output.element == ElementType::F16 {
            found_f16_gemm_msl = true;
            assert!(
                k.source.contains("half") && k.source.contains("simdgroup_float8x8"),
                "f16 tiled GEMM MSL kernel must use `half` storage with `simdgroup_float8x8` f32 accumulation"
            );
        }
    }
    assert!(
        found_f16_gemm_msl,
        "gemm_f16_gpu.smith must emit an f16 tiled GEMM MSL kernel"
    );
}

fn gpu_transformer_titans_benchmark_emits_valid_msl_and_spirv_kernels() {
    let src = read_ml_benchmark("transformer_titans_gpu.smith");
    let spirv_kernels = emit_gpu_kernels(&src)
        .unwrap_or_else(|e| panic!("transformer_titans_gpu.smith SPIR-V failed: {e:?}"));

    assert!(
        !spirv_kernels.is_empty(),
        "transformer_titans_gpu.smith must emit real SPIR-V GPU kernels"
    );
    for k in &spirv_kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("validate_spirv failed for {}: {err}", k.spec.name));
        let compiled_msl = msl::emit_kernel(&k.spec)
            .unwrap_or_else(|err| panic!("msl::emit_kernel failed for {}: {err}", k.spec.name));
        msl::validate_msl(&compiled_msl.source)
            .unwrap_or_else(|err| panic!("validate_msl failed for {}: {err}", k.spec.name));
    }
}

fn gpu_non_lowerable_code_is_compile_error_never_silent_cpu_fallback() {
    // 1. `f64` inside `with device(gpu)` cannot compile to MSL -> must be a compile error.
    let f64_in_gpu = r#"fn bad_f64(xs: [4]f64) -> [4]f64 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.0 }
}

fn main() <Gpu> {
  _ = bad_f64([1.0, 2.0, 3.0, 4.0])
}
"#;
    let err = lower(f64_in_gpu.as_bytes()).expect_err("f64 inside with device(gpu) must fail");
    let msg: String = err
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    assert!(
        msg.contains("f64") || msg.contains("double"),
        "expected diagnostic naming f64/double, got: {msg}"
    );

    // 2. `for` producing a struct inside `with device(gpu)` cannot lower -> must be a compile error.
    let struct_elem_in_gpu = r#"struct Pair {
  a: f32
  b: f32
}

fn bad_struct_for(xs: [4]f32) -> [4]Pair <Gpu> {
  with device(gpu)
  for i { Pair(a: xs[i], b: xs[i] + 1.0) }
}

fn main() <Gpu> {
  _ = bad_struct_for([1.0, 2.0, 3.0, 4.0])
}
"#;
    let err = lower(struct_elem_in_gpu.as_bytes())
        .expect_err("struct element `for` inside with device(gpu) must fail");
    let msg: String = err
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    assert!(
        msg.contains("Pair"),
        "expected diagnostic naming unsupported element type `Pair`, got: {msg}"
    );

    // 3. Dynamic `List` inside `gpu.run` must fail at compile time.
    let list_in_gpu_run = r#"use std.gpu

fn bad_run(xs: [4]f32) -> f32 <Gpu, Alloc> {
  mut buf = gpu.upload(xs)
  gpu.run(mut buf) { w ->
    tmp: List[f32] = [w[0]]
    (w, tmp[0])
  }
}

fn main() <Gpu, Alloc> {
  _ = bad_run([1.0, 2.0, 3.0, 4.0])
}
"#;
    let err = lower(list_in_gpu_run.as_bytes()).expect_err("List inside gpu.run must fail");
    let msg: String = err
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    assert!(
        msg.contains("List"),
        "expected diagnostic naming `List`, got: {msg}"
    );

    // 4. Non-lowerable `f64` inside a helper called from `gpu.run_f16` must fail at compile time.
    let f64_in_run_f16 = r#"use std.gpu (HalfBuffer, run_f16, upload_f16)

fn bad_helper(x: [4]f32) -> ([4]f32, f32) {
  d: [4]f64 = for i { 1.0 }
  (x, float(d[0]))
}

fn main() <Gpu> {
  mut buf: HalfBuffer[[4]u16] = upload_f16([1.0, 2.0, 3.0, 4.0])
  _ = run_f16(mut buf) { w -> bad_helper(w) }
}
"#;
    let err = lower(f64_in_run_f16.as_bytes())
        .expect_err("f64 inside helper called from gpu.run_f16 must fail");
    let msg: String = err
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    assert!(
        msg.contains("f64") || msg.contains("double"),
        "expected diagnostic naming f64/double, got: {msg}"
    );
}

fn gpu_full_device_subset_structs_loops_match_helpers_match_cpu() {
    let source = r#"use std.console (Console, print)
use std.float (exp)
use std.gpu
use std.nn (tanh)

enum Mode {
  scale
  shift
}

struct Params {
  w: [4]f32
  bias: f32
  mode: Mode
}

fn activate(x: f32, m: Mode) -> f32 {
  match m {
    .scale { tanh(x) }
    .shift { exp(-x * x) }
  }
}

fn step_pure(p: Params, xs: [4]f32, rounds: Nat) -> f32 {
  mut cur = xs
  loop _ in 0..rounds {
    cur = for i {
      v = cur[i] * p.w[i] + p.bias
      activate(v, p.mode)
    }
  }
  mean(cur) + sum(for i { cur[i] * cur[i] })
}

fn step_gpu(p: Params, xs: [4]f32, rounds: Nat) -> f32 <Gpu> {
  with device(gpu)
  step_pure(p, xs, rounds)
}

fn main() <Console> {
  with gpu.cpu()
  p1 = Params(w: [0.5, -0.25, 0.75, 0.4], bias: 0.1, mode: .scale)
  p2 = Params(w: [0.5, -0.25, 0.75, 0.4], bias: 0.1, mode: .shift)
  xs: [4]f32 = [1.0, -0.5, 0.25, 0.8]
  c1 = step_pure(p1, xs, 3)
  g1 = step_gpu(p1, xs, 3)
  c2 = step_pure(p2, xs, 2)
  g2 = step_gpu(p2, xs, 2)
  d1 = if g1 >= c1 { g1 - c1 } else { c1 - g1 }
  d2 = if g2 >= c2 { g2 - c2 } else { c2 - g2 }
  if d1 < 0.0001 and d2 < 0.0001 {
    print("ok")
  } else {
    print("mismatch")
  }
}
"#;
    let spirv_kernels =
        emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("SPIR-V failed: {e:?}"));
    let msl_kernels =
        emit_gpu_msl_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("MSL failed: {e:?}"));
    assert!(
        spirv_kernels.len() >= 3,
        "expected >= 3 GPU kernels (for, mean, sum), got {}",
        spirv_kernels.len()
    );
    assert_eq!(spirv_kernels.len(), msl_kernels.len());
    for k in &spirv_kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("validate_spirv failed for {}: {err}", k.spec.name));
    }
    for k in &msl_kernels {
        msl::validate_msl(&k.source)
            .unwrap_or_else(|err| panic!("validate_msl failed for {}: {err}", k.spec.name));
    }

    let prog = lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}"));
    let run = scalar::run(&prog);
    assert_eq!(run.status, 0);
    assert_eq!(run.stdout, b"ok\n");
}
