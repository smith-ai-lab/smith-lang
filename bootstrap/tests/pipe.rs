//! Properties and cases for the pipe operator `|>`: left-associative
//! first-argument chaining at lowest binary precedence, multi-line chaining,
//! byte-for-byte identical compiled executables to nested calls, and refusal
//! of non-call right sides and `mut`/`take` first parameters.

use smith::scalar::{self, Outcome};
use smith::{check, compile, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::any;

pub const ONCE: &[Test] = &[
    (
        "every_pure_pipe_chain_compiles_to_the_same_bytes_as_nested_calls",
        every_pure_pipe_chain_compiles_to_the_same_bytes_as_nested_calls,
    ),
    (
        "pipe_chains_across_modules_traits_generics_function_values_named_args_and_try",
        pipe_chains_across_modules_traits_generics_function_values_named_args_and_try,
    ),
    (
        "pipe_has_lower_precedence_than_or_and_comparisons_and_arithmetic",
        pipe_has_lower_precedence_than_or_and_comparisons_and_arithmetic,
    ),
    (
        "pipe_into_a_non_call_is_refused",
        pipe_into_a_non_call_is_refused,
    ),
    (
        "pipe_into_a_mut_first_parameter_is_refused",
        pipe_into_a_mut_first_parameter_is_refused,
    ),
    (
        "pipe_into_a_take_first_parameter_is_refused",
        pipe_into_a_take_first_parameter_is_refused,
    ),
    (
        "unparenthesized_pipe_in_loop_headers",
        unparenthesized_pipe_in_loop_headers,
    ),
    (
        "pipe_try_chains_and_trailing_lambdas",
        pipe_try_chains_and_trailing_lambdas,
    ),
    (
        "try_wraps_whole_pipeline_while_preserving_operand_precedence",
        try_wraps_whole_pipeline_while_preserving_operand_precedence,
    ),
    (
        "match_and_if_headers_accept_piped_trailing_lambdas",
        match_and_if_headers_accept_piped_trailing_lambdas,
    ),
];

#[derive(Debug)]
struct Chain {
    piped: String,
    nested: String,
}

/// Builds a pure expression chain of 2..=4 steps using single-line and
/// multi-line `|>`, arithmetic on the left, zero-extra-arg calls, multi-arg
/// calls, and named arguments, alongside the exact nested-call equivalent.
fn chain(g: &mut Gen) -> Chain {
    let a = g.below(20) as i64;
    let b = g.below(20) as i64;
    let mut piped = format!("{a} + {b}");
    let mut nested = format!("{a} + {b}");

    let steps = 2 + g.below(3);
    for _ in 0..steps {
        let sep = match g.below(3) {
            0 => " |> ",
            1 => "\n    |> ",
            _ => " |>\n    ",
        };
        match g.below(4) {
            0 => {
                piped = format!("{piped}{sep}inc()");
                nested = format!("inc({nested})");
            }
            1 => {
                let k = g.below(15) as i64;
                piped = format!("{piped}{sep}add_k({k})");
                nested = format!("add_k({nested}, {k})");
            }
            2 => {
                let p = 1 + g.below(3) as i64;
                let q = g.below(10) as i64;
                piped = format!("{piped}{sep}mix({p}, {q})");
                nested = format!("mix({nested}, {p}, {q})");
            }
            _ => {
                let k = g.below(15) as i64;
                piped = format!("{piped}{sep}add_k(by: {k})");
                nested = format!("add_k({nested}, by: {k})");
            }
        }
    }

    let header = "\
use std.int (wrapping_add, wrapping_mul)

fn inc(x: i64) -> i64 {
  wrapping_add(x, 1)
}

fn add_k(x: i64, by: i64) -> i64 {
  wrapping_add(x, by)
}

fn mix(x: i64, scale: i64, offset: i64) -> i64 {
  wrapping_add(wrapping_mul(x, scale), offset)
}

fn compute() -> i64 {
  ";
    let footer = "\n}\n\nfn main() {\n  _ = compute()\n}\n";

    Chain {
        piped: format!("{header}{piped}{footer}"),
        nested: format!("{header}{nested}{footer}"),
    }
}

/// For every generated pure pipe chain, the compiled executable bytes are
/// identical to the nested-call form.
fn every_pure_pipe_chain_compiles_to_the_same_bytes_as_nested_calls() {
    let target = any();
    generate::check(10, 1400, chain, |c| {
        let piped_bytes = compile(c.piped.as_bytes(), target)
            .unwrap_or_else(|e| panic!("piped failed: {e:?}\n{}", c.piped));
        let nested_bytes = compile(c.nested.as_bytes(), target)
            .unwrap_or_else(|e| panic!("nested failed: {e:?}\n{}", c.nested));
        assert_eq!(
            piped_bytes, nested_bytes,
            "compiled bytes differed between piped and nested:\n--- piped ---\n{}\n--- nested ---\n{}",
            c.piped, c.nested
        );
    });
}

/// Piping works with module-qualified calls, trait calls, generic functions,
/// value-parameterized functions, function-typed parameters, local lambdas,
/// named arguments, multi-line chains with comments, and `try`.
fn pipe_chains_across_modules_traits_generics_function_values_named_args_and_try() {
    let source = "\
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.text

trait Scale[T] {
  fn scale(x: T, k: i32) -> T
}

impl Scale[i32] {
  fn scale(x: i32, k: i32) -> i32 {
    wrapping_mul(x, k)
  }
}

fn id[T: Copy](x: T) -> T {
  x
}

fn tag_n[n: Nat](x: i32) -> (i32, Nat) {
  (x, n)
}

fn unwrap_tag(p: (i32, Nat)) -> i32 {
  (x, _) = p
  x
}

fn apply_fn(f: fn(i32) -> i32, x: i32) -> i32 {
  x |> f()
}

fn check_pos(x: i32) -> Result[i32, str] {
  if x > 0 { .ok(x) } else { .err(\"non-positive\") }
}

fn run_try(x: i32) -> Result[i32, str] {
  v = try (x |> check_pos())
  .ok(v |> wrapping_add(1))
}

fn main() <Console, Alloc> {
  inc = fn(x: i32) -> i32 { wrapping_add(x, 1) }
  start: i32 = 2
  a = start
    // comment between piped steps
    |> wrapping_add(3)
    |> Scale.scale(4)
    |> id()
    |> tag_n[5]()
    |> unwrap_tag()
    |> inc()
  b = apply_fn(inc, 9)
  c = match run_try(a) {
    .ok(v) { v }
    .err(_) { 0 }
  }
  s = match \"pre:ok\" |> text.strip_prefix(\"pre:\") {
    .some(rest) { rest }
    .none { \"\" }
  }
  print(\"{a} {b} {c} {s}\")
}
";
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("failed: {e:?}"));
    // a = ((((2 + 3) * 4) |> id |> tag_n[5] |> unwrap_tag) + 1) = 21, b = 10, c = 22, s = "ok"
    assert_eq!(
        scalar::run(&program),
        Outcome {
            stdout: b"21 10 22 ok\n".to_vec(),
            status: 0,
        }
    );

    // Also check the example in knowledge/language/operators.md compiles and prints 14.
    let doc_example = "\
use std.console (Console, print)

fn bump(x: 0..100, by: 0..100) -> 0..200 {
  x + by
}

fn double(x: 0..200) -> 0..400 {
  x * 2
}

fn main() <Console, Alloc> {
  res = 1 + 2
    |> bump(4)
    |> double()
  print(\"{res}\")
}
";
    let doc_prog = lower(doc_example.as_bytes()).unwrap_or_else(|e| panic!("doc example failed: {e:?}"));
    assert_eq!(
        scalar::run(&doc_prog),
        Outcome {
            stdout: b"14\n".to_vec(),
            status: 0,
        }
    );
}

/// `|>` binds more loosely than `or`, `and`, `not`, comparisons, and arithmetic.
fn pipe_has_lower_precedence_than_or_and_comparisons_and_arithmetic() {
    let piped = "\
use std.console (Console, print)

fn flip(b: bool) -> bool {
  not b
}

fn show_bool(b: bool) -> str {
  if b { \"yes\" } else { \"no\" }
}

fn run(x: i32, y: i32) -> str
  requires x >= 0 and x <= 10 and y >= 0 and y <= 10
{
  false or x + 1 == y |> flip() |> show_bool()
}

fn run2(x: i32, y: i32) -> str
  requires x >= 0 and x <= 10 and y >= 0 and y <= 10
{
  true and x < y |> flip() |> show_bool()
}

fn main() <Console, Alloc> {
  a = run(2, 3)
  b = run2(2, 1)
  print(\"{a} {b}\")
}
";
    let nested = "\
use std.console (Console, print)

fn flip(b: bool) -> bool {
  not b
}

fn show_bool(b: bool) -> str {
  if b { \"yes\" } else { \"no\" }
}

fn run(x: i32, y: i32) -> str
  requires x >= 0 and x <= 10 and y >= 0 and y <= 10
{
  show_bool(flip(false or x + 1 == y))
}

fn run2(x: i32, y: i32) -> str
  requires x >= 0 and x <= 10 and y >= 0 and y <= 10
{
  show_bool(flip(true and x < y))
}

fn main() <Console, Alloc> {
  a = run(2, 3)
  b = run2(2, 1)
  print(\"{a} {b}\")
}
";
    let target = any();
    let piped_bytes = compile(piped.as_bytes(), target).expect("piped compiles");
    let nested_bytes = compile(nested.as_bytes(), target).expect("nested compiles");
    assert_eq!(piped_bytes, nested_bytes);
    let program = lower(piped.as_bytes()).expect("lowers");
    assert_eq!(
        scalar::run(&program),
        Outcome {
            stdout: b"no yes\n".to_vec(),
            status: 0,
        }
    );
}

/// Piping into a non-call expression (`5`, bare function name `f`, or `f(1) + 2`)
/// is refused at parse time.
fn pipe_into_a_non_call_is_refused() {
    let cases = [
        "fn main() -> i32 {\n  1 |> 5\n}\n",
        "fn f(x: i32) -> i32 { x }\nfn main() -> i32 {\n  1 |> f\n}\n",
        "fn f(x: i32) -> i32 { x }\nfn main() -> i32 {\n  1 |> f(1) + 2\n}\n",
        "fn main() -> Result[i32, str] {\n  .ok(1 |> try 5)\n}\n",
        "fn f(x: i32) -> Result[i32, str] { .ok(x) }\nfn main() -> Result[i32, str] {\n  .ok(1 |> try f)\n}\n",
    ];
    for source in cases {
        let errors = check(source.as_bytes()).expect_err("should be refused");
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("|>") && e.message.contains("call")),
            "expected pipe-call error for:\n{source}\ngot: {errors:?}"
        );
    }
}

/// Piping into any callee whose first parameter is `mut` (builtin `push`,
/// user function, generic function, trait function, function-typed parameter,
/// or a local holding a named function) is refused naming `|>` and `mut`.
fn pipe_into_a_mut_first_parameter_is_refused() {
    let cases = [
        // Builtin `std.list.push`
        "\
use std.list (push)
fn main() <Alloc> {
  mut xs: List[i32] = []
  xs |> push(3)
}
",
        // Builtin `std.list.push` with `|> try`
        "\
use std.list (push)
fn f() -> Result[(), str] <Alloc> {
  mut xs: List[i32] = []
  xs |> try push(3)
  .ok(())
}
fn main() <Alloc> {
  _ = f()
}
",
        // User-defined `mut` function
        "\
struct Count { n: u8 }
fn bump(c: mut Count) {
  if c.n < 9 { c.n = c.n + 1 }
}
fn main() {
  mut c = Count(n: 0)
  c |> bump()
}
",
        // Generic `mut` function
        "\
fn touch[T](x: mut T) { }
fn main() {
  mut x: i32 = 1
  x |> touch()
}
",
        // Trait `mut` function (unqualified and qualified)
        "\
struct Count { n: u8 }
trait Step[T] {
  fn step(t: mut T)
}
impl Step[Count] {
  fn step(t: mut Count) {
    if t.n < 9 { t.n = t.n + 1 }
  }
}
fn main() {
  mut c = Count(n: 0)
  c |> step()
}
",
        "\
struct Count { n: u8 }
trait Step[T] {
  fn step(t: mut T)
}
impl Step[Count] {
  fn step(t: mut Count) {
    if t.n < 9 { t.n = t.n + 1 }
  }
}
fn main() {
  mut c = Count(n: 0)
  c |> Step.step()
}
",
        // Function-typed parameter with `mut`
        "\
struct Count { n: u8 }
fn apply(f: fn(mut Count), c: mut Count) {
  c |> f()
}
fn main() {
  mut c = Count(n: 0)
  apply(fn(t: mut Count) { if t.n < 9 { t.n = t.n + 1 } }, mut c)
}
",
        // Local holding a named `mut` function
        "\
struct Count { n: u8 }
fn bump(c: mut Count) {
  if c.n < 9 { c.n = c.n + 1 }
}
fn main() {
  mut c = Count(n: 0)
  g = bump
  c |> g()
}
",
    ];
    for source in cases {
        let errors = check(source.as_bytes()).expect_err("should be refused");
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("|>") && e.message.contains("mut")),
            "expected pipe-mut error for:\n{source}\ngot: {errors:?}"
        );
    }
}

/// Piping into any callee whose first parameter is `take` (builtin `freeze`,
/// temporary into `freeze`, user function, `Copy` type into `take`, generic
/// function, trait function, function-typed parameter, or a local holding a
/// named function) is refused naming `|>` and `take`.
fn pipe_into_a_take_first_parameter_is_refused() {
    let cases = [
        // Builtin `std.list.freeze` on a variable
        "\
use std.list (freeze)
fn main() <Alloc> {
  xs: List[i32] = [1, 2]
  _ = xs |> freeze()
}
",
        // Builtin `std.list.freeze` on a temporary expression
        "\
use std.list (freeze)
fn make() -> List[i32] <Alloc> {
  [1, 2]
}
fn main() <Alloc> {
  _ = make() |> freeze()
}
",
        // User-defined `take` function on a non-Copy struct
        "\
struct Boxed { v: List[i32] }
fn consume(b: take Boxed) -> Nat {
  b.v.size
}
fn main() <Alloc> {
  b = Boxed(v: [1])
  _ = b |> consume()
}
",
        // `Copy` value piped into a `take` parameter
        "\
fn consume_int(x: take i32) -> i32 {
  x
}
fn main() -> i32 {
  5 |> consume_int()
}
",
        // Generic `take` function
        "\
fn keep[T](x: take T) -> T {
  x
}
fn main() -> i32 {
  5 |> keep()
}
",
        // Trait `take` function
        "\
struct Boxed { v: List[i32] }
trait Consume[T] {
  fn consume(x: take T) -> Nat
}
impl Consume[Boxed] {
  fn consume(x: take Boxed) -> Nat {
    x.v.size
  }
}
fn main() <Alloc> {
  b = Boxed(v: [1])
  _ = b |> Consume.consume()
}
",
        // Function-typed parameter with `take`
        "\
struct Boxed { v: List[i32] }
fn apply(f: fn(take Boxed) -> Nat, b: take Boxed) -> Nat {
  b |> f()
}
fn main() <Alloc> {
  b = Boxed(v: [1])
  _ = apply(fn(x) { x.v.size }, take b)
}
",
        // Local holding a named `take` function
        "\
struct Boxed { v: List[i32] }
fn consume(b: take Boxed) -> Nat {
  b.v.size
}
fn main() <Alloc> {
  b = Boxed(v: [1])
  g = consume
  _ = b |> g()
}
",
    ];
    for source in cases {
        let errors = check(source.as_bytes()).expect_err("should be refused");
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("|>") && e.message.contains("take")),
            "expected pipe-take error for:\n{source}\ngot: {errors:?}"
        );
    }

    // Regression: module-qualified call (`t |> text.finish()`) must not leak `@module`
    // in either the diagnostic message or its `fix:`.
    let qualified = "\
use std.text
fn main() <Alloc> {
  t = text.text()
  _ = t |> text.finish()
}
";
    let errors = check(qualified.as_bytes()).expect_err("should be refused");
    let err = errors
        .iter()
        .find(|e| e.message.contains("|>") && e.message.contains("take"))
        .unwrap_or_else(|| panic!("expected pipe-take error, got: {errors:?}"));
    assert!(
        !err.message.contains('@'),
        "diagnostic leaked mangled name: {err:?}"
    );
    let fix = err.fix.as_deref().unwrap_or("");
    assert!(
        !fix.contains('@') && fix.contains("text.finish(take t)"),
        "unexpected fix for module-qualified pipe: {err:?}"
    );

    // Regression: call-through-expression (`b |> get_fn()()`) must render the callee
    // expression cleanly in both the diagnostic message and its `fix:`.
    let through = "\
struct Boxed { v: List[i32] }
fn consume(b: take Boxed) -> Nat {
  b.v.size
}
fn get_fn() -> fn(take Boxed) -> Nat {
  consume
}
fn main() <Alloc> {
  b = Boxed(v: [1])
  _ = b |> get_fn()()
}
";
    let errors = check(through.as_bytes()).expect_err("should be refused");
    let err = errors
        .iter()
        .find(|e| e.message.contains("|>") && e.message.contains("take"))
        .unwrap_or_else(|| panic!("expected pipe-take error, got: {errors:?}"));
    assert!(
        !err.message.contains("``") && err.message.contains("get_fn()"),
        "empty or broken callee in diagnostic: {err:?}"
    );
    let fix = err.fix.as_deref().unwrap_or("");
    assert!(
        fix.contains("get_fn()(take b)"),
        "unexpected fix for call-through-expression pipe: {err:?}"
    );
}

/// Unparenthesized `|>` pipelines in `loop` headers — including trailing
/// lambdas on intermediate or final stages and calls followed directly by the
/// loop body — compile to the exact same bytes and run identically to their
/// parenthesized forms.
fn unparenthesized_pipe_in_loop_headers() {
    let target = any();

    let unparenthesized = "\
use std.console (Console, print)
use std.int (wrapping_add)
use std.iter

fn is_pos(x: i32) -> bool {
  x > 0
}

fn main() <Console, Alloc> {
  s = \"abcdefghi\"
  mut sum1: u64 = 0
  loop ch in s |> iter.skip(1) |> iter.step(2) {
    sum1 = wrapping_add(sum1, ch)
  }

  xs: List[i32] = [-3, 1, -2, 4, 5, 6]
  mut sum2: i64 = 0
  loop x in xs[..] |> iter.map { x -> x + 1 } |> iter.limit(3) {
    sum2 = wrapping_add(sum2, x)
  }

  mut sum3: i64 = 0
  loop v in xs[..] |> iter.filter { x -> x > 0 } {
    sum3 = wrapping_add(sum3, v)
  }

  mut sum4: i64 = 0
  loop x in xs[..] |> iter.filter(is_pos) {
    sum4 = wrapping_add(sum4, x)
  }

  mut sum5: u64 = 0
  loop ch in s
    |> iter.skip(2)
    |> iter.step(3) {
    sum5 = wrapping_add(sum5, ch)
  }

  print(\"{sum1} {sum2} {sum3} {sum4} {sum5}\")
}
";

    let parenthesized = "\
use std.console (Console, print)
use std.int (wrapping_add)
use std.iter

fn is_pos(x: i32) -> bool {
  x > 0
}

fn main() <Console, Alloc> {
  s = \"abcdefghi\"
  mut sum1: u64 = 0
  loop ch in (s |> iter.skip(1) |> iter.step(2)) {
    sum1 = wrapping_add(sum1, ch)
  }

  xs: List[i32] = [-3, 1, -2, 4, 5, 6]
  mut sum2: i64 = 0
  loop x in (xs[..] |> iter.map { x -> x + 1 } |> iter.limit(3)) {
    sum2 = wrapping_add(sum2, x)
  }

  mut sum3: i64 = 0
  loop v in (xs[..] |> iter.filter { x -> x > 0 }) {
    sum3 = wrapping_add(sum3, v)
  }

  mut sum4: i64 = 0
  loop x in (xs[..] |> iter.filter(is_pos)) {
    sum4 = wrapping_add(sum4, x)
  }

  mut sum5: u64 = 0
  loop ch in (s
    |> iter.skip(2)
    |> iter.step(3)) {
    sum5 = wrapping_add(sum5, ch)
  }

  print(\"{sum1} {sum2} {sum3} {sum4} {sum5}\")
}
";

    let unparen_lowered =
        lower(unparenthesized.as_bytes()).unwrap_or_else(|e| panic!("unparenthesized: {e:?}"));
    let paren_lowered =
        lower(parenthesized.as_bytes()).unwrap_or_else(|e| panic!("parenthesized: {e:?}"));

    let unparen_out = scalar::run(&scalar::passes(&unparen_lowered));
    let paren_out = scalar::run(&scalar::passes(&paren_lowered));
    assert_eq!(unparen_out.status, 0);
    assert_eq!(unparen_out, paren_out);
    // sum1 = 'b'(98)+'d'(100)+'f'(102)+'h'(104) = 404
    // sum2 = (-2) + 2 + (-1) = -1
    // sum3 = 1 + 4 + 5 + 6 = 16
    // sum4 = 1 + 4 + 5 + 6 = 16
    // sum5 = 'c'(99)+'f'(102)+'i'(105) = 306
    assert_eq!(
        String::from_utf8(unparen_out.stdout).unwrap(),
        "404 -1 16 16 306\n"
    );

    let unparen_bytes = compile(unparenthesized.as_bytes(), target).unwrap();
    let paren_bytes = compile(parenthesized.as_bytes(), target).unwrap();
    assert_eq!(
        unparen_bytes, paren_bytes,
        "unparenthesized loop-header pipe must compile identically to parenthesized form"
    );

    // A non-call right side in a loop header pipe is still refused.
    let bad = "\
fn main() {
  xs: List[i32] = [1, 2]
  loop x in xs |> 5 {
    _ = x
  }
}
";
    let errors = check(bad.as_bytes()).expect_err("non-call pipe in loop header should fail");
    assert!(
        errors.iter().any(|e| e.message.contains("|>")),
        "expected pipe error, got: {errors:?}"
    );
}

/// `x |> try f(a, b)` desugars to `try f(x, a, b)`, supporting zero-arg calls,
/// module-qualified calls, trailing lambdas (with or without parens), line
/// breaks, and multi-step chains (`(try load()) |> try parse() |> try validate() |> finish()`).
fn pipe_try_chains_and_trailing_lambdas() {
    let piped_prog = "\
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.text

fn load(raw: str) -> Result[str, str] {
  if raw.size > 0 { .ok(raw) } else { .err(\"empty\") }
}

fn parse(s: str) -> Result[i64, str] {
  if s == \"ok\" { .ok(10) } else { .err(\"parse\") }
}

fn validate(n: i64, min: i64) -> Result[i64, str] {
  if n >= min { .ok(n) } else { .err(\"validate\") }
}

fn apply_checked(n: i64, f: fn(i64) -> Result[i64, str]) -> Result[i64, str] {
  f(n)
}

fn apply_scaled(n: i64, k: i64, f: fn(i64) -> Result[i64, str]) -> Result[i64, str] {
  f(wrapping_mul(n, k))
}

fn finish(n: i64) -> Result[i64, str] {
  .ok(wrapping_add(n, 1))
}

fn run_chain(raw: str, min: i64) -> Result[i64, str] {
  (try load(raw))
    |> try parse()
    |> try validate(min)
    |> try apply_checked { x -> .ok(wrapping_add(x, 2)) }
    |> try apply_scaled(3) { x -> .ok(x) }
    |> finish()
}

fn strip_opt(s: str) -> Option[str] {
  s |> try text.strip_prefix(\"a:\") |> text.strip_prefix(\"b:\")
}

fn show_res(r: Result[i64, str]) -> str <Alloc> {
  match r {
    .ok(v) { \"ok:{v}\" }
    .err(e) { \"err:{e}\" }
  }
}

fn main() <Console, Alloc> {
  a = show_res(run_chain(\"ok\", 5))
  b = show_res(run_chain(\"\", 5))
  c = show_res(run_chain(\"bad\", 5))
  d = show_res(run_chain(\"ok\", 20))
  e = strip_opt(\"a:b:hi\") ?? \"none\"
  f = strip_opt(\"a:no\") ?? \"none\"
  print(\"{a} {b} {c} {d} {e} {f}\")
}
";
    let nested_prog = "\
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.text

fn load(raw: str) -> Result[str, str] {
  if raw.size > 0 { .ok(raw) } else { .err(\"empty\") }
}

fn parse(s: str) -> Result[i64, str] {
  if s == \"ok\" { .ok(10) } else { .err(\"parse\") }
}

fn validate(n: i64, min: i64) -> Result[i64, str] {
  if n >= min { .ok(n) } else { .err(\"validate\") }
}

fn apply_checked(n: i64, f: fn(i64) -> Result[i64, str]) -> Result[i64, str] {
  f(n)
}

fn apply_scaled(n: i64, k: i64, f: fn(i64) -> Result[i64, str]) -> Result[i64, str] {
  f(wrapping_mul(n, k))
}

fn finish(n: i64) -> Result[i64, str] {
  .ok(wrapping_add(n, 1))
}

fn run_chain(raw: str, min: i64) -> Result[i64, str] {
  finish(try apply_scaled(try apply_checked(try validate(try parse(try load(raw)), min)) { x -> .ok(wrapping_add(x, 2)) }, 3) { x -> .ok(x) })
}

fn strip_opt(s: str) -> Option[str] {
  text.strip_prefix(try text.strip_prefix(s, \"a:\"), \"b:\")
}

fn show_res(r: Result[i64, str]) -> str <Alloc> {
  match r {
    .ok(v) { \"ok:{v}\" }
    .err(e) { \"err:{e}\" }
  }
}

fn main() <Console, Alloc> {
  a = show_res(run_chain(\"ok\", 5))
  b = show_res(run_chain(\"\", 5))
  c = show_res(run_chain(\"bad\", 5))
  d = show_res(run_chain(\"ok\", 20))
  e = strip_opt(\"a:b:hi\") ?? \"none\"
  f = strip_opt(\"a:no\") ?? \"none\"
  print(\"{a} {b} {c} {d} {e} {f}\")
}
";
    let program = lower(piped_prog.as_bytes()).unwrap_or_else(|e| panic!("piped failed: {e:?}"));
    // (10 + 2) * 3 + 1 = 37
    assert_eq!(
        scalar::run(&program),
        Outcome {
            stdout: b"ok:37 err:empty err:parse err:validate hi none\n".to_vec(),
            status: 0,
        }
    );

    let target = any();
    let piped_bytes = compile(piped_prog.as_bytes(), target).expect("piped compiles");
    let nested_bytes = compile(nested_prog.as_bytes(), target).expect("nested compiles");
    assert_eq!(
        piped_bytes, nested_bytes,
        "piped `|> try` must compile to identical bytes as nested `try` calls"
    );
}

/// A leading `try` directly before a `|>` pipeline wraps the entire pipeline
/// (`try a |> f() |> g()` compiles identically to `try (a |> f() |> g())`),
/// including `std.sql` query pipelines, while `(try a) |> b()`, `a |> f(try b)`,
/// `try a + try b`, and `if try f(x) != 0` keep their operand precedence.
fn try_wraps_whole_pipeline_while_preserving_operand_precedence() {
    let unparen = "\
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)

fn double(x: i64) -> i64 {
  wrapping_mul(x, 2)
}

fn check_pos(x: i64) -> Result[i64, str] {
  if x > 0 { .ok(x) } else { .err(\"neg\") }
}

fn add_pair(x: i64, y: i64) -> i64 {
  wrapping_add(x, y)
}

fn pipe_then_try(x: i64) -> Result[i64, str] {
  v = try x |> double() |> check_pos()
  .ok(wrapping_add(v, 1))
}

fn paren_try_then_pipe(x: i64) -> Result[i64, str] {
  v = (try check_pos(x)) |> double()
  .ok(v)
}

fn try_in_call_arg(x: i64, y: i64) -> Result[i64, str] {
  v = x |> add_pair(try check_pos(y))
  .ok(v)
}

fn try_with_arith_and_cmp(a: i64, b: i64) -> Result[i64, str] {
  if try check_pos(a) != 5 { return .err(\"not5\") }
  .ok(wrapping_add(try check_pos(a), try check_pos(b)))
}

fn show(r: Result[i64, str]) -> str <Alloc> {
  match r {
    .ok(v) { \"ok:{v}\" }
    .err(e) { \"err:{e}\" }
  }
}

fn main() <Console, Alloc> {
  a = show(pipe_then_try(3))
  b = show(pipe_then_try(-1))
  c = show(paren_try_then_pipe(4))
  d = show(try_in_call_arg(10, 7))
  e = show(try_with_arith_and_cmp(5, 6))
  f = show(try_with_arith_and_cmp(2, 6))
  print(\"{a} {b} {c} {d} {e} {f}\")
}
";
    let paren = unparen.replace(
        "v = try x |> double() |> check_pos()",
        "v = try (x |> double() |> check_pos())",
    );

    let program = lower(unparen.as_bytes()).unwrap_or_else(|e| panic!("unparen failed: {e:?}"));
    assert_eq!(
        scalar::run(&program),
        Outcome {
            stdout: b"ok:7 err:neg ok:8 ok:17 ok:11 err:not5\n".to_vec(),
            status: 0,
        }
    );

    let target = any();
    let unparen_bytes = compile(unparen.as_bytes(), target).expect("unparen compiles");
    let paren_bytes = compile(paren.as_bytes(), target).expect("paren compiles");
    assert_eq!(
        unparen_bytes, paren_bytes,
        "`try x |> f() |> g()` must compile identically to `try (x |> f() |> g())`"
    );

    // `std.sql` pipeline with `try sql.from(t) |> sql.where { ... } |> sql.all()` and `sql.delete()`.
    let sql_prog = r#"
use std.console (Console, print)
use std.sql
use std.sql (Sql)

struct Goal {
  id: Int
  name: str
}

fn run_sql(goals: sql.Table[Goal], drop_id: Int) -> Result[Int, sql.Error] <Sql, Alloc> {
  try sql.insert(goals, Goal(id: 1, name: "a"))
  try sql.insert(goals, Goal(id: 2, name: "b"))
  _ = try sql.from(goals) |> sql.where { g -> g.id == drop_id } |> sql.delete()
  remaining = try sql.from(goals) |> sql.where { g -> g.id > 0 } |> sql.all()
  .ok(remaining.size)
}

fn main() <Console, Alloc> {
  goals: sql.Table[Goal] = sql.table("goals")
  sql.memory {
    match run_sql(goals, 1) {
      .ok(n) { print("ok:{n}") }
      .err(_) { print("err") }
    }
  }
}
"#;
    let sql_program =
        lower(sql_prog.as_bytes()).unwrap_or_else(|e| panic!("sql try pipe failed: {e:?}"));
    assert_eq!(
        scalar::run(&sql_program),
        Outcome {
            stdout: b"ok:1\n".to_vec(),
            status: 0,
        }
    );
}

/// `match` scrutinees and `if` conditions disambiguate parameterized trailing
/// lambdas (`{ param -> ... }` and `fn(...) { ... }`) from the construct's own
/// `{` body, including `std.sql` pipelines, while preserving normal `match f(x) { ... }`,
/// `if f(x) { ... }`, `match` piped into `|>`, and `match` inside `if`.
fn match_and_if_headers_accept_piped_trailing_lambdas() {
    let unparen = "\
use std.console (Console, print)
use std.int (wrapping_add)
use std.iter

fn map_val(x: i64, f: fn(i64) -> i64) -> i64 {
  f(x)
}

fn wrap_pos(x: i64) -> Result[i64, str] {
  if x > 0 { .ok(x) } else { .err(\"nonpos\") }
}

fn bump(x: i64) -> i64 {
  wrapping_add(x, 1)
}

fn is_big(x: i64) -> bool {
  x > 10
}

fn main() <Console, Alloc> {
  a = match 4 |> map_val { y -> wrapping_add(y, 2) } |> wrap_pos() {
    .ok(v) { v }
    .err(_) { 0 }
  }
  b = match wrap_pos(a) {
    .ok(v) { v }
    .err(_) { 0 }
  } |> bump()
  xs: List[i64] = [-1, 3, 5]
  c = if xs[..] |> iter.any { x -> x > 4 } { 1 } else { 0 }
  d = if is_big(20) { 1 } else { 0 }
  e = if match wrap_pos(b) {
    .ok(_) { true }
    .err(_) { false }
  } { 1 } else { 0 }
  print(\"{a} {b} {c} {d} {e}\")
}
";
    let paren = unparen
        .replace(
            "match 4 |> map_val { y -> wrapping_add(y, 2) } |> wrap_pos() {",
            "match (4 |> map_val { y -> wrapping_add(y, 2) } |> wrap_pos()) {",
        )
        .replace(
            "if xs[..] |> iter.any { x -> x > 4 } {",
            "if (xs[..] |> iter.any { x -> x > 4 }) {",
        );

    let program = lower(unparen.as_bytes()).unwrap_or_else(|e| panic!("unparen failed: {e:?}"));
    assert_eq!(
        scalar::run(&program),
        Outcome {
            stdout: b"6 7 1 1 1\n".to_vec(),
            status: 0,
        }
    );

    let target = any();
    let unparen_bytes = compile(unparen.as_bytes(), target).expect("unparen compiles");
    let paren_bytes = compile(paren.as_bytes(), target).expect("paren compiles");
    assert_eq!(
        unparen_bytes, paren_bytes,
        "piped trailing lambda in `match`/`if` head must compile identically to parenthesized form"
    );

    // `std.sql` pipeline with trailing lambda directly in a `match` scrutinee.
    let sql_match = r#"
use std.console (Console, print)
use std.sql

struct Goal {
  id: Int
  title: str
}

fn main() <Console, Alloc> {
  goals: sql.Table[Goal] = sql.table("goals")
  sql.memory {
    _ = sql.insert(goals, Goal(id: 1, title: "ship"))
    id = 1
    match sql.from(goals) |> sql.where { g -> g.id == id } |> sql.one() {
      .ok(row) { print("found:{row.title}") }
      .err(_) { print("missing") }
    }
    match sql.from(goals) |> sql.where { g -> g.id == 99 } |> sql.one() {
      .ok(row) { print("found:{row.title}") }
      .err(_) { print("missing") }
    }
  }
}
"#;
    let sql_program =
        lower(sql_match.as_bytes()).unwrap_or_else(|e| panic!("sql match failed: {e:?}"));
    assert_eq!(
        scalar::run(&sql_program),
        Outcome {
            stdout: b"found:ship\nmissing\n".to_vec(),
            status: 0,
        }
    );
}


