//! Trait `impl` blocks on structs holding `fn` fields (`Filter[I, T]`,
//! `Map[I, T, U]`, nested `Map[Filter[I, T], T, U]`), including `Iterate` with
//! `loop x in ...` and `break`/`return`, zero-allocation/inlined lowering,
//! `Call` and user traits (including `take`, `mut`, returning the struct,
//! method type parameters, and specialization), ownership and effect soundness,
//! and evaluator vs native target parity.

use smith::scalar::{self, Op};
use smith::target::Target;
use smith::{check, compile, lower};

use crate::Test;
use crate::targets::{fingerprinting, record, run, runnable};

pub const ONCE: &[Test] = &[
    (
        "impl_iterate_on_filter_and_nested_map_filter",
        impl_iterate_on_filter_and_nested_map_filter,
    ),
    (
        "impl_iterate_on_fn_field_struct_inlines_with_zero_alloc_or_calls",
        impl_iterate_on_fn_field_struct_inlines_with_zero_alloc_or_calls,
    ),
    (
        "impl_call_and_user_traits_on_fn_field_structs",
        impl_call_and_user_traits_on_fn_field_structs,
    ),
    (
        "impl_on_fn_field_structs_ownership_and_effects_refusals",
        impl_on_fn_field_structs_ownership_and_effects_refusals,
    ),
];

pub const MACHINE: &[Test] = &[(
    "impl_on_fn_field_structs_native_matches_evaluator",
    impl_on_fn_field_structs_native_matches_evaluator,
)];

fn eval_stdout(source: &str) -> Vec<u8> {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    scalar::run(&program).stdout
}

const ITERATE_COMBINATORS_PROGRAM: &str = r#"use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.list (copy)

struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

impl[I: Iterate[I, T], T] Iterate[Filter[I, T], T] {
  fn each(c: Filter[I, T], body: fn(T) -> Flow) -> Flow {
    loop v in c.inner {
      if c.pred(v) {
        try body(v)
      }
    }
    .go
  }
}

fn filter[I: Iterate[I, T], T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

struct Map[I, T, U] {
  inner: I
  f: fn(T) -> U
}

impl[I: Iterate[I, T], T, U: Discard] Iterate[Map[I, T, U], U] {
  fn each(c: Map[I, T, U], body: fn(U) -> Flow) -> Flow {
    loop v in c.inner {
      try body(c.f(v))
    }
    .go
  }
}

fn map[I: Iterate[I, T], T, U](inner: take I, f: fn(T) -> U) -> Map[I, T, U] {
  Map(inner: inner, f: f)
}

fn is_positive(x: i64) -> bool { x > 0 }

fn first_over(xs: take List[i64], limit: i64, scale: i64) -> i64 {
  loop y in (map(filter(take xs) { x -> x > limit }) { x -> wrapping_mul(x, scale) }) {
    if y > 10 {
      return y
    }
  }
  0
}

fn sum_until_break(xs: take List[i64], cap: i64) -> i64 {
  mut total: i64 = 0
  loop y in (map(filter(take xs) { x -> x > 0 }) { x -> wrapping_mul(x, 2) }) {
    if y >= cap { break }
    total = wrapping_add(total, y)
  }
  total
}

fn main() <Console, Alloc> {
  xs: List[i64] = [-3, -1, 0, 2, 4, 6, 9]
  limit: i64 = 2
  scale: i64 = 3
  owned: List[i64] = [10, 20, 30]
  bound = fn(x: i64) -> bool { x >= 4 }

  // 1. Direct Filter with non-capturing lambda
  mut s1: i64 = 0
  loop v in (filter(copy(xs)) { x -> x > 0 }) {
    s1 = wrapping_add(s1, v)
  }

  // 2. Nested Map[Filter[List[i64], i64], i64, i64] with Copy captures
  mut s2: i64 = 0
  loop y in (map(filter(copy(xs)) { x -> x > limit }) { x -> wrapping_mul(x, scale) }) {
    s2 = wrapping_add(s2, y)
  }

  // 3. Filter capturing an owned non-Copy List, looped over twice (lent to each)
  f_owned = filter(copy(xs)) { x -> x > owned.size }
  mut s3: i64 = 0
  loop v in f_owned { s3 = wrapping_add(s3, v) }
  loop v in f_owned { s3 = wrapping_add(s3, v) }

  // 4. Filter with named function and bound lambda
  mut s4: i64 = 0
  loop v in filter(copy(xs), is_positive) { s4 = wrapping_add(s4, v) }
  mut s5: i64 = 0
  loop v in filter(copy(xs), bound) { s5 = wrapping_add(s5, v) }

  // 5. Early return and break inside nested Map[Filter[...]]
  r = first_over(copy(xs), 2, 3)
  b = sum_until_break(take xs, 12)

  print("{s1} {s2} {s3} {s4} {s5} {r} {b}")
}
"#;

/// `impl[I: Iterate[I, T], T] Iterate[Filter[I, T], T]` and nested
/// `Map[Filter[I, T], T, U]` work in `loop x in ...` with distinct lambdas,
/// `Copy` and owned captures, named/bound functions, and `break`/`return`.
fn impl_iterate_on_filter_and_nested_map_filter() {
    // xs = [-3, -1, 0, 2, 4, 6, 9]
    // s1: positives = 2+4+6+9 = 21
    // s2: > 2 => [4,6,9], *3 => [12,18,27], sum = 57
    // s3: > 3 => [4,6,9], sum=19, looped twice => 38
    // s4: is_positive => 21
    // s5: >= 4 => 4+6+9 = 19
    // r: > 2 => [4,6,9], *3 => [12,18,27], first > 10 => 12
    // b: > 0 => [2,4,6,9], *2 => [4,8,12,18], break at >= 12 => 4+8 = 12
    assert_eq!(
        eval_stdout(ITERATE_COMBINATORS_PROGRAM),
        b"21 57 38 21 19 12 12\n"
    );
}

/// Pure `loop x in map(filter(Countdown(from: 6)) { ... }) { ... }` inlines
/// `c.pred(v)` and `c.f(v)` completely with zero heap allocations and zero
/// calls inside `sum_filtered`.
fn impl_iterate_on_fn_field_struct_inlines_with_zero_alloc_or_calls() {
    let source = r#"use std.int (wrapping_add, wrapping_mul)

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

struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

impl[I: Iterate[I, T], T] Iterate[Filter[I, T], T] {
  fn each(c: Filter[I, T], body: fn(T) -> Flow) -> Flow {
    loop v in c.inner {
      if c.pred(v) {
        try body(v)
      }
    }
    .go
  }
}

fn filter[I: Iterate[I, T], T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

struct Map[I, T, U] {
  inner: I
  f: fn(T) -> U
}

impl[I: Iterate[I, T], T, U: Discard] Iterate[Map[I, T, U], U] {
  fn each(c: Map[I, T, U], body: fn(U) -> Flow) -> Flow {
    loop v in c.inner {
      try body(c.f(v))
    }
    .go
  }
}

fn map[I: Iterate[I, T], T, U](inner: take I, f: fn(T) -> U) -> Map[I, T, U] {
  Map(inner: inner, f: f)
}

fn sum_filtered(n: i64, limit: i64) -> i64 {
  mut acc: i64 = 0
  loop y in (map(filter(Countdown(from: n)) { x -> x > limit }) { x -> wrapping_mul(x, 2) }) {
    acc = wrapping_add(acc, y)
  }
  acc
}

fn main() {
  _ = sum_filtered(6, 2)
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let sum_fn = program
        .functions
        .iter()
        .find(|f| f.name.contains("sum_filtered"))
        .expect("sum_filtered lowered");
    for block in &sum_fn.blocks {
        for inst in &block.instructions {
            assert!(
                !matches!(inst.op, Op::System { .. }),
                "expected zero heap allocations in sum_filtered, found {:?} in {}",
                inst.op,
                sum_fn.name
            );
            // Any direct call to `filter`/`map` constructors is fine; `each`,
            // `c.pred`, and `c.f` are inlined with zero calls.
            if let Op::Call { function, .. } = &inst.op {
                let callee = &program.functions[*function].name;
                assert!(
                    !callee.contains("each") && !callee.contains("pred") && !callee.contains("env"),
                    "expected `each` and stored functions to be inlined, found call to `{callee}`"
                );
            }
        }
    }
    assert_eq!(scalar::run(&program).status, 0);
}

/// `Call`, user traits (with `take`, `mut`, returning the fn-field struct,
/// method type parameters, and specialization), and direct impls on nested
/// fn-field structs all dispatch and lower cleanly.
fn impl_call_and_user_traits_on_fn_field_structs() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)

struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

fn filter[I, T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

impl[I, T] Call[Filter[I, T], T, bool] {
  fn call(f: Filter[I, T], arg: T) -> bool {
    f.pred(arg)
  }
}

trait Tag[X] {
  fn tag(x: X) -> str
}

impl[X] Tag[X] {
  fn tag(x: X) -> str { "generic" }
}

impl[I, T] Tag[Filter[I, T]] {
  fn tag(x: Filter[I, T]) -> str { "filter" }
}

trait Transform[C] {
  fn pass(c: take C) -> C
  fn bump(c: mut C, delta: i64)
  fn apply_with[F: Call[F, bool, i64]](c: C, x: i64, g: F) -> i64
}

struct Toggle {
  bonus: i64
}

impl Call[Toggle, bool, i64] {
  fn call(f: Toggle, arg: bool) -> i64 {
    if arg { f.bonus } else { 0 }
  }
}

impl Transform[Filter[i64, i64]] {
  fn pass(c: take Filter[i64, i64]) -> Filter[i64, i64] {
    c
  }
  fn bump(c: mut Filter[i64, i64], delta: i64) {
    c.inner = wrapping_add(c.inner, delta)
  }
  fn apply_with[F: Call[F, bool, i64]](c: Filter[i64, i64], x: i64, g: F) -> i64 {
    g(c.pred(x))
  }
}

fn describe[X: Tag](x: X) -> str { tag(x) }

fn main() <Console, Alloc> {
  limit: i64 = 3
  owned: List[i64] = [1, 2]
  mut f = filter(10) { x: i64 -> x > limit }
  t1 = describe(f)
  t2 = describe(42)
  c1 = f(5)
  c2 = f(2)
  bump(mut f, 7)
  a = apply_with(f, 5, Toggle(bonus: 99))
  f2 = pass(f)
  f_owned = filter(20) { x: i64 -> x > owned.size }
  f_moved = pass(take f_owned)
  print("{t1} {t2} {c1} {c2} {f2.inner} {f2(4)} {a} {f_moved.inner} {f_moved(3)}")
}
"#;
    assert_eq!(
        eval_stdout(source),
        b"filter generic true false 17 true 99 20 true\n"
    );
}

/// Ownership (non-`Copy` closures, use-after-move, lent captures, `mut`
/// captures, `without Discard`), effects (unlisted effect in stored lambda),
/// duplicate impls, and signature mismatches are all enforced on `impl`s of
/// fn-field structs.
fn impl_on_fn_field_structs_ownership_and_effects_refusals() {
    let head = r#"struct Filter[I, T] {
  inner: I
  pred: fn(T) -> bool
}

impl[I: Iterate[I, T], T] Iterate[Filter[I, T], T] {
  fn each(c: Filter[I, T], body: fn(T) -> Flow) -> Flow {
    loop v in c.inner {
      if c.pred(v) {
        try body(v)
      }
    }
    .go
  }
}

fn filter[I, T](inner: take I, pred: fn(T) -> bool) -> Filter[I, T] {
  Filter(inner: inner, pred: pred)
}

"#;

    // 1. Non-Copy closure stored in Filter refused when Copy is required.
    let non_copy_in_copy_bound = format!(
        r#"{head}
fn dup[X: Copy](x: X) -> (X, X) {{ (x, x) }}

fn main() <Alloc> {{
  owned: List[i64] = [1, 2, 3]
  f = filter(0) {{ x: i64 -> x > owned.size }}
  _ = dup(f)
}}
"#
    );

    // 2. Use-after-move after trait method takes Filter.
    let use_after_take = format!(
        r#"{head}
trait Consume[C] {{
  fn consume(c: take C) -> i64
}}

impl[T] Consume[Filter[i64, T]] {{
  fn consume(c: take Filter[i64, T]) -> i64 {{ c.inner }}
}}

fn main() <Alloc> {{
  owned: List[i64] = [1, 2]
  f = filter(5) {{ x: i64 -> x > owned.size }}
  _ = consume(take f)
  _ = f.pred(3)
}}
"#
    );

    // 3. Lent capture in lambda passed to filter inside loop.
    let lent_capture = format!(
        r#"{head}
fn bad(xs: List[i64], ys: take List[i64]) -> i64 {{
  mut n: i64 = 0
  loop v in (filter(take ys) {{ x: i64 -> x > xs.size }}) {{
    n = v
  }}
  n
}}

fn main() <Alloc> {{
  a: List[i64] = [1, 2]
  b: List[i64] = [3, 4]
  _ = bad(a, take b)
}}
"#
    );

    // 4. Unlisted effect inside lambda stored in Filter.
    let unlisted_effect = format!(
        r#"use std.console (Console, print)

{head}
fn main() <Console, Alloc> {{
  xs: List[i64] = [1, 2, 3]
  loop v in (filter(take xs) {{ x: i64 ->
    print("hi")
    x > 0
  }}) {{
    _ = v
  }}
}}
"#
    );

    // 5. Duplicate impl on Filter[I, T] refused.
    let duplicate_impl = format!(
        r#"{head}
trait Marker[X] {{
  fn mark(x: X) -> i64
}}

impl[I, T] Marker[Filter[I, T]] {{
  fn mark(x: Filter[I, T]) -> i64 {{ 1 }}
}}

impl[I, T] Marker[Filter[I, T]] {{
  fn mark(x: Filter[I, T]) -> i64 {{ 2 }}
}}

fn main() {{
  f = filter(0) {{ x: i64 -> x > 0 }}
  _ = mark(f)
}}
"#
    );

    // 6. `without Discard` value captured in closure passed to Filter refused.
    let undiscardable_capture = format!(
        r#"{head}
struct Ticket {{
  id: i64
}}

without Discard for Ticket

trait Consume[C] {{
  fn consume(c: take C) -> i64
}}

impl[T] Consume[Filter[i64, T]] {{
  fn consume(c: take Filter[i64, T]) -> i64 {{ c.inner }}
}}

fn main() {{
  t = Ticket(id: 1)
  f = filter(0) {{ x: i64 -> x > t.id }}
  _ = consume(take f)
}}
"#
    );

    // 7. Fn-field struct in an `out`-only trait parameter is refused.
    let out_only_fn_struct = format!(
        r#"{head}
trait Make[X, out R] {{
  fn make(x: X) -> R
}}

impl Make[i64, Filter[i64, i64]] {{
  fn make(x: i64) -> Filter[i64, i64] {{
    Filter(inner: x, pred: fn(v: i64) -> bool {{ v > 0 }})
  }}
}}

fn main() {{
  _ = make(1)
}}
"#
    );

    // 8. Use-after-move of a `take` parameter's fn field inside an `impl` method.
    let use_after_take_param_in_impl = format!(
        r#"{head}
trait BadUse[C] {{
  fn bad(c: take C, x: i64) -> bool
}}

fn eat[I, T](c: take Filter[I, T]) -> I {{ c.inner }}

impl BadUse[Filter[i64, i64]] {{
  fn bad(c: take Filter[i64, i64], x: i64) -> bool {{
    _ = eat(take c)
    c.pred(x)
  }}
}}

fn main() <Alloc> {{
  owned: List[i64] = [1, 2]
  f = filter(5) {{ x: i64 -> x > owned.size }}
  _ = bad(take f, 3)
}}
"#
    );

    let cases: &[(&str, String, &str)] = &[
        ("non_copy_in_copy_bound", non_copy_in_copy_bound, "Copy"),
        ("use_after_take", use_after_take, "after it was given away"),
        ("lent_capture", lent_capture, "lent"),
        ("unlisted_effect", unlisted_effect, "`Console` effect"),
        ("duplicate_impl", duplicate_impl, "already implemented"),
        ("undiscardable_capture", undiscardable_capture, "Discard"),
        (
            "out_only_fn_struct",
            out_only_fn_struct,
            "which holds a function",
        ),
        (
            "use_after_take_param_in_impl",
            use_after_take_param_in_impl,
            "after it was given away",
        ),
    ];

    for (label, source, expected) in cases {
        let errors = check(source.as_bytes())
            .expect_err(&format!("expected `{label}` to be refused:\n{source}"));
        assert!(
            errors.iter().any(|e| e.message.contains(expected)),
            "expected `{label}` to fail with `{expected}`, got: {errors:?}\nfor:\n{source}"
        );
    }
}

/// Native target output matches the scalar evaluator for `Iterate` on
/// `Filter[I, T]` and nested `Map[Filter[I, T], T, U]`.
fn impl_on_fn_field_structs_native_matches_evaluator() {
    let expected = eval_stdout(ITERATE_COMBINATORS_PROGRAM);
    assert_eq!(expected, b"21 57 38 21 19 12 12\n");

    let Some(host) = Target::host().filter(|h| runnable().contains(h)) else {
        return;
    };
    let bytes = compile(ITERATE_COMBINATORS_PROGRAM.as_bytes(), host)
        .unwrap_or_else(|e| panic!("{e:?}\n{ITERATE_COMBINATORS_PROGRAM}"));
    record(host, &[&bytes]);
    if fingerprinting() {
        return;
    }
    let ran = run(&bytes);
    assert_eq!(ran.status, 0);
    assert_eq!(ran.stdout, expected);
}
