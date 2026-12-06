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
];

pub const MACHINE: &[Test] = &[(
    "std_iter_native_matches_evaluator",
    std_iter_native_matches_evaluator,
)];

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
