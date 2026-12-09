//! Zero-cost lazy `std.iter` adapters (`filter`, `map`, `limit`, `skip`, `step`)
//! and terminal consumers (`sum`, `count`, `any`, `all`, `find`, `fold`,
//! `collect`), verified for zero-allocation inlining, single-list `collect`,
//! `Flow.stop` short-circuiting, property equivalence against explicit `loop`s,
//! and evaluator vs native target parity.

use smith::scalar::{self, Op};
use smith::target::Target;
use smith::{compile, lower};

use crate::Test;
use crate::generate;
use crate::targets::{fingerprinting, record, run, runnable};

pub const ONCE: &[Test] = &[
    (
        "std_iter_words_pipeline_zero_alloc_single_inlined_pass",
        std_iter_words_pipeline_zero_alloc_single_inlined_pass,
    ),
    (
        "std_iter_collect_allocates_only_final_list",
        std_iter_collect_allocates_only_final_list,
    ),
    (
        "std_iter_short_circuit_any_all_find_limit",
        std_iter_short_circuit_any_all_find_limit,
    ),
    (
        "std_iter_all_adapters_and_consumers",
        std_iter_all_adapters_and_consumers,
    ),
    (
        "std_iter_property_matches_explicit_loop",
        std_iter_property_matches_explicit_loop,
    ),
    (
        "std_iter_random_access_o_n_over_k_and_map_skips_unvisited",
        std_iter_random_access_o_n_over_k_and_map_skips_unvisited,
    ),
    (
        "std_iter_random_access_count_is_o1",
        std_iter_random_access_count_is_o1,
    ),
    (
        "std_iter_random_access_collect_preallocates_with_capacity",
        std_iter_random_access_collect_preallocates_with_capacity,
    ),
    (
        "std_iter_random_access_edge_cases_and_fallbacks",
        std_iter_random_access_edge_cases_and_fallbacks,
    ),
    (
        "std_iter_random_access_property_matches_general_fallback",
        std_iter_random_access_property_matches_general_fallback,
    ),
    (
        "std_iter_range_step_edges_break_and_pipeline",
        std_iter_range_step_edges_break_and_pipeline,
    ),
    (
        "std_iter_range_step_zero_alloc_inlined",
        std_iter_range_step_zero_alloc_inlined,
    ),
    (
        "std_iter_range_step_property_matches_exact_progression",
        std_iter_range_step_property_matches_exact_progression,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "std_iter_native_matches_evaluator",
        std_iter_native_matches_evaluator,
    ),
    (
        "std_iter_random_access_native_matches_evaluator",
        std_iter_random_access_native_matches_evaluator,
    ),
];

fn eval_stdout(source: &str) -> Vec<u8> {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let ran = scalar::run(&program);
    assert_eq!(ran.status, 0, "non-zero exit for:\n{source}");
    ran.stdout
}

/// `text.words(input) |> iter.filter { s -> s.size > 0 } |> iter.map(min_period) |> iter.sum()`
/// compiles without `<Alloc>` and runs in a single inlined pass with zero heap
/// allocations.
fn std_iter_words_pipeline_zero_alloc_single_inlined_pass() {
    let source = r#"use std.console (Console, print)
use std.iter
use std.text

fn min_period(s: str) -> Nat {
  s.size
}

fn words_pipeline(input: str) -> Nat {
  text.words(input)
    |> iter.filter { s -> s.size > 0 }
    |> iter.map(min_period)
    |> iter.sum()
}

fn main() <Console, Alloc> {
  a = words_pipeline("  alpha beta   gamma  ")
  b = words_pipeline("   \t\n  ")
  c = words_pipeline("one")
  print("{a} {b} {c}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let words_fn = program
        .functions
        .iter()
        .find(|f| f.name.contains("words_pipeline"))
        .expect("words_pipeline lowered");
    for block in &words_fn.blocks {
        for inst in &block.instructions {
            assert!(
                !matches!(inst.op, Op::System { .. }),
                "expected zero heap allocations in words_pipeline, found {:?} in {}",
                inst.op,
                words_fn.name
            );
            if let Op::Call { function, .. } = &inst.op {
                let callee = &program.functions[*function].name;
                assert!(
                    !callee.contains("each")
                        && !callee.contains("pred")
                        && !callee.contains("env"),
                    "expected `each` and stored adapter lambdas to be inlined, found call to `{callee}`"
                );
            }
        }
    }
    let ran = scalar::run(&program);
    assert_eq!(ran.status, 0);
    assert_eq!(ran.stdout, b"14 0 3\n");
}

/// `xs[..] |> iter.filter { x -> x > 2 } |> iter.map { x -> wrapping_mul(x, 10) } |> iter.collect()`
/// allocates only the final `List` with no intermediate lists for `filter` or
/// `map`.
fn std_iter_collect_allocates_only_final_list() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_mul)
use std.iter

fn filtered_scaled(xs: List[i64]) -> List[i64] <Alloc> {
  xs[..]
    |> iter.filter { x -> x > 2 }
    |> iter.map { x -> wrapping_mul(x, 10) }
    |> iter.collect()
}

fn main() <Console, Alloc> {
  xs: List[i64] = [1, 2, 3, 4, 5]
  ys = filtered_scaled(xs)
  print("{ys.size}")
  loop v in ys {
    print("{v}")
  }
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let f = program
        .functions
        .iter()
        .find(|f| f.name.contains("filtered_scaled"))
        .expect("filtered_scaled lowered");
    let mut alloc_sites = 0usize;
    for block in &f.blocks {
        for inst in &block.instructions {
            if matches!(inst.op, Op::System { .. }) {
                alloc_sites += 1;
            }
            if let Op::Call { function, .. } = &inst.op {
                let callee = &program.functions[*function].name;
                assert!(
                    !callee.contains("each")
                        && !callee.contains("pred")
                        && !callee.contains("env"),
                    "expected `filter`/`map` to inline into `collect`, found call to `{callee}`"
                );
            }
        }
    }
    // Only the final `List` inside `collect` may allocate (at most one `push`
    // grow site, never intermediate lists for `filter` or `map`).
    assert!(
        alloc_sites <= 1,
        "expected at most 1 allocation site (only the final List), found {alloc_sites}"
    );
    let ran = scalar::run(&program);
    assert_eq!(ran.status, 0);
    assert_eq!(ran.stdout, b"3\n30\n40\n50\n");
}

/// `iter.any`, `iter.all`, `iter.find`, and `iter.limit` short-circuit via
/// `Flow.stop` without evaluating remaining elements.
fn std_iter_short_circuit_any_all_find_limit() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.iter

struct Countdown {
  from: i64
}

impl Iterate[Countdown, i64] {
  fn each(c: Countdown, body: fn(i64) -> Flow) -> Flow {
    if 0 <= c.from {
      loop i in 0..c.from {
        try body(c.from - i)
      }
    }
    .go
  }
}

fn main() <Console, Alloc> {
  xs: List[i64] = [1, 2, 3, 4, 5, 6]

  mut seen_any: Nat = 0
  r_any = xs[..] |> iter.any { x ->
    seen_any = wrapping_add(seen_any, 1)
    x == 3
  }

  mut seen_all: Nat = 0
  r_all = xs[..] |> iter.all { x ->
    seen_all = wrapping_add(seen_all, 1)
    x < 4
  }

  mut seen_find: Nat = 0
  r_find = xs[..] |> iter.find { x ->
    seen_find = wrapping_add(seen_find, 1)
    x == 2
  }
  found_val: i64 = match r_find {
    .some(v) { v }
    .none { -1 }
  }

  mut seen_lim0: Nat = 0
  r_lim0 = xs[..] |> iter.limit(0) |> iter.any { x ->
    seen_lim0 = wrapping_add(seen_lim0, 1)
    true
  }

  mut seen_lim2: Nat = 0
  r_lim2 = xs[..] |> iter.limit(2) |> iter.any { x ->
    seen_lim2 = wrapping_add(seen_lim2, 1)
    false
  }

  // 10,000,000 exceeds the evaluator's 3,000,000-block ceiling, so this only
  // succeeds if `iter.limit` short-circuits `Countdown.each` via `Flow.stop`.
  big_lim = Countdown(from: 10000000) |> iter.limit(3) |> iter.sum()

  print("{r_any}:{seen_any} {r_all}:{seen_all} {found_val}:{seen_find} {r_lim0}:{seen_lim0} {r_lim2}:{seen_lim2} {big_lim}")
}
"#;
    assert_eq!(
        eval_stdout(source),
        b"true:3 false:4 2:2 false:0 false:2 29999997\n"
    );
}

const FULL_SUITE_PROGRAM: &str = r#"use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.iter
use std.text

fn word_len(s: str) -> Nat {
  s.size
}

fn words_total(input: str) -> Nat {
  text.words(input)
    |> iter.filter { s -> s.size > 0 }
    |> iter.map(word_len)
    |> iter.sum()
}

fn main() <Console, Alloc> {
  xs: List[i64] = [-2, 0, 1, 2, 3, 4, 5, 6]
  empty: List[i64] = []
  floats: List[f64] = [1.5, 2.5, 3.0]
  limit_val: i64 = 1
  scale_val: i64 = 10

  // Direct List consumption via |>
  s_list = xs |> iter.sum()
  c_list = xs |> iter.count()
  s_empty = empty |> iter.sum()
  c_empty = empty |> iter.count()
  any_empty = empty |> iter.any { _ -> true }
  all_empty = empty |> iter.all { _ -> false }
  find_none = empty |> iter.find { _ -> true }
  find_none_tag = match find_none {
    .some(_) { 1 }
    .none { 0 }
  }
  f_sum = floats |> iter.sum()

  // Composed adapters with Copy captures + collect
  ys = xs[..]
    |> iter.skip(2)
    |> iter.filter { x -> x > limit_val }
    |> iter.map { x -> wrapping_mul(x, scale_val) }
    |> iter.step(2)
    |> iter.limit(2)
    |> iter.collect()

  // Edge cases for skip / limit / step
  skip_all = xs[..] |> iter.skip(99) |> iter.count()
  step_zero = xs[..] |> iter.step(0) |> iter.count()
  step_one = xs[..] |> iter.step(1) |> iter.count()
  folded = xs[..] |> iter.filter { x -> x > 0 } |> iter.fold(100) { acc: i64, x -> wrapping_add(acc, x) }
  wt = words_total("  smith  iter   rocks ")
  bytes_non_space = "a b c" |> iter.filter { b -> b != ' ' } |> iter.count()

  print("{s_list} {c_list} {s_empty} {c_empty} {any_empty} {all_empty} {find_none_tag} {f_sum}")
  if ys.size >= 2 {
    print("{ys.size} {ys[0]} {ys[1]} {skip_all} {step_zero} {step_one} {folded} {wt} {bytes_non_space}")
  }
}
"#;

/// Exercises all `std.iter` adapters (`filter`, `map`, `limit`, `skip`, `step`)
/// and terminal consumers (`sum`, `count`, `any`, `all`, `find`, `fold`,
/// `collect`) including empty inputs, floats, `str` bytes, and `Copy` captures.
fn std_iter_all_adapters_and_consumers() {
    // xs = [-2, 0, 1, 2, 3, 4, 5, 6] => sum = 19, count = 8
    // skip(2) => [1, 2, 3, 4, 5, 6]
    // filter(> 1) => [2, 3, 4, 5, 6]
    // map(* 10) => [20, 30, 40, 50, 60]
    // step(2) => [20, 40, 60]
    // limit(2) => [20, 40]
    // folded: 100 + 1+2+3+4+5+6 = 121
    // wt: 5 + 4 + 5 = 14
    // bytes_non_space: 3
    assert_eq!(
        eval_stdout(FULL_SUITE_PROGRAM),
        b"19 8 0 0 false true 0 7.0\n2 20 40 0 0 8 121 14 3\n"
    );
}

#[derive(Debug)]
struct PipelineCase {
    xs: Vec<i64>,
    skip_n: usize,
    min_val: i64,
    scale: i64,
    step_k: usize,
    limit_n: usize,
    target: i64,
}

fn pipeline_case(g: &mut generate::Gen) -> PipelineCase {
    let len = g.below(8);
    let mut xs = Vec::with_capacity(len);
    for _ in 0..len {
        xs.push(g.below(21) as i64 - 10);
    }
    PipelineCase {
        xs,
        skip_n: g.below(5),
        min_val: g.below(17) as i64 - 8,
        scale: g.below(7) as i64 - 3,
        step_k: g.below(4),
        limit_n: g.below(6),
        target: g.below(41) as i64 - 20,
    }
}

/// For every generated `List[i64]` and composed `skip`/`filter`/`map`/`step`/
/// `limit` pipeline, every consumer (`collect`, `sum`, `count`, `any`, `all`,
/// `find`, `fold`) matches the equivalent explicit `loop`.
fn std_iter_property_matches_explicit_loop() {
    generate::check(1, 10, pipeline_case, |c| {
        let elems = c
            .xs
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let source = format!(
            r#"use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.iter
use std.list (push)

fn main() <Console, Alloc> {{
  xs: List[i64] = [{elems}]
  skip_n: Nat = {skip_n}
  min_val: i64 = {min_val}
  scale: i64 = {scale}
  step_k: Nat = {step_k}
  limit_n: Nat = {limit_n}
  target: i64 = {target}

  pipe = xs[..]
    |> iter.skip(skip_n)
    |> iter.filter {{ x -> x >= min_val }}
    |> iter.map {{ x -> wrapping_mul(x, scale) }}
    |> iter.step(step_k)
    |> iter.limit(limit_n)

  p_list = pipe |> iter.collect()
  p_sum = pipe |> iter.sum()
  p_count = pipe |> iter.count()
  p_any = pipe |> iter.any {{ y -> y > target }}
  p_all = pipe |> iter.all {{ y -> y >= target }}
  p_find = match (pipe |> iter.find {{ y -> y > target }}) {{
    .some(v) {{ v }}
    .none {{ -9999 }}
  }}
  p_fold = pipe |> iter.fold(7) {{ acc: i64, y -> wrapping_add(wrapping_mul(acc, 3), y) }}

  // Equivalent explicit loop
  mut l_list: List[i64] = []
  mut l_sum: i64 = 0
  mut l_count: Nat = 0
  mut l_any = false
  mut l_all = true
  mut l_find: i64 = -9999
  mut l_found = false
  mut l_fold: i64 = 7
  mut skipped: Nat = 0
  mut step_idx: Nat = 0
  mut emitted: Nat = 0
  loop x in xs {{
    if skipped < skip_n {{
      skipped = skipped + 1
    }} else if x >= min_val {{
      y = wrapping_mul(x, scale)
      if step_k > 0 {{
        if step_idx == 0 {{
          if emitted < limit_n {{
            push(mut l_list, y)
            l_sum = wrapping_add(l_sum, y)
            l_count = wrapping_add(l_count, 1)
            if y > target {{
              l_any = true
              if not l_found {{
                l_find = y
                l_found = true
              }}
            }}
            if y < target {{ l_all = false }}
            l_fold = wrapping_add(wrapping_mul(l_fold, 3), y)
            emitted = emitted + 1
          }}
        }}
        next_step = wrapping_add(step_idx, 1)
        step_idx = if next_step == step_k {{ 0 }} else {{ next_step }}
      }}
    }}
  }}

  mut same_list = p_list.size == l_list.size
  if p_list.size == l_list.size {{
    loop i in 0..p_list.size {{
      if p_list[i] != l_list[i] {{ same_list = false }}
    }}
  }}
  print("{{same_list}}")
  print("{{p_sum}} {{p_count}} {{p_any}} {{p_all}} {{p_find}} {{p_fold}}")
  print("{{l_sum}} {{l_count}} {{l_any}} {{l_all}} {{l_find}} {{l_fold}}")
}}
"#,
            skip_n = c.skip_n,
            min_val = c.min_val,
            scale = c.scale,
            step_k = c.step_k,
            limit_n = c.limit_n,
            target = c.target,
        );
        let out = String::from_utf8(eval_stdout(&source)).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "unexpected output:\n{out}\nfor:\n{source}");
        assert_eq!(lines[0], "true", "collected lists differed for {c:?}");
        assert_eq!(lines[1], lines[2], "consumer results differed for {c:?}");
    });
}

/// Native target output matches the scalar evaluator for the full `std.iter`
/// pipeline suite.
fn std_iter_native_matches_evaluator() {
    let expected = eval_stdout(FULL_SUITE_PROGRAM);
    assert_eq!(
        expected,
        b"19 8 0 0 false true 0 7.0\n2 20 40 0 0 8 121 14 3\n"
    );

    let Some(host) = Target::host().filter(|h| runnable().contains(h)) else {
        return;
    };
    let bytes = compile(FULL_SUITE_PROGRAM.as_bytes(), host)
        .unwrap_or_else(|e| panic!("{e:?}\n{FULL_SUITE_PROGRAM}"));
    record(host, &[&bytes]);
    if fingerprinting() {
        return;
    }
    let ran = run(&bytes);
    assert_eq!(ran.status, 0);
    assert_eq!(ran.stdout, expected);
}

const RANDOM_ACCESS_SUITE_PROGRAM: &str = r#"use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.iter

struct BigRange {
  len: Nat
}

impl Iterate[BigRange, Nat] {
  fn each(c: BigRange, body: fn(Nat) -> Flow) -> Flow {
    loop i in 0..c.len {
      try body(i)
    }
    .go
  }
}

impl RandomAccess[BigRange, Nat] {
  fn size(c: BigRange) -> Nat { c.len }
  fn at(c: BigRange, i: Nat) -> Option[Nat] {
    if i < c.len { .some(i) } else { .none }
  }
}

fn checked_double(x: Nat) -> Nat {
  if x < 9999990 or (x - 9999990) % 3 != 0 {
    mut spin: Nat = 0
    loop _ in 0..4000000 { spin = wrapping_add(spin, 1) }
    return spin
  }
  wrapping_mul(x, 2)
}

fn main() <Console, Alloc> {
  big = BigRange(len: 10000000)

  // O((n - r) / k): visits only 9999990, 9999993, 9999996, 9999999.
  mut visited: Nat = 0
  mut total: Nat = 0
  loop v in (big |> iter.skip(9999990) |> iter.step(3)) {
    visited = wrapping_add(visited, 1)
    total = wrapping_add(total, v)
  }

  // `map` before `skip`/`step` invokes `checked_double` ONLY on yielded elements.
  mapped_sum = big
    |> iter.map(checked_double)
    |> iter.skip(9999990)
    |> iter.step(3)
    |> iter.sum()

  // O(1) `count` on huge `RandomAccess` chains (1 billion elements).
  huge = BigRange(len: 1000000000)
  c_plain = huge |> iter.count()
  c_chain = huge |> iter.skip(100) |> iter.step(7) |> iter.count()
  c_map_lim = huge |> iter.map { x -> x } |> iter.skip(500) |> iter.limit(42) |> iter.step(5) |> iter.count()

  // Edge cases: stride == 0, r >= len, lim == 0, stride > len, huge stride (u64::MAX).
  s = "abcdef"
  e_stride0 = s |> iter.step(0) |> iter.count()
  e_skip_all = s |> iter.skip(6) |> iter.count()
  e_skip_max = s |> iter.skip(18446744073709551615) |> iter.count()
  e_lim0 = s |> iter.limit(0) |> iter.count()
  e_stride_huge = s |> iter.step(18446744073709551615) |> iter.collect()
  e_stride_huge_sum = s |> iter.step(10000000000000000000) |> iter.sum()

  // Non-Copy List[List[u64]] falls back to general Iterate cleanly.
  nested: List[List[u64]] = [[1, 2], [3], [4, 5, 6]]
  nested_count = nested |> iter.count()

  print("{visited} {total} {mapped_sum}")
  print("{c_plain} {c_chain} {c_map_lim}")
  print("{e_stride0} {e_skip_all} {e_skip_max} {e_lim0} {e_stride_huge.size} {e_stride_huge_sum} {nested_count}")
}
"#;

/// `s |> iter.skip(r) |> iter.step(k)` visits only `ceil((s.size - r) / k)`
/// elements, and `s |> iter.map(f) |> iter.skip(r) |> iter.step(k)` invokes `f`
/// only on yielded elements (never on skipped elements).
fn std_iter_random_access_o_n_over_k_and_map_skips_unvisited() {
    let expected = b"4 39999978 79999956\n1000000000 142857129 9\n0 0 0 0 1 97 3\n";
    assert_eq!(eval_stdout(RANDOM_ACCESS_SUITE_PROGRAM), expected);
}

/// `iter.count()` on `RandomAccess` containers and adapter chains runs in O(1)
/// without looping, while non-`RandomAccess` iterables use the general `Iterate`
/// fallback.
fn std_iter_random_access_count_is_o1() {
    let source = r#"use std.console (Console, print)
use std.iter
use std.text

struct HugeRange {
  len: Nat
}

impl Iterate[HugeRange, Nat] {
  fn each(c: HugeRange, body: fn(Nat) -> Flow) -> Flow {
    loop i in 0..c.len {
      try body(i)
    }
    .go
  }
}

impl RandomAccess[HugeRange, Nat] {
  fn size(c: HugeRange) -> Nat { c.len }
  fn at(c: HugeRange, i: Nat) -> Option[Nat] {
    if i < c.len { .some(i) } else { .none }
  }
}

fn count_ra(r: HugeRange) -> Nat {
  r |> iter.skip(10) |> iter.step(3) |> iter.limit(500) |> iter.count()
}

fn main() <Console, Alloc> {
  a = count_ra(HugeRange(len: 1000000000))
  b = HugeRange(len: 1000000000) |> iter.skip(1000000000) |> iter.count()
  c = HugeRange(len: 1000000000) |> iter.step(0) |> iter.count()
  d = text.words("one two three") |> iter.count()
  print("{a} {b} {c} {d}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let count_fn = program
        .functions
        .iter()
        .find(|f| f.name.contains("count_ra"))
        .expect("count_ra lowered");
    // O(1) count has no back-edge loop over elements and calls no `each`.
    for block in &count_fn.blocks {
        for inst in &block.instructions {
            if let Op::Call { function, .. } = &inst.op {
                let callee = &program.functions[*function].name;
                assert!(
                    !callee.contains("each"),
                    "expected O(1) count_ra without calling `each`, found `{callee}`"
                );
            }
        }
    }
    let ran = scalar::run(&program);
    assert_eq!(ran.status, 0);
    assert_eq!(ran.stdout, b"500 0 0 3\n");
}

/// `iter.collect()` on `RandomAccess` chains pre-allocates the output `List`
/// once using `with_capacity` with no doubling reallocations.
fn std_iter_random_access_collect_preallocates_with_capacity() {
    let ra_source = r#"use std.console (Console, print)
use std.iter

struct BigRange {
  len: Nat
}

impl Iterate[BigRange, Nat] {
  fn each(c: BigRange, body: fn(Nat) -> Flow) -> Flow {
    loop i in 0..c.len {
      try body(i)
    }
    .go
  }
}

impl RandomAccess[BigRange, Nat] {
  fn size(c: BigRange) -> Nat { c.len }
  fn at(c: BigRange, i: Nat) -> Option[Nat] {
    if i < c.len { .some(i) } else { .none }
  }
}

fn main() <Console, Alloc> {
  zs = BigRange(len: 10000000) |> iter.skip(9994000) |> iter.collect()
  if zs.size == 6000 {
    print("{zs.size} {zs[0]} {zs[5999]}")
  }
}
"#;
    let ra_prog = lower(ra_source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{ra_source}"));
    let (ra_out, ra_asked) = scalar::run_counting(&ra_prog, usize::MAX);
    assert_eq!(ra_out.status, 0);
    assert_eq!(ra_out.stdout, b"6000 9994000 9999999\n");

    let seq_source = r#"use std.console (Console, print)
use std.iter

struct SeqRange {
  len: Nat
}

impl Iterate[SeqRange, Nat] {
  fn each(c: SeqRange, body: fn(Nat) -> Flow) -> Flow {
    loop i in 0..c.len {
      try body(i)
    }
    .go
  }
}

fn main() <Console, Alloc> {
  zs = SeqRange(len: 6000) |> iter.collect()
  if zs.size == 6000 {
    print("{zs.size} {zs[0]} {zs[5999]}")
  }
}
"#;
    let seq_prog = lower(seq_source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{seq_source}"));
    let (seq_out, seq_asked) = scalar::run_counting(&seq_prog, usize::MAX);
    assert_eq!(seq_out.status, 0);
    assert_eq!(seq_out.stdout, b"6000 0 5999\n");

    // Pre-allocating 6000 u64s (48,000 bytes) fits inside a single 64 KiB
    // arena slab, whereas growing from [] via doubling reallocations exceeds it.
    let ra_bytes: usize = ra_asked.iter().sum();
    let seq_bytes: usize = seq_asked.iter().sum();
    assert!(
        ra_asked.len() < seq_asked.len() && ra_bytes < seq_bytes,
        "expected RandomAccess collect to allocate fewer times/bytes than growing from []: ra={ra_asked:?} ({ra_bytes}B) vs seq={seq_asked:?} ({seq_bytes}B)"
    );
}

/// Edge cases (`stride == 0`, `r >= len`, `lim == 0`, `stride > len`, huge
/// `stride`) and non-`RandomAccess` fallbacks (`Filter`, `text.words`, custom
/// `Iterate`-only struct, non-`Copy` `List[List[u64]]`).
fn std_iter_random_access_edge_cases_and_fallbacks() {
    let source = r#"use std.console (Console, print)
use std.iter
use std.text

struct SeqOnly {
  s: str
}

impl Iterate[SeqOnly, u8] {
  fn each(c: SeqOnly, body: fn(u8) -> Flow) -> Flow {
    loop i in 0..c.s.size {
      try body(c.s[i])
    }
    .go
  }
}

fn main() <Console, Alloc> {
  empty = ""
  s = "abcde"

  c0 = empty |> iter.step(0) |> iter.count()
  c1 = empty |> iter.step(10) |> iter.count()
  c2 = empty |> iter.skip(0) |> iter.count()
  c3 = empty |> iter.skip(5) |> iter.count()
  c4 = empty |> iter.limit(5) |> iter.count()

  s0 = s |> iter.step(0) |> iter.sum()
  s1 = s |> iter.step(100) |> iter.sum()
  s2 = s |> iter.step(18446744073709551615) |> iter.sum()
  s3 = s |> iter.skip(5) |> iter.sum()
  s4 = s |> iter.skip(999) |> iter.sum()
  s5 = s |> iter.limit(0) |> iter.sum()
  s6 = s |> iter.limit(18446744073709551615) |> iter.count()

  // Non-RandomAccess fallbacks
  f_cnt = s |> iter.filter { b -> b != 'c' } |> iter.skip(1) |> iter.step(2) |> iter.count()
  w_cnt = text.words("a b c d e") |> iter.skip(1) |> iter.step(2) |> iter.count()
  seq_cnt = SeqOnly(s: s) |> iter.skip(1) |> iter.step(2) |> iter.limit(5) |> iter.count()
  nested: List[List[u64]] = [[1], [2, 3]]
  n_cnt = nested |> iter.count()

  print("{c0} {c1} {c2} {c3} {c4}")
  print("{s0} {s1} {s2} {s3} {s4} {s5} {s6}")
  print("{f_cnt} {w_cnt} {seq_cnt} {n_cnt}")
}
"#;
    assert_eq!(
        eval_stdout(source),
        b"0 0 0 0 0\n0 97 97 0 0 0 5\n2 2 2 2\n"
    );
}

#[derive(Debug)]
struct RandomAccessCase {
    xs: Vec<i64>,
    text: String,
    skip_n: usize,
    step_k: usize,
    limit_n: usize,
}

fn random_access_case(g: &mut generate::Gen) -> RandomAccessCase {
    let len = g.below(10);
    let mut xs = Vec::with_capacity(len);
    for _ in 0..len {
        xs.push(g.below(21) as i64 - 10);
    }
    let slen = g.below(10);
    let mut text = String::with_capacity(slen);
    for _ in 0..slen {
        text.push((b'a' + g.below(26) as u8) as char);
    }
    RandomAccessCase {
        xs,
        text,
        skip_n: g.below(12),
        step_k: g.below(6),
        limit_n: g.below(12),
    }
}

/// For every random string/slice and random `(r, k, lim)`, specialized
/// `RandomAccess` pipelines produce identical elements, counts, and sums to
/// the general `Iterate` fallback.
fn std_iter_random_access_property_matches_general_fallback() {
    generate::check(2, 10, random_access_case, |c| {
        let elems = c
            .xs
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let source = format!(
            r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.iter

struct SeqSlice[T] {{
  s: Slice[T]
}}

impl[T] Iterate[SeqSlice[T], T] {{
  fn each(c: SeqSlice[T], body: fn(T) -> Flow) -> Flow {{
    loop i in 0..c.s.size {{
      try body(c.s[i])
    }}
    .go
  }}
}}

struct SeqStr {{
  s: str
}}

impl Iterate[SeqStr, u8] {{
  fn each(c: SeqStr, body: fn(u8) -> Flow) -> Flow {{
    loop i in 0..c.s.size {{
      try body(c.s[i])
    }}
    .go
  }}
}}

fn same_i64(a: List[i64], b: List[i64]) -> bool {{
  if a.size != b.size {{ return false }}
  loop i in 0..a.size {{
    if a[i] != b[i] {{ return false }}
  }}
  true
}}

fn same_u8(a: List[u8], b: List[u8]) -> bool {{
  if a.size != b.size {{ return false }}
  loop i in 0..a.size {{
    if a[i] != b[i] {{ return false }}
  }}
  true
}}

fn main() <Console, Alloc> {{
  xs: List[i64] = [{elems}]
  s = "{text}"
  r: Nat = {skip_n}
  k: Nat = {step_k}
  lim: Nat = {limit_n}

  ra_slice = xs[..] |> iter.skip(r) |> iter.step(k) |> iter.limit(lim)
  fb_slice = SeqSlice(s: xs[..]) |> iter.skip(r) |> iter.step(k) |> iter.limit(lim)

  ra_str = s |> iter.map {{ b -> wrapping_add(b, 1) }} |> iter.skip(r) |> iter.step(k) |> iter.limit(lim)
  fb_str = SeqStr(s: s) |> iter.map {{ b -> wrapping_add(b, 1) }} |> iter.skip(r) |> iter.step(k) |> iter.limit(lim)

  ok_slice = same_i64(ra_slice |> iter.collect(), fb_slice |> iter.collect())
  ok_str = same_u8(ra_str |> iter.collect(), fb_str |> iter.collect())

  print("{{ok_slice}} {{ok_str}}")
  print("{{ra_slice |> iter.count()}} {{ra_slice |> iter.sum()}} {{ra_str |> iter.count()}} {{ra_str |> iter.sum()}}")
  print("{{fb_slice |> iter.count()}} {{fb_slice |> iter.sum()}} {{fb_str |> iter.count()}} {{fb_str |> iter.sum()}}")
}}
"#,
            text = c.text,
            skip_n = c.skip_n,
            step_k = c.step_k,
            limit_n = c.limit_n,
        );
        let out = String::from_utf8(eval_stdout(&source)).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "unexpected output:\n{out}\nfor:\n{source}");
        assert_eq!(lines[0], "true true", "collected lists differed for {c:?}");
        assert_eq!(lines[1], lines[2], "count/sum differed for {c:?}");
    });
}

/// Native target output matches the scalar evaluator for the `RandomAccess`
/// specialization suite.
fn std_iter_random_access_native_matches_evaluator() {
    let expected = eval_stdout(RANDOM_ACCESS_SUITE_PROGRAM);
    assert_eq!(
        expected,
        b"4 39999978 79999956\n1000000000 142857129 9\n0 0 0 0 1 97 3\n"
    );

    let Some(host) = Target::host().filter(|h| runnable().contains(h)) else {
        return;
    };
    let bytes = compile(RANDOM_ACCESS_SUITE_PROGRAM.as_bytes(), host)
        .unwrap_or_else(|e| panic!("{e:?}\n{RANDOM_ACCESS_SUITE_PROGRAM}"));
    record(host, &[&bytes]);
    if fingerprinting() {
        return;
    }
    let ran = run(&bytes);
    assert_eq!(ran.status, 0);
    assert_eq!(ran.stdout, expected);
}

/// `iter.range_step` handles basic progressions, empty ranges, oversized steps,
/// boundaries near `u64.max`, early `break`, `|>` pipelines, and O(1)
/// `RandomAccess` composition.
fn std_iter_range_step_edges_break_and_pipeline() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.iter

fn fmt_list(xs: List[Nat]) -> str <Alloc> {
  if xs.size == 0 { return "[]" }
  mut buf = ""
  loop i in 0..xs.size {
    if i > 0 { buf = "{buf}," }
    buf = "{buf}{xs[i]}"
  }
  "[{buf}]"
}

fn main() <Console, Alloc> {
  a = iter.range_step(0, 10, 3) |> iter.collect()
  b = iter.range_step(2, 11, 3) |> iter.collect()
  c = iter.range_step(2, 12, 3) |> iter.collect()
  e1 = iter.range_step(5, 5, 3) |> iter.collect()
  e2 = iter.range_step(10, 3, 2) |> iter.collect()
  big_step = iter.range_step(4, 7, 10) |> iter.collect()

  max_a = iter.range_step(18446744073709551610, 18446744073709551615, 2) |> iter.collect()
  max_b = iter.range_step(18446744073709551610, 18446744073709551615, 10) |> iter.collect()
  max_c = iter.range_step(0, 18446744073709551615, 18446744073709551615) |> iter.collect()
  max_cnt = iter.range_step(0, 18446744073709551615, 1) |> iter.count()
  max_tail = iter.range_step(0, 18446744073709551615, 1) |> iter.skip(18446744073709551613) |> iter.collect()

  // Early break inside `loop i in iter.range_step(...)`
  mut brk_sum: Nat = 0
  mut brk_last: Nat = 0
  loop i in iter.range_step(1, 100, 4) {
    brk_last = i
    if i > 10 { break }
    brk_sum = wrapping_add(brk_sum, i)
  }

  // Pipeline composition + O(1) RandomAccess skip/limit over 1B range
  pipe_sum = iter.range_step(0, 20, 3) |> iter.filter { x -> x % 2 == 0 } |> iter.sum()
  ra_tail = iter.range_step(0, 1000000000, 3) |> iter.skip(333333332) |> iter.limit(2) |> iter.collect()

  print("{fmt_list(a)} {fmt_list(b)} {fmt_list(c)} {fmt_list(e1)} {fmt_list(e2)} {fmt_list(big_step)}")
  print("{fmt_list(max_a)} {fmt_list(max_b)} {fmt_list(max_c)} {max_cnt} {fmt_list(max_tail)}")
  print("{brk_sum} {brk_last} {pipe_sum} {fmt_list(ra_tail)}")
}
"#;
    assert_eq!(
        eval_stdout(source),
        concat!(
            "[0,3,6,9] [2,5,8] [2,5,8,11] [] [] [4]\n",
            "[18446744073709551610,18446744073709551612,18446744073709551614] [18446744073709551610] [0] 18446744073709551615 [18446744073709551613,18446744073709551614]\n",
            "15 13 36 [999999996,999999999]\n",
        )
        .as_bytes()
    );
}

/// `iter.range_step` requires neither `<Alloc>` nor `<Diverge>`, and its
/// single-site `Iterate` implementation inlines with zero heap allocations and
/// zero closure/wrapper calls on the hot path.
fn std_iter_range_step_zero_alloc_inlined() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.iter

fn strided_loop_sum(start: Nat, end: Nat, step: Pos) -> Nat {
  mut total: Nat = 0
  loop i in iter.range_step(start, end, step) {
    total = wrapping_add(total, i)
  }
  total
}

fn strided_pipe_sum(start: Nat, end: Nat, step: Pos) -> Nat {
  iter.range_step(start, end, step)
    |> iter.filter { x -> x % 2 == 0 }
    |> iter.sum()
}

fn main() <Console, Alloc> {
  a = strided_loop_sum(2, 12, 3)
  b = strided_pipe_sum(0, 20, 3)
  print("{a} {b}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    for fn_name in ["strided_loop_sum", "strided_pipe_sum"] {
        let f = program
            .functions
            .iter()
            .find(|f| f.name.contains(fn_name))
            .unwrap_or_else(|| panic!("{fn_name} lowered"));
        for block in &f.blocks {
            for inst in &block.instructions {
                assert!(
                    !matches!(inst.op, Op::System { .. }),
                    "expected zero heap allocations in {fn_name}, found {:?} in {}",
                    inst.op,
                    f.name
                );
                if let Op::Call { function, .. } = &inst.op {
                    let callee = &program.functions[*function].name;
                    assert!(
                        !callee.contains("each")
                            && !callee.contains("pred")
                            && !callee.contains("env"),
                        "expected `range_step` loop and lambdas to inline in {fn_name}, found call to `{callee}`"
                    );
                }
            }
        }
    }
    let ran = scalar::run(&program);
    assert_eq!(ran.status, 0);
    assert_eq!(ran.stdout, b"26 36\n");
}

#[derive(Debug)]
struct RangeStepCase {
    start: u64,
    end: u64,
    step: u64,
}

fn range_step_case(g: &mut generate::Gen) -> RangeStepCase {
    let mode = g.below(4);
    let (start, end, step) = match mode {
        // Near u64::MAX boundary
        0 => {
            let back_start = g.below(30) as u64;
            let back_end = g.below(30) as u64;
            let start = u64::MAX - back_start;
            let end = u64::MAX - back_end;
            let step = if g.one_in(3) {
                u64::MAX - g.below(5) as u64
            } else {
                1 + g.below(12) as u64
            };
            (start, end, step)
        }
        // Empty or single-element ranges
        1 => {
            let start = g.below(50) as u64;
            let end = g.below(start as usize + 2) as u64;
            let step = 1 + g.below(20) as u64;
            (start, end, step)
        }
        // Step larger than span
        2 => {
            let start = g.below(40) as u64;
            let span = g.below(15) as u64;
            let step = span + 1 + g.below(20) as u64;
            (start, start + span, step)
        }
        // General small/medium progression
        _ => {
            let start = g.below(40) as u64;
            let span = g.below(60) as u64;
            let step = 1 + g.below(15) as u64;
            (start, start + span, step)
        }
    };
    RangeStepCase { start, end, step }
}

/// For every generated `(start, end, step >= 1)`, `iter.range_step` yields the
/// exact mathematical progression `start + m * step < end` with no overflow or
/// missed final element.
fn std_iter_range_step_property_matches_exact_progression() {
    generate::check(3, 12, range_step_case, |c| {
        let mut expected = Vec::new();
        let mut m: u128 = 0;
        loop {
            let v = c.start as u128 + m * c.step as u128;
            if v >= c.end as u128 {
                break;
            }
            expected.push(v as u64);
            m += 1;
        }
        let expected_line = expected
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(",");

        let source = format!(
            r#"use std.console (Console, print)
use std.iter

fn main() <Console, Alloc> {{
  r = iter.range_step({start}, {end}, {step})
  cnt = r |> iter.count()
  xs = r |> iter.collect()
  mut buf = ""
  loop i in 0..xs.size {{
    if i > 0 {{ buf = "{{buf}}," }}
    buf = "{{buf}}{{xs[i]}}"
  }}
  mut loop_buf = ""
  mut first = true
  loop v in r {{
    if not first {{ loop_buf = "{{loop_buf}}," }}
    loop_buf = "{{loop_buf}}{{v}}"
    first = false
  }}
  print("{{cnt}}")
  print("{{buf}}")
  print("{{loop_buf}}")
}}
"#,
            start = c.start,
            end = c.end,
            step = c.step,
        );
        let out = String::from_utf8(eval_stdout(&source)).unwrap();
        let lines: Vec<&str> = out.split('\n').collect();
        assert_eq!(lines.len(), 4, "unexpected output:\n{out}\nfor {c:?}");
        assert_eq!(
            lines[0],
            expected.len().to_string(),
            "count mismatch for {c:?}"
        );
        assert_eq!(lines[1], expected_line, "collect mismatch for {c:?}");
        assert_eq!(lines[2], expected_line, "loop mismatch for {c:?}");
    });
}

