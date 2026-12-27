//! GPU lowering of inlined helper functions taking boxed (`> 16`-element) array
//! parameters inside `with device(gpu)` when the caller carries `<Alloc>`
//! (issue #1839):
//! - Calling a pure helper taking `[h, w, c]f32` with `h * w * c > 16` inside
//!   `with device(gpu)` / `for r, c, ch { helper(img, r, c, ch) }` from a
//!   `<Gpu, Alloc>` function lowers cleanly to both SPIR-V and MSL with no
//!   `Type::Address` non-entry block parameters remaining after
//!   `finalize_gpu_function`.
//! - Across generated `> 16`-element shapes, both `smith run`/`smith test` and
//!   standalone `smith build` produce results matching `gpu.cpu()`.

use std::process::Command;

use smith::scalar::{self, Type};
use smith::target::{Target, msl, spirv};
use smith::{emit_gpu_kernels, lower};

use crate::Test;
use crate::generate::{Gen, check};

pub const ONCE: &[Test] = &[
    (
        "gpu_inlined_helper_boxed_array_lowers_to_spirv_and_msl",
        gpu_inlined_helper_boxed_array_lowers_to_spirv_and_msl,
    ),
    (
        "gpu_inlined_helper_boxed_array_shapes_match_cpu",
        gpu_inlined_helper_boxed_array_shapes_match_cpu,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "gpu_inlined_helper_boxed_array_smith_run_matches_cpu",
        gpu_inlined_helper_boxed_array_smith_run_matches_cpu,
    ),
    (
        "gpu_inlined_helper_boxed_array_smith_build_matches_cpu",
        gpu_inlined_helper_boxed_array_smith_build_matches_cpu,
    ),
    (
        "gpu_inlined_helper_boxed_array_smith_test_matches_cpu",
        gpu_inlined_helper_boxed_array_smith_test_matches_cpu,
    ),
];

const CLI_RUN_SOURCE: &str = r#"use std.console (Console, print)
use std.gpu

fn sample(img: [2, 3, 3]f32, r: 0..2, c: 0..3, ch: 0..3) -> f32 {
  r1: 0..2 = if r < 1 { r + 1 } else { 1 }
  c1: 0..3 = if c < 2 { c + 1 } else { 2 }
  a = img[r, c, ch]
  b = img[r1, c1, ch]
  if a > b { a * 0.75 + b * 0.25 } else { a * 0.25 + b * 0.75 }
}

fn run_gpu(img: [2, 3, 3]f32) -> [2, 3, 3]f32 <Gpu> {
  with device(gpu)
  for r, c, ch { sample(img, r, c, ch) }
}

fn run_it() <Gpu, Console, Alloc> {
  img: [2, 3, 3]f32 = for r, c, ch { float((r * 3 + c) * 3 + ch) * 0.5 }
  res = run_gpu(img)
  total = sum(res)
  print("{res[0, 0, 0]} {res[1, 2, 0]} {total}")
}

fn main() <Gpu, Console, Alloc> {
  if gpu.available() {
    run_it()
  } else {
    with gpu.cpu()
    run_it()
  }
}
"#;

fn assert_no_non_entry_address_params(spec: &spirv::KernelSpec) {
    for (bi, blk) in spec.body.blocks.iter().enumerate().skip(1) {
        for &p in &blk.params {
            assert_ne!(
                spec.body.types[p.0],
                Type::Address,
                "kernel `{}` block {bi} still has Type::Address param {p:?}",
                spec.name
            );
        }
    }
}

fn assert_valid_spirv_and_msl(src: &str, label: &str) {
    let spirv_kernels = emit_gpu_kernels(src.as_bytes())
        .unwrap_or_else(|e| panic!("{label}: SPIR-V emission failed: {e:?}"));
    assert!(
        !spirv_kernels.is_empty(),
        "{label}: expected at least one GPU kernel"
    );
    for k in &spirv_kernels {
        assert_no_non_entry_address_params(&k.spec);
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("{label}: validate_spirv failed for {}: {err}", k.spec.name));
        let compiled_msl = msl::emit_kernel(&k.spec)
            .unwrap_or_else(|err| panic!("{label}: msl::emit_kernel failed for {}: {err}", k.spec.name));
        msl::validate_msl(&compiled_msl.source)
            .unwrap_or_else(|err| panic!("{label}: validate_msl failed for {}: {err}", k.spec.name));
    }
}

fn gpu_inlined_helper_boxed_array_lowers_to_spirv_and_msl() {
    // 1. Small boxed array `[2, 3, 3]f32` (18 > 16 elements) with nested helper
    //    calls and branching inside `main() <Gpu, Alloc>`.
    let small_boxed = r#"fn read_at(img: [2, 3, 3]f32, r: 0..2, c: 0..3, ch: 0..3) -> f32 {
  img[r, c, ch]
}

fn sample(img: [2, 3, 3]f32, r: 0..2, c: 0..3, ch: 0..3) -> f32 {
  v = read_at(img, r, c, ch)
  if v > 5.0 { v * 2.0 + 1.0 } else { v + 0.5 }
}

fn main() <Gpu, Alloc> {
  img: [2, 3, 3]f32 = for r, c, ch { float(r * 9 + c * 3 + ch) }
  with device(gpu)
  res: [2, 3, 3]f32 = for r, c, ch { sample(img, r, c, ch) }
  _ = res
}
"#;
    assert_valid_spirv_and_msl(small_boxed, "[2, 3, 3]f32 nested helper");
    lower(small_boxed.as_bytes()).unwrap_or_else(|e| panic!("[2, 3, 3]f32 lower failed: {e:?}"));

    // 2. Large boxed image `[48, 64, 3]f32` (9216 > 16 elements) with bilinear-style
    //    clamped 4-neighbor sampling helper inside `main() <Gpu, Alloc>`.
    let large_bilinear = r#"fn bilinear_like(img: [48, 64, 3]f32, r: 0..48, c: 0..64, ch: 0..3) -> f32 {
  r1: 0..48 = if r < 47 { r + 1 } else { 47 }
  c1: 0..64 = if c < 63 { c + 1 } else { 63 }
  a = img[r, c, ch]
  b = img[r, c1, ch]
  d = img[r1, c, ch]
  e = img[r1, c1, ch]
  (a + b + d + e) * 0.25
}

fn main() <Gpu, Alloc> {
  img: [48, 64, 3]f32 = for r, c, ch { float((r + c + ch) % 17) }
  with device(gpu)
  res: [48, 64, 3]f32 = for r, c, ch { bilinear_like(img, r, c, ch) }
  _ = res
}
"#;
    assert_valid_spirv_and_msl(large_bilinear, "[48, 64, 3]f32 bilinear helper");
    lower(large_bilinear.as_bytes())
        .unwrap_or_else(|e| panic!("[48, 64, 3]f32 lower failed: {e:?}"));
}

#[derive(Debug)]
struct ShapeCase {
    h: usize,
    w: usize,
    c: usize,
}

fn gen_boxed_shape(g: &mut Gen) -> ShapeCase {
    // Always > 16 elements: h in 2..=3, w in 3..=4, c in 3..=4 -> h*w*c in 18..=48.
    let h = 2 + g.below(2);
    let w = 3 + g.below(2);
    let c = 3 + g.below(2);
    ShapeCase { h, w, c }
}

fn make_shape_program(h: usize, w: usize, c: usize, use_cpu_handler: bool) -> String {
    let hm1 = h - 1;
    let wm1 = w - 1;
    let main_sig = if use_cpu_handler {
        "fn main() <Console, Alloc> {\n  with gpu.cpu()\n  run_it()\n}"
    } else {
        "fn main() <Gpu, Console, Alloc> {\n  run_it()\n}"
    };
    format!(
        r#"use std.console (Console, print)
use std.gpu

fn sample(img: [{h}, {w}, {c}]f32, r: 0..{h}, c: 0..{w}, ch: 0..{c}) -> f32 {{
  r1: 0..{h} = if r < {hm1} {{ r + 1 }} else {{ {hm1} }}
  c1: 0..{w} = if c < {wm1} {{ c + 1 }} else {{ {wm1} }}
  a = img[r, c, ch]
  b = img[r1, c1, ch]
  if a > b {{ a * 0.75 + b * 0.25 }} else {{ a * 0.25 + b * 0.75 }}
}}

fn run_gpu(img: [{h}, {w}, {c}]f32) -> [{h}, {w}, {c}]f32 <Gpu> {{
  with device(gpu)
  for r, c, ch {{ sample(img, r, c, ch) }}
}}

fn run_it() <Gpu, Console, Alloc> {{
  img: [{h}, {w}, {c}]f32 = for r, c, ch {{ float((r * {w} + c) * {c} + ch) * 0.5 }}
  res = run_gpu(img)
  total = sum(res)
  print("{{res[0, 0, 0]}} {{res[{hm1}, {wm1}, 0]}} {{total}}")
}}

{main_sig}
"#
    )
}

fn expected_shape_output(h: usize, w: usize, c: usize) -> [f32; 3] {
    let val = |r: usize, col: usize, ch: usize| ((r * w + col) * c + ch) as f32 * 0.5;
    let sample = |r: usize, col: usize, ch: usize| {
        let r1 = (r + 1).min(h - 1);
        let c1 = (col + 1).min(w - 1);
        let a = val(r, col, ch);
        let b = val(r1, c1, ch);
        if a > b {
            a * 0.75 + b * 0.25
        } else {
            a * 0.25 + b * 0.75
        }
    };
    let mut total = 0.0f32;
    for r in 0..h {
        for col in 0..w {
            for ch in 0..c {
                total += sample(r, col, ch);
            }
        }
    }
    [sample(0, 0, 0), sample(h - 1, w - 1, 0), total]
}

fn parse_three_floats(stdout: &str) -> [f32; 3] {
    let vals: Vec<f32> = stdout
        .split_whitespace()
        .map(|s| s.parse::<f32>().unwrap_or_else(|e| panic!("bad float `{s}`: {e}")))
        .collect();
    assert_eq!(vals.len(), 3, "expected 3 floats, got `{stdout}`");
    [vals[0], vals[1], vals[2]]
}

fn assert_triples_close(got: [f32; 3], expected: [f32; 3], tol: f32, label: &str) {
    for i in 0..3 {
        assert!(
            (got[i] - expected[i]).abs() <= tol,
            "{label}[{i}]: got {}, expected {} (diff {} > {tol})",
            got[i],
            expected[i],
            (got[i] - expected[i]).abs()
        );
    }
}

fn gpu_inlined_helper_boxed_array_shapes_match_cpu() {
    check(1839, 2, gen_boxed_shape, |shape| {
        assert!(shape.h * shape.w * shape.c > 16);
        let gpu_src = make_shape_program(shape.h, shape.w, shape.c, false);
        let cpu_src = make_shape_program(shape.h, shape.w, shape.c, true);

        assert_valid_spirv_and_msl(&gpu_src, &format!("{shape:?}"));
        let gpu_prog = lower(gpu_src.as_bytes())
            .unwrap_or_else(|e| panic!("{shape:?}: GPU lower failed: {e:?}"));
        assert!(gpu_prog.uses_gpu());

        let cpu_prog = lower(cpu_src.as_bytes())
            .unwrap_or_else(|e| panic!("{shape:?}: CPU lower failed: {e:?}"));
        let run = scalar::run(&cpu_prog);
        assert_eq!(run.status, 0, "{shape:?}: evaluator exited non-zero");
        let got = parse_three_floats(&String::from_utf8(run.stdout).expect("UTF-8"));
        let expected = expected_shape_output(shape.h, shape.w, shape.c);
        assert_triples_close(got, expected, 1e-3, &format!("{shape:?} evaluator"));
    });
}

fn gpu_inlined_helper_boxed_array_smith_run_matches_cpu() {
    let dir = crate::scratch::path("gpu-inline-boxed-run");
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let run_file = dir.join("run_boxed.smith");
    std::fs::write(&run_file, CLI_RUN_SOURCE).expect("write run_boxed.smith");

    let run_out = crate::clock::output_within(
        Command::new(env!("CARGO_BIN_EXE_smith"))
            .args(["run"])
            .arg(&run_file)
            .current_dir(&dir),
        true,
    )
    .expect("smith run");
    assert!(
        run_out.status.success(),
        "smith run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_vals = parse_three_floats(&String::from_utf8_lossy(&run_out.stdout));
    assert_triples_close(run_vals, expected_shape_output(2, 3, 3), 1e-3, "smith run");
}

fn gpu_inlined_helper_boxed_array_smith_build_matches_cpu() {
    let dir = crate::scratch::path("gpu-inline-boxed-build");
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let run_file = dir.join("run_boxed.smith");
    std::fs::write(&run_file, CLI_RUN_SOURCE).expect("write run_boxed.smith");

    let build_out = crate::clock::output_within(
        Command::new(env!("CARGO_BIN_EXE_smith"))
            .args(["build"])
            .arg(&run_file)
            .current_dir(&dir),
        true,
    )
    .expect("smith build");
    assert!(
        build_out.status.success(),
        "smith build failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );
    let host = Target::host().expect("known host target");
    let bin_path = dir.join(host.executable_name("run_boxed"));
    let exe_out = crate::clock::output_within(&mut Command::new(&bin_path), true)
        .expect("run built binary");
    assert!(
        exe_out.status.success(),
        "built binary failed: {}",
        String::from_utf8_lossy(&exe_out.stderr)
    );
    let exe_vals = parse_three_floats(&String::from_utf8_lossy(&exe_out.stdout));
    assert_triples_close(
        exe_vals,
        expected_shape_output(2, 3, 3),
        1e-3,
        "smith build binary",
    );
}

fn gpu_inlined_helper_boxed_array_smith_test_matches_cpu() {
    let dir = crate::scratch::path("gpu-inline-boxed-test");
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let test_src = r#"use std.gpu
use std.test (Failed, expect)

fn sample(img: [2, 3, 3]f32, r: 0..2, c: 0..3, ch: 0..3) -> f32 {
  r1: 0..2 = if r < 1 { r + 1 } else { 1 }
  c1: 0..3 = if c < 2 { c + 1 } else { 2 }
  (img[r, c, ch] + img[r1, c1, ch]) * 0.5
}

fn run_gpu(img: [2, 3, 3]f32) -> [2, 3, 3]f32 <Gpu> {
  with device(gpu)
  for r, c, ch { sample(img, r, c, ch) }
}

fn test_boxed_array_helper_matches_cpu() -> Result[(), Failed] <Alloc> {
  img: [2, 3, 3]f32 = for r, c, ch { float((r * 3 + c) * 3 + ch) }
  cpu_ref: [2, 3, 3]f32 = for r, c, ch { sample(img, r, c, ch) }
  with gpu.cpu()
  res = run_gpu(img)
  diff = sum(for r, c, ch {
    d = res[r, c, ch] - cpu_ref[r, c, ch]
    d * d
  })
  total = sum(res)
  expect { diff < 0.001 and total > 211.49 and total < 211.51 }
}
"#;
    let test_file = dir.join("boxed_test.smith");
    std::fs::write(&test_file, test_src).expect("write boxed_test.smith");
    let test_out = crate::clock::output_within(
        Command::new(env!("CARGO_BIN_EXE_smith"))
            .args(["test", "boxed_test.smith"])
            .current_dir(&dir),
        true,
    )
    .expect("smith test");
    assert!(
        test_out.status.success(),
        "smith test failed: stdout={} stderr={}",
        String::from_utf8_lossy(&test_out.stdout),
        String::from_utf8_lossy(&test_out.stderr)
    );
}
