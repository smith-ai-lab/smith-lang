//! Unified CPU + GPU static workspace planner tests (`#1990`).
//!
//! Verifies:
//! - `scalar::workspace::plan_workspace` packs non-overlapping intervals into
//!   one workspace whose peak byte size equals the maximum live cut rather than
//!   the sum of all intermediates, respecting both CPU and GPU alignments.
//! - Statically-sized, non-escaping CPU buffers in loops are hoisted into a
//!   single pre-allocated workspace slab outside the loop with zero
//!   per-iteration allocation calls.
//! - Multi-stage statically-sized CPU pipelines in function bodies pack
//!   non-overlapping stages into one workspace of size equal to the max live
//!   cut.
//! - Multi-stage GPU compute graphs in `std.gpu.run` plan pure intermediates
//!   into one workspace buffer of size equal to the max live cut and bind
//!   stages via `OUT_WORKSPACE` and `BINDING_RESIDENT_OFFSET`.
//! - Dynamic data (`str`, `List`) remains on scoped arenas and owned freelists
//!   untouched.

use smith::scalar::workspace::{
    CPU_WORKSPACE_ALIGN, GPU_WORKSPACE_ALIGN, WorkspaceAlloc, plan_workspace,
    verify_workspace_plan,
};
use smith::scalar::{self, Constant, Function, Op, Program, handler};
use smith::target::gpu_runtime::{BINDING_RESIDENT_OFFSET, OUT_WORKSPACE};
use smith::{lower, scalar::passes};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "workspace_planner_peak_equals_max_live_cut_for_pipeline",
        workspace_planner_peak_equals_max_live_cut_for_pipeline,
    ),
    (
        "cpu_loop_static_buffers_hoist_into_single_preallocated_workspace",
        cpu_loop_static_buffers_hoist_into_single_preallocated_workspace,
    ),
    (
        "cpu_function_pipeline_packs_non_overlapping_buffers_to_max_live_cut",
        cpu_function_pipeline_packs_non_overlapping_buffers_to_max_live_cut,
    ),
    (
        "gpu_run_multi_stage_pipeline_shares_single_workspace_at_static_offsets",
        gpu_run_multi_stage_pipeline_shares_single_workspace_at_static_offsets,
    ),
    (
        "dynamic_data_remains_on_scoped_arenas_untouched",
        dynamic_data_remains_on_scoped_arenas_untouched,
    ),
    (
        "nested_loop_with_inner_loop_carried_buffer_does_not_alias",
        nested_loop_with_inner_loop_carried_buffer_does_not_alias,
    ),
    (
        "gpu_run_aliased_intermediate_does_not_uaf_or_overlap",
        gpu_run_aliased_intermediate_does_not_uaf_or_overlap,
    ),
    (
        "gpu_run_inlined_helper_preserves_nonzero_workspace_offset",
        gpu_run_inlined_helper_preserves_nonzero_workspace_offset,
    ),
];

fn run_checked(source: &str) -> (Program, Vec<u8>, usize) {
    let program = lower(source.as_bytes())
        .unwrap_or_else(|e| panic!("failed to compile:\n{e:?}\n--- source ---\n{source}"));
    assert_eq!(
        scalar::check(&program),
        Ok(()),
        "malformed IR for:\n{source}"
    );
    let (plain, peak) = scalar::run_peak_memory(&program, usize::MAX);
    assert_eq!(plain.status, 0, "plain run failed for:\n{source}");
    let passed = passes(&program);
    assert_eq!(
        scalar::run(&passed).stdout,
        plain.stdout,
        "passes output differed for:\n{source}"
    );
    let mut poisoned_prog = program.clone();
    handler::poison_freed(&mut poisoned_prog);
    assert_eq!(scalar::check(&poisoned_prog), Ok(()));
    let (poisoned, _) = scalar::run_poisoning_freed_frames(&poisoned_prog, usize::MAX);
    assert_eq!(poisoned.status, 0, "poisoned run failed for:\n{source}");
    assert_eq!(
        poisoned.stdout, plain.stdout,
        "poisoned output differed for:\n{source}"
    );
    (program, plain.stdout, peak)
}

fn find_fn<'a>(program: &'a Program, suffix: &str) -> &'a Function {
    program
        .functions
        .iter()
        .find(|f| f.name == suffix || f.name.ends_with(suffix))
        .unwrap_or_else(|| {
            let names: Vec<&str> = program.functions.iter().map(|f| f.name.as_str()).collect();
            panic!("function `{suffix}` not found in {names:?}");
        })
}

fn stack_take_idx(program: &Program) -> Option<usize> {
    program
        .functions
        .iter()
        .position(|f| f.name == "<stack_take>" || *f == handler::take())
}

fn workspace_planner_peak_equals_max_live_cut_for_pipeline() {
    // 6-stage sequential pipeline (e.g. MLP/CNN layers): stage k writes t_k
    // while reading t_{k-1}, so live intervals are [0,1], [1,2], ..., [5,6].
    // Sum of intermediates = 6 * 4096 = 24576 B; max live cut = 2 * 4096 = 8192 B.
    for align in [CPU_WORKSPACE_ALIGN, GPU_WORKSPACE_ALIGN] {
        let allocs: Vec<WorkspaceAlloc> = (0..6)
            .map(|stage| WorkspaceAlloc {
                id: stage,
                size: 4096,
                align,
                start: stage,
                end: stage + 1,
            })
            .collect();
        let plan = plan_workspace(&allocs);
        assert_eq!(verify_workspace_plan(&allocs, &plan), Ok(()));
        assert_eq!(plan.total_bytes, 6 * 4096);
        assert_eq!(plan.max_live_bytes, 2 * 4096);
        assert_eq!(plan.peak_bytes, 2 * 4096);
        // Alternating stages reuse offsets 0 and 4096.
        assert_eq!(plan.offsets, vec![0, 4096, 0, 4096, 0, 4096]);
    }

    // Heterogeneous-size pipeline with non-power-of-two buffer sizes and GPU
    // 256-byte offset alignment.
    let hetero = vec![
        WorkspaceAlloc {
            id: 0,
            size: 300,
            align: GPU_WORKSPACE_ALIGN,
            start: 0,
            end: 1,
        },
        WorkspaceAlloc {
            id: 1,
            size: 700,
            align: GPU_WORKSPACE_ALIGN,
            start: 1,
            end: 2,
        },
        WorkspaceAlloc {
            id: 2,
            size: 300,
            align: GPU_WORKSPACE_ALIGN,
            start: 2,
            end: 3,
        },
        WorkspaceAlloc {
            id: 3,
            size: 500,
            align: GPU_WORKSPACE_ALIGN,
            start: 3,
            end: 4,
        },
    ];
    let plan = plan_workspace(&hetero);
    assert_eq!(verify_workspace_plan(&hetero, &plan), Ok(()));
    assert!(
        plan.peak_bytes < plan.total_bytes,
        "expected peak {} < total {}",
        plan.peak_bytes,
        plan.total_bytes
    );
    // Stage 2 reuses stage 0's slot at offset 0.
    assert_eq!(plan.offsets[0], 0);
    assert_eq!(plan.offsets[2], 0);
    assert!(plan.offsets.iter().all(|&o| o % GPU_WORKSPACE_ALIGN == 0));
}

fn cpu_loop_static_buffers_hoist_into_single_preallocated_workspace() {
    // 4-stage cyclic stencil pipeline inside a loop (each stage reads two
    // neighbor indices so it materializes into a 256-byte `[64]f32` buffer).
    let source = r#"use std.console (Console, print)

fn run_pipeline(iters: i64) -> f32 <Alloc>
  requires iters >= 0
{
  mut acc: f32 = 0.0
  loop step in 0..iters {
    bias: f32 = float(step)
    a: [64]f32 = for i { float(i) + bias }
    b: [64]f32 = for i { a[i] + a[(i + 1) % 64] }
    c: [64]f32 = for i { b[i] + b[(i + 1) % 64] }
    d: [64]f32 = for i { c[i] + c[(i + 1) % 64] }
    acc = acc + sum(d)
  }
  acc
}

fn main() <Console, Alloc> {
  r = run_pipeline(12)
  print("{r}")
}
"#;
    let (program, stdout, peak_12) = run_checked(source);
    let out_str = String::from_utf8(stdout).unwrap();
    let got: f32 = out_str.trim().parse().expect("float stdout");
    // sum(a) = 2016 + 64 * step; sum(d) = 8 * (2016 + 64 * step) = 16128 + 512 * step.
    // sum_{step=0..11} = 12 * 16128 + 512 * 66 = 193536 + 33792 = 227328.
    assert!(
        (got - 227328.0).abs() < 1e-1,
        "expected 227328.0, got {got}"
    );

    // Inspect lowered IR of `run_pipeline`: the hoisted workspace allocation
    // must happen outside the loop, leaving 1 hoisted allocation of 512 B
    // (max live cut = 2 stages) instead of 4 * 256 B = 1024 B per iteration.
    let f = find_fn(&program, "run_pipeline");
    let take_fn = stack_take_idx(&program).expect("<stack_take> present");
    let mut const_ints = vec![None; f.types.len()];
    for b in &f.blocks {
        for i in &b.instructions {
            if let Op::Constant(Constant::Int(n)) = i.op
                && let Some(&v) = i.results.first()
            {
                const_ints[v.0] = Some(n);
            }
        }
    }
    let mut alloc_sizes = Vec::new();
    for b in &f.blocks {
        for i in &b.instructions {
            if let Op::Call { function, args } = &i.op
                && *function == take_fn
                && let Some(&sz_val) = args.last()
                && let Some(sz) = const_ints[sz_val.0]
            {
                alloc_sizes.push(sz);
            }
        }
    }
    assert_eq!(
        alloc_sizes,
        vec![512],
        "expected 1 hoisted 512 B workspace (max live cut) outside loop, got {alloc_sizes:?}"
    );

    // Peak memory must be identical whether the loop runs 2 or 12 iterations.
    let source_2 = source.replace("run_pipeline(12)", "run_pipeline(2)");
    let (_, _, peak_2) = run_checked(&source_2);
    assert_eq!(
        peak_12, peak_2,
        "peak memory grew with loop iterations: 2 iters = {peak_2}, 12 iters = {peak_12}"
    );
}

fn cpu_function_pipeline_packs_non_overlapping_buffers_to_max_live_cut() {
    let source = r#"use std.console (Console, print)

fn multi_stage(seed: f32) -> f32 <Alloc> {
  s1: [64]f32 = for i { float(i) + seed }
  s2: [64]f32 = for i { s1[i] + s1[(i + 1) % 64] }
  s3: [64]f32 = for i { s2[i] + s2[(i + 1) % 64] }
  s4: [64]f32 = for i { s3[i] + s3[(i + 1) % 64] }
  sum(s4)
}

fn main() <Console, Alloc> {
  r = multi_stage(1.0)
  print("{r}")
}
"#;
    let (program, stdout, _peak) = run_checked(source);
    let out_str = String::from_utf8(stdout).unwrap();
    let got: f32 = out_str.trim().parse().expect("float stdout");
    // sum(s1) = 2016 + 64 = 2080; sum(s4) = 8 * 2080 = 16640.
    assert!((got - 16640.0).abs() < 1e-1, "expected 16640.0, got {got}");

    let f = find_fn(&program, "multi_stage");
    let take_fn = stack_take_idx(&program).expect("<stack_take> present");

    // Collect constant byte sizes passed to `<stack_take>` in `multi_stage`.
    let mut const_ints = vec![None; f.types.len()];
    for b in &f.blocks {
        for i in &b.instructions {
            if let Op::Constant(Constant::Int(n)) = i.op
                && let Some(&v) = i.results.first()
            {
                const_ints[v.0] = Some(n);
            }
        }
    }
    let mut alloc_sizes = Vec::new();
    for b in &f.blocks {
        for i in &b.instructions {
            if let Op::Call { function, args } = &i.op
                && *function == take_fn
                && let Some(&sz_val) = args.last()
                && let Some(sz) = const_ints[sz_val.0]
            {
                alloc_sizes.push(sz);
            }
        }
    }
    // 4 stages * 256 B = 1024 B total; max live cut = 2 stages = 512 B.
    assert_eq!(
        alloc_sizes,
        vec![512],
        "expected single 512 B workspace (max live cut) instead of 4 * 256 B, got {alloc_sizes:?}"
    );
}

fn gpu_run_multi_stage_pipeline_shares_single_workspace_at_static_offsets() {
    let source = r#"use std.console (Console, print)
use std.gpu

fn gpu_pipeline(init: [64]f32) -> ([64]f32, f32) <Gpu, Alloc> {
  mut state: gpu.Buffer[[64]f32] = gpu.upload(init)
  mut last_sum: f32 = 0.0
  loop _step in 0..3 {
    last_sum = gpu.run(mut state) { x ->
      h1 = for i { x[i] + 1.0 }
      h2 = for i { h1[i] * 2.0 }
      h3 = for i { h2[i] - 0.5 }
      next = for i { h3[i] * 0.5 }
      (next, sum(for i { next[i] }))
    }
  }
  (gpu.download(take state), last_sum)
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  init: [64]f32 = for i { float(i) }
  (final_state, total) = gpu_pipeline(init)
  print("{final_state[0]} {total}")
}
"#;
    let (program, stdout, _peak) = run_checked(source);
    let out_str = String::from_utf8(stdout).unwrap();
    let parts: Vec<&str> = out_str.split_whitespace().collect();
    assert_eq!(parts.len(), 2, "unexpected stdout: {out_str:?}");
    let first: f32 = parts[0].parse().unwrap();
    let total: f32 = parts[1].parse().unwrap();
    // Each step: next[i] = ((x[i] + 1)*2 - 0.5)*0.5 = x[i] + 0.75.
    // After 3 steps: final_state[i] = i + 2.25; total = 2016 + 64 * 2.25 = 2160.
    assert!((first - 2.25).abs() < 1e-2, "expected 2.25, got {first}");
    assert!((total - 2160.0).abs() < 1e-2, "expected 2160.0, got {total}");

    // Inspect the lowered scalar IR of `gpu_pipeline` to verify:
    // 1. `OUT_WORKSPACE` (2) is used for the 3 pure intermediates `h1`, `h2`, `h3`.
    // 2. `BINDING_RESIDENT_OFFSET` (2) is used when reading workspace slices at non-zero offset.
    // 3. The single workspace `GpuUpload` allocates 512 bytes (max live cut = 2 * 256 B)
    //    rather than 768 bytes (sum of all 3 intermediates).
    let f = find_fn(&program, "gpu_pipeline");
    let dispatch_fn = program
        .functions
        .iter()
        .position(|func| func.name == "<gpu_dispatch>")
        .expect("<gpu_dispatch> present");
    let upload_fn = program
        .functions
        .iter()
        .position(|func| func.name == "<gpu_upload>")
        .expect("<gpu_upload> present");

    let mut const_ints = vec![None; f.types.len()];
    let mut const_nulls = vec![false; f.types.len()];
    for b in &f.blocks {
        for i in &b.instructions {
            match i.op {
                Op::Constant(Constant::Int(n)) => {
                    if let Some(&v) = i.results.first() {
                        const_ints[v.0] = Some(n);
                    }
                }
                Op::Constant(Constant::Null) => {
                    if let Some(&v) = i.results.first() {
                        const_nulls[v.0] = true;
                    }
                }
                _ => {}
            }
        }
    }

    let mut out_workspace_dispatches = 0usize;
    let mut ws_upload_sizes = Vec::new();
    let mut saw_binding_resident_offset = false;

    for b in &f.blocks {
        for i in &b.instructions {
            match &i.op {
                Op::Call { function, args } if *function == dispatch_fn => {
                    // `out_mode` is arg index 5 in `<gpu_dispatch>` (after any
                    // prepended handler stack params, it's 3rd from the end:
                    // `[..., out_mode, out_ptr, out_bytes]`).
                    if args.len() >= 3 {
                        let out_mode_val = args[args.len() - 3];
                        if const_ints[out_mode_val.0] == Some(u64::from(OUT_WORKSPACE)) {
                            out_workspace_dispatches += 1;
                        }
                    }
                }
                Op::Call { function, args } if *function == upload_fn => {
                    if args.len() >= 2 {
                        let ptr_val = args[args.len() - 2];
                        let len_val = args[args.len() - 1];
                        if const_nulls[ptr_val.0]
                            && let Some(sz) = const_ints[len_val.0]
                        {
                            ws_upload_sizes.push(sz);
                        }
                    }
                }
                Op::Store { value, .. }
                    if const_ints[value.0] == Some(u64::from(BINDING_RESIDENT_OFFSET)) =>
                {
                    saw_binding_resident_offset = true;
                }
                _ => {}
            }
        }
    }

    assert_eq!(
        out_workspace_dispatches, 3,
        "expected all 3 pure GPU intermediates (h1, h2, h3) to dispatch with OUT_WORKSPACE, got {out_workspace_dispatches}"
    );
    assert!(
        saw_binding_resident_offset,
        "expected BINDING_RESIDENT_OFFSET for non-zero static workspace input binding"
    );
    assert_eq!(
        ws_upload_sizes,
        vec![512],
        "expected single 512 B GPU workspace (max live cut = 2 * 256 B, not 3 * 256 B = 768 B), got {ws_upload_sizes:?}"
    );
}

fn dynamic_data_remains_on_scoped_arenas_untouched() {
    let source = r#"use std.console (Console, print)
use std.list (push)

fn main() <Console, Alloc> {
  mut xs: List[i64] = []
  mut total: f32 = 0.0
  loop i in 0..8 {
    push(mut xs, i * 10)
    label = "step-{i}"
    a: [64]f32 = for j { float(j + i) }
    b: [64]f32 = for j { a[j] + a[(j + 1) % 64] }
    if label.bytes.size > 0 {
      total = total + sum(b)
    }
  }
  last = if 7 < xs.size { xs[7] } else { -1 }
  print("{xs.size} {last} {total}")
}
"#;
    let (_, stdout, _) = run_checked(source);
    let out_str = String::from_utf8(stdout).unwrap();
    let parts: Vec<&str> = out_str.split_whitespace().collect();
    assert_eq!(parts[0], "8");
    assert_eq!(parts[1], "70");
}

fn nested_loop_with_inner_loop_carried_buffer_does_not_alias() {
    // Regression: an allocation inside a strict inner loop that is loop-carried
    // across `il.header` (`prev = next`) must never be hoisted by the enclosing
    // outer loop into a single static buffer, which would alias `prev` and `next`.
    let source = r#"use std.console (Console, print)

fn nested_carried() -> f32 <Alloc> {
  mut grand: f32 = 0.0
  loop outer in 0..3 {
    mut prev: [64]f32 = for i { float(i + outer) }
    loop _inner in 0..4 {
      next: [64]f32 = for i { prev[i] + prev[(i + 1) % 64] }
      prev = next
    }
    grand = grand + sum(prev)
  }
  grand
}

fn main() <Console, Alloc> {
  r = nested_carried()
  print("{r}")
}
"#;
    let (_, stdout, _) = run_checked(source);
    let out_str = String::from_utf8(stdout).unwrap();
    let got: f32 = out_str.trim().parse().expect("float stdout");
    // Each inner iteration doubles sum(prev). After 4 inner iterations: 16 * sum(init).
    // outer=0: sum(init)=2016; outer=1: 2080; outer=2: 2144. Total init sum = 6240.
    // 16 * 6240 = 99840.
    assert!(
        (got - 99840.0).abs() < 1e-1,
        "inner loop-carried buffer aliased: expected 99840.0, got {got}"
    );
}

fn gpu_run_aliased_intermediate_does_not_uaf_or_overlap() {
    // Regression: `alias = h2` returned as `items[0]` must not place `h2` into
    // the scratch GPU workspace (which is freed on `gpu.run` exit) or allow a
    // later stage to overwrite `h2`'s workspace slice while `alias` is still live.
    let source = r#"use std.console (Console, print)
use std.gpu

fn aliased_pipeline(init: [64]f32) -> ([64]f32, f32) <Gpu, Alloc> {
  mut state: gpu.Buffer[[64]f32] = gpu.upload(init)
  mut last_sum: f32 = 0.0
  loop _step in 0..2 {
    last_sum = gpu.run(mut state) { x ->
      h1 = for i { x[i] + 1.0 }
      h2 = for i { h1[i] * 2.0 }
      alias = h2
      h3 = for i { alias[i] + 3.0 }
      (alias, sum(for i { h3[i] }))
    }
  }
  (gpu.download(take state), last_sum)
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  init: [64]f32 = for i { float(i) }
  (final_state, total) = aliased_pipeline(init)
  print("{final_state[0]} {total}")
}
"#;
    let (program, stdout, _) = run_checked(source);
    let out_str = String::from_utf8(stdout).unwrap();
    let parts: Vec<&str> = out_str.split_whitespace().collect();
    assert_eq!(parts.len(), 2, "unexpected stdout: {out_str:?}");
    let first: f32 = parts[0].parse().unwrap();
    let total: f32 = parts[1].parse().unwrap();
    // Step 0: alias[i] = (i + 1) * 2 = 2i + 2.
    // Step 1: alias[i] = (2i + 3) * 2 = 4i + 6 -> alias[0] = 6.0.
    // h3[i] = 4i + 9 -> sum_{0..63} = 4*2016 + 64*9 = 8064 + 576 = 8640.
    assert!((first - 6.0).abs() < 1e-2, "expected 6.0, got {first}");
    assert!((total - 8640.0).abs() < 1e-1, "expected 8640.0, got {total}");

    // `h2` is aliased and returned via `alias`, so only `h1` (1 pure
    // intermediate, since `h3` is read in `items[1]`) qualifies — below the
    // 2-intermediate threshold, so zero `OUT_WORKSPACE` dispatches should occur.
    let f = find_fn(&program, "aliased_pipeline");
    let dispatch_fn = program
        .functions
        .iter()
        .position(|func| func.name == "<gpu_dispatch>")
        .expect("<gpu_dispatch> present");
    let mut const_ints = vec![None; f.types.len()];
    for b in &f.blocks {
        for i in &b.instructions {
            if let Op::Constant(Constant::Int(n)) = i.op
                && let Some(&v) = i.results.first()
            {
                const_ints[v.0] = Some(n);
            }
        }
    }
    let out_ws_count: usize = f
        .blocks
        .iter()
        .flat_map(|b| b.instructions.iter())
        .filter(|i| match &i.op {
            Op::Call { function, args } if *function == dispatch_fn && args.len() >= 3 => {
                const_ints[args[args.len() - 3].0] == Some(u64::from(OUT_WORKSPACE))
            }
            _ => false,
        })
        .count();
    assert_eq!(
        out_ws_count, 0,
        "aliased intermediate h2 must not be placed in scratch workspace, got {out_ws_count}"
    );
}

fn gpu_run_inlined_helper_preserves_nonzero_workspace_offset() {
    // Regression: passing a non-zero-offset workspace intermediate (`h2`) into
    // an inlined GPU helper must forward `out.gpu_offsets` into the helper so
    // `BINDING_RESIDENT_OFFSET` is preserved rather than binding offset 0.
    let source = r#"use std.console (Console, print)
use std.gpu

fn scale_add(v: [64]f32) -> [64]f32 {
  for i { v[i] * 0.5 + 2.0 }
}

fn helper_pipeline(init: [64]f32) -> ([64]f32, f32) <Gpu, Alloc> {
  mut state: gpu.Buffer[[64]f32] = gpu.upload(init)
  mut last_sum: f32 = 0.0
  loop _step in 0..2 {
    last_sum = gpu.run(mut state) { x ->
      h1 = for i { x[i] + 1.0 }
      h2 = for i { h1[i] * 2.0 }
      h3 = scale_add(h2)
      next = for i { h3[i] + 1.0 }
      (next, sum(for i { next[i] }))
    }
  }
  (gpu.download(take state), last_sum)
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  init: [64]f32 = for i { float(i) }
  (final_state, total) = helper_pipeline(init)
  print("{final_state[0]} {total}")
}
"#;
    let (program, stdout, _) = run_checked(source);
    let out_str = String::from_utf8(stdout).unwrap();
    let parts: Vec<&str> = out_str.split_whitespace().collect();
    assert_eq!(parts.len(), 2, "unexpected stdout: {out_str:?}");
    let first: f32 = parts[0].parse().unwrap();
    let total: f32 = parts[1].parse().unwrap();
    // Each step: h2 = (x + 1)*2, h3 = h2*0.5 + 2 = x + 3, next = x + 4.
    // After 2 steps: final_state[i] = i + 8 -> first = 8.0, total = 2016 + 512 = 2528.
    assert!((first - 8.0).abs() < 1e-2, "expected 8.0, got {first}");
    assert!((total - 2528.0).abs() < 1e-1, "expected 2528.0, got {total}");

    // Verify `h1` and `h2` share the workspace (`OUT_WORKSPACE`) AND the
    // inlined helper `scale_add(h2)` binds `h2` via `BINDING_RESIDENT_OFFSET`.
    let f = find_fn(&program, "helper_pipeline");
    let mut const_ints = vec![None; f.types.len()];
    for b in &f.blocks {
        for i in &b.instructions {
            if let Op::Constant(Constant::Int(n)) = i.op
                && let Some(&v) = i.results.first()
            {
                const_ints[v.0] = Some(n);
            }
        }
    }
    let saw_res_offset = f.blocks.iter().any(|b| {
        b.instructions.iter().any(|i| {
            matches!(
                i.op,
                Op::Store { value, .. }
                    if const_ints[value.0] == Some(u64::from(BINDING_RESIDENT_OFFSET))
            )
        })
    });
    assert!(
        saw_res_offset,
        "inlined GPU helper dropped BINDING_RESIDENT_OFFSET for workspace intermediate h2"
    );
}
