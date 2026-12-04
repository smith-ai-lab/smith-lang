//! Tests for functions over code (`Code[T]`), `code { ... }` expressions and
//! patterns, `run(...)` splices, keyword enum case names (`.fn`, `.match`,
//! `.for`, `.loop`), and compile-time code splicing.

use smith::scalar::{self, Outcome};
use smith::{check, lower};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "both_splices_with_hygiene_and_type_checking",
        both_splices_with_hygiene_and_type_checking,
    ),
    (
        "code_pattern_matching_binds_subterms_and_falls_back",
        code_pattern_matching_binds_subterms_and_falls_back,
    ),
    (
        "exhaustive_match_over_core_term_enum_and_keyword_case_names",
        exhaustive_match_over_core_term_enum_and_keyword_case_names,
    ),
    (
        "badly_typed_argument_to_code_param_fails_before_running",
        badly_typed_argument_to_code_param_fails_before_running,
    ),
    (
        "runtime_code_expr_is_refused_cleanly",
        runtime_code_expr_is_refused_cleanly,
    ),
    (
        "type_alias_to_code_splices_cleanly",
        type_alias_to_code_splices_cleanly,
    ),
    (
        "chained_code_splicing_exceeding_limit_fails_cleanly",
        chained_code_splicing_exceeding_limit_fails_cleanly,
    ),
    (
        "deeply_recursive_code_function_hits_depth_limit_cleanly",
        deeply_recursive_code_function_hits_depth_limit_cleanly,
    ),
    (
        "loop_and_lambda_hygiene_inside_code_blocks",
        loop_and_lambda_hygiene_inside_code_blocks,
    ),
    (
        "duplicate_run_binding_in_code_pattern_is_refused",
        duplicate_run_binding_in_code_pattern_is_refused,
    ),
    (
        "ill_typed_code_pattern_body_is_refused",
        ill_typed_code_pattern_body_is_refused,
    ),
];

fn eval_output(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|errs| {
        panic!(
            "expected program to compile, got errors:\n{}",
            errs.iter()
                .map(|e| format!("{}:{}: {}", e.pos.line, e.pos.col, e.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let Outcome { stdout, status } = scalar::run(&program);
    assert_eq!(status, 0, "expected exit status 0");
    String::from_utf8(stdout).expect("utf8 output")
}

fn both_splices_with_hygiene_and_type_checking() {
    let source = r#"use std.console (Console, print)

fn both(first: Code[fn() -> bool], second: Code[fn() -> bool]) -> Code[bool] {
  code { run(first)() and run(second)() }
}

fn both_hygienic(first: Code[fn() -> bool], second: Code[fn() -> bool]) -> Code[bool] {
  code {
    r = run(first)()
    r and run(second)()
  }
}

fn ordered(a: i32, b: i32, c: i32) -> bool {
  both({ a < b }) { b < c }
}

fn ordered_hygienic(r: i32, b: i32, c: i32) -> bool {
  both_hygienic({ r < b }) { b < c }
}

fn show_bool(v: bool) -> str {
  if v { "true" } else { "false" }
}

fn main() <Console> {
  print(show_bool(ordered(1, 2, 3)))
  print(show_bool(ordered(1, 3, 2)))
  print(show_bool(ordered_hygienic(1, 2, 3)))
  print(show_bool(ordered_hygienic(5, 2, 3)))
}
"#;
    assert_eq!(eval_output(source), "true\nfalse\ntrue\nfalse\n");
}

fn code_pattern_matching_binds_subterms_and_falls_back() {
    let source = r#"use std.console (Console, print)

fn swap_eq(expr: Code[bool]) -> Code[bool] {
  match expr {
    code { run(a) == run(b) } { code { run(b) == run(a) } }
    _ { expr }
  }
}

fn swap_sub(expr: Code[0..100]) -> Code[-99..100] {
  match expr {
    code { run(a) - run(b) } { code { run(b) - run(a) } }
    _ { code { 0 } }
  }
}

fn shape_of(expr: Code[bool]) -> Code[str] {
  match expr {
    code { run(a) == run(b) } { code { "eq" } }
    _ { code { "other" } }
  }
}

fn shape_arith(expr: Code[i32]) -> Code[str] {
  match expr {
    code { run(a) + run(b) } { code { "add" } }
    _ { code { "other" } }
  }
}

fn show_bool(v: bool) -> str {
  if v { "true" } else { "false" }
}

fn main() <Console> {
  x: 0..20 = 10
  y: 0..10 = 3
  a: i32 = 10
  b: i32 = 3
  print(show_bool(swap_eq(a == a)))
  print(show_bool(swap_eq(a == b)))
  print(show_bool(swap_eq(a > b)))
  print(shape_of(a == b))
  print(shape_of(a < b))
  print(shape_arith(x + y))
  print(shape_arith(x - y))
  d = swap_sub(x - y)
  if d == -7 { print("swapped") } else { print("wrong") }
}
"#;
    assert_eq!(
        eval_output(source),
        "true\nfalse\ntrue\neq\nother\nadd\nother\nswapped\n"
    );
}

fn exhaustive_match_over_core_term_enum_and_keyword_case_names() {
    let source = r#"use std.console (Console, print)

struct Point {
  x: i32
  y: i32
}

enum CoreTag {
  fn
  match
  for
  loop
}

fn tag_name(t: CoreTag) -> str {
  match t {
    .fn { "fn" }
    .match { "match" }
    .for { "for" }
    .loop { "loop" }
  }
}

fn describe[T](expr: Code[T]) -> Code[str] {
  match expr {
    .literal(_) { code { "literal" } }
    .name(_) { code { "name" } }
    .call(_) { code { "call" } }
    .apply(_) { code { "apply" } }
    .fn(_) { code { "fn" } }
    .bind(_) { code { "bind" } }
    .make(_) { code { "make" } }
    .field(_) { code { "field" } }
    .match(_) { code { "match" } }
    .for(_) { code { "for" } }
    .loop(_) { code { "loop" } }
  }
}

fn describe_fn(expr: Code[fn(i32) -> i32]) -> Code[str] {
  match expr {
    .literal(_) { code { "literal" } }
    .name(_) { code { "name" } }
    .call(_) { code { "call" } }
    .apply(_) { code { "apply" } }
    .fn(_) { code { "fn" } }
    .bind(_) { code { "bind" } }
    .make(_) { code { "make" } }
    .field(_) { code { "field" } }
    .match(_) { code { "match" } }
    .for(_) { code { "for" } }
    .loop(_) { code { "loop" } }
  }
}

fn main() <Console> {
  p = Point(x: 1, y: 2)
  n: i32 = 5
  print(describe(42))
  print(describe(n))
  print(describe(n + 1))
  print(describe_fn({ x: i32 -> x }))
  print(describe(Point(x: 1, y: 2)))
  print(describe(p.x))
  print(describe(if n == 5 { 1 } else { 2 }))
  print(tag_name(.fn))
  print(tag_name(.match))
  print(tag_name(.for))
  print(tag_name(.loop))
}
"#;
    assert_eq!(
        eval_output(source),
        "literal\nname\ncall\nfn\nmake\nfield\nmatch\nfn\nmatch\nfor\nloop\n"
    );

    // Omitting a case from exhaustive `match` on `Code[T]` must be refused.
    let non_exhaustive = r#"fn bad[T](expr: Code[T]) -> Code[str] {
  match expr {
    .literal(_) { code { "literal" } }
    .name(_) { code { "name" } }
    .call(_) { code { "call" } }
    .apply(_) { code { "apply" } }
    .fn(_) { code { "fn" } }
    .bind(_) { code { "bind" } }
    .make(_) { code { "make" } }
    .field(_) { code { "field" } }
    .match(_) { code { "match" } }
    .for(_) { code { "for" } }
  }
}

fn main() {
  _ = bad(1)
}
"#;
    let errs = check(non_exhaustive.as_bytes()).expect_err("non-exhaustive Code match must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("loop")),
        "expected missing `.loop` case in error, got: {errs:?}"
    );
}

fn badly_typed_argument_to_code_param_fails_before_running() {
    // Passing `{ 3 }` where `Code[fn() -> bool]` is required must fail with an
    // ordinary type error before `both` runs.
    let bad_arg = r#"fn both(first: Code[fn() -> bool], second: Code[fn() -> bool]) -> Code[bool] {
  code { run(first)() and run(second)() }
}

fn bad(a: i32, b: i32) -> bool {
  both({ 3 }) { a < b }
}

fn main() {
  _ = bad(1, 2)
}
"#;
    let errs = check(bad_arg.as_bytes()).expect_err("badly typed Code argument must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("bool")),
        "expected ordinary type error mentioning `bool`, got: {errs:?}"
    );

    // A function over code cannot declare effects.
    let with_effect = r#"use std.console (Console, print)

fn bad_effect(x: Code[i32]) -> Code[i32] <Console> {
  print("nope")
  x
}

fn main() <Console> {
  _ = bad_effect(1)
}
"#;
    let errs = check(with_effect.as_bytes()).expect_err("effectful code function must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("effect")),
        "expected error mentioning `effect`, got: {errs:?}"
    );
}

fn runtime_code_expr_is_refused_cleanly() {
    let source = r#"fn main() {
  c = code { 1 + 2 }
  _ = c
}
"#;
    let errs = check(source.as_bytes()).expect_err("runtime code { ... } must be refused");
    assert!(
        errs.iter().any(|e| e.message.contains("function over code")),
        "expected clean error about `function over code`, got: {errs:?}"
    );
}

fn type_alias_to_code_splices_cleanly() {
    let source = r#"use std.console (Console, print)

type MyCode[T] = Code[T]

fn both_alias(first: MyCode[fn() -> bool], second: MyCode[fn() -> bool]) -> MyCode[bool] {
  code { run(first)() and run(second)() }
}

fn ordered(a: i32, b: i32, c: i32) -> bool {
  both_alias({ a < b }) { b < c }
}

fn main() <Console> {
  if ordered(1, 2, 3) { print("ok") } else { print("bad") }
}
"#;
    assert_eq!(eval_output(source), "ok\n");
}

fn chained_code_splicing_exceeding_limit_fails_cleanly() {
    let mut source = String::new();
    for i in 0..17 {
        source.push_str(&format!(
            "fn c{i}(x: Code[i32]) -> Code[i32] {{\n  code {{ c{}(run(x)) }}\n}}\n\n",
            i + 1
        ));
    }
    source.push_str("fn c17(x: Code[i32]) -> Code[i32] {\n  x\n}\n\n");
    source.push_str("fn main() {\n  v: i32 = c0(1)\n  _ = v\n}\n");
    let errs = check(source.as_bytes()).expect_err("chained splicing > 16 rounds must fail cleanly");
    assert!(
        errs.iter().any(|e| e.message.contains("nesting depth")),
        "expected clean error about splicing nesting depth, got: {errs:?}"
    );
}

fn deeply_recursive_code_function_hits_depth_limit_cleanly() {
    let source = r#"fn descend(n: 0..1000, x: Code[i32]) -> Code[i32]
  decreases n
{
  if n == 0 { x } else { descend(n - 1, x) }
}

fn main() {
  v: i32 = descend(400, 1)
  _ = v
}
"#;
    let errs = check(source.as_bytes()).expect_err("deep code recursion must hit depth limit");
    assert!(
        errs.iter().any(|e| e.message.contains("recursion depth")),
        "expected clean error about recursion depth limit, got: {errs:?}"
    );
}

fn loop_and_lambda_hygiene_inside_code_blocks() {
    let source = r#"use std.console (Console, print)

fn sum_up_to(n: Code[0..20]) -> Code[0..400] {
  code {
    mut acc: 0..400 = 0
    loop i in 0..run(n) {
      if acc <= 380 {
        acc = acc + i
      }
    }
    acc
  }
}

fn apply_inc(f: fn(0..50) -> 0..51, v: 0..50) -> 0..51 {
  f(v)
}

fn inc_via_lambda(v: Code[0..50]) -> Code[0..51] {
  code {
    apply_inc({ x: 0..50 -> x + 1 }, run(v))
  }
}

fn main() <Console> {
  acc: 0..20 = 5
  i: 0..20 = 10
  s = sum_up_to(acc)
  if s == 10 and i == 10 { print("loop_ok") } else { print("loop_bad") }
  x: 0..50 = 41
  y = inc_via_lambda(x)
  if y == 42 and x == 41 { print("lambda_ok") } else { print("lambda_bad") }
}
"#;
    assert_eq!(eval_output(source), "loop_ok\nlambda_ok\n");
}

fn duplicate_run_binding_in_code_pattern_is_refused() {
    let source = r#"fn dup(expr: Code[bool]) -> Code[bool] {
  match expr {
    code { run(a) == run(a) } { code { true } }
    _ { expr }
  }
}

fn main() {
  x: i32 = 1
  _ = dup(x == x)
}
"#;
    let errs = check(source.as_bytes()).expect_err("duplicate run(a) in code pattern must fail");
    assert!(
        errs.iter().any(|e| e.message.contains("already defined")),
        "expected error mentioning `already defined`, got: {errs:?}"
    );
}

fn ill_typed_code_pattern_body_is_refused() {
    let source = r#"fn bad_pat(expr: Code[bool]) -> Code[bool] {
  match expr {
    code { 1 + "not_a_number" } { code { true } }
    _ { expr }
  }
}

fn main() {
  x: i32 = 1
  _ = bad_pat(x == 1)
}
"#;
    let errs = check(source.as_bytes()).expect_err("ill-typed code pattern body must fail");
    assert!(
        !errs.is_empty(),
        "expected type error on ill-typed code pattern body"
    );
}
