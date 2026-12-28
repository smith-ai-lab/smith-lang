//! Multi-output 1D/2D/3D parallel GPU tree reductions (`for outer... { sum/mean(for inner... { ... }) }`)
//! across MSL (`threadgroup` + `threadgroup_barrier`), SPIR-V (`Workgroup` + `OpControlBarrier`),
//! live Metal/Vulkan execution, `smith run`/`smith test`, and standalone `smith build` executables.

use smith::target::Target;
use smith::target::metal::MetalContext;
use smith::target::msl;
use smith::target::spirv::{self, DEFAULT_LOCAL_SIZE, ReductionKind};
use smith::target::vulkan::VulkanContext;
use smith::{compile, emit_gpu_kernels, emit_gpu_msl_kernels, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "msl_and_spirv_multi_output_reductions_codegen_and_validate",
        msl_and_spirv_multi_output_reductions_codegen_and_validate,
    ),
    (
        "multi_output_reductions_evaluator_cpu_parity",
        multi_output_reductions_evaluator_cpu_parity,
    ),
    (
        "shadowed_sum_and_mean_not_lowered_as_gpu_tree_reduction",
        shadowed_sum_and_mean_not_lowered_as_gpu_tree_reduction,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "gpu_parallel_reductions_live_device_parity",
        gpu_parallel_reductions_live_device_parity,
    ),
    (
        "gpu_parallel_reductions_standalone_build_parity",
        gpu_parallel_reductions_standalone_build_parity,
    ),
    (
        "gpu_parallel_reductions_smith_run_parity",
        gpu_parallel_reductions_smith_run_parity,
    ),
    (
        "gpu_parallel_reductions_smith_test_parity",
        gpu_parallel_reductions_smith_test_parity,
    ),
    (
        "gpu_shadowed_sum_and_mean_match_cpu",
        gpu_shadowed_sum_and_mean_match_cpu,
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
        let limit = tol.max(e.abs() * 1e-4);
        assert!(
            (g - e).abs() <= limit,
            "{label}[{i}]: got {g}, expected {e} (diff {} > {limit})",
            (g - e).abs()
        );
    }
}

fn msl_and_spirv_multi_output_reductions_codegen_and_validate() {
    let source = r#"fn red_1d_over_2d(frame: [48, 64, 3]f32) -> [16]f32 <Gpu> {
  with device(gpu)
  for k {
    sum(for r, c { frame[r, c, 0] * float(k + 1) * 0.01 })
  }
}

fn red_2d_over_2d(frame: [48, 64, 3]f32, w: [3, 16]f32) -> [3, 16]f32 <Gpu> {
  with device(gpu)
  for ch, k {
    mean(for r, c { frame[r, c, ch] * w[ch, k] })
  }
}

fn red_1d_over_3d(frame: [4, 5, 3]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for k {
    sum(for r, c, ch { frame[r, c, ch] * float(k + 1) })
  }
}

fn red_3d_over_1d(xs: [70]f32) -> [2, 3, 2]f32 <Gpu> {
  with device(gpu)
  for a, b, c {
    sum(for d { xs[d] * float(a * 6 + b * 2 + c + 1) * 0.1 })
  }
}

fn red_2d_over_3d(frame: [3, 5, 3]f32) -> [2, 4]f32 <Gpu> {
  with device(gpu)
  for a, b {
    mean(for r, c, ch { frame[r, c, ch] + float(a * 4 + b) })
  }
}

fn red_1d_over_1d_prelude(xs: [130]f32, w: [5]f32) -> [5]f32 <Gpu> {
  with device(gpu)
  for k {
    scale = w[k] * 0.5
    sum(for i { xs[i] * scale })
  }
}

fn red_scalar_2d(grid: [120, 160]f32) -> f32 <Gpu> {
  with device(gpu)
  sum(for r, c { grid[r, c] })
}

fn red_scalar_3d(frame: [48, 64, 3]f32) -> f32 <Gpu> {
  with device(gpu)
  mean(for r, c, ch { frame[r, c, ch] })
}

fn tiled_gemm_preserved(a: [4, 6]f32, b: [6, 5]f32) -> [4, 5]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn main() <Gpu> {
  f48: [48, 64, 3]f32 = for _r, _c, _ch { 0.0 }
  w316: [3, 16]f32 = for _ch, _k { 0.0 }
  f45: [4, 5, 3]f32 = for _r, _c, _ch { 0.0 }
  xs70: [70]f32 = for _i { 0.0 }
  f35: [3, 5, 3]f32 = for _r, _c, _ch { 0.0 }
  xs130: [130]f32 = for _i { 0.0 }
  w5: [5]f32 = [1.0, 2.0, 3.0, 4.0, 5.0]
  g120: [120, 160]f32 = for _r, _c { 0.0 }
  a46: [4, 6]f32 = for _i, _k { 0.0 }
  b65: [6, 5]f32 = for _k, _j { 0.0 }
  _ = red_1d_over_2d(f48)
  _ = red_2d_over_2d(f48, w316)
  _ = red_1d_over_3d(f45)
  _ = red_3d_over_1d(xs70)
  _ = red_2d_over_3d(f35)
  _ = red_1d_over_1d_prelude(xs130, w5)
  _ = red_scalar_2d(g120)
  _ = red_scalar_3d(f48)
  _ = tiled_gemm_preserved(a46, b65)
}
"#;

    let spirv_kernels = emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let msl_kernels: Vec<_> = spirv_kernels
        .iter()
        .map(|k| msl::emit_kernel(&k.spec).unwrap_or_else(|e| panic!("msl emit: {e}")))
        .collect();
    assert_eq!(spirv_kernels.len(), 9, "expected 9 SPIR-V kernels");
    assert_eq!(msl_kernels.len(), 9, "expected 9 MSL kernels");

    // Expected (reduction_kind, is_multi_output, dispatch_x, reduce_elements) for kernels 0..8.
    let expected_reductions = [
        (ReductionKind::Sum, true, 16u32, 48 * 64),
        (ReductionKind::Mean, true, 48u32, 48 * 64),
        (ReductionKind::Sum, true, 8u32, 4 * 5 * 3),
        (ReductionKind::Sum, true, 12u32, 70),
        (ReductionKind::Mean, true, 8u32, 3 * 5 * 3),
        (ReductionKind::Sum, true, 5u32, 130),
        (ReductionKind::Sum, false, 1u32, 120 * 160),
        (ReductionKind::Mean, false, 1u32, 48 * 64 * 3),
    ];

    for (idx, &(exp_kind, exp_multi, exp_dx, exp_red_elems)) in
        expected_reductions.iter().enumerate()
    {
        let sk = &spirv_kernels[idx];
        let mk = &msl_kernels[idx];

        assert_eq!(sk.spec.reduction, exp_kind, "spirv[{idx}] reduction kind");
        assert_eq!(
            sk.spec.is_multi_output_reduction(),
            exp_multi,
            "spirv[{idx}] multi-output flag"
        );
        assert_eq!(
            sk.spec.total_elements, exp_red_elems,
            "spirv[{idx}] reduce_elements"
        );
        assert_eq!(
            sk.dispatch_groups(),
            (exp_dx, 1, 1),
            "spirv[{idx}] dispatch"
        );
        assert_eq!(
            mk.dispatch_groups(),
            (exp_dx, 1, 1),
            "msl[{idx}] dispatch"
        );
        assert_eq!(
            mk.threads_per_threadgroup(),
            (DEFAULT_LOCAL_SIZE, 1, 1),
            "msl[{idx}] threads_per_threadgroup"
        );

        let spv_summary = spirv::validate_spirv(&sk.words)
            .unwrap_or_else(|err| panic!("SPIR-V validation failed for kernel {idx}: {err}"));
        assert!(
            spv_summary.has_workgroup_memory,
            "spirv[{idx}] missing Workgroup shared memory"
        );
        assert!(
            spv_summary.has_control_barrier,
            "spirv[{idx}] missing OpControlBarrier"
        );
        assert_eq!(spv_summary.local_size, [DEFAULT_LOCAL_SIZE, 1, 1]);

        let msl_summary = msl::validate_msl(mk.source())
            .unwrap_or_else(|err| panic!("MSL validation failed for kernel {idx}: {err}"));
        assert!(msl_summary.is_reduction, "msl[{idx}] not a reduction");
        assert!(
            mk.source().contains("threadgroup "),
            "msl[{idx}] missing threadgroup shared memory"
        );
        assert!(
            mk.source()
                .contains("threadgroup_barrier(mem_flags::mem_threadgroup)"),
            "msl[{idx}] missing threadgroup_barrier"
        );
        if exp_multi {
            assert!(
                mk.source().contains("[[threadgroup_position_in_grid]]"),
                "msl[{idx}] missing [[threadgroup_position_in_grid]]"
            );
            assert!(
                mk.source().contains("out_buf[wg_id]"),
                "msl[{idx}] missing indexed out_buf[wg_id] store"
            );
        } else {
            assert!(
                !mk.source().contains("[[threadgroup_position_in_grid]]"),
                "single-output msl[{idx}] should not declare threadgroup_position_in_grid"
            );
        }
    }

    // Kernel 8 must remain a tiled GEMM, not a multi-output reduction.
    assert!(spirv_kernels[8].spec.gemm.is_some(), "GEMM preserved");
    assert_eq!(spirv_kernels[8].spec.reduction, ReductionKind::None);
    let gemm_msl = msl::validate_msl(msl_kernels[8].source()).expect("valid GEMM MSL");
    assert!(gemm_msl.is_tiled_gemm);
}

fn multi_output_reductions_evaluator_cpu_parity() {
    let source = r#"use std.console (Console, print)
use std.gpu

fn compute_all() -> [5]f32 <Gpu> {
  with device(gpu)
  f: [3, 4, 2]f32 = for r, c, ch { float(r * 8 + c * 2 + ch + 1) * 0.25 }
  w: [2, 3]f32 = for ch, k { float(ch * 3 + k + 1) * 0.5 }
  o1: [3]f32 = for k { sum(for r, c { f[r, c, 0] * float(k + 1) }) }
  o2: [2, 3]f32 = for ch, k { mean(for r, c { f[r, c, ch] * w[ch, k] }) }
  o3: [2, 2, 2]f32 = for a, b, c {
    scale: f32 = float(a * 4 + b * 2 + c + 1)
    sum(for i { f[0, i, 0] * scale })
  }
  s2 = sum(for r, c { f[r, c, 1] })
  [o1[0], o1[2], o2[1, 2], o3[1, 1, 1], s2]
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  r = compute_all()
  print("{r[0]} {r[1]} {r[2]} {r[3]} {r[4]}")
}
"#;
    let prog = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = scalar::run(&prog);
    assert_eq!(out.status, 0);
    let text = String::from_utf8(out.stdout).expect("utf8");
    let nums: Vec<f32> = text
        .split_whitespace()
        .map(|s| s.parse::<f32>().expect("f32"))
        .collect();
    assert_eq!(nums.len(), 5);

    let f = |r: usize, c: usize, ch: usize| (r * 8 + c * 2 + ch + 1) as f32 * 0.25;
    let mut o1_0 = 0.0f32;
    let mut o1_2 = 0.0f32;
    let mut o2_12 = 0.0f32;
    let mut s2 = 0.0f32;
    for r in 0..3 {
        for c in 0..4 {
            o1_0 += f(r, c, 0) * 1.0;
            o1_2 += f(r, c, 0) * 3.0;
            o2_12 += f(r, c, 1) * 6.0 * 0.5;
            s2 += f(r, c, 1);
        }
    }
    o2_12 /= 12.0;
    let mut o3_111 = 0.0f32;
    for i in 0..4 {
        o3_111 += f(0, i, 0) * 8.0;
    }
    assert_close(&nums, &[o1_0, o1_2, o2_12, o3_111, s2], 1e-4, "eval");
}

fn gpu_parallel_reductions_live_device_parity() {
    let direct_src = r#"fn red_2d_stats(frame: [48, 64, 3]f32, w: [3, 4]f32) -> [3, 4]f32 <Gpu> {
  with device(gpu)
  for ch, k {
    mean(for r, c { frame[r, c, ch] * w[ch, k] })
  }
}

fn red_120x160(grid: [120, 160]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  for k {
    sum(for r, c { grid[r, c] * float(k + 1) * 0.01 })
  }
}

fn red_3d_over_1d(xs: [70]f32) -> [2, 3, 2]f32 <Gpu> {
  with device(gpu)
  for a, b, c {
    scale: f32 = float(a * 6 + b * 2 + c + 1) * 0.05
    sum(for d { xs[d] * scale })
  }
}

fn red_2d_over_3d(vol: [5, 7, 3]f32) -> [2, 3]f32 <Gpu> {
  with device(gpu)
  for a, b {
    mean(for r, c, ch { vol[r, c, ch] + float(a * 3 + b) * 0.25 })
  }
}

fn main() <Gpu> {
  f: [48, 64, 3]f32 = for _r, _c, _ch { 0.0 }
  w: [3, 4]f32 = for _ch, _k { 0.0 }
  g: [120, 160]f32 = for _r, _c { 0.0 }
  xs: [70]f32 = for _i { 0.0 }
  v: [5, 7, 3]f32 = for _r, _c, _ch { 0.0 }
  _ = red_2d_stats(f, w)
  _ = red_120x160(g)
  _ = red_3d_over_1d(xs)
  _ = red_2d_over_3d(v)
}
"#;

    let mut frame_data = vec![0.0f32; 48 * 64 * 3];
    for r in 0..48 {
        for c in 0..64 {
            for ch in 0..3 {
                frame_data[(r * 64 + c) * 3 + ch] = ((r * 13 + c * 7 + ch * 5) % 29) as f32 * 0.03;
            }
        }
    }
    let mut w_data = vec![0.0f32; 3 * 4];
    for ch in 0..3 {
        for k in 0..4 {
            w_data[ch * 4 + k] = (ch * 4 + k + 1) as f32 * 0.02;
        }
    }
    let mut exp_stats = vec![0.0f32; 3 * 4];
    for ch in 0..3 {
        for k in 0..4 {
            let mut acc = 0.0f32;
            for r in 0..48 {
                for c in 0..64 {
                    acc += frame_data[(r * 64 + c) * 3 + ch] * w_data[ch * 4 + k];
                }
            }
            exp_stats[ch * 4 + k] = acc / (48.0 * 64.0);
        }
    }

    let mut grid_data = vec![0.0f32; 120 * 160];
    for r in 0..120 {
        for c in 0..160 {
            grid_data[r * 160 + c] = ((r * 17 + c * 11) % 31) as f32 * 0.01;
        }
    }
    let mut exp_120 = vec![0.0f32; 4];
    for (k, slot) in exp_120.iter_mut().enumerate() {
        let mut acc = 0.0f32;
        for &v in &grid_data {
            acc += v * (k + 1) as f32 * 0.01;
        }
        *slot = acc;
    }

    let xs_data: Vec<f32> = (0..70).map(|i| (i + 1) as f32 * 0.04).collect();
    let xs_sum: f32 = xs_data.iter().sum();
    let exp_3d_1d: Vec<f32> = (0..12).map(|idx| xs_sum * (idx + 1) as f32 * 0.05).collect();

    let mut vol_data = vec![0.0f32; 5 * 7 * 3];
    for r in 0..5 {
        for c in 0..7 {
            for ch in 0..3 {
                vol_data[(r * 7 + c) * 3 + ch] = (r + c + ch) as f32 * 0.05;
            }
        }
    }
    let vol_mean: f32 = vol_data.iter().sum::<f32>() / (5 * 7 * 3) as f32;
    let exp_2d_3d: Vec<f32> = (0..6).map(|idx| vol_mean + idx as f32 * 0.25).collect();

    let frame_bytes = f32_slice_to_bytes(&frame_data);
    let w_bytes = f32_slice_to_bytes(&w_data);
    let grid_bytes = f32_slice_to_bytes(&grid_data);
    let xs_bytes = f32_slice_to_bytes(&xs_data);
    let vol_bytes = f32_slice_to_bytes(&vol_data);

    if let Some(mut ctx) = VulkanContext::new() {
        let kernels = emit_gpu_kernels(direct_src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        let out0 = ctx
            .run_kernel(&kernels[0], &[&frame_bytes, &w_bytes])
            .expect("vulkan red_2d_stats");
        assert_close(&bytes_to_f32_vec(&out0), &exp_stats, 1e-3, "vk red_2d_stats");
        let out1 = ctx
            .run_kernel(&kernels[1], &[&grid_bytes])
            .expect("vulkan red_120x160");
        assert_close(&bytes_to_f32_vec(&out1), &exp_120, 1e-2, "vk red_120x160");
        let out2 = ctx
            .run_kernel(&kernels[2], &[&xs_bytes])
            .expect("vulkan red_3d_over_1d");
        assert_close(&bytes_to_f32_vec(&out2), &exp_3d_1d, 1e-3, "vk red_3d_1d");
        let out3 = ctx
            .run_kernel(&kernels[3], &[&vol_bytes])
            .expect("vulkan red_2d_over_3d");
        assert_close(&bytes_to_f32_vec(&out3), &exp_2d_3d, 1e-3, "vk red_2d_3d");
    }

    if let Some(mut ctx) = MetalContext::new() {
        let kernels =
            emit_gpu_msl_kernels(direct_src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        let out0 = ctx
            .run_kernel(&kernels[0], &[&frame_bytes, &w_bytes])
            .expect("metal red_2d_stats");
        assert_close(
            &bytes_to_f32_vec(&out0),
            &exp_stats,
            1e-3,
            "mtl red_2d_stats",
        );
        let out1 = ctx
            .run_kernel(&kernels[1], &[&grid_bytes])
            .expect("metal red_120x160");
        assert_close(
            &bytes_to_f32_vec(&out1),
            &exp_120,
            1e-2,
            "mtl red_120x160",
        );
        let out2 = ctx
            .run_kernel(&kernels[2], &[&xs_bytes])
            .expect("metal red_3d_over_1d");
        assert_close(&bytes_to_f32_vec(&out2), &exp_3d_1d, 1e-3, "mtl red_3d_1d");
        let out3 = ctx
            .run_kernel(&kernels[3], &[&vol_bytes])
            .expect("metal red_2d_over_3d");
        assert_close(&bytes_to_f32_vec(&out3), &exp_2d_3d, 1e-3, "mtl red_2d_3d");
    }
}

const COMPACT_PARITY_PROGRAM: &str = r#"use std.console (Console, print)
use std.float (abs)
use std.gpu

fn stats_2d_2d(frame: [48, 64, 3]f32) -> [3, 4]f32 <Gpu> {
  with device(gpu)
  for ch, k {
    mean(for r, c { frame[r, c, ch] * float(k + 1) })
  }
}

fn stats_1d_3d(vol: [7, 9, 3]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  for k {
    sum(for r, c, ch { vol[r, c, ch] * float(k + 1) * 0.1 })
  }
}

fn run_suite() -> [4]f32 <Gpu> {
  f48: [48, 64, 3]f32 = for r, c, ch { float(((r * 13 + c * 7 + ch * 5) % 29)) * 0.03 }
  v79: [7, 9, 3]f32 = for r, c, ch { float(r * 9 + c + ch) * 0.02 }
  b = stats_2d_2d(f48)
  d = stats_1d_3d(v79)
  [b[0, 0], b[2, 3], d[0], d[3]]
}

fn run_suite_cpu() -> [4]f32 {
  with gpu.cpu()
  run_suite()
}

fn main() <Gpu, Console, Alloc> {
  cpu_out = run_suite_cpu()
  if gpu.available() {
    gpu_out = run_suite()
    mut max_diff: f32 = 0.0
    loop i in 0..4 {
      diff = abs(gpu_out[i] - cpu_out[i])
      if diff > max_diff {
        max_diff = diff
      }
    }
    if max_diff > 0.01 {
      print("FAIL {max_diff}")
    } else {
      print("OK")
    }
  } else {
    print("OK")
  }
}
"#;

fn gpu_parallel_reductions_standalone_build_parity() {
    let Some(host) = Target::host() else {
        return;
    };
    let dir = crate::scratch::path("gpu_parallel_reductions_build");
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let bin = dir.join(host.executable_name("gpu_parallel_red_parity"));
    let bytes = compile(COMPACT_PARITY_PROGRAM.as_bytes(), host)
        .unwrap_or_else(|e| panic!("compile: {e:?}"));
    crate::executable::write(&bin, &bytes);
    let mut cmd = std::process::Command::new(&bin);
    let out = crate::clock::output_within(&mut cmd, true).expect("run standalone exe");
    assert!(
        out.status.success(),
        "standalone executable failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("OK") && !stdout.contains("FAIL"),
        "unexpected standalone output: {stdout}"
    );
}

fn gpu_parallel_reductions_smith_run_parity() {
    let dir = crate::scratch::path("gpu_parallel_reductions_run");
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let run_file = dir.join("parity_run.smith");
    std::fs::write(&run_file, COMPACT_PARITY_PROGRAM).expect("write parity_run.smith");

    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let mut run_cmd = std::process::Command::new(smith_bin);
    run_cmd.current_dir(&dir).arg("run").arg(&run_file);
    let run_out = crate::clock::output_within(&mut run_cmd, true).expect("smith run");
    assert!(
        run_out.status.success(),
        "`smith run` failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_stdout = String::from_utf8_lossy(&run_out.stdout);
    assert!(
        run_stdout.contains("OK") && !run_stdout.contains("FAIL"),
        "unexpected `smith run` output: {run_stdout}"
    );
}

fn gpu_parallel_reductions_smith_test_parity() {
    let dir = crate::scratch::path("gpu_parallel_reductions_test");
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let test_src = r#"use std.float (abs)
use std.gpu
use std.test (Failed, expect)

fn red_2d(frame: [48, 64, 3]f32) -> [3, 4]f32 <Gpu> {
  with device(gpu)
  for ch, k {
    mean(for r, c { frame[r, c, ch] * float(k + 1) })
  }
}

fn red_2d_cpu(frame: [48, 64, 3]f32) -> [3, 4]f32 {
  with gpu.cpu()
  red_2d(frame)
}

fn test_parallel_reduction_parity() -> Result[(), Failed] <Gpu> {
  frame: [48, 64, 3]f32 = for r, c, ch { float(((r * 7 + c * 3 + ch) % 19)) * 0.05 }
  cpu_out = red_2d_cpu(frame)
  if gpu.available() {
    gpu_out = red_2d(frame)
    loop ch in 0..3 {
      loop k in 0..4 {
        try expect { abs(gpu_out[ch, k] - cpu_out[ch, k]) < 0.01 }
      }
    }
  } else {
    try expect { cpu_out[0, 0] > 0.0 }
  }
}
"#;
    let test_file = dir.join("parity_test.smith");
    std::fs::write(&test_file, test_src).expect("write parity_test.smith");
    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let mut test_cmd = std::process::Command::new(smith_bin);
    test_cmd
        .current_dir(&dir)
        .arg("test")
        .arg("parity_test.smith");
    let test_out = crate::clock::output_within(&mut test_cmd, true).expect("smith test");
    assert!(
        test_out.status.success(),
        "`smith test` failed: {}\n{}",
        String::from_utf8_lossy(&test_out.stdout),
        String::from_utf8_lossy(&test_out.stderr)
    );
}

const SHADOWED_REDUCTION_KERNELS: &str = r#"fn sum(xs: [7]f32) -> f32 {
  999.0 + xs[0]
}

fn mean(xs: [7]f32) -> f32 {
  -50.0 + xs[6]
}

fn use_shadowed_sum(a: [3, 7]f32) -> [3]f32 <Gpu> {
  with device(gpu)
  for k { sum(for i { a[k, i] }) }
}

fn use_shadowed_mean(a: [3, 7]f32) -> [3]f32 <Gpu> {
  with device(gpu)
  for k { mean(for i { a[k, i] }) }
}

fn main() <Gpu> {
  a: [3, 7]f32 = for k, i { float(k * 7 + i + 1) }
  _ = use_shadowed_sum(a)
  _ = use_shadowed_mean(a)
}
"#;

fn shadowed_sum_and_mean_not_lowered_as_gpu_tree_reduction() {
    let spirv_kernels =
        emit_gpu_kernels(SHADOWED_REDUCTION_KERNELS.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(spirv_kernels.len(), 2, "expected 2 shadowed kernels");
    for (idx, sk) in spirv_kernels.iter().enumerate() {
        assert_eq!(
            sk.spec.reduction,
            ReductionKind::None,
            "shadowed kernel {idx} must not lower as built-in reduction"
        );
        assert!(
            !sk.spec.is_multi_output_reduction(),
            "shadowed kernel {idx} must not be multi-output tree reduction"
        );
        let spv_summary = spirv::validate_spirv(&sk.words)
            .unwrap_or_else(|err| panic!("SPIR-V validation failed for shadowed[{idx}]: {err}"));
        assert!(
            !spv_summary.has_workgroup_memory && !spv_summary.has_control_barrier,
            "shadowed kernel {idx} should not emit workgroup tree reduction"
        );
        let mk = msl::emit_kernel(&sk.spec)
            .unwrap_or_else(|err| panic!("MSL emit failed for shadowed[{idx}]: {err}"));
        let msl_summary = msl::validate_msl(mk.source())
            .unwrap_or_else(|err| panic!("MSL validation failed for shadowed[{idx}]: {err}"));
        assert!(
            !msl_summary.is_reduction,
            "shadowed kernel {idx} must not validate as MSL reduction"
        );
    }
}

fn gpu_shadowed_sum_and_mean_match_cpu() {
    let a_data: Vec<f32> = (0..21).map(|i| (i + 1) as f32).collect();
    let a_bytes = f32_slice_to_bytes(&a_data);
    // Expected from user-defined `sum` (`999.0 + xs[0]`) and `mean` (`-50.0 + xs[6]`),
    // NOT built-in sum (`28.0, 77.0, 126.0`) or mean (`4.0, 11.0, 18.0`).
    let exp_sum = [1000.0f32, 1007.0, 1014.0];
    let exp_mean = [-43.0f32, -36.0, -29.0];

    if let Some(mut ctx) = VulkanContext::new() {
        let kernels = emit_gpu_kernels(SHADOWED_REDUCTION_KERNELS.as_bytes())
            .unwrap_or_else(|e| panic!("{e:?}"));
        let out_sum = ctx
            .run_kernel(&kernels[0], &[&a_bytes])
            .expect("vk shadowed sum");
        assert_close(&bytes_to_f32_vec(&out_sum), &exp_sum, 1e-4, "vk shadowed sum");
        let out_mean = ctx
            .run_kernel(&kernels[1], &[&a_bytes])
            .expect("vk shadowed mean");
        assert_close(
            &bytes_to_f32_vec(&out_mean),
            &exp_mean,
            1e-4,
            "vk shadowed mean",
        );
    }

    if let Some(mut ctx) = MetalContext::new() {
        let kernels = emit_gpu_msl_kernels(SHADOWED_REDUCTION_KERNELS.as_bytes())
            .unwrap_or_else(|e| panic!("{e:?}"));
        let out_sum = ctx
            .run_kernel(&kernels[0], &[&a_bytes])
            .expect("mtl shadowed sum");
        assert_close(
            &bytes_to_f32_vec(&out_sum),
            &exp_sum,
            1e-4,
            "mtl shadowed sum",
        );
        let out_mean = ctx
            .run_kernel(&kernels[1], &[&a_bytes])
            .expect("mtl shadowed mean");
        assert_close(
            &bytes_to_f32_vec(&out_mean),
            &exp_mean,
            1e-4,
            "mtl shadowed mean",
        );
    }

    let Some(host) = Target::host() else {
        return;
    };
    let parity_src = r#"use std.console (Console, print)
use std.float (abs)
use std.gpu

fn sum(xs: [7]f32) -> f32 {
  999.0 + xs[0]
}

fn mean(xs: [7]f32) -> f32 {
  -50.0 + xs[6]
}

fn run_shadowed(a: [3, 7]f32) -> [6]f32 <Gpu> {
  with device(gpu)
  s = for k { sum(for i { a[k, i] }) }
  m = for k { mean(for i { a[k, i] }) }
  [s[0], s[1], s[2], m[0], m[1], m[2]]
}

fn run_shadowed_cpu(a: [3, 7]f32) -> [6]f32 {
  with gpu.cpu()
  run_shadowed(a)
}

fn main() <Gpu, Console, Alloc> {
  a: [3, 7]f32 = for k, i { float(k * 7 + i + 1) }
  cpu_out = run_shadowed_cpu(a)
  if gpu.available() {
    gpu_out = run_shadowed(a)
    mut max_diff: f32 = 0.0
    loop i in 0..6 {
      diff = abs(gpu_out[i] - cpu_out[i])
      if diff > max_diff {
        max_diff = diff
      }
    }
    if max_diff > 0.001 or abs(gpu_out[0] - 1000.0) > 0.001 or abs(gpu_out[3] + 43.0) > 0.001 {
      print("FAIL {gpu_out[0]} {gpu_out[3]} {max_diff}")
    } else {
      print("OK")
    }
  } else {
    if abs(cpu_out[0] - 1000.0) > 0.001 or abs(cpu_out[3] + 43.0) > 0.001 {
      print("FAIL {cpu_out[0]} {cpu_out[3]}")
    } else {
      print("OK")
    }
  }
}
"#;
    let dir = crate::scratch::path("gpu_shadowed_reduction_build");
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let bin = dir.join(host.executable_name("gpu_shadowed_red"));
    let bytes =
        compile(parity_src.as_bytes(), host).unwrap_or_else(|e| panic!("compile shadowed: {e:?}"));
    crate::executable::write(&bin, &bytes);
    let mut cmd = std::process::Command::new(&bin);
    let out = crate::clock::output_within(&mut cmd, true).expect("run shadowed exe");
    assert!(
        out.status.success(),
        "shadowed standalone executable failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("OK") && !stdout.contains("FAIL"),
        "unexpected shadowed output: {stdout}"
    );
}

