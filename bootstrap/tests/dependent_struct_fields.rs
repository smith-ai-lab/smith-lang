//! Dependent struct fields where an array field's dimensions reference earlier
//! `Nat` / `Pos` fields of the same struct (e.g.
//! `struct Image { h: Pos; w: Pos; pixels: [h, w, 3]f32 }`):
//! compile-time shape checking on construction and update, projection of
//! `img.pixels` as `[img.h, img.w, 3]f32`, passing into generic functions
//! `fn f[h: Pos, w: Pos](x: [h, w, 3]f32)`, bounds proofs `0..img.h`/`0..img.w`,
//! refusal of mismatched shapes and `mut`/temporary projections, and native
//! execution via `smith run`, `smith test`, and `smith build`.

use std::process::Command;

use smith::{check, lower, scalar};

use crate::Test;
use crate::clock;
use crate::generate::{self, Gen};
use crate::numbers::with_header;
use crate::scratch;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "dependent_struct_fields_construct_return_unpack_and_generic_call",
        construct_return_unpack_and_generic_call,
    ),
    (
        "dependent_struct_fields_mismatched_dimensions_are_refused",
        mismatched_dimensions_are_refused,
    ),
    (
        "dependent_struct_fields_mut_and_bounds_safety",
        mut_and_bounds_safety,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "dependent_struct_fields_execute_in_every_native_target",
        execute_in_every_native_target,
    ),
    (
        "dependent_struct_fields_cli_run_test_build",
        cli_run_test_build,
    ),
];

fn stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout).unwrap()
}

/// Property: constructing, returning, updating, and unpacking a dependent
/// struct `Image { h: Pos; w: Pos; pixels: [h, w, 3]f32 }` preserves
/// compile-time shape and `0..img.h` / `0..img.w` bounds proofs across generic
/// calls, `for`, `loop`, `sum`, `mean`, nested structs, and static-to-dyn
/// construction.
fn construct_return_unpack_and_generic_call() {
    generate::check(
        18320,
        4,
        |g: &mut Gen| {
            let h = 1 + g.below(4);
            let w = 1 + g.below(4);
            let ri = g.below(h);
            let rj = g.below(w);
            let rc = g.below(3);
            (h, w, ri, rj, rc)
        },
        |&(h, w, ri, rj, rc)| {
            let source = with_header(format!(
                "struct Image {{\n\
                 \x20 h: Pos\n\
                 \x20 w: Pos\n\
                 \x20 pixels: [h, w, 3]f32\n\
                 }}\n\n\
                 struct Frame {{\n\
                 \x20 img: Image\n\
                 }}\n\n\
                 fn brighten[h: Pos, w: Pos](x: [h, w, 3]f32) -> [h, w, 3]f32 {{\n\
                 \x20 for i, j, c {{ x[i, j, c] + 1.0 }}\n\
                 }}\n\n\
                 fn at_3d(h: Pos, w: Pos, x: [h, w, 3]f32, r: 0..h, c: 0..w, ch: 0..3) -> f32 {{\n\
                 \x20 x[r, c, ch]\n\
                 }}\n\n\
                 fn make_image(h: Pos, w: Pos) -> Image {{\n\
                 \x20 data: [h, w, 3]f32 = for i, j, c {{ float(i) * 10.0 + float(j) * 2.0 + float(c) }}\n\
                 \x20 Image(pixels: data, w: w, h: h)\n\
                 }}\n\n\
                 fn run_case(h: Pos, w: Pos, ri: Nat, rj: Nat) -> (f32, f32, f32, f32) {{\n\
                 \x20 img = make_image(h, w)\n\
                 \x20 bright_px = brighten(img.pixels)\n\
                 \x20 updated = Image(..img, pixels: bright_px)\n\
                 \x20 frame = Frame(img: updated)\n\
                 \x20 mut loop_sum: f32 = 0.0\n\
                 \x20 loop i in 0..img.h {{\n\
                 \x20   loop j in 0..img.w {{\n\
                 \x20     loop_sum = loop_sum + img.pixels[i, j, 0]\n\
                 \x20   }}\n\
                 \x20 }}\n\
                 \x20 sample = if ri < updated.h and rj < updated.w {{\n\
                 \x20   at_3d(updated.h, updated.w, updated.pixels, ri, rj, {rc})\n\
                 \x20 }} else {{ -1.0 }}\n\
                 \x20 static_arr: [2, 2, 3]f32 = for i, j, c {{ float(i + j + c) }}\n\
                 \x20 small = Image(h: 2, w: 2, pixels: static_arr)\n\
                 \x20 (sample, sum(frame.img.pixels), loop_sum, mean(small.pixels))\n\
                 }}\n\n\
                 fn main() <Console, Alloc> {{\n\
                 \x20 h: Pos = {h}\n\
                 \x20 w: Pos = {w}\n\
                 \x20 (sample, total, lsum, m) = run_case(h, w, {ri}, {rj})\n\
                 \x20 print(\"{{sample}} {{total}} {{lsum}} {{m}}\")\n\
                 }}\n"
            ));
            let expected_sample = (ri as f32 * 10.0 + rj as f32 * 2.0 + rc as f32) + 1.0;
            let mut expected_total = 0.0f32;
            let mut expected_lsum = 0.0f32;
            for i in 0..h {
                for j in 0..w {
                    expected_lsum += i as f32 * 10.0 + j as f32 * 2.0;
                    for c in 0..3 {
                        expected_total += (i as f32 * 10.0 + j as f32 * 2.0 + c as f32) + 1.0;
                    }
                }
            }
            let expected_mean = {
                let mut s = 0.0f32;
                for i in 0..2 {
                    for j in 0..2 {
                        for c in 0..3 {
                            s += (i + j + c) as f32;
                        }
                    }
                }
                s / 12.0
            };
            let got = stdout(&source);
            let parts: Vec<f32> = got
                .split_whitespace()
                .map(|s| s.parse::<f32>().unwrap_or_else(|_| panic!("bad float `{s}` in `{got}`")))
                .collect();
            assert_eq!(parts.len(), 4, "got `{got}` for\n{source}");
            assert_eq!(parts[0], expected_sample, "sample for\n{source}");
            assert!(
                (parts[1] - expected_total).abs() <= 1e-3,
                "total {} != {} for\n{source}",
                parts[1],
                expected_total
            );
            assert!(
                (parts[2] - expected_lsum).abs() <= 1e-3,
                "loop_sum {} != {} for\n{source}",
                parts[2],
                expected_lsum
            );
            assert!(
                (parts[3] - expected_mean).abs() <= 1e-4,
                "mean {} != {} for\n{source}",
                parts[3],
                expected_mean
            );
        },
    );
}

/// Constructing `S(h: a, w: b, data: arr)` accepts `[a, b]f32` and refuses
/// mismatched dimensions (`[b, a]f32`, `[4, 4]f32` when `a, b` are runtime),
/// mismatched struct updates, forward field references, and non-`Nat` fields.
fn mismatched_dimensions_are_refused() {
    // 1. Swapped runtime dimensions `[b, a]f32` where `[a, b]f32` is needed.
    let swapped = with_header(
        "struct S {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 data: [h, w]f32\n\
         }\n\
         fn bad(a: Pos, b: Pos) -> S {\n\
         \x20 arr: [b, a]f32 = zeros()\n\
         \x20 S(h: a, w: b, data: arr)\n\
         }\n\
         fn main() <Console, Alloc> { _ = bad(2, 3) }\n"
            .to_string(),
    );
    let errs = check(swapped.as_bytes()).expect_err("must refuse [b, a]f32 for S(h: a, w: b)");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`[b, a]f32`") && e.message.contains("`[a, b]f32`")),
        "{errs:?}\nfor\n{swapped}"
    );

    // 2. Static `[4, 4]f32` when `a, b` are runtime values.
    let static_for_runtime = with_header(
        "struct S {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 data: [h, w]f32\n\
         }\n\
         fn bad(a: Pos, b: Pos) -> S {\n\
         \x20 arr: [4, 4]f32 = zeros()\n\
         \x20 S(h: a, w: b, data: arr)\n\
         }\n\
         fn main() <Console, Alloc> { _ = bad(4, 4) }\n"
            .to_string(),
    );
    let errs = check(static_for_runtime.as_bytes())
        .expect_err("must refuse [4, 4]f32 when a, b are runtime");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`[4, 4]f32`") && e.message.contains("`[a, b]f32`")),
        "{errs:?}\nfor\n{static_for_runtime}"
    );

    // 3. Updating `h` via `..img` without updating `data` is refused.
    let bad_update = with_header(
        "struct S {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 data: [h, w]f32\n\
         }\n\
         fn bad(s: S, other: Pos) -> S {\n\
         \x20 S(..s, h: other)\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 h: Pos = 2\n\
         \x20 w: Pos = 3\n\
         \x20 a: [h, w]f32 = zeros()\n\
         \x20 _ = bad(S(h: h, w: w, data: a), 4)\n\
         }\n"
            .to_string(),
    );
    let errs = check(bad_update.as_bytes()).expect_err("must refuse S(..s, h: other)");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`data`") && e.message.contains("`[other, s.w]f32`")),
        "{errs:?}\nfor\n{bad_update}"
    );

    // 4. Forward reference to a later field is refused.
    let forward_ref = with_header(
        "struct Bad {\n\
         \x20 data: [h]f32\n\
         \x20 h: Pos\n\
         }\n\
         fn use_bad(b: Bad) -> Pos { b.h }\n\
         fn main() <Console, Alloc> {\n\
         \x20 b = Bad(data: [1.0], h: 1)\n\
         \x20 print(\"{use_bad(b)}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(forward_ref.as_bytes()).expect_err("must refuse forward field reference");
    assert!(
        errs.iter().any(|e| e.message.contains("`h`")),
        "{errs:?}\nfor\n{forward_ref}"
    );

    // 5. Non-Nat field used as dimension is refused.
    let non_nat = with_header(
        "struct Bad {\n\
         \x20 x: f32\n\
         \x20 data: [x]f32\n\
         }\n\
         fn use_bad(b: Bad) -> f32 { b.x }\n\
         fn main() <Console, Alloc> {\n\
         \x20 b = Bad(x: 1.0, data: [1.0])\n\
         \x20 print(\"{use_bad(b)}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(non_nat.as_bytes()).expect_err("must refuse non-Nat field as dimension");
    assert!(
        errs.iter().any(|e| e.message.contains("`x`") && e.message.contains("Nat")),
        "{errs:?}\nfor\n{non_nat}"
    );

    // 6. Proven equality `if a == b` allows constructing `S(h: a, w: b, data: arr)`.
    let proven_eq = with_header(
        "struct S {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 data: [h, w]f32\n\
         }\n\
         fn ok(a: Pos, b: Pos) -> f32 {\n\
         \x20 arr: [b, a]f32 = for i, j { float(i + j) }\n\
         \x20 if a == b {\n\
         \x20   s = S(h: a, w: b, data: arr)\n\
         \x20   sum(s.data)\n\
         \x20 } else { 0.0 }\n\
         }\n\
         fn main() <Console, Alloc> { print(\"{ok(2, 2)}\") }\n"
            .to_string(),
    );
    assert_eq!(stdout(&proven_eq), "4.0\n");
}

/// Refuses mutating a dimension field, projecting a dependent field from a
/// `mut` or temporary struct, unproven indexing, and escaping a local struct's
/// dependent array field from a block.
fn mut_and_bounds_safety() {
    // 1. Assigning to a field named by another field's array type is refused.
    let assign_dim = with_header(
        "struct Image {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 pixels: [h, w, 3]f32\n\
         }\n\
         fn bad(img: Image) -> Image {\n\
         \x20 mut copy_img = img\n\
         \x20 copy_img.h = 5\n\
         \x20 copy_img\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 img = Image(h: 2, w: 2, pixels: zeros())\n\
         \x20 print(\"{bad(img).h}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(assign_dim.as_bytes()).expect_err("must refuse assigning to dimension field");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`h`") && e.message.contains("`pixels`")),
        "{errs:?}\nfor\n{assign_dim}"
    );

    // 2. Projecting a dependent field from a `mut` binding is refused.
    let project_mut = with_header(
        "struct Image {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 pixels: [h, w, 3]f32\n\
         }\n\
         fn bad(img: Image) -> f32 {\n\
         \x20 mut m = img\n\
         \x20 sum(m.pixels)\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 img = Image(h: 2, w: 2, pixels: zeros())\n\
         \x20 print(\"{bad(img)}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(project_mut.as_bytes()).expect_err("must refuse projecting from mut");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`pixels`") && e.message.contains("`m`")),
        "{errs:?}\nfor\n{project_mut}"
    );

    // 3. Projecting a dependent field from a temporary value is refused.
    let project_temp = with_header(
        "struct Image {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 pixels: [h, w, 3]f32\n\
         }\n\
         fn mk(h: Pos, w: Pos) -> Image {\n\
         \x20 Image(h: h, w: w, pixels: zeros())\n\
         }\n\
         fn bad(h: Pos, w: Pos) -> f32 { sum(mk(h, w).pixels) }\n\
         fn main() <Console, Alloc> { print(\"{bad(2, 2)}\") }\n"
            .to_string(),
    );
    let errs = check(project_temp.as_bytes()).expect_err("must refuse projecting from temporary");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`pixels`") && e.message.contains("temporary")),
        "{errs:?}\nfor\n{project_temp}"
    );

    // 4. Unproven index into `img.pixels` is refused naming `img.h`.
    let unproven_idx = with_header(
        "struct Image {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 pixels: [h, w, 3]f32\n\
         }\n\
         fn bad(img: Image, k: Nat) -> f32 {\n\
         \x20 img.pixels[k, 0, 0]\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 img = Image(h: 2, w: 2, pixels: zeros())\n\
         \x20 print(\"{bad(img, 0)}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(unproven_idx.as_bytes()).expect_err("must refuse unproven index");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("k < img.h")),
        "{errs:?}\nfor\n{unproven_idx}"
    );

    // 5. Dependent field cannot escape the block where its struct was bound.
    let escape_block = with_header(
        "struct Image {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 pixels: [h, w, 3]f32\n\
         }\n\
         fn mk(h: Pos, w: Pos) -> Image { Image(h: h, w: w, pixels: zeros()) }\n\
         fn bad(cond: bool, h: Pos, w: Pos) -> f32 {\n\
         \x20 p = if cond {\n\
         \x20   img = mk(h, w)\n\
         \x20   img.pixels\n\
         \x20 } else {\n\
         \x20   img2 = mk(h, w)\n\
         \x20   img2.pixels\n\
         \x20 }\n\
         \x20 sum(p)\n\
         }\n\
         fn main() <Console, Alloc> { print(\"{bad(true, 2, 2)}\") }\n"
            .to_string(),
    );
    let errs = check(escape_block.as_bytes()).expect_err("must refuse escaping img.pixels");
    assert!(
        errs.iter().any(|e| e.message.contains("escape")),
        "{errs:?}\nfor\n{escape_block}"
    );

    // 6. `..base` update from a `mut` binding overriding dimensions while
    // copying a dependent array field must be refused.
    let mut_base_override_dims = with_header(
        "struct Image {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 pixels: [h, w, 3]f32\n\
         }\n\
         fn bad(img: Image) -> Image {\n\
         \x20 mut m = img\n\
         \x20 Image(..m, h: 100, w: 100)\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 img = Image(h: 2, w: 2, pixels: zeros())\n\
         \x20 print(\"{bad(img).h}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(mut_base_override_dims.as_bytes())
        .expect_err("must refuse Image(..m, h: 100, w: 100) on mut base");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`pixels`") && e.message.contains("`[100, 100, 3]f32`")),
        "{errs:?}\nfor\n{mut_base_override_dims}"
    );

    // 7. `..base` update from a temporary value overriding dimensions while
    // copying a dependent array field must be refused.
    let temp_base_override_dims = with_header(
        "struct Image {\n\
         \x20 h: Pos\n\
         \x20 w: Pos\n\
         \x20 pixels: [h, w, 3]f32\n\
         }\n\
         fn mk(h: Pos, w: Pos) -> Image { Image(h: h, w: w, pixels: zeros()) }\n\
         fn bad() -> Image {\n\
         \x20 Image(..mk(2, 2), h: 100, w: 100)\n\
         }\n\
         fn main() <Console, Alloc> { print(\"{bad().h}\") }\n"
            .to_string(),
    );
    let errs = check(temp_base_override_dims.as_bytes())
        .expect_err("must refuse Image(..mk(2, 2), h: 100, w: 100) on temporary base");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`pixels`") && e.message.contains("`[100, 100, 3]f32`")),
        "{errs:?}\nfor\n{temp_base_override_dims}"
    );

    // 8. Static-to-dyn array coercion works in function calls, local bindings,
    // and return values (not just struct construction) without panicking.
    let static_to_dyn = with_header(
        "fn total(n: Pos, x: [n]f32) -> f32 { sum(x) }\n\
         fn ret_dyn(n: Pos) -> [n]f32\n\
         \x20 requires n == 2\n\
         {\n\
         \x20 a: [2]f32 = [1.0, 2.0]\n\
         \x20 a\n\
         }\n\
         fn run_cases(n: Pos) -> (f32, f32, f32) {\n\
         \x20 a: [2]f32 = [1.0, 2.0]\n\
         \x20 c1 = total(2, a)\n\
         \x20 c2 = if n == 2 {\n\
         \x20   x: [n]f32 = a\n\
         \x20   sum(x)\n\
         \x20 } else { 0.0 }\n\
         \x20 c3 = if n == 2 { sum(ret_dyn(n)) } else { 0.0 }\n\
         \x20 (c1, c2, c3)\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 (c1, c2, c3) = run_cases(2)\n\
         \x20 print(\"{c1} {c2} {c3}\")\n\
         }\n"
            .to_string(),
    );
    assert_eq!(stdout(&static_to_dyn), "3.0 3.0 3.0\n");
}

/// Property on every native target this machine can run: standalone executables
/// build and run dependent struct fields matching the reference model.
fn execute_in_every_native_target() {
    generate::check(
        18321,
        2,
        |g: &mut Gen| {
            let h = 1 + g.below(4);
            let w = 1 + g.below(4);
            (h, w)
        },
        |&(h, w)| {
            let source = with_header(format!(
                "struct Image {{\n\
                 \x20 h: Pos\n\
                 \x20 w: Pos\n\
                 \x20 pixels: [h, w, 3]f32\n\
                 }}\n\n\
                 fn scale[h: Pos, w: Pos](x: [h, w, 3]f32) -> [h, w, 3]f32 {{\n\
                 \x20 for i, j, c {{ x[i, j, c] * 2.0 }}\n\
                 }}\n\n\
                 fn make_image(h: Pos, w: Pos) -> Image {{\n\
                 \x20 data: [h, w, 3]f32 = for i, j, c {{ float(i + j + c) }}\n\
                 \x20 Image(h: h, w: w, pixels: data)\n\
                 }}\n\n\
                 fn main() <Console, Alloc> {{\n\
                 \x20 h: Pos = {h}\n\
                 \x20 w: Pos = {w}\n\
                 \x20 img = make_image(h, w)\n\
                 \x20 scaled = scale(img.pixels)\n\
                 \x20 print(\"{{sum(scaled)}}\")\n\
                 }}\n"
            ));
            let mut expected = 0.0f32;
            for i in 0..h {
                for j in 0..w {
                    for c in 0..3 {
                        expected += (i + j + c) as f32 * 2.0;
                    }
                }
            }
            let outcome = scalar::Outcome {
                stdout: format!("{expected:.1}\n").into_bytes(),
                status: 0,
            };
            for target in runnable() {
                runs_as(source.as_bytes(), target, &outcome);
            }
        },
    );
}

/// Verifies `smith run`, `smith test`, and `smith build` on CPU with a
/// dependent struct field program.
fn cli_run_test_build() {
    let dir = scratch::path("dep_struct_cli");
    std::fs::create_dir_all(&dir).unwrap();
    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let main_file = dir.join("image.smith");
    let test_file = dir.join("image_test.smith");

    let program = "use std.console (Console, print)\n\n\
        struct Image {\n\
        \x20 h: Pos\n\
        \x20 w: Pos\n\
        \x20 pixels: [h, w, 3]f32\n\
        }\n\n\
        fn brighten[h: Pos, w: Pos](x: [h, w, 3]f32) -> [h, w, 3]f32 {\n\
        \x20 for i, j, c { x[i, j, c] + 1.0 }\n\
        }\n\n\
        fn make_image(h: Pos, w: Pos) -> Image {\n\
        \x20 px: [h, w, 3]f32 = for i, j, c { float(i + j + c) }\n\
        \x20 Image(h: h, w: w, pixels: px)\n\
        }\n\n\
        fn main() <Console, Alloc> {\n\
        \x20 h: Pos = 2\n\
        \x20 w: Pos = 3\n\
        \x20 img = make_image(h, w)\n\
        \x20 bright = brighten(img.pixels)\n\
        \x20 print(\"{sum(bright)}\")\n\
        }\n";
    std::fs::write(&main_file, program).unwrap();

    let test_program = "use std.test (Failed, expect)\n\n\
        struct Image {\n\
        \x20 h: Pos\n\
        \x20 w: Pos\n\
        \x20 pixels: [h, w, 3]f32\n\
        }\n\n\
        fn total[h: Pos, w: Pos](x: [h, w, 3]f32) -> f32 { sum(x) }\n\n\
        pub fn test_dependent_struct_field_roundtrip() -> Result[(), Failed] <Alloc> {\n\
        \x20 h: Pos = 2\n\
        \x20 w: Pos = 3\n\
        \x20 px: [h, w, 3]f32 = for i, j, c { float(i + j + c) }\n\
        \x20 img = Image(h: h, w: w, pixels: px)\n\
        \x20 expect { total(img.pixels) == 45.0 }\n\
        }\n";
    std::fs::write(&test_file, test_program).unwrap();

    // 1. smith run
    let run_out =
        clock::output_within(Command::new(smith_bin).arg("run").arg(&main_file), true).unwrap();
    assert!(
        run_out.status.success(),
        "smith run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "63.0\n");

    // 2. smith test
    let test_out = clock::output_within(
        Command::new(smith_bin)
            .current_dir(&dir)
            .arg("test")
            .arg("image_test.smith"),
        true,
    )
    .unwrap();
    assert!(
        test_out.status.success(),
        "smith test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&test_out.stdout),
        String::from_utf8_lossy(&test_out.stderr)
    );

    let out_bin = dir.join("image");

    // 3. smith build + run binary
    let build_out = clock::output_within(
        Command::new(smith_bin)
            .current_dir(&dir)
            .arg("build")
            .arg("image.smith"),
        true,
    )
    .unwrap();
    assert!(
        build_out.status.success(),
        "smith build failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );
    let bin_out = clock::output_within(&mut Command::new(&out_bin), true).unwrap();
    assert!(
        bin_out.status.success(),
        "built binary failed: {}",
        String::from_utf8_lossy(&bin_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&bin_out.stdout), "63.0\n");
}
