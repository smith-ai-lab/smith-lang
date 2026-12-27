//! Tests for GPU-legal 2D spatial vision primitives in `std.nn`:
//! `bilinear_sample` and `avg_pool_2d`.
//!
//! Verifies:
//! - Exact identity at integer coordinates, clamped border safety for
//!   out-of-bounds coordinates, and exact linear interpolation at fractional
//!   coordinates across generated `[h, w, c]f32` images.
//! - Exact non-overlapping `ph x pw` block average pooling across generated
//!   `[h, w, c]f32` images with divisible `(ph, pw)`.
//! - CPU vs `device(gpu)` parity and valid SPIR-V + MSL kernel emission.

use smith::scalar::{self, Outcome};
use smith::target::{msl, spirv};
use smith::{emit_gpu_kernels, emit_gpu_msl_kernels, lower};

use crate::generate::{self, Gen};
use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "nn_bilinear_sample_properties_and_gpu_parity",
        nn_bilinear_sample_properties_and_gpu_parity,
    ),
    (
        "nn_avg_pool_2d_properties_and_gpu_parity",
        nn_avg_pool_2d_properties_and_gpu_parity,
    ),
    (
        "nn_spatial_primitives_emit_valid_spirv_and_msl",
        nn_spatial_primitives_emit_valid_spirv_and_msl,
    ),
];

fn eval_output(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|errs| {
        panic!(
            "expected program to compile, got errors:\n{}\n--- source ---\n{}",
            errs.iter()
                .map(|e| format!("{}:{}: {}", e.pos.line, e.pos.col, e.message))
                .collect::<Vec<_>>()
                .join("\n"),
            source
        )
    });
    let Outcome { stdout, status } = scalar::run(&program);
    assert_eq!(status, 0, "expected exit status 0");
    String::from_utf8(stdout).expect("utf8 output")
}

fn parse_floats(output: &str) -> Vec<f64> {
    output
        .lines()
        .map(|l| {
            l.trim()
                .parse::<f64>()
                .unwrap_or_else(|e| panic!("expected float line, got `{l}`: {e}"))
        })
        .collect()
}

fn assert_close(actual: f64, expected: f64, tol: f64, label: &str) {
    let diff = (actual - expected).abs();
    assert!(
        diff <= tol,
        "{label}: actual={actual}, expected={expected}, diff={diff} > tol={tol}"
    );
}

fn format_f32_lit(v: f32) -> String {
    let s = format!("{v:.6}");
    if s.contains('.') {
        s
    } else {
        format!("{s}.0")
    }
}

fn format_img_3d(h: usize, w: usize, c: usize, data: &[f32]) -> String {
    let mut out = String::from("[");
    for r in 0..h {
        if r > 0 {
            out.push_str(", ");
        }
        out.push('[');
        for col in 0..w {
            if col > 0 {
                out.push_str(", ");
            }
            out.push('[');
            for ch in 0..c {
                if ch > 0 {
                    out.push_str(", ");
                }
                let v = data[(r * w + col) * c + ch];
                out.push_str(&format_f32_lit(v));
            }
            out.push(']');
        }
        out.push(']');
    }
    out.push(']');
    out
}

fn ref_bilinear_sample(h: usize, w: usize, c: usize, data: &[f32], y: f32, x: f32, ch: usize) -> f32 {
    let sy = y.clamp(0.0, (h - 1) as f32);
    let sx = x.clamp(0.0, (w - 1) as f32);
    let y0_f = sy.floor();
    let x0_f = sx.floor();
    let fy = sy - y0_f;
    let fx = sx - x0_f;
    let y0 = (y0_f as isize).clamp(0, (h - 1) as isize) as usize;
    let x0 = (x0_f as isize).clamp(0, (w - 1) as isize) as usize;
    let y1 = (y0 + 1).min(h - 1);
    let x1 = (x0 + 1).min(w - 1);
    let at = |r: usize, col: usize| data[(r * w + col) * c + ch];
    let top = (1.0 - fx) * at(y0, x0) + fx * at(y0, x1);
    let bot = (1.0 - fx) * at(y1, x0) + fx * at(y1, x1);
    (1.0 - fy) * top + fy * bot
}

#[derive(Debug)]
struct BilinearCase {
    h: usize,
    w: usize,
    c: usize,
    data: Vec<f32>,
    queries: Vec<(f32, f32)>,
}

fn gen_bilinear_case(g: &mut Gen) -> BilinearCase {
    let h = 1 + g.below(4);
    let w = 1 + g.below(4);
    let c = 1 + g.below(3);
    let mut data = Vec::with_capacity(h * w * c);
    for _ in 0..(h * w * c) {
        // Exact quarter-step values in [-4.0, 4.0] to avoid literal rounding noise.
        let q = g.below(33) as i32 - 16;
        data.push(q as f32 * 0.25);
    }
    let int_y = g.below(h) as f32;
    let int_x = g.below(w) as f32;
    let frac_y = (g.below(h * 4) as f32) * 0.25;
    let frac_x = (g.below(w * 4) as f32) * 0.25;
    let queries = vec![
        // Exact integer coordinate
        (int_y, int_x),
        // Fractional coordinate inside bounds
        (frac_y, frac_x),
        // Out-of-bounds negative and positive corners
        (-2.5, -1.25),
        (h as f32 + 3.75, w as f32 + 2.5),
    ];
    BilinearCase {
        h,
        w,
        c,
        data,
        queries,
    }
}

fn nn_bilinear_sample_properties_and_gpu_parity() {
    generate::check(0x1830_0001, 3, gen_bilinear_case, |case| {
        let img_lit = format_img_3d(case.h, case.w, case.c, &case.data);
        let q_len = case.queries.len();
        let mut ys = Vec::with_capacity(q_len);
        let mut xs = Vec::with_capacity(q_len);
        for &(y, x) in &case.queries {
            ys.push(format_f32_lit(y));
            xs.push(format_f32_lit(x));
        }
        let source = format!(
            r#"use std.console (Console, print)
use std.gpu
use std.nn (bilinear_sample)

fn sample_batch(img: [{h}, {w}, {c}]f32, ys: [{q}]f32, xs: [{q}]f32) -> [{q}, {c}]f32 {{
  for i, ch {{ bilinear_sample(img, ys[i], xs[i], ch) }}
}}

fn sample_batch_gpu(img: [{h}, {w}, {c}]f32, ys: [{q}]f32, xs: [{q}]f32) -> [{q}, {c}]f32 <Gpu> {{
  with device(gpu)
  for i, ch {{ bilinear_sample(img, ys[i], xs[i], ch) }}
}}

fn main() <Console, Alloc> {{
  with gpu.cpu()
  img: [{h}, {w}, {c}]f32 = {img_lit}
  ys: [{q}]f32 = [{ys}]
  xs: [{q}]f32 = [{xs}]
  cpu = sample_batch(img, ys, xs)
  dev = sample_batch_gpu(img, ys, xs)
  loop i in 0..{q} {{
    loop ch in 0..{c} {{
      print("{{cpu[i, ch]}}")
      print("{{dev[i, ch]}}")
    }}
  }}
}}
"#,
            h = case.h,
            w = case.w,
            c = case.c,
            q = q_len,
            img_lit = img_lit,
            ys = ys.join(", "),
            xs = xs.join(", "),
        );

        let vals = parse_floats(&eval_output(&source));
        assert_eq!(vals.len(), q_len * case.c * 2);
        let mut idx = 0;
        for (i, &(y, x)) in case.queries.iter().enumerate() {
            for ch in 0..case.c {
                let expected =
                    ref_bilinear_sample(case.h, case.w, case.c, &case.data, y, x, ch) as f64;
                let cpu_v = vals[idx];
                let gpu_v = vals[idx + 1];
                idx += 2;
                let tol = if i == 0 { 0.0 } else { 1e-5 };
                assert_close(
                    cpu_v,
                    expected,
                    tol,
                    &format!("bilinear CPU query {i} ch {ch}"),
                );
                assert_close(
                    gpu_v,
                    cpu_v,
                    1e-6,
                    &format!("bilinear GPU/CPU query {i} ch {ch}"),
                );
            }
        }
    });
}

#[derive(Debug)]
struct AvgPoolCase {
    oh: usize,
    ow: usize,
    ph: usize,
    pw: usize,
    c: usize,
    data: Vec<f32>,
}

fn gen_avg_pool_case(g: &mut Gen) -> AvgPoolCase {
    let oh = 1 + g.below(3);
    let ow = 1 + g.below(3);
    let ph = 1 + g.below(3);
    let pw = 1 + g.below(3);
    let c = 1 + g.below(3);
    let h = oh * ph;
    let w = ow * pw;
    let mut data = Vec::with_capacity(h * w * c);
    for _ in 0..(h * w * c) {
        let q = g.below(33) as i32 - 16;
        data.push(q as f32 * 0.25);
    }
    AvgPoolCase {
        oh,
        ow,
        ph,
        pw,
        c,
        data,
    }
}

fn nn_avg_pool_2d_properties_and_gpu_parity() {
    generate::check(0x1830_0002, 3, gen_avg_pool_case, |case| {
        let h = case.oh * case.ph;
        let w = case.ow * case.pw;
        let img_lit = format_img_3d(h, w, case.c, &case.data);
        let source = format!(
            r#"use std.console (Console, print)
use std.gpu
use std.nn (avg_pool_2d)

fn pool_gpu(img: [{h}, {w}, {c}]f32) -> [{oh}, {ow}, {c}]f32 <Gpu> {{
  with device(gpu)
  avg_pool_2d[{h}, {w}, {c}, {ph}, {pw}](img)
}}

fn main() <Console, Alloc> {{
  with gpu.cpu()
  img: [{h}, {w}, {c}]f32 = {img_lit}
  cpu: [{oh}, {ow}, {c}]f32 = avg_pool_2d[{h}, {w}, {c}, {ph}, {pw}](img)
  dev: [{oh}, {ow}, {c}]f32 = pool_gpu(img)
  loop r in 0..{oh} {{
    loop col in 0..{ow} {{
      loop ch in 0..{c} {{
        print("{{cpu[r, col, ch]}}")
        print("{{dev[r, col, ch]}}")
      }}
    }}
  }}
}}
"#,
            h = h,
            w = w,
            c = case.c,
            oh = case.oh,
            ow = case.ow,
            ph = case.ph,
            pw = case.pw,
            img_lit = img_lit,
        );

        let vals = parse_floats(&eval_output(&source));
        assert_eq!(vals.len(), case.oh * case.ow * case.c * 2);
        let area = (case.ph * case.pw) as f32;
        let mut idx = 0;
        for r in 0..case.oh {
            for col in 0..case.ow {
                for ch in 0..case.c {
                    let mut acc = 0.0_f32;
                    for dr in 0..case.ph {
                        for dc in 0..case.pw {
                            let rr = r * case.ph + dr;
                            let cc = col * case.pw + dc;
                            acc += case.data[(rr * w + cc) * case.c + ch];
                        }
                    }
                    let expected = (acc / area) as f64;
                    let cpu_v = vals[idx];
                    let gpu_v = vals[idx + 1];
                    idx += 2;
                    assert_close(
                        cpu_v,
                        expected,
                        1e-5,
                        &format!("avg_pool_2d CPU [{r},{col},{ch}]"),
                    );
                    assert_close(
                        gpu_v,
                        cpu_v,
                        1e-6,
                        &format!("avg_pool_2d GPU/CPU [{r},{col},{ch}]"),
                    );
                }
            }
        }
    });
}

fn nn_spatial_primitives_emit_valid_spirv_and_msl() {
    let source = r#"use std.nn (avg_pool_2d, bilinear_sample)

fn warp_and_pool(img: [4, 4, 2]f32) -> [2, 2, 2]f32 <Gpu> {
  with device(gpu)
  warped: [4, 4, 2]f32 = for r, col, ch {
    bilinear_sample(img, float(r) - 0.5, float(col) + 0.25, ch)
  }
  avg_pool_2d[4, 4, 2, 2, 2](warped)
}

fn main() <Gpu, Alloc> {
  img: [4, 4, 2]f32 = for r, col, ch { float(r * 4 + col + ch) }
  _ = warp_and_pool(img)
}
"#;

    let spirv_kernels = emit_gpu_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V emission failed: {e:?}"));
    let msl_kernels = emit_gpu_msl_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("MSL emission failed: {e:?}"));

    assert!(
        !spirv_kernels.is_empty(),
        "spatial primitives inside device(gpu) must emit SPIR-V kernels"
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
