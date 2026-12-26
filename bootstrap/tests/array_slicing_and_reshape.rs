//! Compile-time static array slicing (`x[start..end]`, `x[..end]`, `x[start..]`, `x[..]`)
//! and shape-checked `reshape` (`reshape[d0, d1, ...](x)` and context-inferred `reshape(x)`),
//! across evaluator, native executables, `device(gpu)` (SPIR-V & MSL + `with gpu.cpu()`),
//! `std.autodiff`, and compile-time error checks.

use smith::{check, emit_gpu_kernels, emit_gpu_msl_kernels, lower, scalar};

use crate::Test;
use crate::numbers::with_header;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "static_array_slicing_1d_and_multidim_inline_and_boxed",
        static_array_slicing_1d_and_multidim_inline_and_boxed,
    ),
    (
        "reshape_explicit_and_inferred_roundtrips_across_ranks",
        reshape_explicit_and_inferred_roundtrips_across_ranks,
    ),
    (
        "slicing_and_reshape_in_device_gpu_emit_spirv_and_msl_and_run_on_cpu",
        slicing_and_reshape_in_device_gpu_emit_spirv_and_msl_and_run_on_cpu,
    ),
    (
        "autodiff_grad_through_static_slicing_and_reshape",
        autodiff_grad_through_static_slicing_and_reshape,
    ),
    (
        "slicing_and_reshape_compile_errors_reject_invalid_bounds_and_shapes",
        slicing_and_reshape_compile_errors_reject_invalid_bounds_and_shapes,
    ),
    (
        "non_copy_array_slicing_and_reshape_enforce_ownership",
        non_copy_array_slicing_and_reshape_enforce_ownership,
    ),
    (
        "gpu_kernel_reshape_captured_and_unboxed_to_boxed_emit_spirv_and_msl",
        gpu_kernel_reshape_captured_and_unboxed_to_boxed_emit_spirv_and_msl,
    ),
];

pub const MACHINE: &[Test] = &[(
    "slicing_and_reshape_run_in_every_executable",
    slicing_and_reshape_run_in_every_executable,
)];

fn stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout).unwrap()
}

/// Checks 1D and 2D/3D static array slicing across inline and boxed arrays,
/// open-ended bounds (`..end`, `start..`, `..`), zero-length slices, and
/// value-generic `Nat` arithmetic bounds.
fn static_array_slicing_1d_and_multidim_inline_and_boxed() {
    let source = with_header(
        "fn first_half[n: Nat](xs: [n]f32) -> [n / 2]f32 {\n\
         \x20 xs[0..(n / 2)]\n\
         }\n\n\
         fn main() <Console, Alloc> {\n\
         \x20 obs: [195]f32 = for i { float(i) }\n\
         \x20 pixels: [192]f32 = obs[0..192]\n\
         \x20 tail: [3]f32 = obs[192..195]\n\
         \x20 head4: [4]f32 = obs[..4]\n\
         \x20 tail3: [3]f32 = obs[192..]\n\
         \x20 full: [195]f32 = obs[..]\n\
         \x20 empty: [0]f32 = obs[5..5]\n\
         \x20 half: [3]f32 = first_half([10.0, 20.0, 30.0, 40.0, 50.0, 60.0])\n\
         \x20 grid: [4, 2, 3]f32 = for a, b, c {\n\
         \x20   float(a) * 100.0 + float(b) * 10.0 + float(c)\n\
         \x20 }\n\
         \x20 mid: [2, 2, 3]f32 = grid[1..3]\n\
         \x20 print(\"{pixels[0]} {pixels[191]} {tail[0]} {tail[2]} {head4[3]} {tail3[1]} {full[194]} {half[2]} {mid[0, 1, 2]} {mid[1, 0, 1]} {sum(empty)}\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(
        stdout(&source),
        "0.0 191.0 192.0 194.0 3.0 193.0 194.0 30.0 112.0 201.0 0.0\n"
    );
}

/// Checks explicit `reshape[d0, d1, ...](x)` and context-inferred `reshape(x)`
/// across 1D->3D, 3D->2D, 2D->1D, roundtrips, integer arrays crossing the
/// boxed/unboxed threshold, and user shadowing.
fn reshape_explicit_and_inferred_roundtrips_across_ranks() {
    let source = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 obs: [195]f32 = for i { float(i) }\n\
         \x20 img = reshape[8, 8, 3](obs[0..192])\n\
         \x20 mat: [16, 12]f32 = reshape(img)\n\
         \x20 flat = reshape[192](mat)\n\
         \x20 // Verify row-major mapping: (row 2, col 5, ch 1) = (2 * 8 + 5) * 3 + 1 = 64\n\
         \x20 // In [16, 12]: 64 = 5 * 12 + 4\n\
         \x20 ints: [20]i32 = for i { i }\n\
         \x20 imat = reshape[4, 5](ints)\n\
         \x20 iflat: [20]i32 = reshape(imat)\n\
         \x20 small: [6]f32 = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]\n\
         \x20 s2d = reshape[2, 3](small)\n\
         \x20 s1d: [6]f32 = reshape(s2d)\n\
         \x20 print(\"{img[2, 5, 1]} {mat[5, 4]} {flat[64]} {imat[3, 2]} {iflat[17]} {s2d[1, 2]} {s1d[5]}\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(stdout(&source), "64.0 64.0 64.0 17 17 6.0 6.0\n");

    // User function named `reshape` shadows the built-in helper.
    let shadow = with_header(
        "fn reshape(x: f32) -> f32 { x + 1.0 }\n\
         fn main() <Console, Alloc> { print(\"{reshape(41.0)}\") }\n"
            .to_string(),
    );
    assert_eq!(stdout(&shadow), "42.0\n");
}

/// Checks both `x[a..b]` and `reshape` inside `device(gpu)` / `with device(gpu)`:
/// SPIR-V and MSL kernel emission succeed, and `with gpu.cpu()` computes exact results.
fn slicing_and_reshape_in_device_gpu_emit_spirv_and_msl_and_run_on_cpu() {
    let source = "use std.console (Console, print)\n\
                  use std.gpu\n\n\
                  fn process_gpu(obs: [195]f32) -> ([8, 8, 3]f32, [3]f32) <Gpu> {\n\
                  \x20 with device(gpu)\n\
                  \x20 img = reshape[8, 8, 3](obs[0..192])\n\
                  \x20 scaled = for r, c, ch { img[r, c, ch] * 2.0 }\n\
                  \x20 tail: [3]f32 = for k { obs[192..195][k] + 10.0 }\n\
                  \x20 (scaled, tail)\n\
                  }\n\n\
                  fn boxed_offset_gpu(xs: [64]f32) -> [4, 5]f32 <Gpu> {\n\
                  \x20 device(gpu) {\n\
                  \x20   sub = reshape[4, 5](xs[20..40])\n\
                  \x20   for r, c { sub[r, c] + 1.0 }\n\
                  \x20 }\n\
                  }\n\n\
                  fn main() <Console, Alloc> {\n\
                  \x20 obs: [195]f32 = for i { float(i) }\n\
                  \x20 xs: [64]f32 = for i { float(i) }\n\
                  \x20 with gpu.cpu()\n\
                  \x20 (scaled, tail) = process_gpu(obs)\n\
                  \x20 off = boxed_offset_gpu(xs)\n\
                  \x20 print(\"{scaled[2, 5, 1]} {tail[0]} {tail[2]} {off[0, 0]} {off[3, 4]}\")\n\
                  }\n";
    let spirv = emit_gpu_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V emission failed: {e:?}"));
    assert!(
        spirv.len() >= 3,
        "expected at least 3 SPIR-V kernels, got {}",
        spirv.len()
    );
    let msl = emit_gpu_msl_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("MSL emission failed: {e:?}"));
    assert!(
        msl.len() >= 3,
        "expected at least 3 MSL kernels, got {}",
        msl.len()
    );
    assert_eq!(stdout(source), "128.0 202.0 204.0 21.0 40.0\n");
}

/// Checks `std.autodiff.grad` through 1D/2D static slicing, explicit and
/// context-inferred `reshape`, combined slice+reshape, and constant (non-active)
/// slices/reshapes.
fn autodiff_grad_through_static_slicing_and_reshape() {
    let source = "use std.console (Console, print)\n\
                  use std.autodiff (grad)\n\n\
                  fn slice_1d_loss(x: [6]f32) -> f32 {\n\
                  \x20 s = x[2..5]\n\
                  \x20 sum(for i { s[i] * s[i] })\n\
                  }\n\n\
                  fn slice_2d_loss(m: [4, 2]f32) -> f32 {\n\
                  \x20 sub = m[1..3]\n\
                  \x20 sum(for r, c { sub[r, c] * float(r + 1) })\n\
                  }\n\n\
                  fn reshape_loss(x: [6]f32, w: [6]f32) -> f32 {\n\
                  \x20 xm = reshape[2, 3](x)\n\
                  \x20 wm: [2, 3]f32 = reshape(w)\n\
                  \x20 sum(for r, c { xm[r, c] * wm[r, c] })\n\
                  }\n\n\
                  fn slice_and_reshape_loss(obs: [6]f32) -> f32 {\n\
                  \x20 img = reshape[2, 2](obs[1..5])\n\
                  \x20 tail = obs[5..]\n\
                  \x20 sum(for r, c { img[r, c] * img[r, c] }) + tail[0] * 3.0\n\
                  }\n\n\
                  fn main() <Console, Alloc> {\n\
                  \x20 g1 = grad(slice_1d_loss)([1.0, 2.0, 3.0, 4.0, 5.0, 6.0])\n\
                  \x20 m: [4, 2]f32 = for r, c { float(r * 2 + c) }\n\
                  \x20 g2 = grad(slice_2d_loss)(m)\n\
                  \x20 g3 = grad(reshape_loss)([1.0, 1.0, 1.0, 1.0, 1.0, 1.0], [2.0, 3.0, 4.0, 5.0, 6.0, 7.0])\n\
                  \x20 g4 = grad(slice_and_reshape_loss)([10.0, 1.0, 2.0, 3.0, 4.0, 5.0])\n\
                  \x20 print(\"{g1[0]} {g1[1]} {g1[2]} {g1[3]} {g1[4]} {g1[5]}\")\n\
                  \x20 print(\"{g2[0, 0]} {g2[1, 0]} {g2[2, 1]} {g2[3, 0]}\")\n\
                  \x20 print(\"{g3[0]} {g3[2]} {g3[5]}\")\n\
                  \x20 print(\"{g4[0]} {g4[1]} {g4[4]} {g4[5]}\")\n\
                  }\n";
    assert_eq!(
        stdout(source),
        "0.0 0.0 6.0 8.0 10.0 0.0\n0.0 1.0 2.0 0.0\n2.0 4.0 7.0\n0.0 2.0 8.0 3.0\n"
    );
}

/// Checks compile-time diagnostics for out-of-bounds slices, reversed slices,
/// non-constant slice bounds, mismatched reshape element counts, missing
/// reshape target shape, and non-constant reshape dimensions.
fn slicing_and_reshape_compile_errors_reject_invalid_bounds_and_shapes() {
    let cases: &[(&str, &str)] = &[
        // Out-of-bounds slice end
        (
            "fn main() {\n  x: [5]f32 = zeros()\n  _ = x[0..6]\n}\n",
            "out of bounds",
        ),
        // Reversed slice
        (
            "fn main() {\n  x: [6]f32 = zeros()\n  _ = x[5..2]\n}\n",
            "must not exceed",
        ),
        // Non-constant slice bound
        (
            "fn f(x: [6]f32, k: Nat) -> [2]f32 { x[0..k] }\n\
             fn main() {\n  x: [6]f32 = zeros()\n  _ = f(x, 2)\n}\n",
            "compile-time constant",
        ),
        // Mismatched reshape element counts (explicit)
        (
            "fn main() {\n  x: [6]f32 = zeros()\n  _ = reshape[2, 4](x)\n}\n",
            "6 elements",
        ),
        // Mismatched reshape element counts (inferred)
        (
            "fn main() {\n  x: [6]f32 = zeros()\n  y: [2, 4]f32 = reshape(x)\n  _ = y\n}\n",
            "8 elements",
        ),
        // Reshape missing target shape
        (
            "fn main() {\n  x: [6]f32 = zeros()\n  _ = reshape(x)\n}\n",
            "target shape",
        ),
        // Non-constant reshape dimension
        (
            "fn f(x: [6]f32, k: Nat) { _ = reshape[k, 2](x) }\n\
             fn main() {\n  x: [6]f32 = zeros()\n  f(x, 3)\n}\n",
            "compile-time constant",
        ),
    ];
    for &(source, expected_phrase) in cases {
        let errs = check(source.as_bytes()).expect_err(&format!("should fail:\n{source}"));
        let msg = errs
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            msg.contains(expected_phrase),
            "expected `{expected_phrase}` in `{msg}` for:\n{source}"
        );
    }
}

/// Checks ownership rules on non-`Copy` fixed-size arrays (`[4]List[i64]`):
/// - `reshape` without `take` is a compile error;
/// - `reshape` on a lent array is a compile error;
/// - using the source array after `reshape[2, 2](take xs)` is a compile error;
/// - returning, storing, or taking a static slice `xs[1..3]` is a compile error;
/// - mutating/moving `xs` while a lent slice binding `ys = xs[1..3]` is live is a compile error;
/// - valid `reshape[2, 2](take xs)` transfers ownership cleanly and runs without UAF/double-free.
fn non_copy_array_slicing_and_reshape_enforce_ownership() {
    let invalid: &[(&str, &str)] = &[
        // Returning a static slice of a non-Copy array directly
        (
            "fn bad_slice_ret(xs: [4]List[i64]) -> [2]List[i64] {\n\
             \x20 xs[1..3]\n\
             }\n\
             fn main() <Alloc> {\n\
             \x20 xs: [4]List[i64] = [[1], [2], [3], [4]]\n\
             \x20 _ = bad_slice_ret(xs)\n\
             }\n",
            "lent",
        ),
        // Binding and returning a static slice of a non-Copy array
        (
            "fn bad_slice_bind_ret(xs: [4]List[i64]) -> [2]List[i64] {\n\
             \x20 ys = xs[1..3]\n\
             \x20 ys\n\
             }\n\
             fn main() <Alloc> {\n\
             \x20 xs: [4]List[i64] = [[1], [2], [3], [4]]\n\
             \x20 _ = bad_slice_bind_ret(xs)\n\
             }\n",
            "lent",
        ),
        // Moving source array while a non-Copy static slice binding is still used
        (
            "fn consume(xs: take [4]List[i64]) { _ = xs }\n\
             fn bad_slice_uaf(xs: take [4]List[i64]) -> Nat {\n\
             \x20 ys = xs[1..3]\n\
             \x20 consume(take xs)\n\
             \x20 ys[0].size\n\
             }\n\
             fn main() <Alloc> {\n\
             \x20 xs: [4]List[i64] = [[1], [2], [3], [4]]\n\
             \x20 _ = bad_slice_uaf(take xs)\n\
             }\n",
            "borrows",
        ),
        // Calling reshape on a non-Copy array without `take`
        (
            "fn main() <Alloc> {\n\
             \x20 xs: [4]List[i64] = [[1], [2], [3], [4]]\n\
             \x20 ys = reshape[2, 2](xs)\n\
             \x20 _ = ys\n\
             }\n",
            "take",
        ),
        // Calling reshape on a lent non-Copy parameter
        (
            "fn bad_reshape_lent(xs: [4]List[i64]) -> [2, 2]List[i64] {\n\
             \x20 reshape[2, 2](take xs)\n\
             }\n\
             fn main() <Alloc> {\n\
             \x20 xs: [4]List[i64] = [[1], [2], [3], [4]]\n\
             \x20 _ = bad_reshape_lent(xs)\n\
             }\n",
            "lent",
        ),
        // Using source array after ownership transfer via `reshape[2, 2](take xs)`
        (
            "fn main() <Alloc> {\n\
             \x20 xs: [4]List[i64] = [[1], [2], [3], [4]]\n\
             \x20 ys = reshape[2, 2](take xs)\n\
             \x20 _ = xs[0].size + ys[0, 0].size\n\
             }\n",
            "given away",
        ),
    ];
    for &(source, expected_phrase) in invalid {
        let errs = check(source.as_bytes()).expect_err(&format!("should fail:\n{source}"));
        let msg = errs
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            msg.contains(expected_phrase),
            "expected `{expected_phrase}` in `{msg}` for:\n{source}"
        );
    }

    // Valid ownership transfer via `reshape[2, 2](take xs)` and lent read of `xs[1..3]`.
    let valid = "use std.console (Console, print)\n\n\
                 fn read_slice_sizes(xs: [4]List[i64]) -> Nat {\n\
                 \x20 ys = xs[1..3]\n\
                 \x20 ys[0].size + ys[1].size\n\
                 }\n\n\
                 fn main() <Console, Alloc> {\n\
                 \x20 xs: [4]List[i64] = [[10], [20, 21], [30, 31, 32], [40]]\n\
                 \x20 s = read_slice_sizes(xs)\n\
                 \x20 mat = reshape[2, 2](take xs)\n\
                 \x20 print(\"{s} {mat[0, 1].size} {mat[1, 0].size} {mat[1, 1].size}\")\n\
                 }\n";
    assert_eq!(stdout(valid), "5 2 3 1\n");
}

/// Checks `reshape` directly inside `device(gpu)` `for` kernels:
/// 1. Captured boxed array `xs: [64]f32` reshaped to `[8, 8]f32` inside `for r, c`.
/// 2. Captured unboxed array `xs: [20]i32` reshaped to boxed `[4, 5]i32` inside `for r, c`.
/// 3. Local unboxed array `[20]i32` reshaped to boxed `[4, 5]i32` inside `for r, c` (uses `Op::Frame`, not `System::Allocate`).
///
/// Verifies both SPIR-V and MSL emission succeed and `with gpu.cpu()` matches expected output.
fn gpu_kernel_reshape_captured_and_unboxed_to_boxed_emit_spirv_and_msl() {
    let source = "use std.console (Console, print)\n\
                  use std.gpu\n\n\
                  fn captured_reshape_f32(xs: [64]f32) -> [8, 8]f32 <Gpu> {\n\
                  \x20 device(gpu) {\n\
                  \x20   for r, c { reshape[8, 8](xs)[r, c] + 1.0 }\n\
                  \x20 }\n\
                  }\n\n\
                  fn unboxed_to_boxed_captured_i32(xs: [20]i32) -> [4, 5]i32 <Gpu> {\n\
                  \x20 device(gpu) {\n\
                  \x20   for r, c { reshape[4, 5](xs)[r, c] }\n\
                  \x20 }\n\
                  }\n\n\
                  fn unboxed_to_boxed_local_i32(base: 0..1000) -> [4, 5]i32 <Gpu> {\n\
                  \x20 device(gpu) {\n\
                  \x20   for r, c {\n\
                  \x20     local: [20]i32 = for k { base + k }\n\
                  \x20     reshape[4, 5](local)[r, c]\n\
                  \x20   }\n\
                  \x20 }\n\
                  }\n\n\
                  fn main() <Console, Alloc> {\n\
                  \x20 xs_f32: [64]f32 = for i { float(i) }\n\
                  \x20 xs_i32: [20]i32 = for i { i }\n\
                  \x20 with gpu.cpu()\n\
                  \x20 a = captured_reshape_f32(xs_f32)\n\
                  \x20 b = unboxed_to_boxed_captured_i32(xs_i32)\n\
                  \x20 c = unboxed_to_boxed_local_i32(100)\n\
                  \x20 print(\"{a[0, 0]} {a[2, 5]} {a[7, 7]} {b[0, 0]} {b[3, 2]} {b[3, 4]} {c[0, 0]} {c[3, 2]} {c[3, 4]}\")\n\
                  }\n";
    let spirv = emit_gpu_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V emission failed: {e:?}"));
    assert!(
        spirv.len() >= 3,
        "expected at least 3 SPIR-V kernels, got {}",
        spirv.len()
    );
    let msl = emit_gpu_msl_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("MSL emission failed: {e:?}"));
    assert!(
        msl.len() >= 3,
        "expected at least 3 MSL kernels, got {}",
        msl.len()
    );
    assert_eq!(stdout(source), "1.0 22.0 64.0 0 17 19 100 117 119\n");
}

/// Checks static slicing, reshape, `with gpu.cpu()`, and `std.autodiff.grad`
/// in every runnable native executable target.
fn slicing_and_reshape_run_in_every_executable() {
    let source = "use std.console (Console, print)\n\
                  use std.gpu\n\
                  use std.autodiff (grad)\n\n\
                  fn loss(x: [6]f32) -> f32 {\n\
                  \x20 m = reshape[2, 2](x[1..5])\n\
                  \x20 sum(for r, c { m[r, c] * m[r, c] })\n\
                  }\n\n\
                  fn gpu_step(obs: [195]f32) -> f32 <Gpu> {\n\
                  \x20 with device(gpu)\n\
                  \x20 img = reshape[8, 8, 3](obs[0..192])\n\
                  \x20 scaled = for r, c, ch { img[r, c, ch] * 2.0 }\n\
                  \x20 scaled[2, 5, 1] + obs[192..195][2]\n\
                  }\n\n\
                  fn main() <Console, Alloc> {\n\
                  \x20 obs: [195]f32 = for i { float(i) }\n\
                  \x20 with gpu.cpu()\n\
                  \x20 v = gpu_step(obs)\n\
                  \x20 g = grad(loss)([10.0, 1.0, 2.0, 3.0, 4.0, 10.0])\n\
                  \x20 print(\"{v} {g[0]} {g[1]} {g[4]} {g[5]}\")\n\
                  }\n";
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let expected = scalar::run(&program);
    assert_eq!(expected.status, 0);
    assert_eq!(expected.stdout, b"322.0 0.0 2.0 8.0 0.0\n");
    for target in runnable() {
        runs_as(source.as_bytes(), target, &expected);
    }
}
