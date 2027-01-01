//! SPIR-V 1.3 compute shader emission, structural validation, `std.gpu`
//! persistent device buffers, and live Vulkan execution (including Mesa
//! Lavapipe software Vulkan in CI, with clean skip when no Vulkan ICD is
//! available).

use smith::target::spirv::{self, ReductionKind, SPIRV_MAGIC, SPIRV_VERSION_1_3};
use smith::target::vulkan::VulkanContext;
use smith::{check, emit_gpu_kernels, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "spirv_elementwise_and_reduction_kernels_validate_structurally",
        spirv_elementwise_and_reduction_kernels_validate_structurally,
    ),
    (
        "spirv_validator_rejects_malformed_binaries",
        spirv_validator_rejects_malformed_binaries,
    ),
    (
        "std_gpu_buffer_upload_run_download_and_non_copy",
        std_gpu_buffer_upload_run_download_and_non_copy,
    ),
    (
        "spirv_bool_phi_nested_if_unsupported_capture_and_cpu_before_gpu",
        spirv_bool_phi_nested_if_unsupported_capture_and_cpu_before_gpu,
    ),
    (
        "spirv_rejects_cyclic_kernel_body_cleanly",
        spirv_rejects_cyclic_kernel_body_cleanly,
    ),
    (
        "spirv_matmul_matvec_and_contraction_kernels_validate",
        spirv_matmul_matvec_and_contraction_kernels_validate,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "vulkan_elementwise_and_reduction_match_cpu",
        vulkan_elementwise_and_reduction_match_cpu,
    ),
    (
        "vulkan_nested_if_and_bool_phi_match_cpu",
        vulkan_nested_if_and_bool_phi_match_cpu,
    ),
    (
        "vulkan_resident_buffer_multi_kernel_no_redundant_copies",
        vulkan_resident_buffer_multi_kernel_no_redundant_copies,
    ),
    (
        "vulkan_matmul_and_contraction_match_cpu",
        vulkan_matmul_and_contraction_match_cpu,
    ),
    (
        "vulkan_buffer_pool_reuses_size_classes_and_evicts_lru",
        vulkan_buffer_pool_reuses_size_classes_and_evicts_lru,
    ),
];

fn f32_slice_to_bytes(xs: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(xs.len() * 4);
    for &x in xs {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

fn bytes_to_f32_vec(bytes: &[u8]) -> Vec<f32> {
    assert_eq!(bytes.len() % 4, 0, "expected f32 byte multiple");
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn assert_close(got: &[f32], expected: &[f32], tol: f32, label: &str) {
    assert_eq!(got.len(), expected.len(), "{label}: length mismatch");
    for (i, (&g, &e)) in got.iter().zip(expected.iter()).enumerate() {
        assert!(
            (g - e).abs() <= tol,
            "{label}[{i}]: got {g}, expected {e} (diff {} > {tol})",
            (g - e).abs()
        );
    }
}

fn spirv_elementwise_and_reduction_kernels_validate_structurally() {
    let source = r#"fn scale(x: f32, factor: f32) -> f32 {
  x * factor
}

fn helper_double(xs: [5]f32) -> [5]f32 {
  for i { xs[i] * 2.0 + 1.0 }
}

fn elem_1d(xs: [5]f32) -> [5]f32 <Gpu> {
  with device(gpu)
  helper_double(xs)
}

fn elem_2d(a: [2, 3]f32, b: [2, 3]f32) -> [2, 3]f32 <Gpu> {
  with device(gpu)
  for i, j { a[i, j] + b[i, j] * 3.0 }
}

fn relu_1d(xs: [5]f32) -> [5]f32 <Gpu> {
  with device(gpu)
  for i { if xs[i] > 0.0 { xs[i] } else { 0.0 } }
}

fn helper_call_1d(xs: [5]f32) -> [5]f32 <Gpu> {
  with device(gpu)
  for i { scale(xs[i], 2.5) }
}

fn red_sum_1d(xs: [5]f32) -> f32 <Gpu> {
  with device(gpu)
  sum(for i { xs[i] * xs[i] })
}

fn red_mean_2d(a: [2, 3]f32) -> f32 <Gpu> {
  with device(gpu)
  mean(for i, j { a[i, j] + 1.0 })
}

fn red_direct(xs: [5]f32) -> f32 <Gpu> {
  with device(gpu)
  sum(xs)
}

fn main() <Gpu> {
  xs: [5]f32 = [1.0, -2.0, 3.0, -4.0, 5.0]
  a: [2, 3]f32 = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]
  b: [2, 3]f32 = [[0.5, 1.0, 1.5], [2.0, 2.5, 3.0]]
  _ = elem_1d(xs)
  _ = elem_2d(a, b)
  _ = relu_1d(xs)
  _ = helper_call_1d(xs)
  _ = red_sum_1d(xs)
  _ = red_mean_2d(a)
  _ = red_direct(xs)
}
"#;
    let kernels = emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        kernels.len(),
        7,
        "expected 7 GPU compute kernels, got {}",
        kernels.len()
    );

    let mut saw_elementwise = 0usize;
    let mut saw_sum = 0usize;
    let mut saw_mean = 0usize;
    for k in &kernels {
        assert_eq!(k.words[0], SPIRV_MAGIC);
        assert_eq!(k.words[1], SPIRV_VERSION_1_3);
        assert_eq!(k.words[4], 0);
        let summary = spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("SPIR-V validation failed for {}: {err}", k.spec.name));
        assert_eq!(summary.version, SPIRV_VERSION_1_3);
        assert_eq!(summary.entry_point, "main");
        assert!(summary.capabilities.contains(&1)); // Shader
        assert_eq!(
            summary.storage_bindings.len(),
            k.binding_count() as usize,
            "binding count mismatch for {}",
            k.spec.name
        );
        for (idx, &(set, binding)) in summary.storage_bindings.iter().enumerate() {
            assert_eq!(set, 0);
            assert_eq!(binding, idx as u32);
        }
        match k.spec.reduction {
            ReductionKind::None => saw_elementwise += 1,
            ReductionKind::Sum => saw_sum += 1,
            ReductionKind::Mean => saw_mean += 1,
        }
    }
    assert_eq!(saw_elementwise, 4);
    assert_eq!(saw_sum, 2);
    assert_eq!(saw_mean, 1);
}

fn spirv_validator_rejects_malformed_binaries() {
    assert!(spirv::validate_spirv(&[]).is_err());
    assert!(spirv::validate_spirv(&[0x1234_5678, SPIRV_VERSION_1_3, 0, 10, 0]).is_err());
    assert!(spirv::validate_spirv(&[SPIRV_MAGIC, 0x0001_0000, 0, 10, 0]).is_err());
    // Valid header, but missing Shader capability / memory model / entry point.
    assert!(spirv::validate_spirv(&[SPIRV_MAGIC, SPIRV_VERSION_1_3, 0, 10, 0]).is_err());
}

fn std_gpu_buffer_upload_run_download_and_non_copy() {
    let source = r#"use std.console (Console, print)
use std.gpu

fn train_logged(init: [4]f32, steps: Nat) -> [4]f32 <Gpu, Console, Alloc> {
  mut weights: gpu.Buffer[[4]f32] = gpu.upload(init)
  loop step in 0..steps {
    loss = gpu.run(mut weights) { w ->
      next = for i { w[i] * 0.5 }
      (next, sum(for i { next[i] * next[i] }))
    }
    if step == 0 {
      print("step 0 loss={loss}")
    }
  }
  gpu.download(take weights)
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  res = train_logged([4.0, 8.0, 12.0, 16.0], 2)
  print("{res[0]} {res[1]} {res[2]} {res[3]}")
}
"#;
    // Evaluates cleanly on CPU fallback.
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&program);
    assert_eq!(outcome.status, 0);
    let stdout = String::from_utf8(outcome.stdout).expect("utf8");
    assert_eq!(stdout, "step 0 loss=120.0\n1.0 2.0 3.0 4.0\n");

    // Extracts both the elementwise update kernel and the reduction loss kernel from `gpu.run`.
    let kernels = emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 2, "expected 2 kernels inside gpu.run");
    assert_eq!(kernels[0].spec.reduction, ReductionKind::None);
    assert_eq!(kernels[1].spec.reduction, ReductionKind::Sum);
    for k in &kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("invalid SPIR-V for {}: {err}", k.spec.name));
    }

    // Duplicating a `gpu.Buffer[T]` is refused (`without Copy`).
    let dup = r#"use std.gpu

fn duplicate(xs: [4]f32) -> (gpu.Buffer[[4]f32], gpu.Buffer[[4]f32]) <Gpu> {
  buf = gpu.upload(xs)
  (buf, buf)
}

fn main() <Gpu> {
  _ = duplicate([1.0, 2.0, 3.0, 4.0])
}
"#;
    let errs = check(dup.as_bytes()).expect_err("duplicating gpu.Buffer must fail");
    let joined: String = errs
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("given away"),
        "expected move error for gpu.Buffer, got:\n{joined}"
    );

    // Uploading dynamic data (`List[f32]`) is refused at compile time.
    let dynamic_upload = r#"use std.gpu

fn bad() <Gpu> {
  xs: List[f32] = []
  _ = gpu.upload(take xs)
}

fn main() <Gpu> {
  bad()
}
"#;
    let errs = check(dynamic_upload.as_bytes()).expect_err("uploading List must fail");
    let joined: String = errs
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("List"),
        "expected fixed-size error mentioning List, got:\n{joined}"
    );
}

fn maybe_run_spirv_val(words: &[u32], label: &str) {
    let Ok(mut child) = std::process::Command::new("spirv-val")
        .arg("--target-env")
        .arg("vulkan1.1")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    else {
        return;
    };
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let mut bytes = Vec::with_capacity(words.len() * 4);
        for &w in words {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let _ = stdin.write_all(&bytes);
    }
    let output = child.wait_with_output().expect("wait spirv-val");
    assert!(
        output.status.success(),
        "spirv-val failed for {label}:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn vulkan_elementwise_and_reduction_match_cpu() {
    let source = r#"fn elem_1d(xs: [80]f32) -> [80]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.5 - 1.25 }
}

fn elem_2d(a: [4, 5]f32, b: [4, 5]f32) -> [4, 5]f32 <Gpu> {
  with device(gpu)
  for i, j { a[i, j] * 2.0 + b[i, j] }
}

fn relu_1d(xs: [16]f32) -> [16]f32 <Gpu> {
  with device(gpu)
  for i { if xs[i] > 0.0 { xs[i] } else { 0.0 } }
}

fn sum_1d(xs: [80]f32) -> f32 <Gpu> {
  with device(gpu)
  sum(for i { xs[i] * xs[i] })
}

fn mean_2d(a: [4, 5]f32) -> f32 <Gpu> {
  with device(gpu)
  mean(for i, j { a[i, j] + 1.0 })
}

fn main() <Gpu> {
  xs80: [80]f32 = for i { float(i) }
  xs16: [16]f32 = for i { float(i) - 8.0 }
  a: [4, 5]f32 = for i, j { float(i * 5 + j) }
  b: [4, 5]f32 = for i, j { float(j) * 0.5 }
  _ = elem_1d(xs80)
  _ = elem_2d(a, b)
  _ = relu_1d(xs16)
  _ = sum_1d(xs80)
  _ = mean_2d(a)
}
"#;
    let kernels = emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 5);
    for k in &kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("validate_spirv failed for {}: {err}", k.spec.name));
        maybe_run_spirv_val(&k.words, &k.spec.name);
    }

    let Some(mut ctx) = VulkanContext::new() else {
        // No Vulkan loader/ICD on this machine (e.g., macOS or headless runner without Lavapipe).
        return;
    };

    // 1. 1D elementwise over [80]f32 (> 1 workgroup of 64).
    let xs80: Vec<f32> = (0..80).map(|i| i as f32 * 0.25 - 5.0).collect();
    let expected_1d: Vec<f32> = xs80.iter().map(|&x| x * 2.5 - 1.25).collect();
    let got_1d = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[0], &[&f32_slice_to_bytes(&xs80)])
            .expect("run elem_1d"),
    );
    assert_close(&got_1d, &expected_1d, 1e-5, "elem_1d");

    // 2. 2D elementwise over [4, 5]f32.
    let a2d: Vec<f32> = (0..20).map(|i| i as f32 * 0.5).collect();
    let b2d: Vec<f32> = (0..20).map(|i| (i % 5) as f32 - 2.0).collect();
    let expected_2d: Vec<f32> = a2d
        .iter()
        .zip(&b2d)
        .map(|(&a, &b)| a * 2.0 + b)
        .collect();
    let got_2d = bytes_to_f32_vec(
        &ctx.run_kernel(
            &kernels[1],
            &[&f32_slice_to_bytes(&a2d), &f32_slice_to_bytes(&b2d)],
        )
        .expect("run elem_2d"),
    );
    assert_close(&got_2d, &expected_2d, 1e-5, "elem_2d");

    // 3. Conditional if/else ReLU kernel over [16]f32.
    let xs16: Vec<f32> = (0..16).map(|i| i as f32 - 7.5).collect();
    let expected_relu: Vec<f32> = xs16.iter().map(|&x| if x > 0.0 { x } else { 0.0 }).collect();
    let got_relu = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[2], &[&f32_slice_to_bytes(&xs16)])
            .expect("run relu_1d"),
    );
    assert_close(&got_relu, &expected_relu, 1e-5, "relu_1d");

    // 4. 1D reduction sum(for i { xs[i] * xs[i] }) over [80]f32.
    let expected_sum: f32 = xs80.iter().map(|&x| x * x).sum();
    let got_sum = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[3], &[&f32_slice_to_bytes(&xs80)])
            .expect("run sum_1d"),
    );
    assert_close(&got_sum, &[expected_sum], 1e-2, "sum_1d");

    // 5. 2D reduction mean(for i, j { a[i, j] + 1.0 }) over [4, 5]f32.
    let expected_mean: f32 = a2d.iter().map(|&x| x + 1.0).sum::<f32>() / (a2d.len() as f32);
    let got_mean = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[4], &[&f32_slice_to_bytes(&a2d)])
            .expect("run mean_2d"),
    );
    assert_close(&got_mean, &[expected_mean], 1e-4, "mean_2d");
}

fn vulkan_resident_buffer_multi_kernel_no_redundant_copies() {
    let source = r#"use std.gpu

fn train_step(weights: mut gpu.Buffer[[64]f32]) -> f32 <Gpu> {
  gpu.run(mut weights) { w ->
    next = for i { w[i] * 0.9 }
    (next, sum(for i { next[i] * next[i] }))
  }
}

fn main() <Gpu> {
  init: [64]f32 = for i { float(i) + 1.0 }
  mut w = gpu.upload(init)
  _ = train_step(mut w)
  _ = gpu.download(take w)
}
"#;
    let kernels = emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 2);
    for k in &kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("validate_spirv failed for {}: {err}", k.spec.name));
        maybe_run_spirv_val(&k.words, &k.spec.name);
    }

    let Some(mut ctx) = VulkanContext::new() else {
        return;
    };

    let step_pipe = ctx.compile_pipeline(&kernels[0]).expect("compile step");
    let loss_pipe = ctx.compile_pipeline(&kernels[1]).expect("compile loss");

    let init: Vec<f32> = (0..64).map(|i| (i + 1) as f32).collect();
    // Upload initial weights ONCE into resident device memory.
    let mut buf_cur = ctx.upload(&f32_slice_to_bytes(&init)).expect("upload init");
    let mut buf_next = ctx.alloc_buffer(64 * 4).expect("alloc next");
    let buf_loss = ctx.alloc_buffer(4).expect("alloc loss");

    assert_eq!(ctx.stats().uploads, 1);
    assert_eq!(ctx.stats().downloads, 0);

    // Run 5 iterations (10 kernel dispatches) with weights kept resident on device.
    let steps = 5;
    for _ in 0..steps {
        ctx.dispatch(&step_pipe, &[&buf_cur, &buf_next], kernels[0].dispatch_groups())
            .expect("dispatch step");
        ctx.dispatch(&loss_pipe, &[&buf_next, &buf_loss], kernels[1].dispatch_groups())
            .expect("dispatch loss");
        std::mem::swap(&mut buf_cur, &mut buf_next);
    }

    // Zero redundant uploads or downloads occurred during the 5-step loop.
    assert_eq!(ctx.stats().uploads, 1, "expected exactly 1 host-to-device upload");
    assert_eq!(
        ctx.stats().downloads,
        0,
        "expected 0 downloads before final readback"
    );
    assert_eq!(ctx.stats().dispatches, steps * 2);

    // Download final weights and final loss once at the end.
    let final_weights = bytes_to_f32_vec(&ctx.download(&buf_cur).expect("download weights"));
    let final_loss = bytes_to_f32_vec(&ctx.download(&buf_loss).expect("download loss"));
    assert_eq!(ctx.stats().downloads, 2);

    let decay = 0.9f32.powi(steps as i32);
    let expected_weights: Vec<f32> = init.iter().map(|&x| x * decay).collect();
    let expected_loss: f32 = expected_weights.iter().map(|&x| x * x).sum();
    assert_close(&final_weights, &expected_weights, 1e-3, "resident weights");
    assert_close(&final_loss, &[expected_loss], 1e-1, "resident loss");

    ctx.destroy_buffer(buf_cur);
    ctx.destroy_buffer(buf_next);
    ctx.destroy_buffer(buf_loss);
    ctx.destroy_pipeline(step_pipe);
    ctx.destroy_pipeline(loss_pipe);
}

fn spirv_bool_phi_nested_if_unsupported_capture_and_cpu_before_gpu() {
    // 1. Bool OpPhi + nested if/else + CPU-before-GPU helper extraction.
    let source = r#"fn shared_double(xs: [4]f32) -> [4]f32 {
  for i { xs[i] * 2.0 }
}

fn bool_phi_kernel(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i {
    ok = if xs[i] > 0.0 { xs[i] < 5.0 } else { xs[i] == -2.0 }
    if ok { 1.0 } else { 0.0 }
  }
}

fn nested_if_kernel(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i {
    if xs[i] > 0.0 {
      if xs[i] > 3.0 {
        xs[i] * 2.0
      } else {
        xs[i] + 1.0
      }
    } else {
      if xs[i] < -3.0 {
        -xs[i]
      } else {
        0.0
      }
    }
  }
}

fn run_on_gpu(xs: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  shared_double(xs)
}

fn main() <Gpu> {
  xs4: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  xs8: [8]f32 = [-4.0, -2.0, -1.0, 0.0, 1.0, 3.0, 4.0, 6.0]
  // Call `shared_double` on CPU FIRST, then inside `with device(gpu)`.
  _ = shared_double(xs4)
  _ = run_on_gpu(xs4)
  _ = bool_phi_kernel(xs8)
  _ = nested_if_kernel(xs8)
}
"#;
    let kernels = emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        kernels.len(),
        3,
        "expected 3 kernels (bool_phi, nested_if, shared_double), got {}",
        kernels.len()
    );
    for k in &kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("validate_spirv failed for {}: {err}", k.spec.name));
    }

    // 2. `for` inside `with device(gpu)` capturing `bool` and struct fields now
    // compiles directly to a valid SPIR-V compute kernel (never silently skipped).
    let bool_and_struct_capture = r#"use std.gpu

struct Pair {
  a: f32
  b: f32
}

fn capture_bool_and_struct(xs: [4]f32, flag: bool) -> [4]f32 <Gpu> {
  p = Pair(a: 1.0, b: 2.0)
  with device(gpu)
  for i { if flag { xs[i] + p.a } else { xs[i] + p.b } }
}

fn main() {
  with gpu.cpu()
  _ = capture_bool_and_struct([1.0, 2.0, 3.0, 4.0], true)
}
"#;
    let compiled = emit_gpu_kernels(bool_and_struct_capture.as_bytes())
        .unwrap_or_else(|e| panic!("expected bool + struct capture to compile: {e:?}"));
    assert_eq!(
        compiled.len(),
        1,
        "bool + struct capture must emit a GPU kernel"
    );
    spirv::validate_spirv(&compiled[0].words)
        .unwrap_or_else(|err| panic!("validate_spirv failed for bool + struct capture: {err}"));
    let prog = lower(bool_and_struct_capture.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(scalar::run(&prog).status, 0);
}

fn spirv_rejects_cyclic_kernel_body_cleanly() {
    use scalar::{Bits, Block, End, FloatBits, Function, Jump, Op, Type, Value};
    use spirv::{BufferBinding, DEFAULT_LOCAL_SIZE, ElementType, KernelSpec};

    // Build an irreducible CFG (two-entry loop: 0 -> {1, 2}, 1 -> {2, 3}, 2 -> 1).
    let func = Function {
        name: "irreducible_test".to_string(),
        types: vec![
            Type::Int(Bits::B32),        // v0: gid
            Type::Address,               // v1: in0
            Type::Float(FloatBits::F32), // v2: const 0.0
        ],
        results: vec![Type::Float(FloatBits::F32)],
        blocks: vec![
            Block {
                params: vec![Value(0), Value(1)],
                instructions: vec![scalar::Instruction {
                    op: Op::Constant(scalar::Constant::Float(0.0f32.to_bits() as u64)),
                    results: vec![Value(2)],
                    at: scalar::Place::NONE,
                }],
                end: End::Switch {
                    on: Value(0),
                    jumps: vec![
                        Jump {
                            block: 1,
                            args: Vec::new(),
                        },
                        Jump {
                            block: 2,
                            args: Vec::new(),
                        },
                    ],
                },
            },
            Block {
                params: Vec::new(),
                instructions: Vec::new(),
                end: End::Switch {
                    on: Value(0),
                    jumps: vec![
                        Jump {
                            block: 3,
                            args: Vec::new(),
                        },
                        Jump {
                            block: 2,
                            args: Vec::new(),
                        },
                    ],
                },
            },
            Block {
                params: Vec::new(),
                instructions: Vec::new(),
                end: End::Jump(Jump {
                    block: 1,
                    args: Vec::new(),
                }),
            },
            Block {
                params: Vec::new(),
                instructions: Vec::new(),
                end: End::Return(vec![Value(2)]),
            },
        ],
        cold: false,
    };

    let spec = KernelSpec {
        name: "irreducible_test".to_string(),
        shape: vec![4],
        total_elements: 4,
        dynamic_total_binding: None,
        local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
        inputs: vec![BufferBinding {
            binding: 0,
            name: "in0".to_string(),
            element: ElementType::F32,
            len: 4,
            shape: vec![4],
            writable: false,
        }],
        output: BufferBinding {
            binding: 1,
            name: "out".to_string(),
            element: ElementType::F32,
            len: 4,
            shape: vec![4],
            writable: true,
        },
        reduction: ReductionKind::None,
        gemm: None,
        body: func,
    };

    let err = spirv::emit_kernel(&spec)
        .expect_err("irreducible cyclic kernel body must be rejected cleanly");
    assert!(
        err.contains("loop"),
        "expected error mentioning loops, got: {err}"
    );
}

const MATMUL_CONTRACTION_SOURCE: &str = r#"fn dot_gpu(a: [4]f32, b: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  sum(for k { a[k] * b[k] })
}

fn matvec_linear_gpu(w: [3, 4]f32, x: [4]f32, bias: [3]f32) -> [3]f32 <Gpu> {
  with device(gpu)
  for o { sum(for k { w[o, k] * x[k] }) + bias[o] }
}

fn matmul_gpu(a: [2, 3]f32, b: [3, 4]f32) -> [2, 4]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn batched_relu_linear_gpu(w: [2, 3]f32, xs: [4, 3]f32, bias: [2]f32) -> [4, 2]f32 <Gpu> {
  with device(gpu)
  for b, o {
    v = sum(for k { w[o, k] * xs[b, k] }) + bias[o]
    if v > 0.0 { v } else { 0.0 }
  }
}

fn main() <Gpu> {
  a4: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  b4: [4]f32 = [0.5, 1.5, 2.5, 3.5]
  w34: [3, 4]f32 = [[1.0, 2.0, 3.0, 4.0], [-1.0, 0.5, 1.0, -0.5], [0.25, 0.25, 0.25, 0.25]]
  bias3: [3]f32 = [0.5, -1.0, 2.0]
  a23: [2, 3]f32 = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]
  b34: [3, 4]f32 = [[1.0, 0.0, 2.0, -1.0], [0.5, 1.0, 0.0, 2.0], [-1.0, 0.5, 1.0, 0.0]]
  w23: [2, 3]f32 = [[1.0, -2.0, 0.5], [-0.5, 1.0, 2.0]]
  xs43: [4, 3]f32 = [[1.0, 2.0, 3.0], [-1.0, 0.0, 1.0], [2.0, 1.0, -1.0], [0.0, -1.0, 2.0]]
  bias2: [2]f32 = [0.5, -0.25]
  _ = dot_gpu(a4, b4)
  _ = matvec_linear_gpu(w34, a4, bias3)
  _ = matmul_gpu(a23, b34)
  _ = batched_relu_linear_gpu(w23, xs43, bias2)
}
"#;

fn spirv_matmul_matvec_and_contraction_kernels_validate() {
    let kernels =
        emit_gpu_kernels(MATMUL_CONTRACTION_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 4, "expected 4 contraction kernels");
    for k in &kernels {
        assert_eq!(k.words[0], SPIRV_MAGIC);
        assert_eq!(k.words[1], SPIRV_VERSION_1_3);
        let summary = spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("SPIR-V validation failed for {}: {err}", k.spec.name));
        assert_eq!(summary.entry_point, "main");
        assert_eq!(summary.storage_bindings.len(), k.binding_count() as usize);
    }
    assert_eq!(kernels[0].spec.reduction, ReductionKind::Sum);
    assert_eq!(kernels[1].spec.shape, vec![3]);
    assert_eq!(kernels[2].spec.shape, vec![2, 4]);
    assert_eq!(kernels[3].spec.shape, vec![4, 2]);
}

fn vulkan_matmul_and_contraction_match_cpu() {
    let Some(mut ctx) = VulkanContext::new() else {
        eprintln!("skipping vulkan_matmul_and_contraction_match_cpu: no Vulkan ICD available");
        return;
    };
    let kernels =
        emit_gpu_kernels(MATMUL_CONTRACTION_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 4);

    // 0: dot_gpu
    let a4 = [1.0f32, 2.0, 3.0, 4.0];
    let b4 = [0.5f32, 1.5, 2.5, 3.5];
    let dot_out = bytes_to_f32_vec(
        &ctx.run_kernel(
            &kernels[0],
            &[&f32_slice_to_bytes(&a4), &f32_slice_to_bytes(&b4)],
        )
        .expect("vulkan dot_gpu"),
    );
    assert_close(&dot_out, &[25.0], 1e-4, "vulkan dot");

    // 1: matvec_linear_gpu: w[3,4] * x[4] + bias[3]
    let w34: [f32; 12] = [
        1.0, 2.0, 3.0, 4.0, -1.0, 0.5, 1.0, -0.5, 0.25, 0.25, 0.25, 0.25,
    ];
    let bias3 = [0.5f32, -1.0, 2.0];
    let mv_out = bytes_to_f32_vec(
        &ctx.run_kernel(
            &kernels[1],
            &[
                &f32_slice_to_bytes(&w34),
                &f32_slice_to_bytes(&a4),
                &f32_slice_to_bytes(&bias3),
            ],
        )
        .expect("vulkan matvec"),
    );
    let mv_expected: Vec<f32> = (0..3)
        .map(|o| (0..4).map(|k| w34[o * 4 + k] * a4[k]).sum::<f32>() + bias3[o])
        .collect();
    assert_close(&mv_out, &mv_expected, 1e-4, "vulkan matvec");

    // 2: matmul_gpu: a[2,3] * b[3,4] -> [2,4]
    let a23: [f32; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    let b34: [f32; 12] = [
        1.0, 0.0, 2.0, -1.0, 0.5, 1.0, 0.0, 2.0, -1.0, 0.5, 1.0, 0.0,
    ];
    let mm_out = bytes_to_f32_vec(
        &ctx.run_kernel(
            &kernels[2],
            &[&f32_slice_to_bytes(&a23), &f32_slice_to_bytes(&b34)],
        )
        .expect("vulkan matmul"),
    );
    let mut mm_expected = Vec::with_capacity(8);
    for i in 0..2 {
        for j in 0..4 {
            let s: f32 = (0..3).map(|k| a23[i * 3 + k] * b34[k * 4 + j]).sum();
            mm_expected.push(s);
        }
    }
    assert_close(&mm_out, &mm_expected, 1e-4, "vulkan matmul");

    // 3: batched_relu_linear_gpu
    let w23: [f32; 6] = [1.0, -2.0, 0.5, -0.5, 1.0, 2.0];
    let xs43: [f32; 12] = [
        1.0, 2.0, 3.0, -1.0, 0.0, 1.0, 2.0, 1.0, -1.0, 0.0, -1.0, 2.0,
    ];
    let bias2 = [0.5f32, -0.25];
    let br_out = bytes_to_f32_vec(
        &ctx.run_kernel(
            &kernels[3],
            &[
                &f32_slice_to_bytes(&w23),
                &f32_slice_to_bytes(&xs43),
                &f32_slice_to_bytes(&bias2),
            ],
        )
        .expect("vulkan batched relu linear"),
    );
    let mut br_expected = Vec::with_capacity(8);
    for b in 0..4 {
        for o in 0..2 {
            let s: f32 = (0..3).map(|k| w23[o * 3 + k] * xs43[b * 3 + k]).sum::<f32>() + bias2[o];
            br_expected.push(s.max(0.0));
        }
    }
    assert_close(&br_out, &br_expected, 1e-4, "vulkan batched relu linear");
}

fn vulkan_nested_if_and_bool_phi_match_cpu() {
    let source = r#"fn bool_phi_kernel(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i {
    ok = if xs[i] > 0.0 { xs[i] < 5.0 } else { xs[i] == -2.0 }
    if ok { 1.0 } else { 0.0 }
  }
}

fn nested_if_kernel(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i {
    if xs[i] > 0.0 {
      if xs[i] > 3.0 {
        xs[i] * 2.0
      } else {
        xs[i] + 1.0
      }
    } else {
      if xs[i] < -3.0 {
        -xs[i]
      } else {
        0.0
      }
    }
  }
}

fn main() <Gpu> {
  xs: [8]f32 = [-4.0, -2.0, -1.0, 0.0, 1.0, 3.0, 4.0, 6.0]
  _ = bool_phi_kernel(xs)
  _ = nested_if_kernel(xs)
}
"#;
    let kernels = emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 2);
    for k in &kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("validate_spirv failed for {}: {err}", k.spec.name));
        maybe_run_spirv_val(&k.words, &k.spec.name);
    }

    let Some(mut ctx) = VulkanContext::new() else {
        return;
    };

    let xs = vec![-4.0f32, -2.0, -1.0, 0.0, 1.0, 3.0, 4.0, 6.0];
    let expected_bool_phi: Vec<f32> = xs
        .iter()
        .map(|&x| {
            let ok = if x > 0.0 { x < 5.0 } else { x == -2.0 };
            if ok { 1.0 } else { 0.0 }
        })
        .collect();
    let got_bool_phi = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[0], &[&f32_slice_to_bytes(&xs)])
            .expect("run bool_phi_kernel"),
    );
    assert_close(&got_bool_phi, &expected_bool_phi, 1e-5, "bool_phi_kernel");

    let expected_nested: Vec<f32> = xs
        .iter()
        .map(|&x| {
            if x > 0.0 {
                if x > 3.0 { x * 2.0 } else { x + 1.0 }
            } else if x < -3.0 {
                -x
            } else {
                0.0
            }
        })
        .collect();
    let got_nested = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[1], &[&f32_slice_to_bytes(&xs)])
            .expect("run nested_if_kernel"),
    );
    assert_close(&got_nested, &expected_nested, 1e-5, "nested_if_kernel");
}

fn vulkan_buffer_pool_reuses_size_classes_and_evicts_lru() {
    let Some(mut ctx) = VulkanContext::new() else {
        return;
    };

    let source = r#"fn scale_add(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.0 + 3.0 }
}

fn main() <Gpu> {
  xs: [8]f32 = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]
  _ = scale_add(xs)
}
"#;
    let kernels = emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let pipe = ctx
        .compile_pipeline(&kernels[0])
        .expect("compile scale_add Vulkan pipeline");

    // 1. Hot loop: upload + dispatch + download + destroy_buffer must reach zero
    //    steady-state driver allocations while producing exact results every iteration.
    let mut allocs_after_warmup = 0usize;
    for step in 0..48usize {
        let base = step as f32;
        let xs: Vec<f32> = (0..8).map(|i| base + i as f32).collect();
        let expected: Vec<f32> = xs.iter().map(|&x| x * 2.0 + 3.0).collect();

        let in_buf = ctx.upload(&f32_slice_to_bytes(&xs)).expect("upload xs");
        let out_buf = ctx.alloc_buffer(8 * 4).expect("alloc out");
        ctx.dispatch(&pipe, &[&in_buf, &out_buf], kernels[0].dispatch_groups())
            .expect("dispatch scale_add");
        let got = bytes_to_f32_vec(&ctx.download(&out_buf).expect("download out"));
        assert_close(&got, &expected, 1e-5, "vulkan pooled hot loop");

        ctx.destroy_buffer(in_buf);
        ctx.destroy_buffer(out_buf);

        if step == 1 {
            allocs_after_warmup = ctx.driver_alloc_count();
        }
    }
    assert_eq!(
        ctx.driver_alloc_count(),
        allocs_after_warmup,
        "steady-state hot loop must reuse pooled Vulkan buffers with zero new driver allocations"
    );
    assert!(
        ctx.pool_hit_count() >= 90,
        "expected >= 90 pool hits across 48 iterations, got {}",
        ctx.pool_hit_count()
    );
    ctx.destroy_pipeline(pipe);

    // 2. Size-class reuse: 16 B, 64 B, and 200 B all share the 256-byte size class.
    let before = ctx.driver_alloc_count();
    let b1 = ctx.upload(&[1u8; 16]).expect("upload 16B");
    assert_eq!(b1.byte_len(), 16);
    ctx.destroy_buffer(b1);
    let b2 = ctx.upload(&[2u8; 200]).expect("upload 200B");
    assert_eq!(b2.byte_len(), 200);
    assert_eq!(ctx.download(&b2).expect("download 200B"), vec![2u8; 200]);
    ctx.destroy_buffer(b2);
    assert_eq!(
        ctx.driver_alloc_count(),
        before,
        "different sizes within the 256-byte size class must reuse the pooled buffer"
    );

    // 3. Bounded pool + LRU eviction: cap to 4 entries and 2048 bytes total.
    ctx.set_pool_limits(4, 2048);
    assert!(ctx.pooled_buffer_count() <= 4);
    assert!(ctx.pooled_bytes() <= 2048);

    for i in 0..8usize {
        let len = if i % 2 == 0 { 512 } else { 1024 };
        let buf = ctx.alloc_buffer(len).expect("alloc bounded");
        ctx.destroy_buffer(buf);
        assert!(
            ctx.pooled_buffer_count() <= 4,
            "pooled count {} exceeded limit 4",
            ctx.pooled_buffer_count()
        );
        assert!(
            ctx.pooled_bytes() <= 2048,
            "pooled bytes {} exceeded budget 2048",
            ctx.pooled_bytes()
        );
    }

    // Oversized buffer (> max_bytes) is destroyed immediately without evicting pooled entries.
    let count_before_huge = ctx.pooled_buffer_count();
    let bytes_before_huge = ctx.pooled_bytes();
    let huge = ctx.alloc_buffer(4096).expect("alloc oversized");
    ctx.destroy_buffer(huge);
    assert_eq!(ctx.pooled_buffer_count(), count_before_huge);
    assert_eq!(ctx.pooled_bytes(), bytes_before_huge);
}


