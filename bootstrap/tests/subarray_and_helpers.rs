//! Sub-array indexing on multi-dimensional fixed-size arrays (`frames[idx]`,
//! `a[i, j]`, `a[i] = sub`) and built-in array construction helpers (`zeros`,
//! `concat`, `stack`), across small inline and large boxed arrays, evaluator,
//! native executables, and `std.autodiff.grad`.

use smith::{check, lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::with_header;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "subarray_indexing_matches_full_indexing_across_shapes",
        subarray_indexing_matches_full_indexing_across_shapes,
    ),
    (
        "subarray_indexing_boxed_and_inline_with_bounds_checks",
        subarray_indexing_boxed_and_inline_with_bounds_checks,
    ),
    (
        "subarray_indexed_assignment_updates_only_target_slice",
        subarray_indexed_assignment_updates_only_target_slice,
    ),
    (
        "zeros_builds_all_zero_numeric_arrays_and_refuses_invalid_targets",
        zeros_builds_all_zero_numeric_arrays_and_refuses_invalid_targets,
    ),
    (
        "concat_joins_along_axis_zero_and_checks_shapes",
        concat_joins_along_axis_zero_and_checks_shapes,
    ),
    (
        "stack_stacks_along_leading_axis_and_checks_shapes",
        stack_stacks_along_leading_axis_and_checks_shapes,
    ),
    (
        "autodiff_grad_through_subarray_indexing_and_helpers",
        autodiff_grad_through_subarray_indexing_and_helpers,
    ),
    (
        "subarray_zero_sized_assignment_avoids_panic_and_runs_side_effects",
        subarray_zero_sized_assignment_avoids_panic_and_runs_side_effects,
    ),
    (
        "autodiff_grad_with_single_element_constant_stack",
        autodiff_grad_with_single_element_constant_stack,
    ),
    (
        "concat_and_stack_zero_sized_preserve_argument_side_effects",
        concat_and_stack_zero_sized_preserve_argument_side_effects,
    ),
    (
        "value_generic_functions_shadow_builtin_array_helpers",
        value_generic_functions_shadow_builtin_array_helpers,
    ),
];

pub const MACHINE: &[Test] = &[(
    "subarray_and_helpers_run_in_every_executable",
    subarray_and_helpers_run_in_every_executable,
)];

fn stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout).unwrap()
}

/// Property: for every 3D array `a: [d0, d1, d2]f32` and valid indices `i, j, k`,
/// `a[i][j, k] == a[i, j, k]` and `a[i, j][k] == a[i, j, k]`.
fn subarray_indexing_matches_full_indexing_across_shapes() {
    generate::check(
        16750,
        8,
        |g: &mut Gen| {
            let d0 = 1 + g.below(3);
            let d1 = 1 + g.below(3);
            let d2 = 1 + g.below(3);
            (d0, d1, d2)
        },
        |&(d0, d1, d2)| {
            let source = with_header(format!(
                "fn main() <Console, Alloc> {{\n\
                 \x20 a: [{d0}, {d1}, {d2}]f32 = for i, j, k {{\n\
                 \x20   float(i) * 100.0 + float(j) * 10.0 + float(k)\n\
                 \x20 }}\n\
                 \x20 mut ok = true\n\
                 \x20 loop i in 0..{d0} {{\n\
                 \x20   plane: [{d1}, {d2}]f32 = a[i]\n\
                 \x20   loop j in 0..{d1} {{\n\
                 \x20     row1: [{d2}]f32 = a[i, j]\n\
                 \x20     row2: [{d2}]f32 = plane[j]\n\
                 \x20     loop k in 0..{d2} {{\n\
                 \x20       full = a[i, j, k]\n\
                 \x20       if plane[j, k] != full or row1[k] != full or row2[k] != full {{\n\
                 \x20         ok = false\n\
                 \x20       }}\n\
                 \x20     }}\n\
                 \x20   }}\n\
                 \x20 }}\n\
                 \x20 if ok {{ print(\"ok\") }} else {{ print(\"bad\") }}\n\
                 }}\n"
            ));
            assert_eq!(stdout(&source), "ok\n", "for\n{source}");
        },
    );
}

/// Checks boxed `[4, 8, 8]f32` -> boxed `[8, 8]f32` and -> inline `[8]f32`,
/// plus compile-time bounds refusal and too-many-indices refusal.
fn subarray_indexing_boxed_and_inline_with_bounds_checks() {
    let source = with_header(
        "fn frame_at(frames: [4, 8, 8]f32, idx: 0..4) -> [8, 8]f32 {\n\
         \x20 frames[idx]\n\
         }\n\n\
         fn main() <Console, Alloc> {\n\
         \x20 frames: [4, 8, 8]f32 = for f, r, c {\n\
         \x20   float(f) * 100.0 + float(r) * 10.0 + float(c)\n\
         \x20 }\n\
         \x20 f2: [8, 8]f32 = frame_at(frames, 2)\n\
         \x20 row: [8]f32 = frames[3, 5]\n\
         \x20 print(\"{f2[4, 7]} {row[6]} {frames[2][4, 7]}\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(stdout(&source), "247.0 356.0 247.0\n");

    let oob = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 frames: [4, 8, 8]f32 = zeros()\n\
         \x20 f: [8, 8]f32 = frames[4]\n\
         \x20 print(\"{f[0, 0]}\")\n\
         }\n"
        .to_string(),
    );
    let err = check(oob.as_bytes()).unwrap_err();
    assert!(
        err.iter().any(|e| e.message.contains("`4 < 4`")),
        "expected bounds error, got {err:?}"
    );

    let too_many = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 m: [2, 3]f32 = zeros()\n\
         \x20 print(\"{m[0, 0, 0]}\")\n\
         }\n"
        .to_string(),
    );
    assert!(check(too_many.as_bytes()).is_err());
}

/// Assigning a sub-array of a `mut` matrix updates only that slice (both inline and boxed).
fn subarray_indexed_assignment_updates_only_target_slice() {
    let source = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 mut small: [2, 3]i32 = zeros()\n\
         \x20 small[1] = [10, 20, 30]\n\
         \x20 print(\"{small[0, 0]} {small[1, 0]} {small[1, 2]}\")\n\n\
         \x20 mut big: [4, 8, 8]f32 = zeros()\n\
         \x20 patch: [8, 8]f32 = for r, c { float(r * 10 + c) }\n\
         \x20 mut idx: 0..4 = 2\n\
         \x20 big[idx] = patch\n\
         \x20 print(\"{big[0, 3, 4]} {big[2, 3, 4]} {big[3, 3, 4]}\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(stdout(&source), "0 10 30\n0.0 34.0 0.0\n");
}

/// `zeros()` builds all-zero arrays of inline and boxed numeric types and refuses invalid targets.
fn zeros_builds_all_zero_numeric_arrays_and_refuses_invalid_targets() {
    let source = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 a: [4]f32 = zeros()\n\
         \x20 b: [2, 2]f64 = zeros()\n\
         \x20 c: [4]i32 = zeros()\n\
         \x20 big: [4, 8, 9]f32 = zeros()\n\
         \x20 print(\"{a[0]} {a[3]} {b[1, 1]} {c[2]} {sum(big)}\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(stdout(&source), "0.0 0.0 0.0 0 0.0\n");

    let missing_ty = with_header("fn main() <Console, Alloc> { x = zeros() }\n".to_string());
    assert!(check(missing_ty.as_bytes()).is_err());

    let out_of_range =
        with_header("fn main() <Console, Alloc> { x: [4](1..10) = zeros() }\n".to_string());
    assert!(check(out_of_range.as_bytes()).is_err());

    let non_numeric =
        with_header("fn main() <Console, Alloc> { x: [2]bool = zeros() }\n".to_string());
    assert!(check(non_numeric.as_bytes()).is_err());
}

/// `concat(a, b)` joins along axis 0 for 1D, 2D, and boxed 3D arrays and checks shapes.
fn concat_joins_along_axis_zero_and_checks_shapes() {
    let source = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 v: [5]f32 = concat([1.0, 2.0], [3.0, 4.0, 5.0])\n\
         \x20 m1: [2, 3]i32 = for r, c { r * 10 + c }\n\
         \x20 m2: [1, 3]i32 = for r, c { 100 + c }\n\
         \x20 m: [3, 3]i32 = concat(m1, m2)\n\
         \x20 b1: [2, 8, 8]f32 = for f, r, c { 1.0 }\n\
         \x20 b2: [3, 8, 8]f32 = for f, r, c { 2.0 }\n\
         \x20 b: [5, 8, 8]f32 = concat(b1, b2)\n\
         \x20 print(\"{v[0]} {v[4]} {m[0, 2]} {m[2, 2]} {b[1, 0, 0]} {b[2, 0, 0]} {sum(b)}\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(stdout(&source), "1.0 5.0 2 102 1.0 2.0 512.0\n");

    let bad_trailing = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 a: [2, 3]f32 = zeros()\n\
         \x20 b: [2, 4]f32 = zeros()\n\
         \x20 c = concat(a, b)\n\
         }\n"
        .to_string(),
    );
    assert!(check(bad_trailing.as_bytes()).is_err());

    let bad_elem = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 a: [2]f32 = zeros()\n\
         \x20 b: [2]f64 = zeros()\n\
         \x20 c = concat(a, b)\n\
         }\n"
        .to_string(),
    );
    assert!(check(bad_elem.as_bytes()).is_err());
}

/// `stack(a, b, ...)` and `stack([a, b, ...])` stack matching arrays along a new leading axis.
fn stack_stacks_along_leading_axis_and_checks_shapes() {
    let source = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 p0: [3]f32 = [1.0, 2.0, 3.0]\n\
         \x20 p1: [3]f32 = [4.0, 5.0, 6.0]\n\
         \x20 s2: [2, 3]f32 = stack(p0, p1)\n\
         \x20 s3: [3, 3]f32 = stack([p0, p1, zeros()])\n\
         \x20 f0: [8, 8]f32 = for r, c { 1.0 }\n\
         \x20 f1: [8, 8]f32 = for r, c { 3.0 }\n\
         \x20 batch: [2, 8, 8]f32 = stack(f0, f1)\n\
         \x20 print(\"{s2[0, 1]} {s2[1, 2]} {s3[2, 0]} {batch[0, 7, 7]} {batch[1, 7, 7]} {sum(batch)}\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(stdout(&source), "2.0 6.0 0.0 1.0 3.0 256.0\n");

    let bad_shape = with_header(
        "fn main() <Console, Alloc> {\n\
         \x20 a: [2]f32 = zeros()\n\
         \x20 b: [3]f32 = zeros()\n\
         \x20 c = stack(a, b)\n\
         }\n"
        .to_string(),
    );
    assert!(check(bad_shape.as_bytes()).is_err());
}

/// `std.autodiff.grad` differentiates through sub-array indexing, `zeros`, `concat`, and `stack`.
fn autodiff_grad_through_subarray_indexing_and_helpers() {
    let source = "use std.autodiff (grad)\n\
        use std.console (Console, print)\n\n\
        fn loss(a: [2, 3]f32) -> f32 {\n\
        \x20 r0 = a[0]\n\
        \x20 r1 = a[1]\n\
        \x20 z: [2]f32 = zeros()\n\
        \x20 cat = concat(r0, z)\n\
        \x20 stk = stack(r0, r1)\n\
        \x20 3.0 * sum(cat) + 2.0 * sum(stk)\n\
        }\n\n\
        fn main() <Console, Alloc> {\n\
        \x20 a: [2, 3]f32 = for i, j { float(i * 3 + j + 1) }\n\
        \x20 g = grad(loss)(a)\n\
        \x20 // d/d(a[0, j]) = 3 + 2 -> [5, 5, 5]; d/d(a[1, j]) = 2 -> [2, 2, 2]\n\
        \x20 print(\"{g[0, 0]} {g[0, 1]} {g[0, 2]} {g[1, 0]} {g[1, 1]} {g[1, 2]}\")\n\
        }\n";
    assert_eq!(stdout(source), "5.0 5.0 5.0 2.0 2.0 2.0\n");
}

/// Regression: assigning a sub-array of a zero-sized trailing dimension (`[4, 0]f32`)
/// compiles and runs cleanly without dividing by zero and preserves index/RHS side effects.
fn subarray_zero_sized_assignment_avoids_panic_and_runs_side_effects() {
    let source = with_header(
        "fn pick_idx() -> 0..4 <Console> {\n\
         \x20 print(\"idx\")\n\
         \x20 1\n\
         }\n\n\
         fn make_rhs() -> [0]f32 <Console> {\n\
         \x20 print(\"rhs\")\n\
         \x20 zeros()\n\
         }\n\n\
         fn main() <Console, Alloc> {\n\
         \x20 mut a: [4, 0]f32 = zeros()\n\
         \x20 a[0] = zeros()\n\
         \x20 a[pick_idx()] = make_rhs()\n\
         \x20 print(\"done\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(stdout(&source), "rhs\nidx\ndone\n");
}

/// Regression: `std.autodiff.grad` preserves the list wrapper on a 1-element constant `stack([a])`.
fn autodiff_grad_with_single_element_constant_stack() {
    let source = "use std.autodiff (grad)\n\
        use std.console (Console, print)\n\n\
        fn loss(x: f32) -> f32 {\n\
        \x20 a: [2]f32 = [1.0, 2.0]\n\
        \x20 s = stack([a])\n\
        \x20 x * sum(s)\n\
        }\n\n\
        fn main() <Console, Alloc> {\n\
        \x20 g = grad(loss)(1.0)\n\
        \x20 print(\"{g}\")\n\
        }\n";
    assert_eq!(stdout(source), "3.0\n");
}

/// Regression: `concat` and `stack` on zero-sized `[0]f32` arrays evaluate arguments in order.
fn concat_and_stack_zero_sized_preserve_argument_side_effects() {
    let source = with_header(
        "fn make_empty(tag: str) -> [0]f32 <Console> {\n\
         \x20 print(tag)\n\
         \x20 zeros()\n\
         }\n\n\
         fn main() <Console, Alloc> {\n\
         \x20 c: [0]f32 = concat(make_empty(\"A\"), make_empty(\"B\"))\n\
         \x20 s: [2, 0]f32 = stack(make_empty(\"C\"), make_empty(\"D\"))\n\
         \x20 print(\"done\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(stdout(&source), "A\nB\nC\nD\ndone\n");
}

/// Regression: value-generic user functions named `zeros`, `concat`, or `stack`
/// cleanly shadow the built-in array helpers and monomorphize normally.
fn value_generic_functions_shadow_builtin_array_helpers() {
    let source = with_header(
        "fn zeros[n: Nat]() -> [n]f32 { for i { 42.0 } }\n\
         fn concat[n: Nat](a: [n]f32, b: [n]f32) -> [n]f32 { for i { a[i] + b[i] } }\n\
         fn stack[n: Nat](a: [n]f32, b: [n]f32) -> [n]f32 { for i { a[i] * b[i] } }\n\n\
         fn main() <Console, Alloc> {\n\
         \x20 z: [2]f32 = zeros()\n\
         \x20 z3 = zeros[3]()\n\
         \x20 a: [2]f32 = [2.0, 3.0]\n\
         \x20 b: [2]f32 = [4.0, 5.0]\n\
         \x20 c = concat(a, b)\n\
         \x20 s = stack(a, b)\n\
         \x20 print(\"{z[0]} {z3[2]} {c[0]} {c[1]} {s[0]} {s[1]}\")\n\
         }\n"
        .to_string(),
    );
    assert_eq!(stdout(&source), "42.0 42.0 6.0 8.0 8.0 15.0\n");
}

/// End-to-end native executable check for inline + large boxed sub-array indexing and helpers.
fn subarray_and_helpers_run_in_every_executable() {
    let source = with_header(
        "fn frame_at(frames: [4, 8, 8]f32, idx: 0..4) -> [8, 8]f32 {\n\
         \x20 frames[idx]\n\
         }\n\n\
         fn main() <Console, Alloc> {\n\
         \x20 frames: [4, 8, 8]f32 = for f, r, c {\n\
         \x20   float(f) * 100.0 + float(r) * 10.0 + float(c)\n\
         \x20 }\n\
         \x20 f1 = frame_at(frames, 1)\n\
         \x20 f3 = frames[3]\n\
         \x20 stacked: [2, 8, 8]f32 = stack(f1, f3)\n\
         \x20 z: [2, 8, 8]f32 = zeros()\n\
         \x20 joined: [4, 8, 8]f32 = concat(stacked, z)\n\
         \x20 print(\"{joined[0, 2, 3]} {joined[1, 4, 5]} {joined[2, 0, 0]} {joined[1][4, 5]}\")\n\
         }\n"
        .to_string(),
    );
    let outcome = scalar::Outcome {
        stdout: b"123.0 345.0 0.0 345.0\n".to_vec(),
        status: 0,
    };
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}
