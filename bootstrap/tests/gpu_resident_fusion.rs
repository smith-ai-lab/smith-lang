//! Tests for GPU-resident intermediate buffers (`OUT_RESIDENT` / `BINDING_RESIDENT`)
//! and elementwise `for` chain kernel fusion inside `with device(gpu)`.

use std::collections::HashMap;

use smith::target::Target;
use smith::{compile, emit_gpu_kernels, emit_gpu_msl_kernels, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "resident_gpu_intermediates_eliminate_mid_block_downloads",
        resident_gpu_intermediates_eliminate_mid_block_downloads,
    ),
    (
        "elementwise_for_chain_fusion_reduces_dispatches_and_matches_cpu",
        elementwise_for_chain_fusion_reduces_dispatches_and_matches_cpu,
    ),
    (
        "pc_settle_gpu_ir_uses_resident_intermediates_and_fusion",
        pc_settle_gpu_ir_uses_resident_intermediates_and_fusion,
    ),
    (
        "fusion_and_residency_soundness_regressions",
        fusion_and_residency_soundness_regressions,
    ),
    (
        "gpu_kernel_dedup_target_stripping_and_batched_residency",
        gpu_kernel_dedup_target_stripping_and_batched_residency,
    ),
    (
        "transformer_titans_gpu_combined_msl_and_resident_ir",
        transformer_titans_gpu_combined_msl_and_resident_ir,
    ),
];

pub const MACHINE: &[Test] = &[(
    "native_gpu_resident_and_fused_kernels_match_cpu",
    native_gpu_resident_and_fused_kernels_match_cpu,
)];

#[derive(Default, Debug)]
struct GpuIrCounts {
    dispatches: usize,
    inline_dispatches: usize,
    resident_dispatches: usize,
    uploads: usize,
    downloads: usize,
    free_after_downloads: usize,
    frees: usize,
}

fn count_gpu_ops(prog: &scalar::Program) -> GpuIrCounts {
    let mut counts = GpuIrCounts::default();
    for func in &prog.functions {
        if func.name.starts_with('<') {
            continue;
        }
        let mut const_ints = HashMap::new();
        for blk in &func.blocks {
            for ins in &blk.instructions {
                if let scalar::Op::Constant(scalar::Constant::Int(v)) = ins.op
                    && let Some(&r) = ins.results.first()
                {
                    const_ints.insert(r, v);
                }
            }
        }
        for blk in &func.blocks {
            for ins in &blk.instructions {
                if let scalar::Op::Call { function, args } = &ins.op {
                    match prog.functions[*function].name.as_str() {
                        "<gpu_dispatch>" => {
                            counts.dispatches += 1;
                            let omode_val = args.len().checked_sub(3).and_then(|i| args.get(i));
                            if omode_val
                                .and_then(|v| const_ints.get(v))
                                .is_some_and(|&m| m == 1)
                            {
                                counts.resident_dispatches += 1;
                            } else {
                                counts.inline_dispatches += 1;
                            }
                        }
                        "<gpu_upload>" => counts.uploads += 1,
                        "<gpu_download>" => {
                            counts.downloads += 1;
                            if args
                                .last()
                                .and_then(|v| const_ints.get(v))
                                .is_some_and(|&f| f == 1)
                            {
                                counts.free_after_downloads += 1;
                            }
                        }
                        "<gpu_free>" => counts.frees += 1,
                        _ => {}
                    }
                }
            }
        }
    }
    counts
}

const RESIDENT_AND_FUSED_PROGRAM: &str = r#"use std.console (Console, print)
use std.gpu

fn sub_vec(a: [4]f32, b: [4]f32) -> [4]f32 {
  for i { a[i] - b[i] }
}

fn fused_1d_chain(x: [4]f32, y: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  a = for i { x[i] + y[i] }
  b = for i { a[i] * 2.0 - 1.0 }
  for i { b[i] * b[i] + 0.5 }
}

fn fused_2d_renamed_and_mean(m: [2, 3]f32) -> f32 <Gpu> {
  with device(gpu)
  s = for r, c { m[r, c] * 2.0 }
  t = for i, j { s[i, j] + 1.0 }
  mean(for p, q { t[p, q] * t[p, q] })
}

fn fused_3d_chain(a: [2, 2, 2]f32) -> [2, 2, 2]f32 <Gpu> {
  with device(gpu)
  b = for i, j, k { a[i, j, k] + 1.0 }
  for i, j, k { b[i, j, k] * 3.0 }
}

fn resident_diamond_and_helper(x: [4]f32, y: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  diff = sub_vec(x, y)
  p = for i { diff[i] + 2.0 }
  q = for i { diff[i] * 3.0 }
  for i { p[i] + q[i] }
}

fn resident_loop_with_break(x: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  mut cur = x
  loop step in 0..4 {
    scaled = for i { cur[i] * 0.5 }
    next = for i { scaled[i] + 1.0 }
    cur = next
    if step == 2 {
      break
    }
  }
  cur
}

fn non_fused_transpose(m: [2, 2]f32) -> [2, 2]f32 <Gpu> {
  with device(gpu)
  a = for i, j { m[i, j] + 1.0 }
  for i, j { a[j, i] * 2.0 }
}

fn non_fused_mutation_barrier(x: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  mut k: f32 = 2.0
  a = for i { x[i] * k }
  k = 10.0
  for i { a[i] + k }
}

fn bump_elem(v: mut f32) {
  v = v + 10.0
}

fn loop_indexing_in_consumer(x: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  a = for i { x[i] + 1.0 }
  for i {
    mut acc: f32 = 0.0
    loop j in 0..4 {
      acc = acc + a[j]
    }
    acc + a[i]
  }
}

fn transitive_mut_barrier(x: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  mut k: f32 = 2.0
  a = for i { x[i] * k }
  b = for i { a[i] + 1.0 }
  k = 10.0
  for i { b[i] + k }
}

fn mut_index_arg_barrier(x: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  mut s = x
  a = for i { s[i] * 2.0 }
  bump_elem(mut s[0])
  for i { a[i] + s[i] }
}

fn cpu_read_of_resident_binding(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  a = for i { x[i] + 1.0 }
  b = for i { a[i] * 2.0 }
  c = for i { a[i] + 3.0 }
  a[0] + b[0] + c[0]
}

fn outer_mut_updated_in_loop_and_if(x: [4]f32, cond: bool) -> [4]f32 <Gpu> {
  with device(gpu)
  mut acc = for i { x[i] + 1.0 }
  loop _ in 0..2 {
    acc = for i { acc[i] + 1.0 }
    _ = for i { acc[i] * 2.0 }
  }
  if cond {
    acc = for i { acc[i] * 3.0 }
    _ = for i { acc[i] + 1.0 }
  }
  acc
}

struct OptPair {
  a: Option[[4]f32]
  b: [4]f32
}

fn coerced_gpu_bindings_and_struct_fields(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  opt_s: Option[f32] = sum(for i { x[i] + 1.0 })
  p1 = OptPair(
    a: for i { x[i] * 2.0 },
    b: for i { x[i] + 3.0 },
  )
  r = for i { x[i] * 2.0 }
  p2 = OptPair(
    a: r,
    b: for i { r[i] + 3.0 },
  )
  v1 = match opt_s {
    .some(v) { v }
    .none { 0.0 }
  }
  v2 = match p1.a {
    .some(arr) { arr[0] + arr[3] }
    .none { 0.0 }
  }
  v3 = match p2.a {
    .some(arr) { arr[0] + arr[3] }
    .none { 0.0 }
  }
  v1 + v2 + p1.b[0] + v3 + p2.b[0]
}

fn loop_carried_gpu_mut(x: [4]f32, steps: Nat) -> [4]f32 <Gpu> {
  with device(gpu)
  x0 = for i { x[i] * 2.0 }
  mut cur = x0
  loop _ in 0..steps {
    cur = for i { cur[i] + 1.0 }
  }
  for i { cur[i] + x0[i] }
}

fn block_return_loop_carried_gpu_mut(x: [4]f32, steps: Nat) -> (f32, f32) <Gpu> {
  with device(gpu)
  res = match () {
    _ {
      mut cur = for i { x[i] + 1.0 }
      loop _ in 0..steps {
        cur = for i { cur[i] + 1.0 }
      }
      cur
    }
  }
  doubled = for i { res[i] * 2.0 }
  (doubled[0] + res[0], doubled[3] + res[3])
}

fn loop_carried_alias_escape_in_match(x: [4]f32) -> (f32, f32) <Gpu> {
  with device(gpu)
  mut cur = for i { x[i] + 1.0 }
  mut acc0: f32 = 0.0
  mut acc3: f32 = 0.0
  loop _ in 0..3 {
    snap = match () {
      _ {
        alias = cur
        z = alias
        z
      }
    }
    cur = for i { cur[i] * 2.0 }
    acc0 = acc0 + snap[0]
    acc3 = acc3 + snap[3]
  }
  (acc0 + cur[0], acc3 + cur[3])
}

fn run_all() <Gpu, Console, Alloc> {
  x: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  y: [4]f32 = [0.5, -1.0, 1.5, 2.0]
  c1 = fused_1d_chain(x, y)
  m23: [2, 3]f32 = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]
  m_val = fused_2d_renamed_and_mean(m23)
  a3: [2, 2, 2]f32 = [[[1.0, 2.0], [3.0, 4.0]], [[5.0, 6.0], [7.0, 8.0]]]
  c3 = fused_3d_chain(a3)
  rd = resident_diamond_and_helper(x, y)
  rl = resident_loop_with_break(x)
  m22: [2, 2]f32 = [[1.0, 2.0], [3.0, 4.0]]
  tr = non_fused_transpose(m22)
  mb = non_fused_mutation_barrier(x)
  li = loop_indexing_in_consumer(x)
  tm = transitive_mut_barrier(x)
  mi = mut_index_arg_barrier(x)
  lc = cpu_read_of_resident_binding(x)
  om = outer_mut_updated_in_loop_and_if(x, true)
  cg = coerced_gpu_bindings_and_struct_fields(x)
  lm0 = loop_carried_gpu_mut(x, 0)
  lm3 = loop_carried_gpu_mut(x, 3)
  (br0_a, br0_b) = block_return_loop_carried_gpu_mut(x, 0)
  (br3_a, br3_b) = block_return_loop_carried_gpu_mut(x, 3)
  (ae_a, ae_b) = loop_carried_alias_escape_in_match(x)
  print("{c1[0]} {c1[3]}")
  print("{m_val}")
  print("{c3[0, 0, 0]} {c3[1, 1, 1]}")
  print("{rd[0]} {rd[3]}")
  print("{rl[0]} {rl[3]}")
  print("{tr[0, 1]} {tr[1, 0]}")
  print("{mb[0]} {mb[3]}")
  print("{li[0]} {li[3]}")
  print("{tm[0]} {tm[3]}")
  print("{mi[0]} {mi[3]}")
  print("{lc}")
  print("{om[0]} {om[3]}")
  print("{cg}")
  print("{lm0[0]} {lm0[3]} {lm3[0]} {lm3[3]}")
  print("{br0_a} {br0_b} {br3_a} {br3_b}")
  print("{ae_a} {ae_b}")
}

fn main() <Gpu, Console, Alloc> {
  if gpu.available() {
    run_all()
  } else {
    with gpu.cpu()
    run_all()
  }
}
"#;

fn resident_gpu_intermediates_eliminate_mid_block_downloads() {
    let diamond_src = r#"use std.gpu

fn sub_vec(a: [4]f32, b: [4]f32) -> [4]f32 {
  for i { a[i] - b[i] }
}

fn run(x: [4]f32, y: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  diff = sub_vec(x, y)
  p = for i { diff[i] + 2.0 }
  q = for i { diff[i] * 3.0 }
  res = for i { p[i] + q[i] }
  res[0]
}

fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0], [0.5, 1.5, 2.5, 3.5])
}
"#;
    let prog = lower(diamond_src.as_bytes()).expect("lower diamond");
    let counts = count_gpu_ops(&prog);
    // `diff` stays OUT_RESIDENT (1 resident dispatch), `p` and `q` both fuse
    // into `res` (1 inline dispatch), zero mid-block GpuDownloads, and `diff`
    // is freed at block exit!
    assert_eq!(
        counts.dispatches, 2,
        "expected 2 dispatches (1 resident `diff`, 1 fused `res`), got {counts:?}"
    );
    assert_eq!(
        counts.resident_dispatches, 1,
        "expected `diff` to stay GPU-resident, got {counts:?}"
    );
    assert_eq!(
        counts.downloads, 0,
        "expected zero mid-block GpuDownload calls, got {counts:?}"
    );
    assert_eq!(
        counts.frees, 1,
        "expected 1 GpuFree for resident intermediate `diff`, got {counts:?}"
    );

    // Must compile cleanly for every target in Target::ALL.
    for &target in Target::ALL {
        let bin = compile(RESIDENT_AND_FUSED_PROGRAM.as_bytes(), target)
            .unwrap_or_else(|e| panic!("compile failed for {}: {e:?}", target.name()));
        assert!(!bin.is_empty());
    }
}

fn elementwise_for_chain_fusion_reduces_dispatches_and_matches_cpu() {
    let check_kernel_count = |label: &str, src: &str, expected: usize| {
        let spirv = emit_gpu_kernels(src.as_bytes())
            .unwrap_or_else(|e| panic!("{label}: spirv failed: {e:?}"));
        let msl = emit_gpu_msl_kernels(src.as_bytes())
            .unwrap_or_else(|e| panic!("{label}: msl failed: {e:?}"));
        assert_eq!(
            spirv.len(),
            expected,
            "{label}: expected {expected} SPIR-V kernel(s), got {}",
            spirv.len()
        );
        assert_eq!(
            msl.len(),
            expected,
            "{label}: expected {expected} MSL kernel(s), got {}",
            msl.len()
        );
    };

    check_kernel_count(
        "1d_3stage_chain",
        r#"use std.gpu
fn run(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  a = for i { x[i] + 1.0 }
  b = for i { a[i] * 2.0 }
  c = for i { b[i] * b[i] - 3.0 }
  c[0]
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0])
}
"#,
        1,
    );

    check_kernel_count(
        "2d_renamed_and_mean",
        r#"use std.gpu
fn run(m: [2, 3]f32) -> f32 <Gpu> {
  with device(gpu)
  s = for r, c { m[r, c] * 2.0 }
  t = for i, j { s[i, j] + 1.0 }
  mean(for p, q { t[p, q] * t[p, q] })
}
fn main() <Gpu> {
  _ = run([[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]])
}
"#,
        1,
    );

    check_kernel_count(
        "3d_chain",
        r#"use std.gpu
fn run(a: [2, 2, 2]f32) -> f32 <Gpu> {
  with device(gpu)
  b = for i, j, k { a[i, j, k] + 1.0 }
  c = for i, j, k { b[i, j, k] * 3.0 }
  c[0, 0, 0]
}
fn main() <Gpu> {
  _ = run([[[1.0, 2.0], [3.0, 4.0]], [[5.0, 6.0], [7.0, 8.0]]])
}
"#,
        1,
    );

    // Transpose reads `a[j, i]` (not `a[i, j]`): must NOT fuse, must emit 2 kernels
    // with `a` kept GPU-resident.
    let transpose_src = r#"use std.gpu
fn run(m: [2, 2]f32) -> f32 <Gpu> {
  with device(gpu)
  a = for i, j { m[i, j] + 1.0 }
  b = for i, j { a[j, i] * 2.0 }
  b[0, 0]
}
fn main() <Gpu> {
  _ = run([[1.0, 2.0], [3.0, 4.0]])
}
"#;
    check_kernel_count("non_fused_transpose", transpose_src, 2);
    let tr_counts = count_gpu_ops(&lower(transpose_src.as_bytes()).expect("lower transpose"));
    assert_eq!(tr_counts.resident_dispatches, 1);
    assert_eq!(tr_counts.downloads, 0);

    // Mutation of captured scalar `k` between producer and consumer: must NOT fuse.
    let barrier_src = r#"use std.gpu
fn run(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  mut k: f32 = 2.0
  a = for i { x[i] * k }
  k = 10.0
  b = for i { a[i] + k }
  b[0]
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0])
}
"#;
    check_kernel_count("mutation_barrier", barrier_src, 2);
    let mb_counts = count_gpu_ops(&lower(barrier_src.as_bytes()).expect("lower barrier"));
    assert_eq!(mb_counts.resident_dispatches, 1);
    assert_eq!(mb_counts.downloads, 0);
}

fn count_unique_gpu_blobs(prog: &scalar::Program) -> usize {
    let mut blobs = std::collections::HashSet::new();
    let Some(disp_fn) = prog
        .functions
        .iter()
        .position(|f| f.name == "<gpu_dispatch>")
    else {
        return 0;
    };
    for func in &prog.functions {
        if func.name.starts_with('<') {
            continue;
        }
        let mut data_consts = HashMap::new();
        for blk in &func.blocks {
            for ins in &blk.instructions {
                if let scalar::Op::Constant(scalar::Constant::Data(d)) = ins.op
                    && let Some(&r) = ins.results.first()
                {
                    data_consts.insert(r, d);
                }
            }
        }
        for blk in &func.blocks {
            for ins in &blk.instructions {
                if let scalar::Op::Call { function, args } = &ins.op
                    && *function == disp_fn
                {
                    for arg in args {
                        if let Some(&d) = data_consts.get(arg) {
                            blobs.insert(d);
                        }
                    }
                }
            }
        }
    }
    blobs.len()
}

fn pc_settle_gpu_ir_uses_resident_intermediates_and_fusion() {
    let source =
        std::fs::read("../measure/ml/smith/pc_settle_gpu.smith").expect("read pc_settle_gpu.smith");
    let prog = lower(&source).expect("lower pc_settle_gpu.smith");
    let counts = count_gpu_ops(&prog);
    assert!(
        counts.resident_dispatches >= 20,
        "expected pc_settle_gpu to keep multi-kernel intermediates resident, got {counts:?}"
    );
    assert!(
        counts.inline_dispatches <= 7,
        "expected pc_settle_gpu to minimize inline GPU-CPU sync dispatches, got {counts:?}"
    );
    assert!(
        counts.frees + counts.free_after_downloads >= counts.resident_dispatches,
        "expected every resident intermediate to be freed, got {counts:?}"
    );
    let unique_blobs = count_unique_gpu_blobs(&prog);
    assert!(
        unique_blobs < counts.dispatches,
        "expected identical GPU kernels in pc_settle_gpu to deduplicate (unique={unique_blobs}, dispatches={})",
        counts.dispatches
    );
}

fn gpu_kernel_dedup_target_stripping_and_batched_residency() {
    let src = r#"use std.gpu

struct Pair {
  a: [4]f32
  b: [4]f32
}

fn run(x: [4]f32, y: [4]f32) -> (Pair, f32) <Gpu> {
  with device(gpu)
  // Two identical kernels over different inputs: must deduplicate to 1 blob.
  p1 = for i { x[i] * 2.0 + 1.0 }
  p2 = for i { y[i] * 2.0 + 1.0 }
  // Straight-line mut accumulator: must stay GPU-resident across overwrite.
  mut acc = for i { p1[i] + p2[i] }
  acc = for i { acc[i] + x[i] }
  // Struct constructor with two `for` fields: both batch before downloading.
  pair = Pair(
    a: for i { acc[i] + 1.0 },
    b: for i { acc[i] - 1.0 },
  )
  // Two consecutive scalar reductions: first stays OUT_RESIDENT so both batch.
  s1 = sum(for i { p1[i] * p1[i] })
  s2 = sum(for i { p2[i] * p2[i] })
  (pair, s1 + s2)
}

fn main() <Gpu> {
  with gpu.cpu()
  _ = run([1.0, 2.0, 3.0, 4.0], [0.5, 1.5, 2.5, 3.5])
}
"#;
    let prog = lower(src.as_bytes()).expect("lower dedup/residency program");
    let counts = count_gpu_ops(&prog);
    assert!(
        counts.resident_dispatches >= 7,
        "expected p1, p2, mut acc (x2), Pair fields (x2), and s1 to be OUT_RESIDENT, got {counts:?}"
    );
    assert_eq!(
        counts.inline_dispatches, 1,
        "expected only final reduction s2 to flush inline, got {counts:?}"
    );
    assert!(
        counts.frees + counts.free_after_downloads >= counts.resident_dispatches,
        "expected every resident buffer to be freed, got {counts:?}"
    );
    let unique_blobs = count_unique_gpu_blobs(&prog);
    assert!(
        unique_blobs < counts.dispatches,
        "expected identical kernels p1 and p2 to share one shader blob (unique={unique_blobs}, dispatches={})",
        counts.dispatches
    );

    // Verify target-specific shader stripping across all native targets:
    // - Apple targets strip SPIR-V magic (0x07230203 LE) and retain MSL
    // - Vulkan targets strip MSL (`#include <metal_stdlib>`) and retain SPIR-V
    let spirv_magic: &[u8] = &[0x03, 0x02, 0x23, 0x07];
    let msl_header: &[u8] = b"#include <metal_stdlib>";
    for &target in Target::ALL {
        let bin = compile(src.as_bytes(), target)
            .unwrap_or_else(|e| panic!("compile failed for {}: {e:?}", target.name()));
        let has_spirv = bin.windows(spirv_magic.len()).any(|w| w == spirv_magic);
        let msl_header_count = bin
            .windows(msl_header.len())
            .filter(|w| *w == msl_header)
            .count();
        if target.name().starts_with("macos") {
            assert!(
                !has_spirv,
                "{}: binary must strip unused SPIR-V shader blobs",
                target.name()
            );
            assert_eq!(
                msl_header_count,
                1,
                "{}: binary must combine all unique MSL compute kernels into one library",
                target.name()
            );
        } else if target.is_machine_code() && !target.is_freestanding() {
            assert_eq!(
                msl_header_count,
                0,
                "{}: binary must strip unused MSL shader blobs",
                target.name()
            );
            assert!(
                has_spirv,
                "{}: binary must retain SPIR-V shader blobs",
                target.name()
            );
        }
    }
}

fn transformer_titans_gpu_combined_msl_and_resident_ir() {
    let source = std::fs::read("../measure/ml/smith/transformer_titans_gpu.smith")
        .expect("read transformer_titans_gpu.smith");
    let prog = lower(&source).expect("lower transformer_titans_gpu.smith");
    let counts = count_gpu_ops(&prog);
    assert!(
        counts.resident_dispatches >= 115,
        "expected transformer_titans_gpu to keep forward/NS intermediates resident (after fusion), got {counts:?}"
    );
    assert!(
        counts.inline_dispatches <= 27,
        "expected transformer_titans_gpu to eliminate mid-step OUT_INLINE syncs, got {counts:?}"
    );
    assert!(
        counts.downloads <= 69,
        "expected transformer_titans_gpu to eliminate muon.step Newton-Schulz DOWNLOAD syncs, got {counts:?}"
    );
    assert!(
        counts.frees + counts.free_after_downloads >= counts.resident_dispatches,
        "expected every resident intermediate to be freed, got {counts:?}"
    );

    // Verify zero mid-step `<gpu_download>` flushes between dispatches in `main.train_step_gpu`
    // (previously 14 static / 28 dynamic flushes inside `muon.step`'s Newton-Schulz loops).
    let disp_fn = prog
        .functions
        .iter()
        .position(|f| f.name == "<gpu_dispatch>")
        .expect("<gpu_dispatch>");
    let dl_fn = prog
        .functions
        .iter()
        .position(|f| f.name == "<gpu_download>")
        .expect("<gpu_download>");
    let train_step = prog
        .functions
        .iter()
        .find(|f| f.name == "main.train_step_gpu")
        .expect("main.train_step_gpu");
    let mut const_ints = HashMap::new();
    for blk in &train_step.blocks {
        for ins in &blk.instructions {
            if let scalar::Op::Constant(scalar::Constant::Int(v)) = ins.op
                && let Some(&r) = ins.results.first()
            {
                const_ints.insert(r, v);
            }
        }
    }
    let mut batch_open = false;
    let mut download_flushes = 0usize;
    for blk in &train_step.blocks {
        for ins in &blk.instructions {
            if let scalar::Op::Call { function, args } = &ins.op {
                if *function == disp_fn {
                    let omode = args
                        .len()
                        .checked_sub(3)
                        .and_then(|i| args.get(i))
                        .and_then(|v| const_ints.get(v))
                        .copied();
                    batch_open = omode == Some(1);
                } else if *function == dl_fn && batch_open {
                    download_flushes += 1;
                    batch_open = false;
                }
            }
        }
    }
    assert_eq!(
        download_flushes, 0,
        "expected zero mid-step GpuDownload flushes in main.train_step_gpu, got {download_flushes}"
    );

    let spirv_magic: &[u8] = &[0x03, 0x02, 0x23, 0x07];
    let msl_header: &[u8] = b"#include <metal_stdlib>";
    let apple_target = Target::ALL
        .iter()
        .copied()
        .find(|t| t.name().starts_with("macos"))
        .expect("Apple target in Target::ALL");
    let bin = apple_target.emit(&prog);
    assert!(
        !bin.windows(spirv_magic.len()).any(|w| w == spirv_magic),
        "{}: binary must strip SPIR-V blobs",
        apple_target.name()
    );
    assert_eq!(
        bin.windows(msl_header.len())
            .filter(|w| *w == msl_header)
            .count(),
        1,
        "{}: binary must emit exactly one combined MSL library",
        apple_target.name()
    );

    // `store_bytes` lowers Metal selector strings as 64-bit integer chunks in `<gpu_init>`.
    let set_bytes_chunk = u64::from_le_bytes(*b"setBytes");
    let unretained_chunk = u64::from_le_bytes(*b"hUnretai");
    let has_const = |want: u64| {
        prog.functions.iter().any(|f| {
            f.name.starts_with("<gpu_")
                && f.blocks.iter().any(|b| {
                    b.instructions.iter().any(|ins| {
                        matches!(
                            ins.op,
                            scalar::Op::Constant(scalar::Constant::Int(v)) if v == want
                        )
                    })
                })
        })
    };
    assert!(
        has_const(set_bytes_chunk),
        "GPU runtime must bind small inline Metal inputs via setBytes:length:atIndex:"
    );
    assert!(
        has_const(unretained_chunk),
        "GPU runtime must use commandBufferWithUnretainedReferences"
    );
}

fn fusion_and_residency_soundness_regressions() {
    let check_kernel_count = |label: &str, src: &str, expected: usize| {
        let spirv = emit_gpu_kernels(src.as_bytes())
            .unwrap_or_else(|e| panic!("{label}: spirv failed: {e:?}"));
        let msl = emit_gpu_msl_kernels(src.as_bytes())
            .unwrap_or_else(|e| panic!("{label}: msl failed: {e:?}"));
        assert_eq!(
            spirv.len(),
            expected,
            "{label}: expected {expected} SPIR-V kernel(s), got {}",
            spirv.len()
        );
        assert_eq!(
            msl.len(),
            expected,
            "{label}: expected {expected} MSL kernel(s), got {}",
            msl.len()
        );
    };

    // 1. Expr::Loop indexing `a[j]` inside consumer `for i`: must NOT fuse.
    check_kernel_count(
        "loop_indexing_in_consumer",
        r#"use std.gpu
fn run(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  a = for i { x[i] + 1.0 }
  b = for i {
    mut acc: f32 = 0.0
    loop j in 0..4 {
      acc = acc + a[j]
    }
    acc + a[i]
  }
  b[0]
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0])
}
"#,
        2,
    );

    // 2. Transitive mutation barrier `a = for { x[i] * k }; b = for { a[i] + 1 }; k = 10; for { b[i] + k }`:
    // `a` fuses into `b`, but `b` must NOT fuse across `k = 10.0`.
    check_kernel_count(
        "transitive_mut_barrier",
        r#"use std.gpu
fn run(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  mut k: f32 = 2.0
  a = for i { x[i] * k }
  b = for i { a[i] + 1.0 }
  k = 10.0
  c = for i { b[i] + k }
  c[0]
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0])
}
"#,
        2,
    );

    // 3. `mut arr[k]` argument between producer and consumer: must NOT fuse.
    check_kernel_count(
        "mut_index_arg_barrier",
        r#"use std.gpu
fn bump_elem(v: mut f32) {
  v = v + 10.0
}
fn run(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  mut s = x
  a = for i { s[i] * 2.0 }
  bump_elem(mut s[0])
  b = for i { a[i] + s[i] }
  b[0]
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0])
}
"#,
        2,
    );

    // 4. Nested 1-statement GPU helpers lower cleanly with active-helper tracking.
    let nested_helpers_src = r#"use std.gpu
fn h2(x: [4]f32) -> [4]f32 {
  for i { x[i] + 1.0 }
}
fn h1(x: [4]f32) -> f32 {
  0.5 * sum(h2(x))
}
fn run(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  h1(x)
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0])
}
"#;
    let _ = lower(nested_helpers_src.as_bytes()).expect("nested GPU helpers must lower");

    // 5. A GPU `for` binding with multiple CPU reads stays GPU-resident and
    //    caches its CPU download in `out.gpu_downloaded` so it is downloaded
    //    only once (never twice).
    let multi_cpu_read_src = r#"use std.gpu
fn run(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  a = for i { x[i] + 1.0 }
  b = for i { a[i] * 2.0 }
  c = for i { a[i] + 3.0 }
  a[0] + a[3] + b[0] + c[0]
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0])
}
"#;
    let mc_counts = count_gpu_ops(&lower(multi_cpu_read_src.as_bytes()).expect("lower multi cpu"));
    assert_eq!(
        mc_counts.resident_dispatches, 2,
        "both `a` and `b` should stay GPU-resident to batch with `c`, got {mc_counts:?}"
    );
    assert_eq!(
        mc_counts.downloads, 2,
        "cached download must download `a` once (not twice) plus `b` once, got {mc_counts:?}"
    );

    // 5b. Counted loop carrying a GPU-resident `mut` matrix keeps both initial
    //     value and loop-body update `OUT_RESIDENT` with zero mid-loop syncs.
    let loop_carried_src = r#"use std.gpu
fn run(x: [8, 8]f32, steps: Nat) -> [8, 8]f32 <Gpu> {
  with device(gpu)
  x0 = for i, j { x[i, j] * 2.0 }
  mut cur = x0
  loop _ in 0..steps {
    cur = for i, j { cur[i, j] + 1.0 }
  }
  for i, j { cur[i, j] + x0[i, j] }
}
fn main() <Gpu, Alloc> {
  m: [8, 8]f32 = for i, j { float(i + j) }
  _ = run(m, 3)
}
"#;
    let lc_mut_counts =
        count_gpu_ops(&lower(loop_carried_src.as_bytes()).expect("lower loop carried mut"));
    assert_eq!(
        lc_mut_counts.resident_dispatches, 2,
        "both `x0` and loop-carried `cur` must use OUT_RESIDENT, got {lc_mut_counts:?}"
    );
    assert_eq!(
        lc_mut_counts.inline_dispatches, 1,
        "only the final return kernel should flush inline, got {lc_mut_counts:?}"
    );
    assert_eq!(
        lc_mut_counts.frees, 3,
        "expected exactly 3 GpuFree sites (loop-prev, loop-final, x0) with no double-free, got {lc_mut_counts:?}"
    );

    // 5c. Small homed (`[4]f32`) loop-carried `mut` array must also carry its
    //     GPU handle across the loop with no stale handle or double-free.
    let loop_carried_homed_src = r#"use std.gpu
fn run(x: [4]f32, steps: Nat) -> [4]f32 <Gpu> {
  with device(gpu)
  x0 = for i { x[i] * 2.0 }
  mut cur = x0
  loop _ in 0..steps {
    cur = for i { cur[i] + 1.0 }
  }
  for i { cur[i] + x0[i] }
}
fn main() <Gpu, Alloc> {
  _ = run([1.0, 2.0, 3.0, 4.0], 3)
}
"#;
    let lc_homed_counts = count_gpu_ops(
        &lower(loop_carried_homed_src.as_bytes()).expect("lower homed loop carried mut"),
    );
    assert_eq!(
        lc_homed_counts.resident_dispatches, 2,
        "homed `x0` and loop-carried `cur` must use OUT_RESIDENT, got {lc_homed_counts:?}"
    );
    assert_eq!(
        lc_homed_counts.inline_dispatches, 1,
        "only the final return kernel should flush inline for homed loop-carried mut, got {lc_homed_counts:?}"
    );
    assert_eq!(
        lc_homed_counts.frees, 3,
        "expected exactly 3 GpuFree sites (loop-prev, loop-final, x0) for homed mut, got {lc_homed_counts:?}"
    );

    // 6. Outer `mut` GPU array assigned inside `loop`/`if` must NOT become
    //    `OUT_RESIDENT` (otherwise the inner block frees its handle and leaves
    //    dummy zeros in the outer `mut` variable).
    let outer_mut_src = r#"use std.gpu
fn run(x: [4]f32, cond: bool) -> [4]f32 <Gpu> {
  with device(gpu)
  mut acc = for i { x[i] + 1.0 }
  loop _ in 0..2 {
    acc = for i { acc[i] + 1.0 }
    _ = for i { acc[i] * 2.0 }
  }
  if cond {
    acc = for i { acc[i] * 3.0 }
    _ = for i { acc[i] + 1.0 }
  }
  acc
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0], true)
}
"#;
    let om_counts = count_gpu_ops(&lower(outer_mut_src.as_bytes()).expect("lower outer mut"));
    assert_eq!(
        om_counts.resident_dispatches, 0,
        "outer `mut` updated inside `loop`/`if` must not use OUT_RESIDENT, got {om_counts:?}"
    );

    // 7. Indexed `mut` call argument (`bump(mut acc[0])`) must disable `mut`
    //    GPU residency for `acc`.
    let mut_idx_res_src = r#"use std.gpu
fn bump_elem(v: mut f32) {
  v = v + 10.0
}
fn run(x: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  mut acc = for i { x[i] + 1.0 }
  bump_elem(mut acc[0])
  res = for i { acc[i] * 2.0 }
  res[0]
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0])
}
"#;
    let mi_res_counts =
        count_gpu_ops(&lower(mut_idx_res_src.as_bytes()).expect("lower mut index residency"));
    assert_eq!(
        mi_res_counts.resident_dispatches, 0,
        "`mut` array passed via `mut acc[0]` must not stay OUT_RESIDENT, got {mi_res_counts:?}"
    );

    // 8. Aliasing a loop-carried `mut` inside the loop body (`prev = cur;
    //    cur = for ...; acc = for { acc + prev }`) must stay SSA-wellformed
    //    and defer freeing the replaced handle until iteration end.
    let alias_loop_carried_src = r#"use std.gpu
fn run(x: [4]f32, steps: Nat) -> [4]f32 <Gpu> {
  with device(gpu)
  mut cur = for i { x[i] + 1.0 }
  mut acc = for i { x[i] * 0.0 }
  loop _ in 0..steps {
    prev = cur
    cur = for i { cur[i] + 1.0 }
    acc = for i { acc[i] + prev[i] }
  }
  for i { acc[i] + cur[i] }
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0], 3)
}
"#;
    let alias_lc_prog =
        lower(alias_loop_carried_src.as_bytes()).expect("lower aliased loop carried mut");
    scalar::check(&alias_lc_prog).expect("wellformed aliased loop carried mut");
    let alias_lc_counts = count_gpu_ops(&alias_lc_prog);
    assert!(
        alias_lc_counts.resident_dispatches >= 2 && alias_lc_counts.frees >= 2,
        "aliased loop-carried mut should keep GPU residency with deferred frees, got {alias_lc_counts:?}"
    );

    // 9. `if`-wrapped loop and nested loop mutating a `mut` GPU variable must
    //    NOT keep the outer `mut` GPU-resident.
    let if_loop_mut_src = r#"use std.gpu
fn run(x: [4]f32, cond: bool) -> [4]f32 <Gpu> {
  with device(gpu)
  mut cur = for i { x[i] + 1.0 }
  if cond {
    loop _ in 0..3 {
      cur = for i { cur[i] + 1.0 }
    }
  }
  for i { cur[i] * 2.0 }
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0], true)
}
"#;
    let if_loop_prog = lower(if_loop_mut_src.as_bytes()).expect("lower if-wrapped loop mut");
    scalar::check(&if_loop_prog).expect("wellformed if-wrapped loop mut");
    let if_loop_counts = count_gpu_ops(&if_loop_prog);
    assert_eq!(
        if_loop_counts.resident_dispatches, 0,
        "mut updated in if-wrapped loop must not stay OUT_RESIDENT, got {if_loop_counts:?}"
    );

    let nested_loop_mut_src = r#"use std.gpu
fn run(x: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  mut cur = for i { x[i] + 1.0 }
  loop _ in 0..2 {
    loop _ in 0..3 {
      cur = for i { cur[i] + 1.0 }
    }
  }
  for i { cur[i] * 2.0 }
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0])
}
"#;
    let nested_loop_prog = lower(nested_loop_mut_src.as_bytes()).expect("lower nested loop mut");
    scalar::check(&nested_loop_prog).expect("wellformed nested loop mut");
    let nested_loop_counts = count_gpu_ops(&nested_loop_prog);
    assert_eq!(
        nested_loop_counts.resident_dispatches, 0,
        "mut updated in nested loop must not stay OUT_RESIDENT, got {nested_loop_counts:?}"
    );

    // 10. Returning a loop-carried `mut` from a single-arm `match` with 0
    //     iterations must materialize on host so both `h_init` and `to_free`
    //     are safely freed on match-arm scope exit.
    let match_zero_iter_src = r#"use std.gpu
fn run(x: [4]f32, steps: Nat) -> [4]f32 <Gpu> {
  with device(gpu)
  res = match 0 {
    _ {
      mut cur = for i { x[i] + 1.0 }
      loop _ in 0..steps {
        cur = for i { cur[i] + 1.0 }
      }
      cur
    }
  }
  for i { res[i] * 2.0 }
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0], 0)
}
"#;
    let match_zero_prog =
        lower(match_zero_iter_src.as_bytes()).expect("lower single-arm match loop carried mut");
    scalar::check(&match_zero_prog).expect("wellformed single-arm match loop carried");
    let match_zero_counts = count_gpu_ops(&match_zero_prog);
    assert!(
        match_zero_counts.downloads >= 1,
        "returning loop-carried mut from single-arm match must materialize on host, got {match_zero_counts:?}"
    );

    // 11. `gpu.run` with a conditional branch reading a resident buffer must
    //     save/restore `gpu_downloaded` across the branch block so SSA
    //     dominance holds when the buffer is read again after the branch.
    let gpu_run_branch_src = r#"use std.gpu
fn run(init: [4]f32, flag: bool) -> ([4]f32, f32) <Gpu> {
  mut buf: gpu.Buffer[[4]f32] = gpu.upload(init)
  res = gpu.run(mut buf) { w ->
    next = for i { w[i] + 1.0 }
    a = if flag { next[0] } else { 0.0 }
    b = next[1]
    (next, a + b)
  }
  (gpu.download(take buf), res)
}
fn main() <Gpu> {
  _ = run([1.0, 2.0, 3.0, 4.0], true)
}
"#;
    let gpu_run_branch_prog =
        lower(gpu_run_branch_src.as_bytes()).expect("lower gpu.run conditional branch");
    scalar::check(&gpu_run_branch_prog)
        .expect("gpu.run conditional branch reading resident buffer must be SSA-wellformed");

    // 12. Returning a loop-carried GPU `mut` variable initialized inside a
    //     `match ()` block must promote ownership on 0 iterations and preserve
    //     exact values for both `n == 0` and `n == 3` across downstream GPU
    //     ops and CPU reads.
    let block_return_zero_and_three_src = r#"use std.console (Console, print)
use std.gpu
fn run(x: [4]f32, steps: Nat) -> (f32, f32) <Gpu> {
  with device(gpu)
  res = match () {
    _ {
      mut cur = for i { x[i] + 1.0 }
      loop _ in 0..steps {
        cur = for i { cur[i] + 1.0 }
      }
      cur
    }
  }
  doubled = for i { res[i] * 2.0 }
  (doubled[0] + res[0], doubled[3] + res[3])
}
fn main() <Gpu, Console, Alloc> {
  with gpu.cpu()
  x: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  (a0, b0) = run(x, 0)
  (a3, b3) = run(x, 3)
  print("{a0} {b0} {a3} {b3}")
}
"#;
    let block_ret_prog = lower(block_return_zero_and_three_src.as_bytes())
        .expect("lower match() block return of loop-carried mut");
    scalar::check(&block_ret_prog)
        .expect("match() block return of loop-carried mut must be SSA-wellformed");
    let block_ret_eval = scalar::run(&block_ret_prog);
    assert_eq!(
        block_ret_eval.status, 0,
        "evaluator failed on block_return_loop_carried_gpu_mut"
    );
    assert_eq!(
        String::from_utf8_lossy(&block_ret_eval.stdout),
        "6.0 15.0 15.0 24.0\n"
    );

    // 13. Transitive alias of a loop-carried GPU `mut` escaping an inner
    //     `match ()` block before mutation must materialize instead of
    //     escaping a dangling GPU handle across iterations.
    let alias_escape_src = r#"use std.console (Console, print)
use std.gpu
fn run(x: [4]f32) -> (f32, f32) <Gpu> {
  with device(gpu)
  mut cur = for i { x[i] + 1.0 }
  mut acc0: f32 = 0.0
  mut acc3: f32 = 0.0
  loop _ in 0..3 {
    snap = match () {
      _ {
        alias = cur
        z = alias
        z
      }
    }
    cur = for i { cur[i] * 2.0 }
    acc0 = acc0 + snap[0]
    acc3 = acc3 + snap[3]
  }
  (acc0 + cur[0], acc3 + cur[3])
}
fn main() <Gpu, Console, Alloc> {
  with gpu.cpu()
  (a, b) = run([1.0, 2.0, 3.0, 4.0])
  print("{a} {b}")
}
"#;
    let alias_escape_prog =
        lower(alias_escape_src.as_bytes()).expect("lower loop-carried alias escape");
    scalar::check(&alias_escape_prog)
        .expect("loop-carried alias escape in match() must be SSA-wellformed");
    let alias_escape_counts = count_gpu_ops(&alias_escape_prog);
    assert!(
        alias_escape_counts.downloads >= 1,
        "escaping transitive alias of loop-carried mut must materialize on host, got {alias_escape_counts:?}"
    );
    let alias_escape_eval = scalar::run(&alias_escape_prog);
    assert_eq!(
        alias_escape_eval.status, 0,
        "evaluator failed on loop_carried_alias_escape_in_match"
    );
    assert_eq!(
        String::from_utf8_lossy(&alias_escape_eval.stdout),
        "30.0 75.0\n"
    );
}

fn native_gpu_resident_and_fused_kernels_match_cpu() {
    let Some(target) = Target::host() else {
        return;
    };

    let bytes = compile(RESIDENT_AND_FUSED_PROGRAM.as_bytes(), target).expect("compile native");
    let dir =
        std::env::temp_dir().join(format!("smith_gpu_resident_fusion_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let bin = dir.join(if cfg!(windows) {
        "resident_fusion.exe"
    } else {
        "resident_fusion"
    });
    std::fs::write(&bin, &bytes).expect("write exe");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&bin).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&bin, perms).expect("chmod");
    }

    let mut cpu_cmd = std::process::Command::new(&bin);
    cpu_cmd.env("SMITH_GPU_DISABLE", "1");
    let cpu_out = crate::clock::output_within(&mut cpu_cmd, true).expect("run cpu fallback");
    assert!(
        cpu_out.status.success(),
        "CPU fallback failed: {}",
        String::from_utf8_lossy(&cpu_out.stderr)
    );
    let cpu_stdout = String::from_utf8(cpu_out.stdout).expect("utf8");

    // Verify expected mathematical outputs on CPU fallback first.
    let lines: Vec<&str> = cpu_stdout.lines().collect();
    assert_eq!(
        lines.len(),
        16,
        "expected 16 output lines, got: {cpu_stdout}"
    );
    // c1[0] = ((1.0+0.5)*2 - 1)^2 + 0.5 = 2^2 + 0.5 = 4.5
    // c1[3] = ((4.0+2.0)*2 - 1)^2 + 0.5 = 11^2 + 0.5 = 121.5
    assert_eq!(lines[0], "4.5 121.5");
    // c3[0,0,0] = (1+1)*3 = 6.0, c3[1,1,1] = (8+1)*3 = 27.0
    assert_eq!(lines[2], "6.0 27.0");
    // rd[0]: diff[0]=0.5, p=2.5, q=1.5, p+q=4.0
    // rd[3]: diff[3]=2.0, p=4.0, q=6.0, p+q=10.0
    assert_eq!(lines[3], "4.0 10.0");
    // tr[0,1] = (m[1,0]+1)*2 = (3+1)*2 = 8.0, tr[1,0] = (m[0,1]+1)*2 = (2+1)*2 = 6.0
    assert_eq!(lines[5], "8.0 6.0");
    // mb[0] = 1*2 + 10 = 12.0, mb[3] = 4*2 + 10 = 18.0
    assert_eq!(lines[6], "12.0 18.0");
    // li[0] = sum([2,3,4,5]) + 2 = 16.0, li[3] = 14 + 5 = 19.0
    assert_eq!(lines[7], "16.0 19.0");
    // tm[0] = (1*2 + 1) + 10 = 13.0, tm[3] = (4*2 + 1) + 10 = 19.0
    assert_eq!(lines[8], "13.0 19.0");
    // mi[0] = (1*2) + (1+10) = 13.0, mi[3] = (4*2) + 4 = 12.0
    assert_eq!(lines[9], "13.0 12.0");
    // lc = 2.0 + 4.0 + 5.0 = 11.0
    assert_eq!(lines[10], "11.0");
    // om: [1,2,3,4] +1 init => [2,3,4,5], +2 in loop => [4,5,6,7], *3 in if => [12,15,18,21]
    assert_eq!(lines[11], "12.0 21.0");
    // cg: 14.0 + (2.0+8.0) + 4.0 + (2.0+8.0) + 5.0 = 43.0
    assert_eq!(lines[12], "43.0");
    // lm0: x0=[2,4,6,8], 0 steps => cur+x0 = [4,8,12,16]
    // lm3: x0=[2,4,6,8], 3 steps => (x0+3)+x0 = [7,11,15,19]
    assert_eq!(lines[13], "4.0 16.0 7.0 19.0");
    // br0: res=[2,3,4,5], out=[4,6,8,10] => (6.0, 15.0)
    // br3: res=[5,6,7,8], out=[10,12,14,16] => (15.0, 24.0)
    assert_eq!(lines[14], "6.0 15.0 15.0 24.0");
    // ae: snap0=[2,3,4,5], snap1=[4,6,8,10], snap2=[8,12,16,20], final cur=[16,24,32,40]
    // acc0+cur[0] = (2+4+8)+16 = 30.0, acc3+cur[3] = (5+10+20)+40 = 75.0
    assert_eq!(lines[15], "30.0 75.0");

    // Run on native GPU when available (Vulkan on Linux, Metal on macOS).
    let mut gpu_cmd = std::process::Command::new(&bin);
    gpu_cmd.env_remove("SMITH_GPU_DISABLE");
    let gpu_out = crate::clock::output_within(&mut gpu_cmd, true).expect("run native gpu");
    if gpu_out.status.success() {
        let gpu_stdout = String::from_utf8(gpu_out.stdout).expect("utf8");
        let gpu_lines: Vec<&str> = gpu_stdout.lines().collect();
        assert_eq!(
            gpu_lines.len(),
            lines.len(),
            "GPU line count diverged from CPU fallback:\ngpu:\n{gpu_stdout}\ncpu:\n{cpu_stdout}"
        );
        for (line_idx, (gl, cl)) in gpu_lines.iter().zip(lines.iter()).enumerate() {
            let gvals: Vec<f32> = gl
                .split_whitespace()
                .map(|s| s.parse::<f32>().expect("gpu f32"))
                .collect();
            let cvals: Vec<f32> = cl
                .split_whitespace()
                .map(|s| s.parse::<f32>().expect("cpu f32"))
                .collect();
            assert_eq!(
                gvals.len(),
                cvals.len(),
                "line {line_idx} token count mismatch: gpu={gl:?} cpu={cl:?}"
            );
            for (g, c) in gvals.iter().zip(cvals.iter()) {
                assert!(
                    (g - c).abs() <= 1e-4,
                    "line {line_idx} GPU output {g} diverged from CPU {c} (gpu={gl:?}, cpu={cl:?})"
                );
            }
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}
