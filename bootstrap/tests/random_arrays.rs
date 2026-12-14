//! Random array fills (`normal(take k)`, `uniform(take k)`) and `split_n`
//! per-iteration keys in `for` comprehensions, as `knowledge/language/random-arrays.md`
//! specifies.

use smith::{check, lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "linear_init_fills_2d_and_1d_arrays_deterministically_from_one_key_each",
        linear_init_fills_2d_and_1d_arrays_deterministically_from_one_key_each,
    ),
    (
        "array_fills_support_f64_nd_shapes_and_large_boxed_arrays",
        array_fills_support_f64_nd_shapes_and_large_boxed_arrays,
    ),
    (
        "split_n_gives_each_for_iteration_a_distinct_deterministic_key",
        split_n_gives_each_for_iteration_a_distinct_deterministic_key,
    ),
    (
        "split_n_refuses_double_use_wrong_index_and_linearity_violations",
        split_n_refuses_double_use_wrong_index_and_linearity_violations,
    ),
    (
        "property_random_array_fills_are_deterministic_and_uniform_in_unit_interval",
        property_random_array_fills_are_deterministic_and_uniform_in_unit_interval,
    ),
    (
        "uniform_and_split_n_work_without_importing_normal",
        uniform_and_split_n_work_without_importing_normal,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "every_executable_matches_evaluator_for_random_array_fills_and_split_n",
        every_executable_matches_evaluator_for_random_array_fills_and_split_n,
    ),
];

fn printed(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    String::from_utf8(scalar::run(&program).stdout).unwrap()
}

fn linear_init_fills_2d_and_1d_arrays_deterministically_from_one_key_each() {
    let source = r#"use std.console (Console, print)
use std.random (Key, normal, seeded, split, uniform)

struct Linear[i: Nat, o: Nat] {
  w: [o, i]f32
  b: [o]f32
}

fn init_linear[i: Nat, o: Nat](key: take Key) -> Linear[i, o] {
  (kw, kb) = split(take key)
  Linear(w: normal(take kw), b: uniform(take kb))
}

fn main() <Console, Alloc> {
  l1: Linear[3, 2] = init_linear(seeded(42))
  l2: Linear[3, 2] = init_linear(seeded(42))
  loop r in 0..2 {
    loop c in 0..3 {
      print("{l1.w[r, c]} {l2.w[r, c]}")
    }
  }
  loop r in 0..2 {
    print("{l1.b[r]} {l2.b[r]}")
  }
}
"#;
    let out = printed(source);
    let lines: Vec<Vec<f32>> = out
        .lines()
        .map(|l| {
            l.split(' ')
                .map(|x| x.parse::<f32>().unwrap())
                .collect()
        })
        .collect();
    assert_eq!(lines.len(), 8);
    // Determinism across repeated calls with the same seed.
    for row in &lines {
        assert_eq!(row[0].to_bits(), row[1].to_bits());
        assert!(row[0].is_finite());
    }
    // Distinct elements in w and b.
    let w_bits: Vec<u32> = lines[..6].iter().map(|r| r[0].to_bits()).collect();
    for i in 0..w_bits.len() {
        for j in (i + 1)..w_bits.len() {
            assert_ne!(w_bits[i], w_bits[j], "weight elements {i} and {j} collided");
        }
    }
    // Every uniform bias lies in [0, 1).
    for row in &lines[6..] {
        assert!((0.0..1.0).contains(&row[0]), "uniform out of [0, 1): {}", row[0]);
    }
    assert_ne!(lines[6][0].to_bits(), lines[7][0].to_bits());
}

fn array_fills_support_f64_nd_shapes_and_large_boxed_arrays() {
    let source = r#"use std.console (Console, print)
use std.random (normal, seeded, uniform)

fn main() <Console, Alloc> {
  cube: [2, 2, 2]f32 = uniform(seeded(7))
  vec64: [4]f64 = uniform(seeded(11))
  mat64: [2, 2]f64 = normal(seeded(13))
  big_u: [17, 16]f32 = uniform(seeded(19))
  big_n: [17, 16]f32 = normal(seeded(23))
  mut bad_u = false
  loop a in 0..2 {
    loop b in 0..2 {
      loop c in 0..2 {
        v = cube[a, b, c]
        if v < 0.0 or v >= 1.0 { bad_u = true }
      }
    }
  }
  loop i in 0..4 {
    v = vec64[i]
    if v < 0.0 or v >= 1.0 { bad_u = true }
  }
  loop r in 0..17 {
    loop c in 0..16 {
      v = big_u[r, c]
      if v < 0.0 or v >= 1.0 { bad_u = true }
    }
  }
  print("{bad_u}")
  print("{mat64[0, 0]} {mat64[1, 1]}")
  print("{big_u[0, 0]} {big_u[16, 15]} {big_n[0, 0]} {big_n[16, 15]}")
}
"#;
    let out = printed(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0], "false", "all uniform elements must be in [0, 1)");
    let m64: Vec<f64> = lines[1].split(' ').map(|x| x.parse().unwrap()).collect();
    assert!(m64[0].is_finite() && m64[1].is_finite());
    assert_ne!(m64[0].to_bits(), m64[1].to_bits());
    let big: Vec<f32> = lines[2].split(' ').map(|x| x.parse().unwrap()).collect();
    assert!((0.0..1.0).contains(&big[0]) && (0.0..1.0).contains(&big[1]));
    assert_ne!(big[0].to_bits(), big[1].to_bits());
    assert!(big[2].is_finite() && big[3].is_finite());
    assert_ne!(big[2].to_bits(), big[3].to_bits());
}

fn split_n_gives_each_for_iteration_a_distinct_deterministic_key() {
    let source = r#"use std.console (Console, print)
use std.random (Key, normal, seeded, split_n, uniform)

fn dropout[n: Nat](x: [n]f32, rate: f32, key: take Key) -> [n]f32 {
  keys = split_n(take key)
  for i {
    if uniform(take keys[i]) < rate { 0.0 } else { x[i] }
  }
}

fn grid_2d(key: take Key) -> [2, 3]f32 {
  keys = split_n(take key)
  for i, j { uniform(take keys[i, j]) }
}

fn nested_2d(key: take Key) -> [2][3]f32 {
  keys = split_n(take key)
  for i {
    row = split_n(take keys[i])
    for j { uniform(take row[j]) }
  }
}

fn cond_key(x: [4]f32, key: take Key) -> [4]f32 {
  keys = split_n(take key)
  for i {
    if x[i] > 0.0 { uniform(take keys[i]) } else { normal(take keys[i]) }
  }
}

fn main() <Console, Alloc> {
  xs: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  d1 = dropout(xs, 0.5, seeded(99))
  d2 = dropout(xs, 0.5, seeded(99))
  loop i in 0..4 {
    print("{d1[i]} {d2[i]}")
  }
  g1 = grid_2d(seeded(77))
  g2: [2, 3]f32 = uniform(seeded(77))
  loop i in 0..2 {
    loop j in 0..3 {
      print("{g1[i, j]} {g2[i, j]}")
    }
  }
  n1 = nested_2d(seeded(55))
  print("{n1[0][0]} {n1[0][1]} {n1[1][0]} {n1[1][1]}")
  c = cond_key([1.0, -1.0, 1.0, -1.0], seeded(33))
  print("{c[0]} {c[1]} {c[2]} {c[3]}")
}
"#;
    let out = printed(source);
    let lines: Vec<Vec<f32>> = out
        .lines()
        .map(|l| l.split(' ').map(|x| x.parse::<f32>().unwrap()).collect())
        .collect();
    assert_eq!(lines.len(), 12);
    // Dropout is deterministic.
    for row in &lines[0..4] {
        assert_eq!(row[0].to_bits(), row[1].to_bits());
    }
    // 2D split_n matches 2D uniform array fill element-for-element, all distinct in [0, 1).
    let mut seen = Vec::new();
    for row in &lines[4..10] {
        assert_eq!(row[0].to_bits(), row[1].to_bits());
        assert!((0.0..1.0).contains(&row[0]));
        assert!(!seen.contains(&row[0].to_bits()));
        seen.push(row[0].to_bits());
    }
    // Nested split_n produces distinct values in [0, 1).
    let nested = &lines[10];
    for i in 0..nested.len() {
        assert!((0.0..1.0).contains(&nested[i]));
        for j in (i + 1)..nested.len() {
            assert_ne!(nested[i].to_bits(), nested[j].to_bits());
        }
    }
    // Conditional branch taking keys[i] once per branch works.
    assert!((0.0..1.0).contains(&lines[11][0]));
    assert!(lines[11][1].is_finite());
}

fn split_n_refuses_double_use_wrong_index_and_linearity_violations() {
    let cases: &[(&str, &str)] = &[
        (
            "taking keys[i] twice in one iteration",
            r#"use std.random (Key, split_n, uniform)
fn twice(key: take Key) -> [4]f32 {
  keys = split_n(take key)
  for i { uniform(take keys[i]) + uniform(take keys[i]) }
}
"#,
        ),
        (
            "indexing keys[0] with a non-loop index",
            r#"use std.random (Key, split_n, uniform)
fn same(key: take Key) -> [4]f32 {
  keys = split_n(take key)
  for i { uniform(take keys[0]) }
}
"#,
        ),
        (
            "indexing keys[i + 1] with arithmetic on the loop index",
            r#"use std.random (Key, split_n, uniform)
fn shifted(key: take Key) -> [4]f32 {
  keys = split_n(take key)
  for i { uniform(take keys[i + 1]) }
}
"#,
        ),
        (
            "indexing keys[0] outside a for loop",
            r#"use std.random (Key, split_n, uniform)
fn outside(key: take Key) -> f32 {
  keys = split_n(take key)
  uniform(take keys[0])
}
"#,
        ),
        (
            "indexing keys[i] in a 2D for i, j (missing j)",
            r#"use std.random (Key, split_n, uniform)
fn partial_2d(key: take Key) -> [2, 3]f32 {
  keys = split_n(take key)
  for i, j { uniform(take keys[i]) }
}
"#,
        ),
        (
            "indexing outer keys[i] inside a nested for j",
            r#"use std.random (Key, split_n, uniform)
fn nested_reuse(key: take Key) -> [2][3]f32 {
  keys = split_n(take key)
  for i {
    for j { uniform(take keys[i]) }
  }
}
"#,
        ),
        (
            "taking keys[i] inside an inner loop within for i",
            r#"use std.random (Key, split_n, uniform)
fn loop_reuse(key: take Key) -> [4]f32 {
  keys = split_n(take key)
  for i {
    mut acc: f32 = 0.0
    loop k in 0..2 {
      acc = acc + uniform(take keys[i])
    }
    acc
  }
}
"#,
        ),
        (
            "reusing keys in a second for loop",
            r#"use std.random (Key, split_n, uniform)
fn two_loops(key: take Key) -> ([4]f32, [4]f32) {
  keys = split_n(take key)
  a: [4]f32 = for i { uniform(take keys[i]) }
  b: [4]f32 = for i { uniform(take keys[i]) }
  (a, b)
}
"#,
        ),
        (
            "using a lent SplitKeys parameter in a for loop",
            r#"use std.random (SplitKeys, uniform)
fn lent_keys(keys: SplitKeys) -> [4]f32 {
  for i { uniform(take keys[i]) }
}
"#,
        ),
        (
            "omitting take when passing keys[i] to uniform",
            r#"use std.random (Key, split_n, uniform)
fn missing_take(key: take Key) -> [4]f32 {
  keys = split_n(take key)
  for i { uniform(keys[i]) }
}
"#,
        ),
        (
            "filling a non-float array with normal",
            r#"use std.random (Key, normal)
fn bad_fill(key: take Key) -> [4]i32 {
  normal(take key)
}
"#,
        ),
    ];

    for (label, source) in cases {
        let result = check(source.as_bytes());
        assert!(
            result.is_err(),
            "expected refusal for {label}, but it checked:\n{source}"
        );
    }

    let lambda_cases: &[(&str, &str)] = &[
        (
            "passing block lambda taking keys[i] to a lent fn parameter",
            r#"use std.random (Key, seeded, split_n, uniform)

fn call_twice(f: fn() -> f32) -> f32 {
  f() + f()
}

fn bad(key: take Key) -> [4]f32 {
  keys = split_n(take key)
  for i { call_twice({ uniform(take keys[i]) }) }
}

fn main() {
  _ = bad(seeded(1))
}
"#,
        ),
        (
            "passing explicit fn lambda taking keys[i] to a lent fn parameter",
            r#"use std.random (Key, seeded, split_n, uniform)

fn call_twice_arg(f: fn(f32) -> f32) -> f32 {
  f(1.0) + f(2.0)
}

fn bad_arg(key: take Key) -> [4]f32 {
  keys = split_n(take key)
  for i { call_twice_arg(fn(x: f32) { uniform(take keys[i]) + x }) }
}

fn main() {
  _ = bad_arg(seeded(1))
}
"#,
        ),
    ];

    for (label, source) in lambda_cases {
        let Err(errors) = check(source.as_bytes()) else {
            panic!("expected refusal for {label}, but it checked:\n{source}");
        };
        assert!(
            errors.iter().any(|e| e.message.contains("gives away")),
            "expected give-away error for {label}, got {errors:?}\n{source}"
        );
    }

    // Passing a lambda that takes `keys[i]` to a `take fn` parameter is allowed
    // because the callee can call it at most once.
    let take_fn_source = r#"use std.console (Console, print)
use std.random (Key, seeded, split_n, uniform)

fn call_once(f: take fn() -> f32) -> f32 {
  f()
}

fn ok_once(key: take Key) -> [4]f32 {
  keys = split_n(take key)
  for i { call_once({ uniform(take keys[i]) }) }
}

fn main() <Console, Alloc> {
  v = ok_once(seeded(7))
  print("{v[0]} {v[1]} {v[2]} {v[3]}")
}
"#;
    let out = printed(take_fn_source);
    let vals: Vec<f32> = out
        .trim()
        .split(' ')
        .map(|x| x.parse::<f32>().unwrap())
        .collect();
    assert_eq!(vals.len(), 4);
    for i in 0..vals.len() {
        assert!((0.0..1.0).contains(&vals[i]));
        for j in (i + 1)..vals.len() {
            assert_ne!(vals[i].to_bits(), vals[j].to_bits());
        }
    }
}

fn uniform_and_split_n_work_without_importing_normal() {
    let source = r#"use std.console (Console, print)
use std.random (Key, seeded, split_n, uniform)

fn draw_split(key: take Key) -> [3]f32 {
  keys = split_n(take key)
  for i { uniform(take keys[i]) }
}

fn main() <Console, Alloc> {
  s: f32 = uniform(seeded(1))
  arr32: [3]f32 = uniform(seeded(2))
  arr64: [2]f64 = uniform(seeded(3))
  sp = draw_split(seeded(2))
  print("{s}")
  print("{arr32[0]} {arr32[1]} {arr32[2]}")
  print("{arr64[0]} {arr64[1]}")
  print("{sp[0]} {sp[1]} {sp[2]}")
}
"#;
    let out = printed(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4);
    let s: f32 = lines[0].parse().unwrap();
    assert!((0.0..1.0).contains(&s));
    let arr32: Vec<f32> = lines[1].split(' ').map(|x| x.parse().unwrap()).collect();
    let arr64: Vec<f64> = lines[2].split(' ').map(|x| x.parse().unwrap()).collect();
    let sp: Vec<f32> = lines[3].split(' ').map(|x| x.parse().unwrap()).collect();
    assert_eq!(arr32.len(), 3);
    assert_eq!(arr64.len(), 2);
    assert_eq!(sp.len(), 3);
    for i in 0..3 {
        assert!((0.0..1.0).contains(&arr32[i]));
        assert_eq!(arr32[i].to_bits(), sp[i].to_bits());
    }
    for v in &arr64 {
        assert!((0.0..1.0).contains(v));
    }
    assert_ne!(arr64[0].to_bits(), arr64[1].to_bits());
}

fn seed_and_shape(g: &mut Gen) -> (u64, u64, u64) {
    let seed = (0..4).fold(0u64, |n, _| n << 16 | g.below(1 << 16) as u64);
    let m = (g.below(4) as u64) + 1;
    let n = (g.below(4) as u64) + 1;
    (seed, m, n)
}

fn property_random_array_fills_are_deterministic_and_uniform_in_unit_interval() {
    generate::check(8, 1, seed_and_shape, |&(seed, m, n)| {
        let source = format!(
            r#"use std.console (Console, print)
use std.random (normal, seeded, uniform)

fn main() <Console, Alloc> {{
  u1: [{m}, {n}]f32 = uniform(seeded({seed}))
  u2: [{m}, {n}]f32 = uniform(seeded({seed}))
  n1: [{m}, {n}]f32 = normal(seeded({seed}))
  n2: [{m}, {n}]f32 = normal(seeded({seed}))
  loop r in 0..{m} {{
    loop c in 0..{n} {{
      print("{{u1[r, c]}} {{u2[r, c]}} {{n1[r, c]}} {{n2[r, c]}}")
    }}
  }}
}}
"#
        );
        let out = printed(&source);
        let rows: Vec<Vec<f32>> = out
            .lines()
            .map(|l| l.split(' ').map(|x| x.parse::<f32>().unwrap()).collect())
            .collect();
        assert_eq!(rows.len() as u64, m * n);
        for row in &rows {
            assert_eq!(row[0].to_bits(), row[1].to_bits(), "uniform not deterministic");
            assert_eq!(row[2].to_bits(), row[3].to_bits(), "normal not deterministic");
            assert!(
                (0.0..1.0).contains(&row[0]),
                "uniform {} out of [0, 1) for seed={seed} shape=[{m}, {n}]",
                row[0]
            );
            assert!(row[2].is_finite(), "normal {} not finite", row[2]);
        }
    });
}

fn every_executable_matches_evaluator_for_random_array_fills_and_split_n() {
    let source = r#"use std.console (Console, print)
use std.random (Key, normal, seeded, split, split_n, uniform)

struct Linear[i: Nat, o: Nat] {
  w: [o, i]f32
  b: [o]f32
}

fn init_linear[i: Nat, o: Nat](key: take Key) -> Linear[i, o] {
  (kw, kb) = split(take key)
  Linear(w: normal(take kw), b: uniform(take kb))
}

fn main() <Console, Alloc> {
  layer: Linear[3, 2] = init_linear(seeded(12345))
  print("{layer.w[0, 0]} {layer.w[1, 2]} {layer.b[0]} {layer.b[1]}")
  m64: [2, 2]f64 = uniform(seeded(67890))
  print("{m64[0, 0]} {m64[1, 1]}")
  big: [17, 16]f32 = uniform(seeded(54321))
  print("{big[0, 0]} {big[16, 15]}")
  keys = split_n(seeded(11111))
  res: [2, 2]f32 = for r, c { uniform(take keys[r, c]) }
  print("{res[0, 0]} {res[0, 1]} {res[1, 0]} {res[1, 1]}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let outcome = scalar::run(&program);
    for target in targets::runnable().into_iter().filter(|t| t.builds_floats()) {
        targets::runs_as(source.as_bytes(), target, &outcome);
    }
}
