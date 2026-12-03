//! Implicit single-step wrapping into enums with a unique matching case.
//!
//! Checks every expected-type position (returns, block tails, function/struct/
//! enum arguments, typed bindings, `mut` assignments, `if`/`match` arms,
//! tuples, lists), integer range widening and ambiguity, `Option[()]`,
//! `Result[str, str]`, `without Convert`, single-step non-chaining, explicit
//! user `impl Convert`, and equivalence with `Convert.convert`.

use smith::scalar;
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::with_header;

pub const ONCE: &[Test] = &[
    (
        "value_enum_wraps_int_text_and_bool_in_every_expected_position",
        value_enum_wraps_int_text_and_bool_in_every_expected_position,
    ),
    (
        "option_wraps_narrow_integer_product_and_unit_call_tail",
        option_wraps_narrow_integer_product_and_unit_call_tail,
    ),
    (
        "result_wraps_unique_cases_and_refuses_duplicate_case_type",
        result_wraps_unique_cases_and_refuses_duplicate_case_type,
    ),
    (
        "ambiguous_integer_cases_refuse_literal_and_narrow_range",
        ambiguous_integer_cases_refuse_literal_and_narrow_range,
    ),
    (
        "without_convert_refuses_implicit_enum_wrapping",
        without_convert_refuses_implicit_enum_wrapping,
    ),
    (
        "implicit_wrapping_is_single_step_and_user_convert_stays_explicit",
        implicit_wrapping_is_single_step_and_user_convert_stays_explicit,
    ),
    (
        "implicit_wrapping_matches_convert_for_generated_enums",
        implicit_wrapping_matches_convert_for_generated_enums,
    ),
    (
        "without_discard_enum_binding_and_field_overwrite_are_refused",
        without_discard_enum_binding_and_field_overwrite_are_refused,
    ),
    (
        "overwriting_task_in_enum_with_implicitly_wrapped_value_detaches_without_leak",
        overwriting_task_in_enum_with_implicitly_wrapped_value_detaches_without_leak,
    ),
    (
        "non_copy_payload_implicit_wrapping_requires_take_and_refuses_use_after_move",
        non_copy_payload_implicit_wrapping_requires_take_and_refuses_use_after_move,
    ),
];

fn run(source: &str) -> String {
    let full = with_header(source.to_string());
    let program = lower(full.as_bytes()).unwrap_or_else(|e| panic!("failed to lower:\n{full}\n{e:?}"));
    let outcome = scalar::run(&program);
    assert_eq!(outcome.status, 0, "nonzero status for:\n{full}");
    String::from_utf8(outcome.stdout).expect("utf8 stdout")
}

fn value_enum_wraps_int_text_and_bool_in_every_expected_position() {
    let source = r#"
enum Value {
  int: i64
  text: str
  flag: bool
}

struct Pair {
  first: Value
  second: Value
}

enum Holder {
  item: Value
}

fn from_int() -> Value { 42 }
fn from_text() -> Value { "hi" }
fn from_flag() -> Value { true }

fn early(kind: i64) -> Value {
  if kind == 0 {
    return 7
  }
  if kind == 1 {
    return "early"
  }
  false
}

fn choose(flag: bool) -> Value {
  if flag { 99 } else { "no" }
}

fn by_match(n: i64) -> Value {
  match n {
    0 { 10 }
    1 { "one" }
    _ { true }
  }
}

fn id(v: Value) -> Value { v }

fn main() <Console, Alloc> {
  a: Value = 1
  mut b: Value = "start"
  b = true
  p = Pair(first: 2, second: "two")
  h = Holder.item("held")
  xs: List[Value] = [3, "three", false]
  pair: (Value, Value) = (4, "four")
  (t0, t1) = pair
  print("{from_int()}|{from_text()}|{from_flag()}")
  print("{early(0)}|{early(1)}|{early(2)}")
  print("{choose(true)}|{choose(false)}")
  print("{by_match(0)}|{by_match(1)}|{by_match(2)}")
  five = id("five")
  print("{id(5)}|{five}|{a}|{b}|{p.first}|{p.second}|{h}|{xs[0]}|{xs[1]}|{xs[2]}|{t0}|{t1}")
}
"#;
    let out = run(source);
    assert_eq!(
        out,
        ".int(42)|.text(\"hi\")|.flag(true)\n\
         .int(7)|.text(\"early\")|.flag(false)\n\
         .int(99)|.text(\"no\")\n\
         .int(10)|.text(\"one\")|.flag(true)\n\
         .int(5)|.text(\"five\")|.int(1)|.flag(true)|.int(2)|.text(\"two\")|.item(.text(\"held\"))|.int(3)|.text(\"three\")|.flag(false)|.int(4)|.text(\"four\")\n"
    );
}

fn option_wraps_narrow_integer_product_and_unit_call_tail() {
    let source = r#"
struct Item {
  id: 0..1000
}

fn product(a: Item, b: Item, c: Item) -> Option[u64] {
  a.id * b.id * c.id
}

fn log_and_wrap(ans: u64) -> Option[()] <Console, Alloc> {
  print("{ans}")
}

fn main() <Console, Alloc> {
  p = product(a: Item(id: 10), b: Item(id: 20), c: Item(id: 30))
  u = log_and_wrap(6000)
  print("{p}|{u}")
}
"#;
    let out = run(source);
    assert_eq!(out, "6000\n.some(6000)|.some(())\n");
}

fn result_wraps_unique_cases_and_refuses_duplicate_case_type() {
    let ok_and_err = r#"
fn check_val(good: bool) -> Result[u64, str] {
  if good { 42 } else { "oops" }
}

fn main() <Console, Alloc> {
  print("{check_val(true)}|{check_val(false)}")
}
"#;
    assert_eq!(run(ok_and_err), ".ok(42)|.err(\"oops\")\n");

    let ambiguous = with_header(
        r#"
fn bad() -> Result[str, str] {
  "oops"
}

fn main() {
  _ = bad()
}
"#
        .to_string(),
    );
    assert!(
        check(ambiguous.as_bytes()).is_err(),
        "Result[str, str] must refuse bare \"oops\""
    );

    let explicit = r#"
fn good(ok: bool) -> Result[str, str] {
  if ok { .ok("yes") } else { .err("oops") }
}

fn main() <Console, Alloc> {
  print("{good(true)}|{good(false)}")
}
"#;
    assert_eq!(run(explicit), ".ok(\"yes\")|.err(\"oops\")\n");
}

fn ambiguous_integer_cases_refuse_literal_and_narrow_range() {
    let literal_ambiguous = with_header(
        r#"
enum Two {
  a: i32
  b: i64
}

fn bad() -> Two { 42 }

fn main() {
  _ = bad()
}
"#
        .to_string(),
    );
    assert!(
        check(literal_ambiguous.as_bytes()).is_err(),
        "Two {{ a: i32, b: i64 }} must refuse bare literal 42"
    );

    let range_ambiguous = with_header(
        r#"
enum Two {
  a: i32
  b: i64
}

fn bad(x: 0..100) -> Two { x }

fn main() {
  _ = bad(10)
}
"#
        .to_string(),
    );
    assert!(
        check(range_ambiguous.as_bytes()).is_err(),
        "Two {{ a: i32, b: i64 }} must refuse narrow range 0..100 that fits both cases"
    );

    let explicit_ok = r#"
enum Two {
  a: i32
  b: i64
}

fn pick(small: bool) -> Two {
  if small { .a(42) } else { .b(42) }
}

fn main() <Console, Alloc> {
  print("{pick(true)}|{pick(false)}")
}
"#;
    assert_eq!(run(explicit_ok), ".a(42)|.b(42)\n");
}

fn without_convert_refuses_implicit_enum_wrapping() {
    let refused_literal = with_header(
        r#"
enum Closed {
  int: i64
  text: str
}

without Convert for Closed

fn bad() -> Closed { 42 }

fn main() {
  _ = bad()
}
"#
        .to_string(),
    );
    assert!(
        check(refused_literal.as_bytes()).is_err(),
        "enum with `without Convert` must refuse implicit wrapping of literal"
    );

    let refused_var = with_header(
        r#"
enum Closed {
  int: i64
  text: str
}

without Convert for Closed

fn bad(s: str) -> Closed { s }

fn main() {
  _ = bad("hi")
}
"#
        .to_string(),
    );
    assert!(
        check(refused_var.as_bytes()).is_err(),
        "enum with `without Convert` must refuse implicit wrapping of typed value"
    );
}

fn implicit_wrapping_is_single_step_and_user_convert_stays_explicit() {
    // Two-step chaining `i64 -> Inner -> Outer` must be refused.
    let chained_literal = with_header(
        r#"
enum Inner {
  num: i64
}

enum Outer {
  inner: Inner
  none
}

fn bad() -> Outer { 42 }

fn main() {
  _ = bad()
}
"#
        .to_string(),
    );
    assert!(
        check(chained_literal.as_bytes()).is_err(),
        "two-step chaining i64 -> Inner -> Outer must be refused"
    );

    let chained_var = with_header(
        r#"
enum Inner {
  num: i64
}

enum Outer {
  inner: Inner
  none
}

fn bad(x: i64) -> Outer { x }

fn main() {
  _ = bad(42)
}
"#
        .to_string(),
    );
    assert!(
        check(chained_var.as_bytes()).is_err(),
        "two-step chaining from typed i64 -> Inner -> Outer must be refused"
    );

    // Single-step `Inner -> Outer` works.
    let single_step = r#"
enum Inner {
  num: i64
}

enum Outer {
  inner: Inner
  none
}

fn wrap(x: Inner) -> Outer { x }

fn main() <Console, Alloc> {
  print("{wrap(Inner.num(42))}")
}
"#;
    assert_eq!(run(single_step), ".inner(.num(42))\n");

    // User-defined `impl Convert[Feet, Meters]` must stay explicit.
    let user_convert_refused = with_header(
        r#"
struct Feet {
  value: f64
}

struct Meters {
  value: f64
}

impl Convert[Feet, Meters] {
  fn convert(a: take Feet) -> Meters { Meters(value: a.value * 0.3048) }
}

fn bad(f: Feet) -> Meters { f }

fn main() {
  _ = bad(Feet(value: 10.0))
}
"#
        .to_string(),
    );
    assert!(
        check(user_convert_refused.as_bytes()).is_err(),
        "user-defined impl Convert must not be implicit"
    );
}

#[derive(Debug)]
struct WrapCase {
    implicit_src: String,
    explicit_src: String,
}

/// Generates an enum with 2..=4 distinct payload types and a program exercising
/// implicit wrapping in returns, bindings, `mut` assignments, function args,
/// struct fields, and `if` arms, paired with the identical program using
/// explicit `Convert.convert(x)`.
fn wrap_case(g: &mut Gen) -> WrapCase {
    let pool: &[(&str, &str)] = &[
        ("i64", "42"),
        ("str", "\"abc\""),
        ("bool", "true"),
        ("u8", "7"),
        ("f64", "2.5"),
    ];
    let count = 2 + g.below(3); // 2..=4 distinct cases
    let mut chosen: Vec<usize> = Vec::with_capacity(count);
    while chosen.len() < count {
        let pick = g.below(pool.len());
        if !chosen.contains(&pick) {
            chosen.push(pick);
        }
    }
    let idx = g.below(count);
    let (ty, val) = pool[chosen[idx]];
    let other_idx = (idx + 1) % count;
    let (other_ty, other_val) = pool[chosen[other_idx]];

    let mut enum_def = String::from("enum E {\n");
    for (k, &p) in chosen.iter().enumerate() {
        enum_def.push_str(&format!("  c{k}: {}\n", pool[p].0));
    }
    enum_def.push_str("  empty\n}\n\n");

    let build = |wrap_x: &str, wrap_y: &str| {
        let src = format!(
            "{enum_def}\
             struct Boxed {{\n  v: E\n}}\n\n\
             fn ret(x: {ty}) -> E {{ {wrap_x} }}\n\
             fn take_e(v: E) -> E {{ v }}\n\
             fn branch(flag: bool, x: {ty}, y: {other_ty}) -> E {{\n  if flag {{ {wrap_x} }} else {{ {wrap_y} }}\n}}\n\n\
             fn main() <Console, Alloc> {{\n  \
               x: {ty} = {val}\n  \
               y: {other_ty} = {other_val}\n  \
               bound: E = {wrap_x}\n  \
               mut slot: E = .empty\n  \
               slot = {wrap_y}\n  \
               boxed = Boxed(v: {wrap_x})\n  \
               arg = take_e({wrap_y})\n  \
               print(\"{{ret(x)}}|{{bound}}|{{slot}}|{{boxed.v}}|{{arg}}|{{branch(true, x, y)}}|{{branch(false, x, y)}}\")\n\
             }}\n"
        );
        with_header(src)
    };

    WrapCase {
        implicit_src: build("x", "y"),
        explicit_src: build("Convert.convert(x)", "Convert.convert(y)"),
    }
}

/// For every generated enum with distinct payload types and no `without Convert`,
/// implicit wrapping produces the exact same output as `Convert.convert(x)`.
fn implicit_wrapping_matches_convert_for_generated_enums() {
    generate::check(2427, 20, wrap_case, |c| {
        let imp = lower(c.implicit_src.as_bytes())
            .unwrap_or_else(|e| panic!("implicit failed:\n{}\n{e:?}", c.implicit_src));
        let exp = lower(c.explicit_src.as_bytes())
            .unwrap_or_else(|e| panic!("explicit failed:\n{}\n{e:?}", c.explicit_src));
        let imp_out = scalar::run(&imp);
        let exp_out = scalar::run(&exp);
        assert_eq!(imp_out, exp_out);
        assert_eq!(imp_out.status, 0, "nonzero status:\n{}", c.implicit_src);
    });
}

fn without_discard_enum_binding_and_field_overwrite_are_refused() {
    let decls = r#"
struct Res {
  id: i64
}

without Copy for Res
without Discard for Res

enum MaybeRes {
  num: i64
  res: Res
}

struct Holder {
  slot: MaybeRes
}

fn consume(r: take MaybeRes) <Diverge> {
  loop {
    n = 1
  }
}

fn inspect(r: MaybeRes) {
  match r {
    .num(_) {}
    .res(_) {}
  }
}
"#;

    // 1. Undiscardable binding with implicitly wrapped payload must be refused.
    let implicit_binding = with_header(format!(
        "{decls}\nfn main() {{\n  x: MaybeRes = 42\n}}\n"
    ));
    let explicit_binding = with_header(format!(
        "{decls}\nfn main() {{\n  x: MaybeRes = .num(42)\n}}\n"
    ));
    let imp_err = check(implicit_binding.as_bytes()).expect_err("implicit binding must be refused");
    let exp_err = check(explicit_binding.as_bytes()).expect_err("explicit binding must be refused");
    assert!(
        imp_err[0].message.contains("dropped"),
        "expected drop error, got: {imp_err:?}"
    );
    assert_eq!(imp_err[0].message, exp_err[0].message);

    // 2. Overwriting an undiscardable struct field with an implicitly wrapped value must be refused.
    let implicit_field = with_header(format!(
        "{decls}\nfn main() <Diverge> {{\n  mut h = Holder(slot: .res(Res(id: 1)))\n  h.slot = 42\n  consume(take h.slot)\n}}\n"
    ));
    let explicit_field = with_header(format!(
        "{decls}\nfn main() <Diverge> {{\n  mut h = Holder(slot: .res(Res(id: 1)))\n  h.slot = .num(42)\n  consume(take h.slot)\n}}\n"
    ));
    let imp_err =
        check(implicit_field.as_bytes()).expect_err("implicit field overwrite must be refused");
    let exp_err =
        check(explicit_field.as_bytes()).expect_err("explicit field overwrite must be refused");
    assert!(
        imp_err[0].message.contains("dropped"),
        "expected drop error, got: {imp_err:?}"
    );
    assert_eq!(imp_err[0].message, exp_err[0].message);

    // 3. Reassigning a retaken undiscardable field with an implicitly wrapped value must still
    //    track the field as undiscardable if dropped at scope end.
    let implicit_retaken = with_header(format!(
        "{decls}\nfn main() <Diverge> {{\n  mut h = Holder(slot: .res(Res(id: 1)))\n  consume(take h.slot)\n  h.slot = 42\n}}\n"
    ));
    let retaken_err = check(implicit_retaken.as_bytes()).expect_err(
        "retaken field reassigned an implicitly wrapped MaybeRes must not be silently dropped",
    );
    assert!(
        retaken_err[0].message.contains("dropped"),
        "expected drop error, got: {retaken_err:?}"
    );

    // 4. Passing an implicitly wrapped temporary to a lent parameter must be refused when
    //    the enum is `without Discard`.
    let implicit_temp = with_header(format!("{decls}\nfn main() {{\n  inspect(42)\n}}\n"));
    let explicit_temp = with_header(format!("{decls}\nfn main() {{\n  inspect(.num(42))\n}}\n"));
    let imp_err = check(implicit_temp.as_bytes()).expect_err("implicit temp must be refused");
    let exp_err = check(explicit_temp.as_bytes()).expect_err("explicit temp must be refused");
    assert!(
        imp_err[0].message.contains("dropped"),
        "expected drop error, got: {imp_err:?}"
    );
    assert_eq!(imp_err[0].message, exp_err[0].message);
}

fn overwriting_task_in_enum_with_implicitly_wrapped_value_detaches_without_leak() {
    let make_program = |rounds: usize, body: &str| {
        format!(
            "use std.console (Console, print)\n\
             use std.task (Task, Tasks, spawn, test_scheduler)\n\n\
             enum MaybeTask {{\n  num: i64\n  job: Task[i64]\n}}\n\n\
             struct Holder {{\n  slot: MaybeTask\n}}\n\n\
             fn run() -> i64 <Diverge, Alloc> {{\n  \
               with test_scheduler(0)\n  \
               loop _ in 0..{rounds} {{\n{body}  }}\n  \
               1\n\
             }}\n\n\
             fn main() <Console, Diverge, Alloc> {{\n  \
               print(\"{{run()}}\")\n\
             }}\n"
        )
    };
    let measure = |src: &str| {
        let program = lower(src.as_bytes()).unwrap_or_else(|e| panic!("failed:\n{src}\n{e:?}"));
        assert_eq!(scalar::check(&program), Ok(()));
        let pp = scalar::passes(&program);
        let (outcome, requests) = scalar::run_counting(&pp, usize::MAX);
        assert_eq!(outcome.status, 0);
        assert_eq!(outcome.stdout, b"1\n");
        requests.iter().sum::<usize>()
    };

    // Overwriting a `mut` variable holding a Task in an enum with `42`.
    let var_body = "    mut x: MaybeTask = spawn { 1 }\n    x = 42\n";
    let few_var = measure(&make_program(5, var_body));
    let many_var = measure(&make_program(40, var_body));
    assert_eq!(few_var, many_var, "mut var overwrite must detach old Task");

    // Overwriting a struct field holding a Task in an enum with `42`.
    let field_body = "    mut h = Holder(slot: spawn { 1 })\n    h.slot = 42\n";
    let few_field = measure(&make_program(5, field_body));
    let many_field = measure(&make_program(40, field_body));
    assert_eq!(
        few_field, many_field,
        "struct field overwrite must detach old Task"
    );
}

fn non_copy_payload_implicit_wrapping_requires_take_and_refuses_use_after_move() {
    let decls = r#"
enum MaybeList {
  num: i64
  items: List[i32]
}

fn consume(v: take MaybeList) -> i64 {
  match v {
    .num(n) { n }
    .items(_) { 3 }
  }
}
"#;

    // Non-Copy payload (`List[i32]`) passed to `take MaybeList` requires `take`.
    let missing_take = with_header(format!(
        "{decls}\nfn main() <Alloc> {{\n  xs: List[i32] = [1, 2, 3]\n  _ = consume(xs)\n}}\n"
    ));
    let err = check(missing_take.as_bytes())
        .expect_err("non-Copy payload passed to `take MaybeList` must require `take`");
    assert!(
        err[0].message.contains("take"),
        "expected missing take error, got: {err:?}"
    );

    // Use-after-move of `xs` after `consume(take xs)` must be refused.
    let use_after_move = with_header(format!(
        "{decls}\nfn main() <Alloc> {{\n  xs: List[i32] = [1, 2, 3]\n  _ = consume(take xs)\n  _ = consume(take xs)\n}}\n"
    ));
    let err = check(use_after_move.as_bytes())
        .expect_err("using xs after `consume(take xs)` must be refused");
    assert!(
        err[0].message.contains("given away"),
        "expected use-after-move error, got: {err:?}"
    );

    // Valid move with `take xs`, plus Copy payload `n: i64` passed without `take` and still usable.
    let valid = format!(
        "{decls}\nfn main() <Console, Alloc> {{\n  xs: List[i32] = [1, 2, 3]\n  n: i64 = 10\n  a = consume(take xs)\n  b = consume(n)\n  print(\"{{a}}|{{b}}|{{n}}\")\n}}\n"
    );
    assert_eq!(run(&valid), "3|10|10\n");
}

