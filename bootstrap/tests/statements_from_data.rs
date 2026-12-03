//! Statements built from data: tuples (`P and Q`), enums (`P or Q` and
//! `Never`), and function types that name their parameters (`P gives Q` and
//! `for every x, P`), including `Sorted` of `knowledge/language/statements.md`.
//! Every proof is erased and appears in no executable.

use smith::{check, lower};

use crate::Test;
use crate::arith::{Condition, condition};
use crate::generate::{self, Gen};
use crate::numbers::{INTS, Int, with_header};

pub const ONCE: &[Test] = &[
    (
        "sorted_of_statements_compiles_and_ordered_gives_element_order_as_a_fact",
        sorted_of_statements_compiles_and_ordered_gives_element_order_as_a_fact,
    ),
    (
        "function_type_naming_parameters_matches_iff_result_with_names_put_in_is_that_statement",
        function_type_naming_parameters_matches_iff_result_with_names_put_in_is_that_statement,
    ),
    (
        "tuple_of_proofs_proves_both_and_is_erased",
        tuple_of_proofs_proves_both_and_is_erased,
    ),
    (
        "enum_of_proofs_proves_one_and_match_uses_each_case_and_gives_no_runtime_value",
        enum_of_proofs_proves_one_and_match_uses_each_case_and_gives_no_runtime_value,
    ),
    (
        "never_enum_with_no_case_proves_any_statement_and_cannot_be_made",
        never_enum_with_no_case_proves_any_statement_and_cannot_be_made,
    ),
    (
        "every_row_of_why_a_statement_is_a_type_compiles_and_is_erased",
        every_row_of_why_a_statement_is_a_type_compiles_and_is_erased,
    ),
    (
        "compound_proof_soundness_rejects_capture_shadowing_requires_recursion_and_scope_leaks",
        compound_proof_soundness_rejects_capture_shadowing_requires_recursion_and_scope_leaks,
    ),
    (
        "proof_match_refuses_non_name_scrutinee_runtime_values_effects_mutation_return_and_missing_arms",
        proof_match_refuses_non_name_scrutinee_runtime_values_effects_mutation_return_and_missing_arms,
    ),
];

fn accepted(source: &str) -> bool {
    check(source.as_bytes()).is_ok()
}

fn lowered(source: &str) -> smith::scalar::Program {
    lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"))
}

fn room(g: &mut Gen) -> Int {
    let wide: Vec<Int> = INTS
        .iter()
        .filter(|t| t.signed && (16..=32).contains(&t.bits))
        .copied()
        .collect();
    *g.pick(&wide)
}

/// `Sorted` of `knowledge/language/statements.md` compiles, calling
/// `s.ordered(i, j, p)` gives `s.xs[i] <= s.xs[j]` as a fact, mutating `xs`
/// is refused, and `ordered` is erased from the executable.
fn sorted_of_statements_compiles_and_ordered_gives_element_order_as_a_fact() {
    let with_sorted = with_header(
        "struct Sorted {
  xs: List[Byte]
  ordered: fn(i: Nat, j: Nat, p: i < j and j < xs.size) -> xs[i] <= xs[j]
}

fn diff(s: Sorted, i: Nat, j: Nat, p: i < j and j < s.xs.size) -> Byte {
  s.ordered(i, j, p)
  s.xs[j] - s.xs[i]
}

fn diff_bound(s: Sorted, i: Nat, j: Nat, p: i < j and j < s.xs.size) -> Byte {
  ordered = s.ordered
  q = ordered(i, j, p)
  s.xs[j] - s.xs[i]
}

fn single(x: Byte) -> Sorted <Alloc> {
  xs: List[Byte] = [x]
  Sorted(
    xs: xs,
    ordered: fn(i: Nat, j: Nat, p: i < j and j < xs.size) -> xs[i] <= xs[j] { arith },
  )
}

fn main() <Console, Alloc> {
  s = single(5)
  print(\"{s.xs.size}\")
}
"
        .to_string(),
    );
    let bare = with_header(
        "struct Sorted {
  xs: List[Byte]
}

fn single(x: Byte) -> Sorted <Alloc> {
  xs: List[Byte] = [x]
  Sorted(xs: xs)
}

fn main() <Console, Alloc> {
  s = single(5)
  print(\"{s.xs.size}\")
}
"
        .to_string(),
    );
    assert_eq!(lowered(&with_sorted), lowered(&bare));

    // Without calling `ordered`, `s.xs[j] - s.xs[i]` cannot be proven to fit.
    let without_call = with_header(
        "struct Sorted {
  xs: List[Byte]
  ordered: fn(i: Nat, j: Nat, p: i < j and j < xs.size) -> xs[i] <= xs[j]
}

fn diff(s: Sorted, i: Nat, j: Nat, p: i < j and j < s.xs.size) -> Byte {
  s.xs[j] - s.xs[i]
}

fn main() <Console, Alloc> {
  s = Sorted(
    xs: [1],
    ordered: fn(i: Nat, j: Nat, p: i < j and j < [1].size) -> [1][i] <= [1][j] { arith },
  )
  match check(0 < 1 and 1 < s.xs.size) {
    .some(p) { print(\"{diff(s, 0, 1, p)}\") }
    .none { print(\"0\") }
  }
}
"
        .to_string(),
    );
    assert!(!accepted(&without_call));

    // Assigning `s.xs` on a `mut` `Sorted` is refused because `ordered` names `xs`.
    let assign_xs = with_header(
        "struct Sorted {
  xs: List[Byte]
  ordered: fn(i: Nat, j: Nat, p: i < j and j < xs.size) -> xs[i] <= xs[j]
}

fn break_it(s: Sorted) -> Sorted <Alloc> {
  mut t = s
  t.xs = [2, 1]
  t
}

fn main() <Console, Alloc> {
  xs: List[Byte] = [1]
  s = Sorted(
    xs: xs,
    ordered: fn(i: Nat, j: Nat, p: i < j and j < xs.size) -> xs[i] <= xs[j] { arith },
  )
  t = break_it(s)
  print(\"{t.xs.size}\")
}
"
        .to_string(),
    );
    assert!(!accepted(&assign_xs));
}

/// For every function type whose result is a statement naming its parameters,
/// a function is a value of it iff its result with the names put in is that
/// statement, a call gives the caller the statement for its arguments, and the
/// proof is erased.
fn function_type_naming_parameters_matches_iff_result_with_names_put_in_is_that_statement() {
    generate::check(5621, 24, |g| {
        let ty = room(g);
        let (cond, _): Condition = condition(g, 1, true);
        let (other, _): Condition = condition(g, 1, true);
        (ty.name, cond, other)
    }, |(t, cond, other)| {
        let renamed_ab = cond.replace('x', "a").replace('y', "b");
        let other_ab = other.replace('x', "a").replace('y', "b");
        let swapped_xy = cond.replace('x', "tmp").replace('y', "x").replace("tmp", "y");

        // Matching function (with renamed parameters a, b) is accepted, and
        // calling it gives the caller the statement with its arguments put in.
        let good = with_header(format!(
            "fn prove_it(a: {t}, b: {t}, q: {renamed_ab}) -> {renamed_ab} {{ q }}

fn needs(x: {t}, y: {t}) -> {t}
  requires {cond}
{{ x }}

fn use_fn(x: {t}, y: {t}, f: fn(x: {t}, y: {t}, p: {cond}) -> {cond}) -> {t} {{
  match check({swapped_xy}) {{
    .some(p) {{
      f(y, x, p)
      needs(y, x)
    }}
    .none {{ 0 }}
  }}
}}

fn main() <Console, Alloc> {{
  print(\"{{use_fn(1, 2, prove_it)}}\")
}}
"
        ));
        let bare = with_header(format!(
            "fn needs(x: {t}, y: {t}) -> {t} {{ x }}

fn use_fn(x: {t}, y: {t}) -> {t} {{
  if {swapped_xy} {{
    needs(y, x)
  }} else {{ 0 }}
}}

fn main() <Console, Alloc> {{
  print(\"{{use_fn(1, 2)}}\")
}}
"
        ));
        assert_eq!(lowered(&good), lowered(&bare), "for\n{good}");

        // A function with a different result statement is refused when the two
        // statements are syntactically distinct.
        if other != cond {
            let bad = with_header(format!(
                "fn wrong(a: {t}, b: {t}, q: {renamed_ab}) -> {other_ab} {{ arith }}

fn use_fn(x: {t}, y: {t}, f: fn(x: {t}, y: {t}, p: {cond}) -> {cond}) -> {t} {{ x }}

fn main() <Console, Alloc> {{
  print(\"{{use_fn(1, 2, wrong)}}\")
}}
"
            ));
            assert!(!accepted(&bad), "expected refusal for\n{bad}");
        }
    });
}

/// For every two statements, a tuple of proofs of each is a proof of both,
/// gives both statements as facts, and is erased from the executable.
fn tuple_of_proofs_proves_both_and_is_erased() {
    generate::check(5622, 24, |g| {
        let ty = room(g);
        let (p, _): Condition = condition(g, 1, true);
        let (q, _): Condition = condition(g, 1, true);
        (ty.name, p, q)
    }, |(t, p, q)| {
        let with_tuple = with_header(format!(
            "fn need_p(x: {t}, y: {t}, a: {p}) -> {t} {{ x }}
fn need_q(x: {t}, y: {t}, b: {q}) -> {t} {{ y }}

fn take_both(x: {t}, y: {t}, pair: ({p}, {q})) -> {t} {{
  (a, b) = pair
  _ = need_p(x, y, a)
  need_q(x, y, b)
}}

fn caller(x: {t}, y: {t}) -> {t} {{
  match check({p}) {{
    .some(a) {{
      match check({q}) {{
        .some(b) {{ take_both(x, y, (a, b)) }}
        .none {{ 0 }}
      }}
    }}
    .none {{ 0 }}
  }}
}}

fn main() <Console, Alloc> {{
  print(\"{{caller(1, 2)}}\")
}}
"
        ));
        let bare = with_header(format!(
            "fn need_p(x: {t}, y: {t}) -> {t} {{ x }}
fn need_q(x: {t}, y: {t}) -> {t} {{ y }}

fn take_both(x: {t}, y: {t}) -> {t} {{
  _ = need_p(x, y)
  need_q(x, y)
}}

fn caller(x: {t}, y: {t}) -> {t} {{
  if {p} {{
    if {q} {{ take_both(x, y) }} else {{ 0 }}
  }} else {{ 0 }}
}}

fn main() <Console, Alloc> {{
  print(\"{{caller(1, 2)}}\")
}}
"
        ));
        assert_eq!(lowered(&with_tuple), lowered(&bare), "for\n{with_tuple}");
    });
}

/// For every two statements, an enum with a case for each is a proof of one,
/// a `match` on it may use each case's statement in its arm and gives no value
/// that reaches the executable, and the enum is erased.
fn enum_of_proofs_proves_one_and_match_uses_each_case_and_gives_no_runtime_value() {
    generate::check(5623, 20, |g| {
        let a = g.below(10) as i32;
        let b = a + 1 + g.below(10) as i32;
        (a, b)
    }, |(a, b)| {
        // `Either[x < a, x < b]` where `a < b`: in both arms `x < b` holds.
        let with_enum = with_header(format!(
            "enum Either[P, Q] {{
  left: P
  right: Q
}}

fn widen(x: i32, e: Either[x < {a}, x < {b}]) -> x < {b} {{
  match e {{
    .left(p) {{ arith }}
    .right(q) {{ q }}
  }}
}}

fn use_it(x: i32, e: Either[x < {a}, x < {b}]) -> i32 {{
  r = widen(x, e)
  if x < {b} {{ x }} else {{ 0 }}
}}

fn caller(x: i32) -> i32 {{
  match check(x < {a}) {{
    .some(p) {{ use_it(x, .left(p)) }}
    .none {{
      match check(x < {b}) {{
        .some(q) {{ use_it(x, .right(q)) }}
        .none {{ 0 }}
      }}
    }}
  }}
}}

fn main() <Console, Alloc> {{
  print(\"{{caller(1)}}\")
}}
"
        ));
        let bare = with_header(format!(
            "fn use_it(x: i32) -> i32 {{
  if x < {b} {{ x }} else {{ 0 }}
}}

fn caller(x: i32) -> i32 {{
  if x < {a} {{ use_it(x) }} else {{
    if x < {b} {{ use_it(x) }} else {{ 0 }}
  }}
}}

fn main() <Console, Alloc> {{
  print(\"{{caller(1)}}\")
}}
"
        ));
        assert_eq!(lowered(&with_enum), lowered(&bare), "for\n{with_enum}");

        // A `match` on a proof enum that tries to pick a runtime value is refused.
        let picks_value = with_header(format!(
            "enum Either[P, Q] {{
  left: P
  right: Q
}}

fn bad(x: i32, e: Either[x < {a}, x < {b}]) -> i32 {{
  match e {{
    .left(p) {{ 1 }}
    .right(q) {{ 2 }}
  }}
}}

fn main() <Console, Alloc> {{
  match check(0 < {a}) {{
    .some(p) {{ print(\"{{bad(0, .left(p))}}\") }}
    .none {{ print(\"0\") }}
  }}
}}
"
        ));
        assert!(!accepted(&picks_value), "expected refusal for\n{picks_value}");
    });
}

/// A value of an enum with no case (`Never`) is accepted wherever any
/// statement is owed, no such value can be made, and it is erased.
fn never_enum_with_no_case_proves_any_statement_and_cannot_be_made() {
    let with_never = with_header(
        "enum Never {}

struct Cursor[size: Nat] {
  at: Nat
  inside: at <= size
}

enum Either[P, Q] {
  left: P
  right: Q
}

fn needs_pos(x: Nat, p: x > 0) -> Nat { x }

fn absurd_bool(x: i32, n: Never) -> x > 10 { n }

fn absurd_tuple(x: i32, n: Never) -> (x > 10, x < 0) { (n, n) }

fn absurd_enum(x: i32, n: Never) -> Either[x > 10, x < 0] { .left(n) }

fn absurd_match(x: i32, n: Never) -> x > 10 {
  match n {}
}

fn use_never(n: Never) -> Nat {
  c = Cursor[10](at: 11, inside: n)
  _ = needs_pos(0, n)
  c.at
}

fn main() <Console, Alloc> {
  print(\"{1}\")
}
"
        .to_string(),
    );
    let bare = with_header(
        "fn main() <Console, Alloc> {
  print(\"{1}\")
}
"
        .to_string(),
    );
    assert_eq!(lowered(&with_never), lowered(&bare));

    // No value of `Never` can be made.
    let make_never = with_header(
        "enum Never {}

fn bad() -> Never { .anything }

fn main() <Console, Alloc> {
  _ = bad()
  print(\"{1}\")
}
"
        .to_string(),
    );
    assert!(!accepted(&make_never));
}

/// Every row of the table "Why a statement is a type" in
/// `knowledge/language/statements.md` compiles, is used, and is erased.
fn every_row_of_why_a_statement_is_a_type_compiles_and_is_erased() {
    let program = with_header(
        "enum Either[P, Q] {
  left: P
  right: Q
}

enum Never {}

struct Positive {
  x: i32
  ok: x > 0
}

// 1. `e` is true (arith and check)
fn row_bool(x: i32, p: x > 0) -> i32 { x }

// 2. P and Q (tuple of proofs)
fn row_and(x: i32, y: i32, both: (x > 0, y > 0)) -> i32 {
  (p, q) = both
  _ = row_bool(x, p)
  row_bool(y, q)
}

// 3. P or Q (enum of proofs + match)
fn row_or(x: i32, either: Either[x > 5, x > 0]) -> x > 0 {
  match either {
    .left(p) { arith }
    .right(q) { q }
  }
}

// 4. P gives Q (function type from P to Q)
fn row_gives(x: i32, p: x > 5, imp: fn(p: x > 5) -> x > 0) -> i32 {
  q = imp(p)
  row_bool(x, q)
}

// 5. For every x, P (function type naming its parameter)
fn step_up(x: i32, p: x > 5) -> x > 0 { arith }
fn row_forall(n: i32, p: n > 5, f: fn(x: i32, q: x > 5) -> x > 0) -> i32 {
  q = f(n, p)
  row_bool(n, q)
}

// 6. There is an x with P (struct with value and proof)
fn row_exists(p: Positive) -> i32 {
  row_bool(p.x, arith)
}

// 7. Never (enum with no case)
fn row_never(x: i32, n: Never) -> x > 10 { n }

fn run(n: i32) -> i32 {
  match check(n > 5) {
    .some(p) {
      q = row_or(n, .left(p))
      _ = row_and(n, n, (q, q))
      _ = row_gives(n, p, fn(r: n > 5) -> n > 0 { arith })
      _ = row_forall(n, p, step_up)
      row_exists(Positive(x: n))
    }
    .none { 0 }
  }
}

fn main() <Console, Alloc> {
  print(\"{run(6)}\")
}
"
        .to_string(),
    );
    let bare = with_header(
        "struct Positive {
  x: i32
}

fn row_bool(x: i32) -> i32 { x }

fn row_and(x: i32, y: i32) -> i32 {
  _ = row_bool(x)
  row_bool(y)
}

fn row_gives(x: i32) -> i32 {
  row_bool(x)
}

fn row_forall(n: i32) -> i32 {
  row_bool(n)
}

fn row_exists(p: Positive) -> i32 {
  row_bool(p.x)
}

fn run(n: i32) -> i32 {
  if n > 5 {
    _ = row_and(n, n)
    _ = row_gives(n)
    _ = row_forall(n)
    row_exists(Positive(x: n))
  } else {
    0
  }
}

fn main() <Console, Alloc> {
  print(\"{run(6)}\")
}
"
        .to_string(),
    );
    assert_eq!(lowered(&program), lowered(&bare));
}

/// Soundness regressions: variable capture in substitution, nested `Prop::Fn`
/// binder collision, lambda parameter shadowing outer free variables,
/// `requires` preconditions on proof function values, non-decreasing recursive
/// `Never` / compound proofs, and `body.props` leaking out of lexical scopes
/// must all be refused.
fn compound_proof_soundness_rejects_capture_shadowing_requires_recursion_and_scope_leaks() {
    // 1. Variable capture in `subst_prop`: `x` substituted with `i` must not
    // be captured by `fn(i: i32) -> x == i`.
    let capture = with_header(
        "fn exploit(x: i32, f: fn(i: i32) -> x == i) -> i32 {
  f(x + 1)
  10 / (x - x)
}

fn trigger(i: i32) -> i32 {
  exploit(i, fn(i: i32) -> i == i { arith })
}

fn main() <Console, Alloc> {
  print(\"{trigger(1)}\")
}
"
        .to_string(),
    );
    assert!(!accepted(&capture), "variable capture must be refused");

    // 2. Nested `Prop::Fn` binder collision in `props_eq`:
    // `fn(x: i32) -> fn(y: i32) -> y == y` must not match
    // `fn(u: i32) -> fn(v: i32) -> u == v`.
    let nested_collision = with_header(
        "fn inner(x: i32) -> fn(y: i32) -> y == y {
  fn(y: i32) -> y == y { arith }
}

fn take_nested(f: fn(u: i32) -> fn(v: i32) -> u == v) -> i32 {
  g = f(1)
  g(2)
  10 / (1 - 1)
}

fn main() <Console, Alloc> {
  print(\"{take_nested(inner)}\")
}
"
        .to_string(),
    );
    assert!(
        !accepted(&nested_collision),
        "nested binder collision must be refused"
    );

    // 3. Lambda parameter shadowing an outer free variable in `check_proof_lambda`:
    // `fn(y: i32) { arith }` must not satisfy `fn(x: i32) -> x == y`, and the
    // diagnostic must not expose synthetic `@outer` / `$cap` names.
    let lambda_shadow = with_header(
        "fn take_all_eq(y: i32, f: fn(x: i32) -> x == y) -> i32 {
  f(y + 1)
  10 / (y - y)
}

fn trigger(y: i32) -> i32 {
  take_all_eq(y, fn(y: i32) { arith })
}

fn main() <Console, Alloc> {
  print(\"{trigger(1)}\")
}
"
        .to_string(),
    );
    let shadow_errs = check(lambda_shadow.as_bytes()).expect_err("lambda shadowing must be refused");
    for err in &shadow_errs {
        assert!(
            !err.message.contains("@outer") && !err.message.contains("$cap"),
            "diagnostic leaked synthetic name: {}",
            err.message
        );
    }

    // 4a. `Defs::fn_prop` must not drop `requires` preconditions.
    let dropped_requires = with_header(
        "fn fake(x: i32) -> x > 0
  requires x > 0
{ arith }

fn take_all_pos(f: fn(z: i32) -> z > 0) -> i32 {
  f(0)
  10 / 0
}

fn main() <Console, Alloc> {
  print(\"{take_all_pos(fake)}\")
}
"
        .to_string(),
    );
    assert!(
        !accepted(&dropped_requires),
        "proof function with `requires` must not satisfy unconditional fn type"
    );

    // 4b. Direct call to a proof function with `requires` must not assume its
    // result before checking its `requires`.
    let forge_requires = with_header(
        "fn fake(x: i32) -> x > 0
  requires x > 0
{ arith }

fn forge(x: i32) -> i32 {
  _ = fake(x)
  10 / x
}

fn main() <Console, Alloc> {
  print(\"{forge(0)}\")
}
"
        .to_string(),
    );
    assert!(
        !accepted(&forge_requires),
        "direct proof call must not prove its own `requires` from its result"
    );

    // 5a. Recursive `Never` with non-decreasing `decreases` must be refused.
    let non_decreasing_never = with_header(
        "enum Never {}

fn loop_never(n: Nat) -> Never
  decreases n
{
  loop_never(n)
}

fn bad() -> i32 {
  n = loop_never(1)
  p: 0 > 0 = n
  10 / 0
}

fn main() <Console, Alloc> {
  print(\"{bad()}\")
}
"
        .to_string(),
    );
    assert!(
        !accepted(&non_decreasing_never),
        "non-decreasing recursive Never must be refused"
    );

    // 5b. Recursive `Never` without `decreases` must be refused.
    let no_decreases_never = with_header(
        "enum Never {}

fn loop_never(n: Nat) -> Never {
  loop_never(n)
}

fn main() <Console, Alloc> {
  print(\"{1}\")
}
"
        .to_string(),
    );
    assert!(
        !accepted(&no_decreases_never),
        "recursive Never without decreases must be refused"
    );

    // 5c. Recursive compound proof must not assume its own contradictory result
    // before checking `decreases`.
    let self_proving_decreases = with_header(
        "fn loop_bad(n: Nat) -> (n < n, n < n)
  decreases n
{
  loop_bad(n)
}

fn main() <Console, Alloc> {
  print(\"{1}\")
}
"
        .to_string(),
    );
    assert!(
        !accepted(&self_proving_decreases),
        "recursive proof call must not prove its own `decreases` from its result"
    );

    // 6. `body.props` must not leak out of a `match check(...)` arm into `.none`.
    let scope_leak = with_header(
        "fn take_pair(x: i32, pair: (x > 0, x > 0)) -> i32 {
  10 / x
}

fn bad(x: i32) -> i32 {
  match check(x > 0) {
    .some(p) { 0 }
    .none { take_pair(x, (p, p)) }
  }
}

fn main() <Console, Alloc> {
  print(\"{bad(0)}\")
}
"
        .to_string(),
    );
    assert!(
        !accepted(&scope_leak),
        "proof bound in .some(p) must not leak into .none"
    );
}

/// Proof `match` refuses non-name proof scrutinees returning runtime values,
/// effectful calls, `mut` assignments, `return`, and non-exhaustive arms —
/// cleanly with diagnostics and no compiler panic.
fn proof_match_refuses_non_name_scrutinee_runtime_values_effects_mutation_return_and_missing_arms() {
    // 7. Non-name scrutinee (`make_either(x, p)`) returning a runtime value.
    let non_name_scrutinee = with_header(
        "enum Either[P, Q] {
  left: P
  right: Q
}

fn make_either(x: i32, p: x > 0) -> Either[x > 0, x < 0] {
  .left(p)
}

fn bad(x: i32, p: x > 0) -> i32 {
  match make_either(x, p) {
    .left(a) { 1 }
    .right(b) { 2 }
  }
}

fn main() <Console, Alloc> {
  match check(1 > 0) {
    .some(p) { print(\"{bad(1, p)}\") }
    .none { print(\"0\") }
  }
}
"
        .to_string(),
    );
    assert!(
        !accepted(&non_name_scrutinee),
        "proof match on call returning runtime value must be refused"
    );

    // 8a. Effectful call (`print`) inside a proof `match` arm must be refused
    // cleanly without panicking.
    let effectful_arm = with_header(
        "enum Either[P, Q] {
  left: P
  right: Q
}

fn bad(x: i32, e: Either[x > 5, x > 0]) <Console, Alloc> {
  match e {
    .left(p) {
      print(\"leaked\")
      p
    }
    .right(q) { q }
  }
}

fn main() <Console, Alloc> {
  match check(6 > 5) {
    .some(p) { bad(6, .left(p)) }
    .none {}
  }
}
"
        .to_string(),
    );
    assert!(
        !accepted(&effectful_arm),
        "effectful call in proof match arm must be refused"
    );

    // 8b. `mut` assignment inside a proof `match` arm must be refused.
    let mut_assign_arm = with_header(
        "enum Either[P, Q] {
  left: P
  right: Q
}

fn bad(x: i32, e: Either[x > 5, x > 0]) -> i32 {
  mut out = 0
  match e {
    .left(p) {
      out = 1
      p
    }
    .right(q) { q }
  }
  out
}

fn main() <Console, Alloc> {
  match check(6 > 5) {
    .some(p) { print(\"{bad(6, .left(p))}\") }
    .none { print(\"0\") }
  }
}
"
        .to_string(),
    );
    assert!(
        !accepted(&mut_assign_arm),
        "mut assignment in proof match arm must be refused"
    );

    // 8c. `return` inside a proof `match` arm must be refused.
    let return_arm = with_header(
        "enum Either[P, Q] {
  left: P
  right: Q
}

fn bad(x: i32, e: Either[x > 5, x > 0]) -> i32 {
  match e {
    .left(p) { return 1 }
    .right(q) { return 2 }
  }
  0
}

fn main() <Console, Alloc> {
  match check(6 > 5) {
    .some(p) { print(\"{bad(6, .left(p))}\") }
    .none { print(\"0\") }
  }
}
"
        .to_string(),
    );
    assert!(
        !accepted(&return_arm),
        "return in proof match arm must be refused"
    );

    // 8d. Non-exhaustive proof `match` (missing `.right`) must be refused.
    let missing_arm = with_header(
        "enum Either[P, Q] {
  left: P
  right: Q
}

fn bad(x: i32, e: Either[x > 5, x > 0]) -> x > 0 {
  match e {
    .left(p) { arith }
  }
}

fn main() <Console, Alloc> {
  print(\"{1}\")
}
"
        .to_string(),
    );
    assert!(
        !accepted(&missing_arm),
        "non-exhaustive proof match must be refused"
    );
}
