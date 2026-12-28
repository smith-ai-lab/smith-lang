//! Runtime-valued dependent array dimensions on CPU: `[n]T` and `[h, w, 3]T`
//! where `n: Nat` / `h: Pos, w: Pos` are immutable runtime bindings, with
//! compile-time shape and bounds checking, generic function instantiation,
//! refusal of `mut` dimensions and mismatched shapes, and zero-overhead static
//! layout preserved for compile-time constant dimensions.

use smith::{check, compile, lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::with_header;
use crate::targets::{any, runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "runtime_arrays_zeros_for_indexing_and_generic_calls",
        runtime_zeros_for_indexing_and_generic_calls,
    ),
    (
        "runtime_arrays_distinct_dims_refused_unless_proven_equal",
        distinct_runtime_dims_refused_unless_proven_equal,
    ),
    (
        "runtime_arrays_mut_dimension_variable_is_refused",
        mut_dimension_variable_is_refused,
    ),
    (
        "runtime_arrays_ops_mutation_subarrays_and_empty",
        runtime_array_ops_mutation_subarrays_and_empty,
    ),
    (
        "runtime_arrays_static_dimensions_keep_zero_overhead_static_layout",
        static_dimensions_keep_zero_overhead_static_layout,
    ),
];

pub const MACHINE: &[Test] = &[(
    "runtime_arrays_execute_in_every_native_target",
    runtime_arrays_execute_in_every_native_target,
)];

fn stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout).unwrap()
}

/// Property: for every immutable runtime `n: Nat` and `h: Pos, w: Pos`,
/// `zeros()`, `for i, j, c { ... }`, safe indexing with `0..n` / `0..h` / `0..w`,
/// and passing to generic `fn blend[h: Pos, w: Pos](a: [h, w, 3]f32, b: [h, w, 3]f32) -> [h, w, 3]f32`
/// compile and produce exact results matching the reference model.
fn runtime_zeros_for_indexing_and_generic_calls() {
    generate::check(
        18310,
        6,
        |g: &mut Gen| {
            let n = 1 + g.below(5);
            let h = 1 + g.below(4);
            let w = 1 + g.below(4);
            let ri = g.below(h);
            let rj = g.below(w);
            let rc = g.below(3);
            (n, h, w, ri, rj, rc)
        },
        |&(n, h, w, ri, rj, rc)| {
            let source = with_header(format!(
                "fn blend[h: Pos, w: Pos](a: [h, w, 3]f32, b: [h, w, 3]f32) -> [h, w, 3]f32 {{\n\
                 \x20 for i, j, c {{ a[i, j, c] + b[i, j, c] }}\n\
                 }}\n\n\
                 fn at_1d(n: Nat, xs: [n]f32, i: 0..n) -> f32 {{ xs[i] }}\n\n\
                 fn at_3d(h: Pos, w: Pos, img: [h, w, 3]f32, r: 0..h, c: 0..w, ch: 0..3) -> f32 {{\n\
                 \x20 img[r, c, ch]\n\
                 }}\n\n\
                 fn run_case(n: Nat, h: Pos, w: Pos, ri: Nat, rj: Nat) -> (f32, f32, f32) {{\n\
                 \x20 z: [n]f32 = zeros()\n\
                 \x20 a: [h, w, 3]f32 = for i, j, c {{ float(i) * 10.0 + float(j) * 2.0 + float(c) }}\n\
                 \x20 b: [h, w, 3]f32 = for i, j, c {{ float(i + j + c) }}\n\
                 \x20 blended = blend(a, b)\n\
                 \x20 z0 = if 0 < n {{ at_1d(n, z, 0) }} else {{ -1.0 }}\n\
                 \x20 sample = if ri < h and rj < w {{ at_3d(h, w, blended, ri, rj, {rc}) }} else {{ -1.0 }}\n\
                 \x20 (z0, sample, sum(blended))\n\
                 }}\n\n\
                 fn main() <Console, Alloc> {{\n\
                 \x20 n: Nat = {n}\n\
                 \x20 h: Pos = {h}\n\
                 \x20 w: Pos = {w}\n\
                 \x20 (z0, sample, total) = run_case(n, h, w, {ri}, {rj})\n\
                 \x20 print(\"{{z0}} {{sample}} {{total}}\")\n\
                 }}\n"
            ));
            let expected_sample =
                (ri as f32 * 10.0 + rj as f32 * 2.0 + rc as f32) + ((ri + rj + rc) as f32);
            let mut expected_total = 0.0f32;
            for i in 0..h {
                for j in 0..w {
                    for c in 0..3 {
                        expected_total += (i as f32 * 10.0 + j as f32 * 2.0 + c as f32)
                            + ((i + j + c) as f32);
                    }
                }
            }
            let got = stdout(&source);
            let parts: Vec<f32> = got
                .split_whitespace()
                .map(|s| s.parse::<f32>().unwrap_or_else(|_| panic!("bad float `{s}` in `{got}`")))
                .collect();
            assert_eq!(parts.len(), 3, "got `{got}` for\n{source}");
            assert_eq!(parts[0], 0.0, "zeros()[0] for\n{source}");
            assert_eq!(parts[1], expected_sample, "sample for\n{source}");
            assert!(
                (parts[2] - expected_total).abs() <= 1e-3,
                "sum {} != {} for\n{source}",
                parts[2],
                expected_total
            );
        },
    );
}

/// Property: distinct runtime bindings `n: Nat` and `m: Nat` are refused when
/// passing `[n]f32` where `[m]f32` is expected or adding `[n]f32 + [m]f32`
/// without a proof that `n == m`, while `if n == m` / `requires n == m` allows it;
/// unproven indexing `xs[i]` is also refused.
fn distinct_runtime_dims_refused_unless_proven_equal() {
    // 1. Passing `[n]f32` where `[m]f32` is expected is refused.
    let mismatch_call = with_header(
        "fn take_m(m: Nat, xs: [m]f32) -> f32 { sum(xs) }\n\
         fn bad(n: Nat, m: Nat) -> f32 {\n\
         \x20 xs: [n]f32 = zeros()\n\
         \x20 take_m(m, xs)\n\
         }\n\
         fn main() <Console, Alloc> { print(\"{bad(3, 3)}\") }\n"
            .to_string(),
    );
    let errs = check(mismatch_call.as_bytes()).expect_err("must refuse [n]f32 as [m]f32");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`[n]f32`") && e.message.contains("`[m]f32`")),
        "{errs:?}\nfor\n{mismatch_call}"
    );

    // 2. Adding `[n]f32 + [m]f32` without proof `n == m` is refused.
    let mismatch_add = with_header(
        "fn bad_add(n: Nat, m: Nat) -> [n]f32 {\n\
         \x20 a: [n]f32 = zeros()\n\
         \x20 b: [m]f32 = zeros()\n\
         \x20 a + b\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 x = bad_add(3, 3)\n\
         \x20 print(\"{sum(x)}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(mismatch_add.as_bytes()).expect_err("must refuse [n]f32 + [m]f32");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`[n]f32`") && e.message.contains("`[m]f32`")),
        "{errs:?}\nfor\n{mismatch_add}"
    );

    // 3. Generic function with two mismatched runtime arrays is refused.
    let mismatch_generic = with_header(
        "fn combine[k: Nat](a: [k]f32, b: [k]f32) -> [k]f32 { for i { a[i] + b[i] } }\n\
         fn bad_gen(n: Nat, m: Nat) -> [n]f32 {\n\
         \x20 a: [n]f32 = zeros()\n\
         \x20 b: [m]f32 = zeros()\n\
         \x20 combine(a, b)\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 x = bad_gen(3, 4)\n\
         \x20 print(\"{sum(x)}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(mismatch_generic.as_bytes()).expect_err("must refuse combine([n], [m])");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`[n]f32`") && e.message.contains("`[m]f32`")),
        "{errs:?}\nfor\n{mismatch_generic}"
    );

    // 4. Adding `[n]f32 + [m]f32` WITH a proof `if n == m` compiles and runs.
    let proven_add = with_header(
        "fn add_if_eq(n: Nat, m: Nat) -> f32 {\n\
         \x20 a: [n]f32 = for i { float(i) + 1.0 }\n\
         \x20 b: [m]f32 = for i { float(i) * 2.0 }\n\
         \x20 if n == m {\n\
         \x20   c: [n]f32 = a + b\n\
         \x20   sum(c)\n\
         \x20 } else {\n\
         \x20   -1.0\n\
         \x20 }\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 print(\"{add_if_eq(4, 4)} {add_if_eq(4, 5)}\")\n\
         }\n"
            .to_string(),
    );
    // (1+0) + (2+2) + (3+4) + (4+6) = 1 + 4 + 7 + 10 = 22.0
    assert_eq!(stdout(&proven_add), "22.0 -1.0\n");

    // 5. Unproven index `xs[i]` on `[n]f32` is refused naming `i < n`.
    let bad_index = with_header(
        "fn bad_idx(n: Nat, i: Nat) -> f32 {\n\
         \x20 xs: [n]f32 = zeros()\n\
         \x20 xs[i]\n\
         }\n\
         fn main() <Console, Alloc> { print(\"{bad_idx(4, 2)}\") }\n"
            .to_string(),
    );
    let errs = check(bad_index.as_bytes()).expect_err("must refuse unproven xs[i]");
    assert!(
        errs.iter().any(|e| e.message.contains("i < n")),
        "{errs:?}\nfor\n{bad_index}"
    );
}

/// Using a `mut` variable (local or parameter) as an array dimension is refused
/// at compile time so reassigning a dimension variable can never happen.
fn mut_dimension_variable_is_refused() {
    let mut_local = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 mut n: Nat = 4\n\
         \x20 xs: [n]f32 = zeros()\n\
         \x20 n = 5\n\
         \x20 print(\"{sum(xs)} {n}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(mut_local.as_bytes()).expect_err("must refuse mut local dimension");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`n`") && e.message.contains("mut")),
        "{errs:?}\nfor\n{mut_local}"
    );

    let mut_param = with_header(
        "fn bad(n: mut Nat, xs: [n]f32) -> f32 {\n\
         \x20 n = 10\n\
         \x20 sum(xs)\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 mut n: Nat = 4\n\
         \x20 k: Nat = 4\n\
         \x20 xs: [k]f32 = zeros()\n\
         \x20 print(\"{bad(mut n, xs)}\")\n\
         }\n"
            .to_string(),
    );
    let errs = check(mut_param.as_bytes()).expect_err("must refuse mut parameter dimension");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("`n`") && e.message.contains("mut")),
        "{errs:?}\nfor\n{mut_param}"
    );
}

/// Runtime arrays support element-wise arithmetic, `map`, `mean` (for `Pos`),
/// copy-on-write `mut` indexed assignment, sub-array indexing, and empty `n = 0`.
fn runtime_array_ops_mutation_subarrays_and_empty() {
    let source = with_header(
        "fn double_f(x: f32) -> f32 { x * 2.0 }\n\n\
         fn run_ops(n: Nat, h: Pos, w: Pos) -> (f32, f32, f32, f32, f32) {\n\
         \x20 empty: [n]f32 = zeros()\n\
         \x20 s_empty = sum(empty)\n\
         \x20 a: [h, w, 3]f32 = for i, j, c { float(i) * 10.0 + float(j) + float(c) }\n\
         \x20 scaled = a * 2.0\n\
         \x20 mapped = map(double_f, a)\n\
         \x20 m = mean(mapped)\n\
         \x20 mut copy_a = a\n\
         \x20 copy_a[0, 0, 0] = 99.0\n\
         \x20 plane: [w, 3]f32 = a[0]\n\
         \x20 row: [3]f32 = plane[0]\n\
         \x20 (s_empty, a[0, 0, 0], copy_a[0, 0, 0], row[2], m - mean(scaled))\n\
         }\n\n\
         fn main() <Console, Alloc> {\n\
         \x20 n: Nat = 0\n\
         \x20 h: Pos = 2\n\
         \x20 w: Pos = 3\n\
         \x20 (e, orig, mutated, sub, diff) = run_ops(n, h, w)\n\
         \x20 print(\"{e} {orig} {mutated} {sub} {diff}\")\n\
         }\n"
            .to_string(),
    );
    assert_eq!(stdout(&source), "0.0 0.0 99.0 2.0 0.0\n");
}

/// Compile-time constant dimensions (`[48, 64, 3]f32` and small `[4]f32`) keep
/// their existing zero-overhead static layout and monomorphized codegen.
fn static_dimensions_keep_zero_overhead_static_layout() {
    // 1. Generic function called with static dimensions compiles to the exact
    //    same bytes as hand-specialized static code.
    let generic_static = with_header(
        "fn blend[h: Pos, w: Pos](a: [h, w, 3]f32, b: [h, w, 3]f32) -> [h, w, 3]f32 {\n\
         \x20 for i, j, c { a[i, j, c] + b[i, j, c] }\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 a: [2, 3, 3]f32 = zeros()\n\
         \x20 b: [2, 3, 3]f32 = zeros()\n\
         \x20 c = blend(a, b)\n\
         \x20 print(\"{c[0, 0, 0]}\")\n\
         }\n"
            .to_string(),
    );
    let hand_static = with_header(
        "fn blend_static(a: [2, 3, 3]f32, b: [2, 3, 3]f32) -> [2, 3, 3]f32 {\n\
         \x20 for i, j, c { a[i, j, c] + b[i, j, c] }\n\
         }\n\
         fn main() <Console, Alloc> {\n\
         \x20 a: [2, 3, 3]f32 = zeros()\n\
         \x20 b: [2, 3, 3]f32 = zeros()\n\
         \x20 c = blend_static(a, b)\n\
         \x20 print(\"{c[0, 0, 0]}\")\n\
         }\n"
            .to_string(),
    );
    let a_bytes = compile(generic_static.as_bytes(), any())
        .unwrap_or_else(|e| panic!("{e:?}\n{generic_static}"));
    let b_bytes = compile(hand_static.as_bytes(), any())
        .unwrap_or_else(|e| panic!("{e:?}\n{hand_static}"));
    assert!(
        a_bytes == b_bytes,
        "static generic blend must compile identically to hand-specialized static code"
    );

    // 2. Large static `[48, 64, 3]f32` still compiles and runs accurately.
    let large_static = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 img: [48, 64, 3]f32 = zeros()\n\
         \x20 print(\"{img[47, 63, 2]}\")\n\
         }\n"
            .to_string(),
    );
    assert_eq!(stdout(&large_static), "0.0\n");
}

/// Property on every native target this machine can run: standalone executables
/// execute runtime-dimensioned arrays accurately and match the reference model.
fn runtime_arrays_execute_in_every_native_target() {
    generate::check(
        18311,
        2,
        |g: &mut Gen| {
            let n = 1 + g.below(6);
            let h = 1 + g.below(4);
            let w = 1 + g.below(4);
            (n, h, w)
        },
        |&(n, h, w)| {
            let source = with_header(format!(
                "fn blend[h: Pos, w: Pos](a: [h, w, 3]f32, b: [h, w, 3]f32) -> [h, w, 3]f32 {{\n\
                 \x20 for i, j, c {{ a[i, j, c] + b[i, j, c] }}\n\
                 }}\n\n\
                 fn main() <Console, Alloc> {{\n\
                 \x20 n: Nat = {n}\n\
                 \x20 h: Pos = {h}\n\
                 \x20 w: Pos = {w}\n\
                 \x20 mut xs: [n]f32 = zeros()\n\
                 \x20 loop i in 0..n {{ xs[i] = float(i) + 1.0 }}\n\
                 \x20 a: [h, w, 3]f32 = for i, j, c {{ float(i + j + c) }}\n\
                 \x20 b: [h, w, 3]f32 = for i, j, c {{ 1.0 }}\n\
                 \x20 blended = blend(a, b)\n\
                 \x20 print(\"{{sum(xs)}} {{sum(blended)}}\")\n\
                 }}\n"
            ));
            let expected_xs: f32 = (0..n).map(|i| i as f32 + 1.0).sum();
            let mut expected_out = 0.0f32;
            for i in 0..h {
                for j in 0..w {
                    for c in 0..3 {
                        expected_out += (i + j + c) as f32 + 1.0;
                    }
                }
            }
            let expected_str = format!("{expected_xs:.1} {expected_out:.1}\n");
            let outcome = scalar::Outcome {
                stdout: expected_str.into_bytes(),
                status: 0,
            };
            for target in runnable() {
                runs_as(source.as_bytes(), target, &outcome);
            }
        },
    );
}
