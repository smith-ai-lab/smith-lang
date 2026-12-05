//! `with device(gpu)` and the `Gpu` effect: enforces GPU-eligibility rules at
//! compile time (no effects, no dynamic data such as `List`, no non-tail
//! recursion — directly or transitively) and runs the scope on CPU until the
//! SPIR-V and Metal emitters land.

use smith::{check, lower, scalar};

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "doubled_and_pure_helpers_run_inside_device_gpu",
        doubled_and_pure_helpers_run_inside_device_gpu,
    ),
    (
        "tail_recursive_helpers_run_inside_device_gpu",
        tail_recursive_helpers_run_inside_device_gpu,
    ),
    (
        "omitting_gpu_effect_for_device_gpu_is_refused",
        omitting_gpu_effect_for_device_gpu_is_refused,
    ),
    (
        "effects_and_handlers_inside_device_gpu_are_refused",
        effects_and_handlers_inside_device_gpu_are_refused,
    ),
    (
        "dynamic_data_inside_device_gpu_is_refused_directly_and_transitively",
        dynamic_data_inside_device_gpu_is_refused_directly_and_transitively,
    ),
    (
        "non_tail_recursion_inside_device_gpu_is_refused_directly_and_transitively",
        non_tail_recursion_inside_device_gpu_is_refused_directly_and_transitively,
    ),
    (
        "invalid_device_calls_are_refused",
        invalid_device_calls_are_refused,
    ),
];

pub const MACHINE: &[Test] = &[(
    "device_gpu_executables_match_evaluator",
    device_gpu_executables_match_evaluator,
)];

fn eval_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for:\n{source}"));
    let outcome = scalar::run(&program);
    assert_eq!(outcome.status, 0, "non-zero exit for:\n{source}");
    String::from_utf8(outcome.stdout).expect("utf8 stdout")
}

fn refused_with(source: &str, expected: &[&str]) {
    let Err(errors) = check(source.as_bytes()) else {
        panic!("expected compile error for:\n{source}");
    };
    let joined: String = errors
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for needle in expected {
        assert!(
            joined.contains(needle),
            "expected error mentioning `{needle}`, got:\n{joined}\nfor:\n{source}"
        );
    }
}

fn doubled_and_pure_helpers_run_inside_device_gpu() {
    let source = r#"use std.console (Console, print)

struct Pair {
  a: f32
  b: f32
}

fn scale(x: f32, factor: f32) -> f32 {
  x * factor
}

fn doubled[n: Nat](xs: [n]f32) -> [n]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.0 }
}

fn ramp() -> [4]f32 <Gpu> {
  with device(gpu)
  base: [4]f32 = for i { scale(float(i), 2.0) }
  p = Pair(a: base[1], b: base[2])
  for i { base[i] + p.a - p.a }
}

fn main() <Gpu, Console, Alloc> {
  ys = doubled([1.0, 2.0, 3.0])
  rs = ramp()
  print("{ys[0]} {ys[1]} {ys[2]} | {rs[0]} {rs[1]} {rs[2]} {rs[3]}")
}
"#;
    assert_eq!(eval_stdout(source), "2.0 4.0 6.0 | 0.0 2.0 4.0 6.0\n");
}

fn tail_recursive_helpers_run_inside_device_gpu() {
    let source = r#"use std.console (Console, print)

fn power(x: f64, n: Nat, acc: f64) -> f64
  decreases n
{
  if n == 0 { acc } else { power(x, n - 1, acc * x) }
}

fn even_step(n: Nat, acc: f64) -> f64
  decreases n
{
  if n == 0 { acc } else { odd_step(n - 1, acc + 1.0) }
}

fn odd_step(n: Nat, acc: f64) -> f64
  decreases n
{
  if n == 0 { acc } else { even_step(n - 1, acc + 2.0) }
}

fn compute(x: f64, n: Nat) -> (f64, f64) <Gpu> {
  with device(gpu)
  (power(x, n, 1.0), even_step(4, 0.0))
}

fn main() <Gpu, Console, Alloc> {
  (p, s) = compute(2.0, 5)
  print("{p} {s}")
}
"#;
    assert_eq!(eval_stdout(source), "32.0 6.0\n");
}

fn omitting_gpu_effect_for_device_gpu_is_refused() {
    // Missing <Gpu> on the function that opens `with device(gpu)`.
    let missing_on_fn = r#"fn doubled[n: Nat](xs: [n]f32) -> [n]f32 {
  with device(gpu)
  for i { xs[i] * 2.0 }
}

fn main() {
  _ = doubled([1.0, 2.0, 3.0])
}
"#;
    refused_with(missing_on_fn, &["Gpu"]);

    // Missing <Gpu> on a caller of a <Gpu> function.
    let missing_on_caller = r#"fn doubled[n: Nat](xs: [n]f32) -> [n]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.0 }
}

fn main() {
  _ = doubled([1.0, 2.0, 3.0])
}
"#;
    refused_with(missing_on_caller, &["Gpu", "doubled"]);
}

fn effects_and_handlers_inside_device_gpu_are_refused() {
    // <Console> inside with device(gpu)
    let console = r#"use std.console (Console, print)

fn noisy(xs: [3]f32) -> [3]f32 <Gpu, Console> {
  with device(gpu)
  print("running")
  for i { xs[i] * 2.0 }
}

fn main() <Gpu, Console> {
  _ = noisy([1.0, 2.0, 3.0])
}
"#;
    refused_with(console, &["Console"]);

    // <Fs> inside with device(gpu)
    let fs = r#"use std.fs (Fs, read_text)

fn reads_file(xs: [3]f32) -> [3]f32 <Gpu, Fs, Alloc> {
  with device(gpu)
  _ = read_text("a.txt")
  for i { xs[i] * 2.0 }
}

fn main() <Gpu, Fs, Alloc> {
  _ = reads_file([1.0, 2.0, 3.0])
}
"#;
    refused_with(fs, &["Fs"]);

    // <Alloc> function called inside with device(gpu) (even with constant args)
    let alloc = r#"fn make_str(x: i32) -> str <Alloc> {
  "val={x}"
}

fn allocates() -> i32 <Gpu, Alloc> {
  with device(gpu)
  _ = make_str(1)
  1
}

fn main() <Gpu, Alloc> {
  _ = allocates()
}
"#;
    refused_with(alloc, &["Alloc"]);

    // <Diverge> (open-ended loop) inside with device(gpu)
    let diverge = r#"fn spins() <Gpu, Diverge> {
  with device(gpu)
  loop { }
}

fn main() <Gpu, Diverge> {
  spins()
}
"#;
    refused_with(diverge, &["Diverge"]);

    // Transitive `with arena()` hidden inside a pure helper
    let transitive_arena = r#"use std.alloc (arena)

fn pure_alloc_helper(x: i32) -> i32 {
  with arena()
  s = "n={x}"
  if s == "n=1" { 1 } else { 2 }
}

fn calls_arena_helper(x: i32) -> i32 <Gpu> {
  with device(gpu)
  pure_alloc_helper(x)
}

fn main() <Gpu> {
  _ = calls_arena_helper(1)
}
"#;
    refused_with(transitive_arena, &["arena", "pure_alloc_helper"]);

    // Effect handler directly inside with device(gpu)
    let direct_handler = r#"effect Ping {
  fn ping() -> i32
}

fn handled() -> i32 <Gpu> {
  with device(gpu)
  Ping(ping: { 1 }) { ping() }
}

fn main() <Gpu> {
  _ = handled()
}
"#;
    refused_with(direct_handler, &["Ping"]);
}

fn dynamic_data_inside_device_gpu_is_refused_directly_and_transitively() {
    // Direct List construction inside with device(gpu)
    let direct_list = r#"use std.list (push)

fn collected(xs: [3]f32) -> List[f32] <Gpu, Alloc> {
  with device(gpu)
  mut made: List[f32] = []
  push(mut made, xs[0])
  made
}

fn main() <Gpu, Alloc> {
  _ = collected([1.0, 2.0, 3.0])
}
"#;
    refused_with(direct_list, &["List", "Alloc"]);

    // Direct empty List construction (no <Alloc> needed!)
    let direct_empty_list = r#"fn empty() -> List[f32] <Gpu> {
  with device(gpu)
  made: List[f32] = []
  made
}

fn main() <Gpu> {
  _ = empty()
}
"#;
    refused_with(direct_empty_list, &["List"]);

    // Transitive pure helper constructing a List (2 hops)
    let transitive_list = r#"fn inner_list() -> u64 {
  xs: List[f32] = []
  xs.size
}

fn outer_helper() -> u64 {
  inner_list()
}

fn uses_helper() -> u64 <Gpu> {
  with device(gpu)
  outer_helper()
}

fn main() <Gpu> {
  _ = uses_helper()
}
"#;
    refused_with(transitive_list, &["List", "outer_helper", "inner_list"]);

    // Struct holding a dynamic List field
    let struct_with_list = r#"struct Bag {
  items: List[f32]
}

fn make_bag() -> Bag <Gpu> {
  with device(gpu)
  Bag(items: [])
}

fn main() <Gpu> {
  _ = make_bag()
}
"#;
    refused_with(struct_with_list, &["List"]);
}

fn non_tail_recursion_inside_device_gpu_is_refused_directly_and_transitively() {
    // Direct call to non-tail recursive function
    let direct_non_tail = r#"fn power_slow(x: f32, n: Nat) -> f32 <Alloc>
  decreases n
{
  if n == 0 { 1.0 } else { x * power_slow(x, n - 1) }
}

fn cubed(x: f32) -> f32 <Gpu, Alloc> {
  with device(gpu)
  power_slow(x, 3)
}

fn main() <Gpu, Alloc> {
  _ = cubed(2.0)
}
"#;
    refused_with(direct_non_tail, &["tail recursion", "power_slow"]);

    // Transitive pure wrapper around non-tail recursive function (via arena)
    let transitive_non_tail = r#"use std.alloc (arena)

fn power_slow(x: f32, n: Nat) -> f32 <Alloc>
  decreases n
{
  if n == 0 { 1.0 } else { x * power_slow(x, n - 1) }
}

fn pure_wrapper(x: f32) -> f32 {
  with arena()
  power_slow(x, 3)
}

fn cubed(x: f32) -> f32 <Gpu> {
  with device(gpu)
  pure_wrapper(x)
}

fn main() <Gpu> {
  _ = cubed(2.0)
}
"#;
    refused_with(
        transitive_non_tail,
        &["tail recursion", "pure_wrapper", "power_slow"],
    );

    // Non-tail mutual recursion
    let mutual_non_tail = r#"fn ping(n: Nat) -> i64 <Alloc>
  decreases n
{
  if n == 0 { 0 } else { 1 + pong(n - 1) }
}

fn pong(n: Nat) -> i64 <Alloc>
  decreases n
{
  if n == 0 { 0 } else { 2 + ping(n - 1) }
}

fn run_mutual() -> i64 <Gpu, Alloc> {
  with device(gpu)
  ping(4)
}

fn main() <Gpu, Alloc> {
  _ = run_mutual()
}
"#;
    refused_with(mutual_non_tail, &["tail recursion", "ping"]);
}

fn invalid_device_calls_are_refused() {
    let wrong_device = r#"fn bad() -> i32 <Gpu> {
  with device(cpu)
  1
}

fn main() <Gpu> {
  _ = bad()
}
"#;
    refused_with(wrong_device, &["gpu"]);

    let missing_block = r#"fn bad() <Gpu> {
  device(gpu)
}

fn main() <Gpu> {
  bad()
}
"#;
    refused_with(missing_block, &["device(gpu)"]);
}

fn device_gpu_executables_match_evaluator() {
    let source = r#"use std.console (Console, print)

fn power(x: f64, n: Nat, acc: f64) -> f64
  decreases n
{
  if n == 0 { acc } else { power(x, n - 1, acc * x) }
}

fn doubled[n: Nat](xs: [n]f32) -> [n]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.0 }
}

fn run_power(x: f64, n: Nat) -> f64 <Gpu> {
  with device(gpu)
  power(x, n, 1.0)
}

fn main() <Gpu, Console, Alloc> {
  ys = doubled([1.0, 2.0, 3.0])
  p = run_power(2.0, 6)
  print("{ys[0]} {ys[1]} {ys[2]} {p}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let expected = scalar::run(&program);
    assert_eq!(expected.status, 0);
    assert_eq!(expected.stdout, b"2.0 4.0 6.0 64.0\n");
    for target in runnable() {
        runs_as(source.as_bytes(), target, &expected);
    }
}
