//! Element-wise array operators (`+`, `-`, unary `-`, `* k`, `k *`, `/ k`,
//! and `map(f, v)`) on 1D, 2D, and 3D fixed-size float arrays: CPU execution,
//! exact equivalence to `for` comprehensions, compile-time refusals, GPU
//! kernel emission (SPIR-V & MSL), and `std.autodiff.grad`.

use smith::{check, emit_gpu_kernels, emit_gpu_msl_kernels, lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::with_header;

pub const ONCE: &[Test] = &[
    (
        "element_wise_1d_2d_3d_cpu_f32_and_f64_and_map",
        element_wise_1d_2d_3d_cpu_f32_and_f64_and_map,
    ),
    (
        "element_wise_matches_for_comprehension_property",
        element_wise_matches_for_comprehension_property,
    ),
    ("element_wise_refusals", element_wise_refusals),
    (
        "element_wise_gpu_msl_and_spirv_1d_2d_3d",
        element_wise_gpu_msl_and_spirv_1d_2d_3d,
    ),
    ("element_wise_autodiff_grad", element_wise_autodiff_grad),
    (
        "element_wise_trait_map_and_iter_map",
        element_wise_trait_map_and_iter_map,
    ),
    (
        "element_wise_gpu_narrow_map_bool",
        element_wise_gpu_narrow_map_bool,
    ),
];

fn lowered(source: &str) -> scalar::Program {
    lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"))
}

fn stdout(source: &str) -> String {
    let out = scalar::run(&lowered(source));
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout).unwrap()
}

/// 1D, 2D, and 3D float arrays (`f32` and `f64`) support `+`, `-`, unary `-`,
/// `a * k`, `k * a`, `a / k`, and `map(f, a)` on CPU (including boxed arrays).
fn element_wise_1d_2d_3d_cpu_f32_and_f64_and_map() {
    let source = with_header(
        r#"fn half32(x: f32) -> f32 { x * 0.5 }
fn half64(x: f64) -> f64 { x * 0.5 }
fn ident[T: Copy](x: T) -> T { x }

fn main() <Console, Alloc> {
  // 1D f32
  a1: [3]f32 = [1.0, 2.0, 3.0]
  b1: [3]f32 = [4.0, 5.0, 6.0]
  print("{a1 + b1}")
  print("{a1 - b1}")
  print("{-a1}")
  print("{a1 * 2.0}")
  print("{2.0 * a1}")
  print("{b1 / 2.0}")
  print("{map(half32, b1)}")

  // 1D f64 + generic map + lambda map
  d1: [2]f64 = [4.0, 9.0]
  e1: [2]f64 = [1.0, 3.0]
  print("{d1 + e1}")
  print("{d1 - e1}")
  print("{-e1}")
  print("{d1 * 0.5}")
  print("{0.5 * d1}")
  print("{d1 / 2.0}")
  print("{map(half64, d1)}")
  print("{map(ident, d1)}")
  m_lam: [2]f64 = map({ x -> x * 2.0 }, e1)
  print("{m_lam}")

  // 2D f32
  a2: [2, 2]f32 = for i, j { float(i * 2 + j + 1) }
  b2: [2, 2]f32 = for i, j { 2.0 }
  c2 = a2 + b2
  d2 = 0.5 * c2 - a2 / 2.0
  m2 = map(half32, b2)
  print("{c2[0, 0]} {c2[1, 1]} {d2[0, 0]} {d2[1, 1]} {m2[0, 1]}")

  // 3D f64
  a3: [2, 2, 2]f64 = for b, i, j { float(b * 4 + i * 2 + j) }
  b3: [2, 2, 2]f64 = for b, i, j { 1.0 }
  r3 = -(a3 + b3) * 2.0
  m3 = map(half64, a3)
  print("{r3[0, 0, 0]} {r3[1, 1, 1]} {m3[1, 0, 1]}")
}
"#
        .to_string(),
    );
    assert_eq!(
        stdout(&source),
        "[5.0, 7.0, 9.0]\n\
         [-3.0, -3.0, -3.0]\n\
         [-1.0, -2.0, -3.0]\n\
         [2.0, 4.0, 6.0]\n\
         [2.0, 4.0, 6.0]\n\
         [2.0, 2.5, 3.0]\n\
         [2.0, 2.5, 3.0]\n\
         [5.0, 12.0]\n\
         [3.0, 6.0]\n\
         [-1.0, -3.0]\n\
         [2.0, 4.5]\n\
         [2.0, 4.5]\n\
         [2.0, 4.5]\n\
         [2.0, 4.5]\n\
         [4.0, 9.0]\n\
         [2.0, 6.0]\n\
         3.0 6.0 1.0 1.0 1.0\n\
         -2.0 -16.0 2.5\n",
        "for\n{source}"
    );
}

/// Property: for generated 1D `[n]` and 2D `[m, n]` float arrays `a`, `b` and
/// non-zero scalar `k`, `a + b`, `a - b`, `-a`, `a * k`, `k * a`, and `a / k`
/// produce the exact same elements as the equivalent `for` comprehension.
fn element_wise_matches_for_comprehension_property() {
    generate::check(
        0x1672_e1e3,
        6,
        |g: &mut Gen| {
            let is_2d = g.below(2) == 1;
            let f64_mode = g.below(2) == 1;
            let m = 1 + g.below(3);
            let n = 1 + g.below(3);
            let count = if is_2d { m * n } else { n };
            let mut a = Vec::with_capacity(count);
            let mut b = Vec::with_capacity(count);
            for _ in 0..count {
                a.push((g.below(11) as i64 - 5) as f64 * 0.5);
                b.push((g.below(11) as i64 - 5) as f64 * 0.5);
            }
            let k = *g.pick(&[-2.0, -0.5, 0.5, 2.0, 4.0]);
            (is_2d, f64_mode, m, n, a, b, k)
        },
        |(is_2d, f64_mode, m, n, a, b, k)| {
            let fty = if *f64_mode { "f64" } else { "f32" };
            let fmt_f = |x: f64| {
                let s = format!("{x}");
                if s.contains('.') { s } else { format!("{s}.0") }
            };
            let k_lit = fmt_f(*k);
            let body = if !*is_2d {
                let a_lits: Vec<String> = a.iter().map(|&x| fmt_f(x)).collect();
                let b_lits: Vec<String> = b.iter().map(|&x| fmt_f(x)).collect();
                format!(
                    "fn main() <Console, Alloc> {{\n\
                       a: [{n}]{fty} = [{a_str}]\n\
                       b: [{n}]{fty} = [{b_str}]\n\
                       k: {fty} = {k_lit}\n\
                       op_add = a + b\n\
                       for_add: [{n}]{fty} = for i {{ a[i] + b[i] }}\n\
                       op_sub = a - b\n\
                       for_sub: [{n}]{fty} = for i {{ a[i] - b[i] }}\n\
                       op_neg = -a\n\
                       for_neg: [{n}]{fty} = for i {{ -a[i] }}\n\
                       op_mul_r = a * k\n\
                       for_mul_r: [{n}]{fty} = for i {{ a[i] * k }}\n\
                       op_mul_l = k * a\n\
                       for_mul_l: [{n}]{fty} = for i {{ k * a[i] }}\n\
                       op_div = a / k\n\
                       for_div: [{n}]{fty} = for i {{ a[i] / k }}\n\
                       print(\"{{op_add}}|{{for_add}}\")\n\
                       print(\"{{op_sub}}|{{for_sub}}\")\n\
                       print(\"{{op_neg}}|{{for_neg}}\")\n\
                       print(\"{{op_mul_r}}|{{for_mul_r}}\")\n\
                       print(\"{{op_mul_l}}|{{for_mul_l}}\")\n\
                       print(\"{{op_div}}|{{for_div}}\")\n\
                     }}\n",
                    a_str = a_lits.join(", "),
                    b_str = b_lits.join(", "),
                )
            } else {
                let a_lits: Vec<String> = a.iter().map(|&x| fmt_f(x)).collect();
                let b_lits: Vec<String> = b.iter().map(|&x| fmt_f(x)).collect();
                let total = m * n;
                format!(
                    "fn main() <Console, Alloc> {{\n\
                       a_flat: [{total}]{fty} = [{a_str}]\n\
                       b_flat: [{total}]{fty} = [{b_str}]\n\
                       a: [{m}, {n}]{fty} = for i, j {{ a_flat[i * {n} + j] }}\n\
                       b: [{m}, {n}]{fty} = for i, j {{ b_flat[i * {n} + j] }}\n\
                       k: {fty} = {k_lit}\n\
                       op_add = a + b\n\
                       for_add: [{m}, {n}]{fty} = for i, j {{ a[i, j] + b[i, j] }}\n\
                       op_sub = a - b\n\
                       for_sub: [{m}, {n}]{fty} = for i, j {{ a[i, j] - b[i, j] }}\n\
                       op_neg = -a\n\
                       for_neg: [{m}, {n}]{fty} = for i, j {{ -a[i, j] }}\n\
                       op_mul_r = a * k\n\
                       for_mul_r: [{m}, {n}]{fty} = for i, j {{ a[i, j] * k }}\n\
                       op_mul_l = k * a\n\
                       for_mul_l: [{m}, {n}]{fty} = for i, j {{ k * a[i, j] }}\n\
                       op_div = a / k\n\
                       for_div: [{m}, {n}]{fty} = for i, j {{ a[i, j] / k }}\n\
                       loop i in 0..{m} {{\n\
                         loop j in 0..{n} {{\n\
                           print(\"{{op_add[i, j]}}|{{for_add[i, j]}}\")\n\
                           print(\"{{op_sub[i, j]}}|{{for_sub[i, j]}}\")\n\
                           print(\"{{op_neg[i, j]}}|{{for_neg[i, j]}}\")\n\
                           print(\"{{op_mul_r[i, j]}}|{{for_mul_r[i, j]}}\")\n\
                           print(\"{{op_mul_l[i, j]}}|{{for_mul_l[i, j]}}\")\n\
                           print(\"{{op_div[i, j]}}|{{for_div[i, j]}}\")\n\
                         }}\n\
                       }}\n\
                     }}\n",
                    a_str = a_lits.join(", "),
                    b_str = b_lits.join(", "),
                )
            };
            let source = with_header(body);
            let out = stdout(&source);
            for line in out.lines() {
                let (lhs, rhs) = line.split_once('|').expect("pair");
                assert_eq!(lhs, rhs, "mismatch for\n{source}");
            }
        },
    );
}

/// `a * b`, `a / b`, `a ^ b` on two arrays, `w + b` on mismatched shapes,
/// and `k / a` are refused at compile time with clear diagnostics.
fn element_wise_refusals() {
    let cases = [
        (
            "fn f(x: [3]f32, y: [3]f32) -> [3]f32 { x * y }\n\
             fn main() {\n  a: [3]f32 = [1.0, 2.0, 3.0]\n  _ = f(a, a)\n}\n",
            "*",
        ),
        (
            "fn f(x: [3]f32, y: [3]f32) -> [3]f32 { x / y }\n\
             fn main() {\n  a: [3]f32 = [1.0, 2.0, 3.0]\n  _ = f(a, a)\n}\n",
            "/",
        ),
        (
            "fn f(x: [3]f32, y: [3]f32) -> [3]f32 { x ^ y }\n\
             fn main() {\n  a: [3]f32 = [1.0, 2.0, 3.0]\n  _ = f(a, a)\n}\n",
            "^",
        ),
        (
            "fn f(w: [2, 3]f32, b: [2]f32) -> [2, 3]f32 { w + b }\n\
             fn main() {\n  w: [2, 3]f32 = for i, j { 1.0 }\n  b: [2]f32 = [1.0, 2.0]\n  _ = f(w, b)\n}\n",
            "shape",
        ),
        (
            "fn f(x: [3]f32, y: [4]f32) -> [3]f32 { x - y }\n\
             fn main() {\n  x: [3]f32 = [1.0, 2.0, 3.0]\n  y: [4]f32 = [1.0, 2.0, 3.0, 4.0]\n  _ = f(x, y)\n}\n",
            "shape",
        ),
        (
            "fn f(k: f32, x: [3]f32) -> [3]f32 { k / x }\n\
             fn main() {\n  a: [3]f32 = [1.0, 2.0, 3.0]\n  _ = f(2.0, a)\n}\n",
            "/",
        ),
    ];
    for (src, needle) in cases {
        let errs = check(src.as_bytes()).expect_err(&format!("expected refusal for:\n{src}"));
        assert!(
            errs.iter().any(|e| e.message.contains(needle)),
            "expected diagnostic containing `{needle}` for:\n{src}\ngot: {errs:?}"
        );
    }
}

/// Element-wise array ops and `map` compile to valid SPIR-V and MSL kernels
/// inside `with device(gpu)` for 1D, 2D, and 3D `f32` arrays, and execute
/// accurately with CPU fallback.
fn element_wise_gpu_msl_and_spirv_1d_2d_3d() {
    let source = r#"use std.console (Console, print)
use std.gpu

fn half(x: f32) -> f32 { x * 0.5 }

fn run_gpu_1d(a1: [4]f32, b1: [4]f32) -> ([4]f32, [4]f32, [4]f32, [4]f32, [4]f32, [4]f32, [4]f32) <Gpu> {
  with device(gpu)
  s1 = a1 + b1
  d1 = a1 - b1
  n1 = -a1
  r1 = a1 * 2.0
  l1 = 2.0 * a1
  q1 = b1 / 2.0
  m1 = map(half, a1)
  (s1, d1, n1, r1, l1, q1, m1)
}

fn run_gpu_nd(a2: [2, 2]f32, b2: [2, 2]f32, a3: [2, 2, 2]f32, b3: [2, 2, 2]f32) -> ([2, 2]f32, [2, 2]f32, [2, 2, 2]f32, [2, 2, 2]f32) <Gpu> {
  with device(gpu)
  s2 = a2 + b2
  m2 = map(half, s2)
  s3 = (a3 + b3) * 0.5
  m3 = map(half, a3)
  (s2, m2, s3, m3)
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  a1: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  b1: [4]f32 = [4.0, 3.0, 2.0, 1.0]
  a2: [2, 2]f32 = for i, j { float(i * 2 + j + 1) }
  b2: [2, 2]f32 = for i, j { 2.0 }
  a3: [2, 2, 2]f32 = for b, i, j { float(b * 4 + i * 2 + j + 1) }
  b3: [2, 2, 2]f32 = for b, i, j { 1.0 }
  (s1, d1, n1, r1, l1, q1, m1) = run_gpu_1d(a1, b1)
  (s2, m2, s3, m3) = run_gpu_nd(a2, b2, a3, b3)
  print("{s1[0]} {d1[0]} {n1[1]} {r1[2]} {l1[3]} {q1[0]} {m1[3]}")
  print("{s2[1, 1]} {m2[1, 1]} {s3[1, 1, 1]} {m3[1, 1, 1]}")
}
"#;

    let spirv_kernels = emit_gpu_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V kernel emission failed: {e:?}"));
    assert!(
        spirv_kernels.len() >= 11,
        "expected SPIR-V kernels for all 1D/2D/3D element-wise ops and map, got {}",
        spirv_kernels.len()
    );

    let msl_kernels = emit_gpu_msl_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("MSL kernel emission failed: {e:?}"));
    assert_eq!(
        msl_kernels.len(),
        spirv_kernels.len(),
        "MSL and SPIR-V kernel counts should match"
    );

    assert_eq!(
        stdout(source),
        "5.0 -3.0 -2.0 6.0 8.0 2.0 2.0\n6.0 3.0 4.5 4.0\n"
    );
}

/// `std.autodiff.grad` differentiates cleanly through `a + b`, `a - b`, `-a`,
/// `a * k`, `k * a`, and `a / k` on 1D and 2D float arrays.
fn element_wise_autodiff_grad() {
    let source = with_header(
        r#"use std.autodiff (grad)

fn f_add_sub(p: ([3]f64, [3]f64)) -> f64 {
  (a, b) = p
  c = a + b
  d = c - b
  sum(d) + sum(c)
}

fn f_neg_scale(p: ([3]f64, f64)) -> f64 {
  (a, k) = p
  u = -a
  v = a * k
  w = k * a
  q = a / k
  sum(u + v + w + q)
}

fn f_2d(p: ([2, 2]f32, f32)) -> f32 {
  (m, k) = p
  y = (k * m - m) / 2.0
  sum(y)
}

fn f_const_arr_scale(k: f64) -> f64 {
  c1: [3]f64 = [1.0, 2.0, 3.0]
  c2: [3]f64 = [4.0, 5.0, 6.0]
  sum(c1 * k) + sum(k * c2)
}

fn main() <Console, Alloc> {
  a: [3]f64 = [1.0, 2.0, 3.0]
  b: [3]f64 = [4.0, 5.0, 6.0]
  (ga, gb) = grad(f_add_sub)((a, b))
  print("{ga} {gb}")

  // u + v + w + q = a * (-1 + 2*k + 1/k). At k = 2.0:
  // d/da_i = -1 + 4 + 0.5 = 3.5
  // d/dk = sum(a) * (2 - 1/k^2) = 6 * (2 - 0.25) = 10.5
  (ga2, gk) = grad(f_neg_scale)((a, 2.0))
  print("{ga2} {gk}")

  // y = ((k - 1) / 2) * m. At k = 3.0:
  // d/dm_{i,j} = 1.0, d/dk = sum(m) / 2 = 5.0
  m: [2, 2]f32 = for i, j { float(i * 2 + j + 1) }
  (gm, gmk) = grad(f_2d)((m, 3.0))
  print("{gm[0, 0]} {gm[1, 1]} {gmk}")

  // c1 * k + k * c2: d/dk = sum(c1) + sum(c2) = 6.0 + 15.0 = 21.0
  gc = grad(f_const_arr_scale)(2.5)
  print("{gc}")
}
"#
        .to_string(),
    );
    assert_eq!(
        stdout(&source),
        "[2.0, 2.0, 2.0] [1.0, 1.0, 1.0]\n\
         [3.5, 3.5, 3.5] 10.5\n\
         1.0 1.0 5.0\n\
         21.0\n",
        "for\n{source}"
    );
}

/// A 2-arg trait function named `map` and `use std.iter (map)` are not hijacked
/// by built-in array `map(f, v)`.
fn element_wise_trait_map_and_iter_map() {
    let trait_source = with_header(
        r#"struct Acc {
  base: 0..100
}

trait Mapper[T] {
  fn map(x: T, y: 0..100) -> 0..200
}

impl Mapper[Acc] {
  fn map(x: Acc, y: 0..100) -> 0..200 {
    x.base + y
  }
}

fn main() <Console, Alloc> {
  r = map(Acc(base: 10), 5)
  print("{r}")
}
"#
        .to_string(),
    );
    assert_eq!(stdout(&trait_source), "15\n", "for\n{trait_source}");

    let iter_source = with_header(
        r#"use std.iter (map, range_step, sum)

fn add1(x: Nat) -> Nat {
  if x < 100 { x + 1 } else { x }
}

fn main() <Console, Alloc> {
  total = sum(map(range_step(1, 4, 1), add1))
  print("{total}")
}
"#
        .to_string(),
    );
    assert_eq!(stdout(&iter_source), "9\n", "for\n{iter_source}");
}

/// `map` returning narrow types (`bool`) works on CPU and inside `with device(gpu)`
/// without buffer overflow or kernel return-type mismatch (SPIR-V & MSL).
fn element_wise_gpu_narrow_map_bool() {
    let source = r#"use std.console (Console, print)
use std.gpu

fn is_pos(x: f32) -> bool { x > 0.0 }

fn gpu_flags_small(v: [4]f32) -> [4]bool <Gpu> {
  with device(gpu)
  map(is_pos, v)
}

fn gpu_flags_boxed(v: [64]f32) -> [64]bool <Gpu, Alloc> {
  with device(gpu)
  map({ x -> x > 0.0 }, v)
}

fn main() <Console, Alloc> {
  v: [4]f32 = [-2.0, 0.0, 1.5, 3.0]
  cpu_small = map(is_pos, v)
  print("{cpu_small[0]} {cpu_small[1]} {cpu_small[2]} {cpu_small[3]}")

  big: [64]f32 = for i { float(i) - 31.5 }
  cpu_big = map({ x -> x > 0.0 }, big)

  with gpu.cpu()
  g_small = gpu_flags_small(v)
  g_big = gpu_flags_boxed(big)
  print("{g_small[0]} {g_small[1]} {g_small[2]} {g_small[3]}")
  print("{cpu_big[0]} {cpu_big[31]} {cpu_big[32]} {cpu_big[63]}")
  print("{g_big[0]} {g_big[31]} {g_big[32]} {g_big[63]}")
}
"#;

    let spirv_kernels = emit_gpu_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V kernel emission failed: {e:?}"));
    assert!(
        spirv_kernels.len() >= 2,
        "expected SPIR-V kernels for narrow-output GPU map, got {}",
        spirv_kernels.len()
    );

    let msl_kernels = emit_gpu_msl_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("MSL kernel emission failed: {e:?}"));
    assert_eq!(
        msl_kernels.len(),
        spirv_kernels.len(),
        "MSL and SPIR-V kernel counts should match"
    );

    assert_eq!(
        stdout(source),
        "false false true true\n\
         false false true true\n\
         false false true true\n\
         false false true true\n"
    );
}

