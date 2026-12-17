//! `derive Vector for T`: fieldwise `+`, `-`, unary `-`, `k * a`, `a * k`,
//! and `a / k` across `f32` and `f64` scalar, array, matrix, and nested
//! `Vector` structs on CPU and inside `with device(gpu)` (SPIR-V & MSL).

use smith::{check, emit_gpu_kernels, emit_gpu_msl_kernels, lower, lower_project, scalar};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::with_header;

pub const ONCE: &[Test] = &[
    (
        "derive_vector_linear_and_nested_mlp",
        derive_vector_linear_and_nested_mlp,
    ),
    (
        "derive_vector_f32_and_f64_scalars_and_arrays",
        derive_vector_f32_and_f64_scalars_and_arrays,
    ),
    ("derive_vector_autodiff", derive_vector_autodiff),
    (
        "derive_vector_autodiff_edge_cases",
        derive_vector_autodiff_edge_cases,
    ),
    ("derive_vector_boxed_arrays", derive_vector_boxed_arrays),
    (
        "derive_vector_matches_fieldwise_property",
        derive_vector_matches_fieldwise_property,
    ),
    ("derive_vector_refusals", derive_vector_refusals),
    (
        "derive_vector_orphan_refusal",
        derive_vector_orphan_refusal,
    ),
    (
        "derive_vector_gpu_msl_and_spirv",
        derive_vector_gpu_msl_and_spirv,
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

/// Value-generic `Linear[i, o]` and nested `Mlp[i, h, o]` with `derive Vector`
/// support `a + b`, `a - b`, `lr * g`, `g * lr`, `-a`, `a / 2.0`, and
/// `m - lr * g` in one expression, as well as `std.nn` layers.
fn derive_vector_linear_and_nested_mlp() {
    let source = r#"use std.console (Console, print)
use std.nn.linear
use std.nn.norm

struct Dense[i: Nat, o: Nat] {
  w: [o, i]f32
  b: [o]f32
}

derive Vector for Dense

struct Mlp[i: Nat, h: Nat, o: Nat] {
  l1: Dense[i, h]
  l2: Dense[h, o]
}

derive Vector for Mlp

fn main() <Console, Alloc> {
  a: Dense[2, 2] = Dense(w: [[1.0, 2.0], [3.0, 4.0]], b: [5.0, 6.0])
  b: Dense[2, 2] = Dense(w: [[0.5, 1.0], [1.5, 2.0]], b: [1.0, 2.0])
  s = a + b
  d = a - b
  k = 2.0 * b
  kr = b * 2.0
  n = -b
  q = a / 2.0
  print("{s.w[0, 0]} {s.w[1, 1]} {s.b[0]} {s.b[1]}")
  print("{d.w[0, 0]} {d.w[1, 1]} {d.b[0]} {d.b[1]}")
  print("{k.w[0, 1]} {kr.w[0, 1]} {n.b[1]} {q.w[1, 1]}")

  m: Mlp[2, 2, 1] = Mlp(
    l1: a,
    l2: Dense(w: [[10.0, 20.0]], b: [30.0]),
  )
  g: Mlp[2, 2, 1] = Mlp(
    l1: b,
    l2: Dense(w: [[2.0, 4.0]], b: [6.0]),
  )
  lr: f32 = 0.5
  step = m - lr * g
  print("{step.l1.w[0, 0]} {step.l1.b[1]} {step.l2.w[0, 1]} {step.l2.b[0]}")

  // Verify std.nn derived structs work directly.
  sl1: linear.Linear[2, 1] = linear.Linear(weight: [[2.0, 4.0]], bias: [1.0])
  sl2: linear.Linear[2, 1] = linear.Linear(weight: [[1.0, 2.0]], bias: [0.5])
  sl3 = sl1 - 0.5 * sl2
  rn: norm.RMSNorm[2] = norm.init_rms[2]()
  rn2 = 2.0 * rn + rn
  print("{sl3.weight[0, 0]} {sl3.bias[0]} {rn2.weight[0]}")
}
"#;
    assert_eq!(
        stdout(source),
        "1.5 6.0 6.0 8.0\n\
         0.5 2.0 4.0 4.0\n\
         2.0 2.0 -2.0 2.0\n\
         0.75 5.0 18.0 27.0\n\
         1.5 0.75 3.0\n",
        "for\n{source}"
    );
}

/// Works for both `f32` and `f64` structs, including scalar float fields
/// (`struct Model { w: f64, b: f64 }`) combined with `std.autodiff.value_and_grad`,
/// and structs mixing scalar float and multi-dimensional array fields of the same width.
fn derive_vector_f32_and_f64_scalars_and_arrays() {
    let source = with_header(
        r#"use std.autodiff (value_and_grad)

struct Model {
  w: f64
  b: f64
}

derive Vector for Model

struct Mixed32 {
  s: f32
  v: [2]f32
  m: [2, 2]f32
}

derive Vector for Mixed32

struct Arr64 {
  x: [3]f64
}

derive Vector for Arr64

fn loss(m: Model) -> f64 {
  // (m.w * 2.0 + m.b - 5.0)^2
  e = m.w * 2.0 + m.b - 5.0
  e * e
}

fn main() <Console, Alloc> {
  m0 = Model(w: 1.0, b: 1.0)
  (_, g) = value_and_grad(m0) { m -> loss(m) }
  // e = -2.0, de/dw = 2 => dl/dw = -8.0, dl/db = -4.0
  m1 = m0 - 0.25 * g
  print("{m1.w} {m1.b}")

  x = Mixed32(s: 2.0, v: [4.0, 6.0], m: [[1.0, 2.0], [3.0, 4.0]])
  y = Mixed32(s: 1.0, v: [1.0, 2.0], m: [[0.5, 1.0], [1.5, 2.0]])
  z = x - 2.0 * y
  print("{z.s} {z.v[0]} {z.v[1]} {z.m[1, 1]}")

  a64 = Arr64(x: [2.0, 4.0, 6.0])
  b64 = Arr64(x: [1.0, 1.0, 1.0])
  c64 = -a64 + 3.0 * b64
  print("{c64.x[0]} {c64.x[1]} {c64.x[2]}")
}
"#
        .to_string(),
    );
    assert_eq!(
        stdout(&source),
        "3.0 2.0\n\
         0.0 2.0 2.0 0.0\n\
         1.0 -1.0 -3.0\n",
        "for\n{source}"
    );
}

/// `std.autodiff` (`grad` and `value_and_grad`) differentiates through derived
/// `Vector` ops (`+`, `-`, unary `-`, `k * a`, `a * k`, `a / k`) for scalar
/// fields, float-array fields, nested `derive Vector` structs, and active
/// scalar operands (`const_struct * active_scalar`, `active_struct / active_scalar`,
/// `const_struct / active_scalar`).
fn derive_vector_autodiff() {
    let source = with_header(
        r#"use std.autodiff (grad, value_and_grad)

struct Line {
  slope: f64
  intercept: f64
}

derive Vector for Line

struct Pair {
  line: Line
  k: f64
}

struct Inner {
  w: [2]f32
  b: f32
}

derive Vector for Inner

struct Outer {
  inner: Inner
  scale: f32
}

derive Vector for Outer

fn f_scale(m: Line) -> f64 {
  m2 = 2.0 * m
  m2.slope * m2.slope + m2.intercept
}

fn f_ops(m: Line) -> f64 {
  shift = Line(slope: 1.0, intercept: 4.0)
  s = (m + shift) - (-m)
  t = (s * 3.0) / 2.0
  t.slope + t.intercept
}

fn f_const_struct_active_scalar(k: f64) -> f64 {
  c = Line(slope: 3.0, intercept: 5.0)
  a = c * k
  b = k * c
  d = c / k
  a.slope + b.intercept + d.slope
}

fn f_active_struct_active_scalar(p: Pair) -> f64 {
  q = p.line / p.k
  q.slope + q.intercept
}

fn f_nested(o: Outer) -> f32 {
  o2 = 2.0 * o + (-o) / 2.0
  o2.inner.w[0] * o2.inner.w[0] + o2.inner.w[1] + o2.inner.b + o2.scale
}

fn main() <Console, Alloc> {
  m0 = Line(slope: 3.0, intercept: 1.0)
  g1 = grad(f_scale)(m0)
  (v1, vg1) = value_and_grad(m0) { m -> f_scale(m) }
  print("{v1} {g1.slope} {g1.intercept} {vg1.slope} {vg1.intercept}")

  g2 = grad(f_ops)(m0)
  print("{g2.slope} {g2.intercept}")

  gk = grad(f_const_struct_active_scalar)(2.0)
  print("{gk}")

  gp = grad(f_active_struct_active_scalar)(Pair(line: Line(slope: 4.0, intercept: 8.0), k: 2.0))
  print("{gp.line.slope} {gp.line.intercept} {gp.k}")

  o0 = Outer(inner: Inner(w: [1.0, 2.0], b: 3.0), scale: 4.0)
  (_, go) = value_and_grad(o0) { o -> f_nested(o) }
  print("{go.inner.w[0]} {go.inner.w[1]} {go.inner.b} {go.scale}")
}
"#
        .to_string(),
    );
    assert_eq!(
        stdout(&source),
        "38.0 24.0 2.0 24.0 2.0\n\
         3.0 3.0\n\
         7.25\n\
         0.5 0.5 -3.0\n\
         4.5 1.5 1.5 1.5\n",
        "for\n{source}"
    );
}

/// Regression tests for `std.autodiff` with `derive Vector`:
/// 1. Float-only structs with manual `impl Add` / `impl Mul` (no `derive Vector`)
///    are NOT hijacked by `derive Vector` AD.
/// 2. Mixed active `.array_val` + const `.array_val` / `.tensor` (both `f64`
///    and `f32`) and 2D `.array_val` literals (`Mat(w: [[x, 1.0], [2.0, 3.0]])`)
///    differentiate accurately.
/// 3. Compound left-recursive scalar expressions on the LHS of `scalar * struct`
///    (`2.0 * p.k * p.m` and `sin(k) * m`) resolve their own operand types
///    without colliding with the outer struct expression's position.
fn derive_vector_autodiff_edge_cases() {
    let source = with_header(
        r#"use std.autodiff (grad, value_and_grad)
use std.float (sin)

struct Custom {
  x: f64
  y: f64
}

impl Add[Custom] {
  fn valid(a: Custom, b: Custom) -> bool {
    true
  }
  fn add(a: Custom, b: Custom) -> Custom {
    Custom(x: a.x + 2.0 * b.x, y: a.y - b.y)
  }
}

struct Complex {
  re: f64
  im: f64
}

impl Mul[Complex, Complex] {
  fn valid(a: Complex, b: Complex) -> bool {
    true
  }
  fn mul(a: Complex, b: Complex) -> Complex {
    Complex(re: a.re * b.re - a.im * b.im, im: a.re * b.im + a.im * b.re)
  }
}

struct V64 {
  w: [2]f64
}

derive Vector for V64

struct V32 {
  w: [2]f32
}

derive Vector for V32

struct MixPair {
  x: f64
  p: V64
}

struct Mat64 {
  w: [2, 2]f64
}

derive Vector for Mat64

struct Line {
  slope: f64
  intercept: f64
}

derive Vector for Line

struct ScalePair {
  k: f64
  m: Line
}

fn f_custom(a: Custom) -> f64 {
  b = Custom(x: 3.0, y: 1.0)
  c = a + b
  c.x + c.y
}

fn f_complex(a: Complex) -> f64 {
  b = Complex(re: 2.0, im: 3.0)
  c = a * b
  c.re + c.im
}

fn f_arr_const_f64(x: f64) -> f64 {
  r = V64(w: [x, 2.0 * x]) + V64(w: [1.0, 3.0])
  r.w[0] + r.w[1]
}

fn f_arr_const_f32(x: f32) -> f32 {
  r = V32(w: [x, 2.0 * x]) + V32(w: [1.0, 3.0])
  r.w[0] + r.w[1]
}

fn f_arr_tensor(pair: MixPair) -> f64 {
  r = V64(w: [pair.x, 2.0 * pair.x]) + pair.p
  r.w[0] + r.w[1]
}

fn f_mat_nd(x: f64) -> f64 {
  m = Mat64(w: [[x, 1.0], [2.0, 3.0]])
  m2 = 2.0 * m
  m2.w[0, 0] + m2.w[1, 1]
}

fn f_chained_mul(p: ScalePair) -> f64 {
  r = 2.0 * p.k * p.m
  r.slope + r.intercept
}

fn f_sin_mul(k: f64) -> f64 {
  m = Line(slope: 3.0, intercept: 5.0)
  r = sin(k) * m
  r.slope + r.intercept
}

fn main() <Console, Alloc> {
  // Custom(x: 1 + 2*3, y: 4 - 1) = (7, 3) => primal 10.0 (NOT 1+3 + 4+1 = 9.0)
  (vc, _) = value_and_grad(Custom(x: 1.0, y: 4.0)) { a -> f_custom(a) }
  // Complex(1, 2) * Complex(2, 3) = (-4, 7) => primal 3.0
  (vz, _) = value_and_grad(Complex(re: 1.0, im: 2.0)) { a -> f_complex(a) }
  print("{vc} {vz}")

  g64 = grad(f_arr_const_f64)(2.0)
  g32 = grad(f_arr_const_f32)(2.0)
  print("{g64} {g32}")

  gmix = grad(f_arr_tensor)(MixPair(x: 2.0, p: V64(w: [5.0, 7.0])))
  print("{gmix.x} {gmix.p.w[0]} {gmix.p.w[1]}")

  gmat = grad(f_mat_nd)(4.0)
  print("{gmat}")

  // r = 2.0 * k * (slope, intercept) => dr/dk = 2*(3+5) = 16, dr/dslope = 2*2 = 4, dr/dintercept = 4
  gch = grad(f_chained_mul)(ScalePair(k: 2.0, m: Line(slope: 3.0, intercept: 5.0)))
  print("{gch.k} {gch.m.slope} {gch.m.intercept}")

  // d/dk (sin(k) * (3 + 5)) at k = 0.0 is 8.0 * cos(0.0) = 8.0
  gsin = grad(f_sin_mul)(0.0)
  print("{gsin}")
}
"#
        .to_string(),
    );
    assert_eq!(
        stdout(&source),
        "10.0 3.0\n\
         3.0 3.0\n\
         3.0 1.0 1.0\n\
         2.0\n\
         16.0 4.0 4.0\n\
         8.0\n",
        "for\n{source}"
    );
}

/// Boxed float-array fields (`> 256` elements, e.g. `[512]f32`) support `+`,
/// `-`, unary `-`, `k * a`, `a * k`, and `a / k` on CPU and inside
/// `with device(gpu)` (under `with gpu.cpu()`).
fn derive_vector_boxed_arrays() {
    let source = r#"use std.console (Console, print)
use std.gpu

struct Big {
  v: [512]f32
}

derive Vector for Big

fn gpu_step(a: Big, b: Big, k: f32) -> Big <Gpu> {
  with device(gpu)
  a - k * b
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  a = Big(v: for i { float(i) })
  b = Big(v: for _ { 2.0 })
  s = a + b
  d = a - b
  kl = 3.0 * a
  kr = a * 3.0
  q = a / 2.0
  n = -b
  g = gpu_step(a, b, 0.5)
  print("{s.v[0]} {s.v[511]} {d.v[10]} {kl.v[4]} {kr.v[4]} {q.v[10]} {n.v[0]} {g.v[10]}")
}
"#;
    assert_eq!(
        stdout(source),
        "2.0 513.0 8.0 12.0 12.0 5.0 -2.0 9.0\n",
        "for\n{source}"
    );
}

/// Property: for generated `f32` and `f64` scalar and nested array structs,
/// `a + b`, `a - b`, `k * a`, `a * k`, `a / k`, and `-a` match explicit
/// fieldwise operations.
fn derive_vector_matches_fieldwise_property() {
    generate::check(
        0x1673_0ec0,
        4,
        |g: &mut Gen| {
            let f64_mode = g.below(2) == 1;
            let f = |g: &mut Gen| -> f64 { (g.below(11) as i64 - 5) as f64 * 0.5 };
            let a = [f(g), f(g), f(g), f(g)];
            let b = [f(g), f(g), f(g), f(g)];
            let k = *g.pick(&[-2.0, -0.5, 0.5, 2.0, 4.0]);
            (f64_mode, a, b, k)
        },
        |(f64_mode, a, b, k)| {
            let fty = if *f64_mode { "f64" } else { "f32" };
            let fmt_f = |x: f64| {
                let s = format!("{x}");
                if s.contains('.') { s } else { format!("{s}.0") }
            };
            let [a0, a1, a2, a3] = a.map(fmt_f);
            let [b0, b1, b2, b3] = b.map(fmt_f);
            let kl = fmt_f(*k);
            let source = with_header(format!(
                r#"struct Inner {{
  w: [2]{fty}
  b: {fty}
}}

derive Vector for Inner

struct Outer {{
  inner: Inner
  scale: {fty}
}}

derive Vector for Outer

fn main() <Console, Alloc> {{
  a0: {fty} = {a0}
  a1: {fty} = {a1}
  a2: {fty} = {a2}
  a3: {fty} = {a3}
  b0: {fty} = {b0}
  b1: {fty} = {b1}
  b2: {fty} = {b2}
  b3: {fty} = {b3}
  k: {fty} = {kl}
  a = Outer(inner: Inner(w: [a0, a1], b: a2), scale: a3)
  b = Outer(inner: Inner(w: [b0, b1], b: b2), scale: b3)
  add_v = a + b
  sub_v = a - b
  sc_l = k * a
  sc_r = a * k
  div_v = a / k
  neg_v = -a
  ok_add = add_v.inner.w[0] == a0 + b0 and add_v.inner.w[1] == a1 + b1 and add_v.inner.b == a2 + b2 and add_v.scale == a3 + b3
  ok_sub = sub_v.inner.w[0] == a0 - b0 and sub_v.inner.w[1] == a1 - b1 and sub_v.inner.b == a2 - b2 and sub_v.scale == a3 - b3
  ok_scl = sc_l.inner.w[0] == k * a0 and sc_l.inner.w[1] == k * a1 and sc_l.inner.b == k * a2 and sc_l.scale == k * a3
  ok_scr = sc_r.inner.w[0] == a0 * k and sc_r.scale == a3 * k and div_v.inner.w[0] == a0 / k and div_v.scale == a3 / k
  ok_neg = neg_v.inner.w[0] == -a0 and neg_v.inner.b == -a2 and neg_v.scale == -a3
  print("{{ok_add}} {{ok_sub}} {{ok_scl}} {{ok_scr}} {{ok_neg}}")
}}
"#
            ));
            let out = stdout(&source);
            assert_eq!(out, "true true true true true\n", "for\n{source}");
        },
    );
}

/// Invalid `derive Vector` targets and invalid operations on `Vector` structs
/// are refused at compile time with clear diagnostics.
fn derive_vector_refusals() {
    let cases: &[(&str, &str)] = &[
        // Non-vector field: str
        (
            "struct BadStr {\n  x: f32\n  name: str\n}\nderive Vector for BadStr\nfn main() {}",
            "name",
        ),
        // Non-vector field: Int
        (
            "struct BadInt {\n  x: f32\n  n: Int\n}\nderive Vector for BadInt\nfn main() {}",
            "n",
        ),
        // Non-vector field: List
        (
            "struct BadList {\n  xs: List[f32]\n}\nderive Vector for BadList\nfn main() {}",
            "xs",
        ),
        // Non-vector field: integer array
        (
            "struct BadArr {\n  xs: [3]Int\n}\nderive Vector for BadArr\nfn main() {}",
            "xs",
        ),
        // Nested struct without derive Vector
        (
            "struct Plain {\n  x: f32\n}\nstruct Outer {\n  p: Plain\n}\nderive Vector for Outer\nfn main() {}",
            "Plain",
        ),
        // Mixed f32 and f64 fields
        (
            "struct Mixed {\n  a: f32\n  b: f64\n}\nderive Vector for Mixed\nfn main() {}",
            "f32",
        ),
        // Mixed f32 and f64 across nested structs
        (
            "struct A {\n  x: [2]f32\n}\nderive Vector for A\nstruct B {\n  a: A\n  y: f64\n}\nderive Vector for B\nfn main() {}",
            "f32",
        ),
        // Empty struct
        (
            "struct Empty {}\nderive Vector for Empty\nfn main() {}",
            "Empty",
        ),
        // Enum instead of struct
        (
            "enum E {\n  A\n  B\n}\nderive Vector for E\nfn main() {}",
            "enum",
        ),
        // Unknown derivable trait
        (
            "struct S {\n  x: f32\n}\nderive Eq for S\nfn main() {}",
            "Vector",
        ),
        // Two Vector structs multiplied together
        (
            "struct V {\n  x: [2]f32\n}\nderive Vector for V\nfn f(a: V, b: V) -> V { a * b }\nfn main() {\n  v = V(x: [1.0, 2.0])\n  _ = f(v, v)\n}",
            "*",
        ),
        // Two different Vector structs added together
        (
            "struct Linear[i: Nat, o: Nat] {\n  w: [o, i]f32\n}\nderive Vector for Linear\nfn f(a: Linear[2, 3], b: Linear[3, 2]) -> Linear[2, 3] { a + b }\nfn main() {\n  a: Linear[2, 3] = Linear(w: for r, c { 1.0 })\n  b: Linear[3, 2] = Linear(w: for r, c { 1.0 })\n  _ = f(a, b)\n}",
            "+",
        ),
        // Scaling f32 Vector by f64 scalar
        (
            "struct V {\n  x: [2]f32\n}\nderive Vector for V\nfn f(a: V, k: f64) -> V { k * a }\nfn main() {\n  v = V(x: [1.0, 2.0])\n  _ = f(v, 2.0)\n}",
            "f64",
        ),
        // Scaling Vector by Int
        (
            "struct V {\n  x: [2]f32\n}\nderive Vector for V\nfn f(a: V, k: Int) -> V { k * a }\nfn main() {\n  v = V(x: [1.0, 2.0])\n  _ = f(v, 2)\n}",
            "*",
        ),
        // Duplicate derive Vector
        (
            "struct V {\n  x: f32\n}\nderive Vector for V\nderive Vector for V\nfn main() {}",
            "V",
        ),
        // Conflict with manual impl Add
        (
            "struct V {\n  x: f32\n}\nderive Vector for V\nimpl Add[V] {\n  fn add(a: V, b: V) -> V { V(x: a.x + b.x) }\n}\nfn main() {}",
            "Add",
        ),
        // Conflict with manual impl Mul
        (
            "struct V {\n  x: f32\n}\nderive Vector for V\nimpl Mul[f32, V] {\n  fn mul(k: f32, a: V) -> V { V(x: k * a.x) }\n}\nfn main() {}",
            "Mul",
        ),
    ];

    for (src, must_mention) in cases {
        let err = check(src.as_bytes()).expect_err(&format!("expected refusal for:\n{src}"));
        assert!(
            err.iter().any(|e| e.message.contains(must_mention)),
            "expected diagnostic mentioning `{must_mention}`, got {err:?} for:\n{src}"
        );
    }

    // Fix hint for a nested un-derived value-generic struct names the
    // user-written struct without internal `#` or `@` mangling.
    let nested_generic = "\
struct Layer[n: Nat] {
  w: [n]f32
}

struct Net[n: Nat] {
  l: Layer[n]
}

derive Vector for Net

fn main() {
  _ : Net[2] = Net(l: Layer(w: [1.0, 2.0]))
}
";
    let err = check(nested_generic.as_bytes()).expect_err("expected refusal for un-derived Layer");
    assert!(
        err.iter().any(|e| {
            e.fix.as_deref().is_some_and(|f| {
                f.contains("derive Vector for Layer") && !f.contains('#') && !f.contains('@')
            })
        }),
        "expected clean fix hint for `Layer`, got {err:?}"
    );
}

/// `derive Vector for T` must be written in the module that defines `T`:
/// deriving `Vector` for an imported struct is refused.
fn derive_vector_orphan_refusal() {
    let other = "\
pub struct Imported {
  w: [2]f32
  b: f32
}
";
    let main = "\
use other (Imported)

derive Vector for Imported

fn main() {}
";
    let err = lower_project(main.as_bytes(), &[("other", other)])
        .expect_err("expected refusal for orphan derive Vector");
    assert!(
        err.iter().any(|e| e.message.contains("Imported")),
        "expected diagnostic mentioning `Imported`, got {err:?}"
    );
}

/// Inside `with device(gpu)`, `derive Vector` emits SPIR-V and MSL kernels for
/// array fields across nested structs and executes identically under `with gpu.cpu()`.
fn derive_vector_gpu_msl_and_spirv() {
    let source = r#"use std.console (Console, print)
use std.gpu

struct Linear[i: Nat, o: Nat] {
  w: [o, i]f32
  b: [o]f32
}

derive Vector for Linear

struct Mlp[i: Nat, h: Nat, o: Nat] {
  l1: Linear[i, h]
  l2: Linear[h, o]
}

derive Vector for Mlp

fn gpu_step(m: Mlp[2, 2, 1], g: Mlp[2, 2, 1], lr: f32) -> Mlp[2, 2, 1] <Gpu> {
  with device(gpu)
  m - lr * g
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  m: Mlp[2, 2, 1] = Mlp(
    l1: Linear(w: [[1.0, 2.0], [3.0, 4.0]], b: [5.0, 6.0]),
    l2: Linear(w: [[10.0, 20.0]], b: [30.0]),
  )
  g: Mlp[2, 2, 1] = Mlp(
    l1: Linear(w: [[0.5, 1.0], [1.5, 2.0]], b: [1.0, 2.0]),
    l2: Linear(w: [[2.0, 4.0]], b: [6.0]),
  )
  lr: f32 = 0.5
  res = gpu_step(m, g, lr)
  expected = m - lr * g
  ok1 = res.l1.w[0, 0] == expected.l1.w[0, 0] and res.l1.w[1, 1] == expected.l1.w[1, 1] and res.l1.b[0] == expected.l1.b[0] and res.l1.b[1] == expected.l1.b[1]
  ok2 = res.l2.w[0, 0] == expected.l2.w[0, 0] and res.l2.w[0, 1] == expected.l2.w[0, 1] and res.l2.b[0] == expected.l2.b[0]
  print("{ok1} {ok2} {res.l1.w[0, 0]} {res.l2.w[0, 1]} {res.l2.b[0]}")
}
"#;

    let spirv_kernels = emit_gpu_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V kernel emission failed: {e:?}"));
    // `lr * g` has 4 array fields (l1.w, l1.b, l2.w, l2.b) and `m - ...` has 4 array fields = 8 kernels.
    assert!(
        spirv_kernels.len() >= 8,
        "expected SPIR-V kernels for all nested Vector array fields, got {}",
        spirv_kernels.len()
    );

    let msl_kernels = emit_gpu_msl_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("MSL kernel emission failed: {e:?}"));
    assert_eq!(
        msl_kernels.len(),
        spirv_kernels.len(),
        "MSL and SPIR-V kernel counts should match"
    );

    assert_eq!(stdout(source), "true true 0.75 18.0 27.0\n");
}
