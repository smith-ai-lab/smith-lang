//! `with device(gpu)` and the `Gpu` effect: enforces GPU-eligibility rules at
//! compile time (no effects, no dynamic data such as `List`, no non-tail
//! recursion — directly or transitively) and runs the scope on CPU until the
//! SPIR-V and Metal emitters land.

use smith::{check, emit_gpu_kernels, emit_gpu_msl_kernels, lower, scalar};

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
    (
        "device_parameter_and_local_and_trait_shadowing_are_not_hijacked",
        device_parameter_and_local_and_trait_shadowing_are_not_hijacked,
    ),
    (
        "trait_methods_and_call_trait_impls_inside_device_gpu_are_checked",
        trait_methods_and_call_trait_impls_inside_device_gpu_are_checked,
    ),
    (
        "runtime_function_values_inside_device_gpu_are_refused",
        runtime_function_values_inside_device_gpu_are_refused,
    ),
    (
        "generic_device_gpu_functions_instantiated_with_dynamic_types_are_refused",
        generic_device_gpu_functions_instantiated_with_dynamic_types_are_refused,
    ),
    (
        "mixed_tail_and_non_tail_mutual_recursion_inside_device_gpu_is_refused",
        mixed_tail_and_non_tail_mutual_recursion_inside_device_gpu_is_refused,
    ),
    (
        "assign_lhs_index_expression_inside_device_gpu_is_checked",
        assign_lhs_index_expression_inside_device_gpu_is_checked,
    ),
    (
        "ill_typed_bound_trait_call_in_device_gpu_gives_error_without_panic",
        ill_typed_bound_trait_call_in_device_gpu_gives_error_without_panic,
    ),
    (
        "bound_trait_impl_resolved_at_instantiation_is_checked_in_device_gpu",
        bound_trait_impl_resolved_at_instantiation_is_checked_in_device_gpu,
    ),
    (
        "inline_device_gpu_matches_wrapper_and_emits_spirv_and_msl",
        inline_device_gpu_matches_wrapper_and_emits_spirv_and_msl,
    ),
    (
        "inline_device_gpu_in_branches_loops_nested_and_mixed_functions",
        inline_device_gpu_in_branches_loops_nested_and_mixed_functions,
    ),
    (
        "inline_device_gpu_rejects_illegal_ops_and_missing_gpu_effect",
        inline_device_gpu_rejects_illegal_ops_and_missing_gpu_effect,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "device_gpu_executables_match_evaluator",
        device_gpu_executables_match_evaluator,
    ),
    (
        "inline_device_gpu_executables_match_evaluator",
        inline_device_gpu_executables_match_evaluator,
    ),
];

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
use std.gpu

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

fn main() <Console, Alloc> {
  with gpu.cpu()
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
use std.gpu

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

fn main() <Console, Alloc> {
  with gpu.cpu()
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

fn device_parameter_and_local_and_trait_shadowing_are_not_hijacked() {
    // (a) Parameter named `device` taking a non-Copy value must still enforce move checking.
    let use_after_move = r#"struct Boxed {
  v: i32
}

without Copy for Boxed

fn consume(b: take Boxed) -> i32 {
  b.v
}

fn bad(device: fn(take Boxed) -> i32, b: take Boxed) -> i32 {
  _ = device(take b)
  consume(take b)
}

fn main() {
  _ = bad(consume, Boxed(v: 1))
}
"#;
    refused_with(use_after_move, &["given away"]);

    // (b) Local `Ty::Named` binding named `device` works normally.
    let local_named = r#"use std.console (Console, print)

fn helper(x: 0..100) -> 0..101 {
  x + 1
}

fn main() <Console, Alloc> {
  device = helper
  print("{device(41)}")
}
"#;
    assert_eq!(eval_stdout(local_named), "42\n");

    // (c) Trait method named `device` works normally.
    let trait_method = r#"use std.console (Console, print)

trait HasDevice[T] {
  fn device(x: T) -> i32
}

struct Sensor {
  id: i32
}

impl HasDevice[Sensor] {
  fn device(x: Sensor) -> i32 {
    x.id
  }
}

fn main() <Console, Alloc> {
  print("{device(Sensor(id: 7))}")
}
"#;
    assert_eq!(eval_stdout(trait_method), "7\n");
}

fn trait_methods_and_call_trait_impls_inside_device_gpu_are_checked() {
    // Trait method using `with arena()` + `List` inside `with device(gpu)`.
    let trait_method_arena = r#"use std.alloc (arena)
use std.list (push)

trait Compute[T] {
  fn work(x: T) -> f32
}

struct Tag {}

impl Compute[Tag] {
  fn work(x: Tag) -> f32 {
    with arena()
    mut xs: List[f32] = []
    push(mut xs, 1.0)
    xs[0]
  }
}

fn bad() -> f32 <Gpu> {
  with device(gpu)
  work(Tag())
}

fn main() <Gpu> {
  _ = bad()
}
"#;
    refused_with(trait_method_arena, &["List", "arena"]);

    // `impl Call` using `with arena()` + `List` inside `with device(gpu)`.
    let call_trait_arena = r#"use std.alloc (arena)
use std.list (push)

struct Runner {}

impl Call[Runner, f32, f32] {
  fn call(r: Runner, x: f32) -> f32 {
    with arena()
    mut xs: List[f32] = []
    push(mut xs, x)
    xs[0]
  }
}

fn bad(x: f32) -> f32 <Gpu> {
  with device(gpu)
  r = Runner()
  r(x)
}

fn main() <Gpu> {
  _ = bad(1.0)
}
"#;
    refused_with(call_trait_arena, &["List", "arena"]);

    // Trait method with non-tail recursion inside `with device(gpu)`.
    let trait_non_tail = r#"use std.alloc (arena)

fn power_slow(x: f32, n: Nat) -> f32 <Alloc>
  decreases n
{
  if n == 0 { 1.0 } else { x * power_slow(x, n - 1) }
}

trait Eval[T] {
  fn eval(t: T, x: f32) -> f32
}

struct Slow {}

impl Eval[Slow] {
  fn eval(t: Slow, x: f32) -> f32 {
    with arena()
    power_slow(x, 3)
  }
}

fn bad(x: f32) -> f32 <Gpu> {
  with device(gpu)
  eval(Slow(), x)
}

fn main() <Gpu> {
  _ = bad(2.0)
}
"#;
    refused_with(trait_non_tail, &["tail recursion"]);
}

fn runtime_function_values_inside_device_gpu_are_refused() {
    let direct_value_call = r#"fn run_it(f: fn(i32) -> i32) -> i32 <Gpu> {
  with device(gpu)
  f(1)
}

fn inc(x: i32) -> i32 {
  x + 1
}

fn main() <Gpu> {
  _ = run_it(inc)
}
"#;
    refused_with(direct_value_call, &["runtime function value"]);

    let transitive_value_call = r#"fn apply(f: fn(i32) -> i32, x: i32) -> i32 {
  f(x)
}

fn run_it(f: fn(i32) -> i32) -> i32 <Gpu> {
  with device(gpu)
  apply(f, 1)
}

fn inc(x: i32) -> i32 {
  x + 1
}

fn main() <Gpu> {
  _ = run_it(inc)
}
"#;
    refused_with(transitive_value_call, &["runtime function value"]);
}

fn generic_device_gpu_functions_instantiated_with_dynamic_types_are_refused() {
    let with_list = r#"fn gpu_id[T](x: take T) -> T <Gpu> {
  with device(gpu)
  x
}

fn main() <Gpu> {
  xs: List[f32] = []
  _ = gpu_id(take xs)
}
"#;
    refused_with(with_list, &["List"]);

    let with_str = r#"fn gpu_id[T](x: take T) -> T <Gpu> {
  with device(gpu)
  x
}

fn main() <Gpu> {
  _ = gpu_id("hello")
}
"#;
    refused_with(with_str, &["str"]);

    // Fixed-size instantiations still compile and run cleanly.
    let fixed_size_ok = r#"use std.console (Console, print)

fn gpu_id[T](x: take T) -> T <Gpu> {
  with device(gpu)
  x
}

fn main() <Gpu, Console, Alloc> {
  a: i32 = gpu_id(42)
  b: [2]f64 = gpu_id([1.0, 2.0])
  print("{a} {b[0]} {b[1]}")
}
"#;
    assert_eq!(eval_stdout(fixed_size_ok), "42 1.0 2.0\n");
}

fn mixed_tail_and_non_tail_mutual_recursion_inside_device_gpu_is_refused() {
    // `a` tail-calls `b` in one branch and non-tail-calls `b` in another,
    // wrapped in `with arena()` so `wrap` carries no `<Alloc>`.
    let mixed_mutual = r#"use std.alloc (arena)

fn a(n: Nat, flag: bool) -> f64 <Alloc>
  decreases n
{
  if n == 0 {
    0.0
  } else if flag {
    b(n - 1, false)
  } else {
    1.0 + b(n - 1, true)
  }
}

fn b(n: Nat, flag: bool) -> f64 <Alloc>
  decreases n
{
  if n == 0 { 0.0 } else { a(n - 1, flag) }
}

fn wrap(n: Nat) -> f64 {
  with arena()
  a(n, true)
}

fn bad(n: Nat) -> f64 <Gpu> {
  with device(gpu)
  wrap(n)
}

fn main() <Gpu> {
  _ = bad(4)
}
"#;
    refused_with(mixed_mutual, &["tail recursion"]);
}

fn assign_lhs_index_expression_inside_device_gpu_is_checked() {
    let lhs_index_non_tail = r#"use std.alloc (arena)

fn slow(n: Nat) -> f64 <Alloc>
  decreases n
{
  if n == 0 { 0.0 } else { 1.0 + slow(n - 1) }
}

fn bad_index() -> 0..1 {
  with arena()
  _ = slow(2)
  0
}

fn bad(xs: take List[f32]) -> List[f32] <Gpu>
  requires xs.size == 1
{
  mut ys = xs
  with device(gpu)
  ys[bad_index()] = 9.0
  ys
}

fn main() <Gpu, Alloc> {
  _ = bad([1.0])
}
"#;
    refused_with(lhs_index_non_tail, &["List", "tail recursion", "bad_index"]);
}

fn ill_typed_bound_trait_call_in_device_gpu_gives_error_without_panic() {
    let missing_impl = r#"trait Compute[T] {
  fn compute(x: T) -> f32
}

fn gpu_generic[T](x: T) -> f32 <Gpu>
  requires Compute[T]
{
  with device(gpu)
  compute(x)
}

fn main() <Gpu> {
  _ = gpu_generic(1.0)
}
"#;
    refused_with(missing_impl, &["Compute"]);
}

fn bound_trait_impl_resolved_at_instantiation_is_checked_in_device_gpu() {
    // Bound-trait impl using `with arena()` + `List` resolved during generic instantiation.
    let bound_arena = r#"use std.alloc (arena)
use std.list (push)

trait Compute[T] {
  fn compute(x: T) -> f32
}

impl Compute[f32] {
  fn compute(x: f32) -> f32 {
    with arena()
    mut xs: List[f32] = []
    push(mut xs, x)
    xs[0]
  }
}

fn gpu_generic[T](x: T) -> f32 <Gpu>
  requires Compute[T]
{
  with device(gpu)
  compute(x)
}

fn main() <Gpu> {
  x: f32 = 1.0
  _ = gpu_generic(x)
}
"#;
    refused_with(bound_arena, &["arena", "List"]);

    // Bound-trait impl with non-tail recursion (wrapped in `with arena()`)
    // resolved during generic instantiation.
    let bound_non_tail = r#"use std.alloc (arena)

fn power_slow(x: f32, n: Nat) -> f32 <Alloc>
  decreases n
{
  if n == 0 { 1.0 } else { x * power_slow(x, n - 1) }
}

trait Compute[T] {
  fn compute(x: T) -> f32
}

impl Compute[f32] {
  fn compute(x: f32) -> f32 {
    with arena()
    power_slow(x, 3)
  }
}

fn gpu_generic[T](x: T) -> f32 <Gpu>
  requires Compute[T]
{
  with device(gpu)
  compute(x)
}

fn main() <Gpu> {
  x: f32 = 2.0
  _ = gpu_generic(x)
}
"#;
    refused_with(bound_non_tail, &["tail recursion", "arena"]);
}

fn inline_device_gpu_matches_wrapper_and_emits_spirv_and_msl() {
    let shared = r#"use std.console (Console, print)
use std.gpu

struct Stats {
  total: f32
  avg: f32
}

fn linear_step(w: [2, 3]f32, x: [3]f32, b: [2]f32) -> [2]f32 {
  for o { sum(for k { w[o, k] * x[k] }) + b[o] }
}
"#;

    let wrapper_source = format!(
        r#"{shared}
fn scale_gpu(xs: [4]f32, factor: f32) -> [4]f32 <Gpu> {{
  with device(gpu)
  for i {{ xs[i] * factor + 1.0 }}
}}

fn stats_gpu(xs: [4]f32) -> Stats <Gpu> {{
  with device(gpu)
  sq = for i {{ xs[i] * xs[i] }}
  Stats(total: sum(sq), avg: mean(sq))
}}

fn linear_gpu(w: [2, 3]f32, x: [3]f32, b: [2]f32) -> [2]f32 <Gpu> {{
  with device(gpu)
  linear_step(w, x, b)
}}

fn main() <Console, Alloc> {{
  with gpu.cpu()
  xs: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  ys = scale_gpu(xs, 3.0)
  st = stats_gpu(ys)
  w: [2, 3]f32 = [[1.0, 2.0, 3.0], [-1.0, 0.5, 2.0]]
  x3: [3]f32 = [2.0, 4.0, 6.0]
  b: [2]f32 = [0.5, -1.0]
  mv = linear_gpu(w, x3, b)
  print("{{ys[0]}} {{ys[3]}} {{st.total}} {{st.avg}} {{mv[0]}} {{mv[1]}}")
}}
"#
    );

    let inline_source = format!(
        r#"{shared}
fn main() <Console, Alloc> {{
  with gpu.cpu()
  xs: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  factor: f32 = 3.0
  ys = device(gpu) {{ for i {{ xs[i] * factor + 1.0 }} }}
  st = device(gpu) {{
    sq = for i {{ ys[i] * ys[i] }}
    Stats(total: sum(sq), avg: mean(sq))
  }}
  w: [2, 3]f32 = [[1.0, 2.0, 3.0], [-1.0, 0.5, 2.0]]
  x3: [3]f32 = [2.0, 4.0, 6.0]
  b: [2]f32 = [0.5, -1.0]
  mv = device(gpu) {{ linear_step(w, x3, b) }}
  print("{{ys[0]}} {{ys[3]}} {{st.total}} {{st.avg}} {{mv[0]}} {{mv[1]}}")
}}
"#
    );

    let wrapper_out = eval_stdout(&wrapper_source);
    let inline_out = eval_stdout(&inline_source);
    assert_eq!(inline_out, wrapper_out);

    let wrapper_spirv = emit_gpu_kernels(wrapper_source.as_bytes())
        .unwrap_or_else(|e| panic!("wrapper SPIR-V failed: {e:?}"));
    let inline_spirv = emit_gpu_kernels(inline_source.as_bytes())
        .unwrap_or_else(|e| panic!("inline SPIR-V failed: {e:?}"));
    assert!(
        !inline_spirv.is_empty(),
        "expected inline device(gpu) to emit SPIR-V kernels"
    );
    assert_eq!(inline_spirv.len(), wrapper_spirv.len());

    let wrapper_msl = emit_gpu_msl_kernels(wrapper_source.as_bytes())
        .unwrap_or_else(|e| panic!("wrapper MSL failed: {e:?}"));
    let inline_msl = emit_gpu_msl_kernels(inline_source.as_bytes())
        .unwrap_or_else(|e| panic!("inline MSL failed: {e:?}"));
    assert!(
        !inline_msl.is_empty(),
        "expected inline device(gpu) to emit MSL kernels"
    );
    assert_eq!(inline_msl.len(), wrapper_msl.len());
}

fn inline_device_gpu_in_branches_loops_nested_and_mixed_functions() {
    let source = r#"use std.console (Console, print)
use std.gpu
use std.list (push)

enum Mode {
  double
  shift
}

fn cpu_only_handled(xs: [3]f32) -> [3]f32 {
  with gpu.cpu()
  device(gpu) { for i { xs[i] + 10.0 } }
}

fn run_mixed(mode: Mode, flag: bool) -> f32 <Gpu, Console, Alloc> {
  // Host-only dynamic data and I/O in the same function outside device(gpu).
  mut labels: List[str] = ["start"]
  mut acc: [3]f32 = [1.0, 2.0, 3.0]

  // Multiple inline device(gpu) blocks inside a loop.
  loop step in 0..3 {
    acc = device(gpu) { for i { acc[i] + 1.0 } }
    if step == 1 {
      push(mut labels, "mid")
    }
  }

  // Inline device(gpu) inside match and if/else branches, plus `with device(gpu)` in a branch.
  branched = match mode {
    .double {
      if flag {
        device(gpu) { for i { acc[i] * 2.0 } }
      } else {
        with device(gpu)
        for i { acc[i] * 3.0 }
      }
    }
    .shift {
      device(gpu) { for i { acc[i] + 5.0 } }
    }
  }

  // Nested device(gpu) inside device(gpu), and two inline blocks in one expression.
  nested = device(gpu) {
    inner = device(gpu) { for i { branched[i] + 1.0 } }
    sum(inner)
  }
  combined = device(gpu) { sum(acc) } + device(gpu) { sum(branched) }
  if labels.size >= 2 {
    print("{labels[0]} {labels[1]}")
  }
  nested + combined
}

fn main() <Console, Alloc> {
  handled = cpu_only_handled([1.0, 2.0, 3.0])
  with gpu.cpu()
  a = run_mixed(.double, true)
  b = run_mixed(.double, false)
  c = run_mixed(.shift, true)
  print("{handled[0]} {handled[2]} {a} {b} {c}")
}
"#;
    let out = eval_stdout(source);
    assert_eq!(
        out,
        "start mid\nstart mid\nstart mid\n11.0 13.0 78.0 108.0 78.0\n"
    );

    let spirv = emit_gpu_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V failed for mixed/nested inline device(gpu): {e:?}"));
    let msl = emit_gpu_msl_kernels(source.as_bytes())
        .unwrap_or_else(|e| panic!("MSL failed for mixed/nested inline device(gpu): {e:?}"));
    assert!(!spirv.is_empty());
    assert!(!msl.is_empty());
}

fn inline_device_gpu_rejects_illegal_ops_and_missing_gpu_effect() {
    // 1. Missing `<Gpu>` effect on enclosing function without `with gpu.cpu()`.
    let missing_gpu = r#"fn bad(xs: [3]f32) -> [3]f32 {
  device(gpu) { for i { xs[i] * 2.0 } }
}

fn main() {
  _ = bad([1.0, 2.0, 3.0])
}
"#;
    refused_with(missing_gpu, &["Gpu"]);

    // 2. Effect (`Console`) inside inline `device(gpu) { ... }`.
    let console_in_block = r#"use std.console (Console, print)

fn bad(xs: [3]f32) -> [3]f32 <Gpu, Console> {
  res = device(gpu) {
    print("nope")
    for i { xs[i] * 2.0 }
  }
  res
}

fn main() <Gpu, Console> {
  _ = bad([1.0, 2.0, 3.0])
}
"#;
    refused_with(console_in_block, &["Console"]);

    // 3. Capturing a dynamic-size outer local (`List[f32]`) inside inline `device(gpu) { ... }`.
    let captures_list = r#"fn bad() -> f32 <Gpu, Alloc> {
  xs: List[f32] = [1.0, 2.0]
  device(gpu) { xs[0] }
}

fn main() <Gpu, Alloc> {
  _ = bad()
}
"#;
    refused_with(captures_list, &["fixed-size", "List"]);

    // 4. Non-tail recursion inside inline `device(gpu) { ... }`.
    let non_tail = r#"fn fact(n: Nat) -> Nat <Alloc>
  decreases n
{
  if n == 0 { 1 } else { n * fact(n - 1) }
}

fn bad() -> Nat <Gpu, Alloc> {
  device(gpu) { fact(4) }
}

fn main() <Gpu, Alloc> {
  _ = bad()
}
"#;
    refused_with(non_tail, &["tail recursion", "fact"]);

    // 5. `device(gpu)` inside a `for` comprehension is refused.
    let inside_for = r#"fn bad(xs: [3]f32) -> [3]f32 <Gpu> {
  for i { device(gpu) { xs[i] * 2.0 } }
}

fn main() <Gpu> {
  _ = bad([1.0, 2.0, 3.0])
}
"#;
    refused_with(inside_for, &["Gpu"]);
}

fn inline_device_gpu_executables_match_evaluator() {
    let source = r#"use std.console (Console, print)
use std.gpu

fn main() <Console, Alloc> {
  with gpu.cpu()
  mut xs: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  loop _i in 0..2 {
    xs = device(gpu) { for j { xs[j] * 2.0 } }
  }
  total = device(gpu) { sum(for j { xs[j] + 1.0 }) }
  print("{xs[0]} {xs[3]} {total}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let expected = scalar::run(&program);
    assert_eq!(expected.status, 0);
    assert_eq!(expected.stdout, b"4.0 16.0 44.0\n");
    for target in runnable() {
        runs_as(source.as_bytes(), target, &expected);
    }
}



