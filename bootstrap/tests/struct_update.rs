//! Properties and cases for base-first struct update syntax:
//! `S(..base, field: val)` for `Copy` structs or lent bases whose copied fields
//! are `Copy`, `S(..take base, field: val)` for non-`Copy` structs (moving
//! unchanged fields and dropping overridden non-`Copy` fields), single
//! evaluation of the base expression, generic and value-generic structs,
//! `std.autodiff.grad`, compile-time refusals (unknown/duplicate field,
//! mismatched base type, misplaced/duplicate/mut base, non-struct call,
//! ownership/take errors, private fields from another module), and native
//! target parity.

use smith::scalar::{self, Outcome};
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "struct_update_copies_unchanged_fields_for_copy_and_non_copy_structs",
        struct_update_copies_unchanged_fields_for_copy_and_non_copy_structs,
    ),
    (
        "struct_update_matches_explicit_construction_for_generated_subsets",
        struct_update_matches_explicit_construction_for_generated_subsets,
    ),
    (
        "struct_update_evaluates_base_once_and_supports_generics_and_autodiff",
        struct_update_evaluates_base_once_and_supports_generics_and_autodiff,
    ),
    (
        "struct_update_refuses_invalid_uses",
        struct_update_refuses_invalid_uses,
    ),
    (
        "struct_update_preserves_proof_discard_and_borrow_soundness",
        struct_update_preserves_proof_discard_and_borrow_soundness,
    ),
    (
        "large_boxed_struct_deserialize_indexed_array_and_closure_capture",
        large_boxed_struct_deserialize_indexed_array_and_closure_capture,
    ),
];

pub const MACHINE: &[Test] = &[(
    "struct_update_evaluates_identically_on_every_runnable_target",
    struct_update_evaluates_identically_on_every_runnable_target,
)];

fn run(source: &str) -> Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    scalar::run(&program)
}

fn says(lines: &[&str]) -> Outcome {
    let mut stdout = lines.join("\n").into_bytes();
    stdout.push(b'\n');
    Outcome { stdout, status: 0 }
}

/// Updating a 6-field `Copy` struct copies the unmentioned fields without
/// listing them (including zero overrides), and updating a non-`Copy` struct
/// works with `..take s` (moving unchanged fields, reading `s` in overrides,
/// and dropping overridden non-`Copy` fields) as well as lending `s` when
/// every copied field is `Copy`.
fn struct_update_copies_unchanged_fields_for_copy_and_non_copy_structs() {
    let source = r#"
use std.console (Console, print)
use std.int (wrapping_add)

struct Body {
  x: i32
  y: i32
  vx: i32
  vy: i32
  radius: i32
  brightness: i32
}

struct State {
  items: List[i32]
  tag: str
  step: i32
}

fn make_state() -> State <Alloc> {
  State(items: [10, 20], tag: "temp", step: 5)
}

fn advance(s: take State) -> State {
  State(..take s, step: wrapping_add(s.step, 1))
}

fn replace_items(s: take State) -> State <Alloc> {
  State(..take s, items: [99])
}

fn lend_copy_fields(s: State) -> State <Alloc> {
  State(..s, items: [77, 88])
}

fn first_or_zero(xs: List[i32]) -> i32 {
  if xs.size > 0 { xs[0] } else { 0 }
}

fn main() <Console, Alloc> {
  b = Body(x: 1, y: 2, vx: 3, vy: 4, radius: 5, brightness: 6)
  b2 = Body(..b, x: 10, vx: 30)
  b3 = Body(..b)
  print("{b2.x} {b2.y} {b2.vx} {b2.vy} {b2.radius} {b2.brightness}")
  print("{b3.x} {b3.y} {b3.vx} {b3.vy} {b3.radius} {b3.brightness}")

  s0 = State(items: [1, 2, 3], tag: "init", step: 0)
  s_lent = lend_copy_fields(s0)
  print("{s_lent.items.size} {s_lent.tag} {s_lent.step}")

  s1 = advance(take s0)
  print("{s1.items.size} {s1.tag} {s1.step}")

  s2 = replace_items(take s1)
  print("{s2.items.size} {first_or_zero(s2.items)} {s2.tag} {s2.step}")

  s3 = State(..make_state(), items: [42])
  print("{s3.items.size} {first_or_zero(s3.items)} {s3.tag} {s3.step}")
}
"#;
    assert_eq!(
        run(source),
        says(&[
            "10 2 30 4 5 6",
            "1 2 3 4 5 6",
            "2 init 0",
            "3 init 1",
            "1 99 init 1",
            "1 42 temp 5",
        ])
    );
}

/// For any struct `S` with fields `f1..fn` and any subset of overridden fields,
/// `S(..base, overrides...)` produces the exact same value as constructing `S`
/// with each overridden field and every other field read from `base`.
fn struct_update_matches_explicit_construction_for_generated_subsets() {
    let cases = |g: &mut Gen| {
        let n = 1 + g.below(6);
        let mask = g.below(1usize << n);
        let base_vals: Vec<i32> = (0..n).map(|_| g.below(50) as i32).collect();
        let over_vals: Vec<i32> = (0..n).map(|_| 100 + g.below(50) as i32).collect();
        (n, mask, base_vals, over_vals)
    };
    generate::check(1679, 25, cases, |(n, mask, base_vals, over_vals)| {
        let mut fields_decl = String::new();
        let mut base_args = Vec::new();
        let mut update_args = vec!["..b".to_string()];
        let mut explicit_args = Vec::new();
        let mut print_parts = Vec::new();
        for i in 0..*n {
            let fname = format!("f{i}");
            fields_decl.push_str(&format!("  {fname}: i32\n"));
            base_args.push(format!("{fname}: {}", base_vals[i]));
            if (mask & (1 << i)) != 0 {
                update_args.push(format!("{fname}: {}", over_vals[i]));
                explicit_args.push(format!("{fname}: {}", over_vals[i]));
            } else {
                explicit_args.push(format!("{fname}: b.{fname}"));
            }
            print_parts.push(format!("{{u.{fname}}}"));
        }
        let mk = |expr: String| {
            format!(
                "use std.console (Console, print)\n\n\
                 struct S {{\n{fields_decl}}}\n\n\
                 fn main() <Console, Alloc> {{\n  \
                 b = S({})\n  \
                 u = {expr}\n  \
                 print(\"{}\")\n}}\n",
                base_args.join(", "),
                print_parts.join(" "),
            )
        };
        let update_src = mk(format!("S({})", update_args.join(", ")));
        let explicit_src = mk(format!("S({})", explicit_args.join(", ")));
        assert_eq!(
            run(&update_src),
            run(&explicit_src),
            "struct update differed from explicit construction for n={n}, mask={mask:#b}"
        );
    });
}

/// The base expression is evaluated once (not once per copied field), and
/// struct update works with generic structs, value-generic structs, and
/// `std.autodiff.grad`.
fn struct_update_evaluates_base_once_and_supports_generics_and_autodiff() {
    let source = r#"
use std.autodiff (grad)
use std.console (Console, print)
use std.int (wrapping_add)

struct Pair {
  a: f32
  b: f32
  c: f32
}

struct Boxed[T] {
  value: T
  label: str
  count: i32
}

struct Fixed[n: Nat] {
  data: [n]i32
  tag: i32
}

fn make_pair() -> Pair <Console> {
  print("base-eval")
  Pair(a: 1.0, b: 2.0, c: 3.0)
}

fn loss(x: f32) -> f32 {
  p0 = Pair(a: x, b: 3.0, c: 5.0)
  p1 = Pair(..p0, b: x * 2.0)
  p1.a * p1.b + p1.c
}

fn main() <Console, Alloc> {
  p = Pair(..make_pair(), b: 20.0)
  print("{p.a} {p.b} {p.c}")

  g0: Boxed[List[i32]] = Boxed(value: [1, 2], label: "a", count: 1)
  g1 = Boxed(..take g0, label: "b", count: wrapping_add(g0.count, 1))
  print("{g1.value.size} {g1.label} {g1.count}")

  f0: Fixed[3] = Fixed(data: [4, 5, 6], tag: 1)
  f1 = Fixed(..f0, tag: 9)
  print("{f1.data[0]} {f1.data[2]} {f1.tag}")

  d = grad(loss)(4.0)
  print("{d}")
}
"#;
    assert_eq!(
        run(source),
        says(&["base-eval", "1.0 20.0 3.0", "2 b 2", "4 6 9", "16.0"])
    );
}

/// Unknown fields, duplicate fields, mismatched base types, misplaced/duplicate/
/// `mut` bases, `..` on non-struct calls, piping into a struct update, missing
/// `take` on non-`Copy` bases, use-after-move, moving a lent non-`Copy` base,
/// and updating a struct with private fields from another module are all
/// refused at compile time.
fn struct_update_refuses_invalid_uses() {
    let cases = [
        // Unknown field.
        (
            "struct Body { x: i32\n y: i32 }\nfn main() {\n  b = Body(x: 1, y: 2)\n  _ = Body(..b, nope: 3)\n}\n",
            "nope",
        ),
        // Duplicate overridden field.
        (
            "struct Body { x: i32\n y: i32 }\nfn main() {\n  b = Body(x: 1, y: 2)\n  _ = Body(..b, x: 3, x: 4)\n}\n",
            "twice",
        ),
        // Base of a different struct type.
        (
            "struct Body { x: i32\n y: i32 }\nstruct Other { x: i32\n y: i32 }\nfn main() {\n  o = Other(x: 1, y: 2)\n  _ = Body(..o, x: 3)\n}\n",
            "Body",
        ),
        // Misplaced base (non-first position).
        (
            "struct Body { x: i32\n y: i32 }\nfn main() {\n  b = Body(x: 1, y: 2)\n  _ = Body(x: 3, ..b)\n}\n",
            "first",
        ),
        // Two bases.
        (
            "struct Body { x: i32\n y: i32 }\nfn main() {\n  b = Body(x: 1, y: 2)\n  _ = Body(..b, ..b)\n}\n",
            "one base",
        ),
        // `..mut base` is refused.
        (
            "struct Body { x: i32\n y: i32 }\nfn main() {\n  mut b = Body(x: 1, y: 2)\n  _ = Body(..mut b, x: 3)\n}\n",
            "mut",
        ),
        // Non-struct function call with `..`.
        (
            "fn foo(x: i32) -> i32 { x }\nfn main() {\n  _ = foo(..1)\n}\n",
            "struct",
        ),
        // Enum case call with `..`.
        (
            "enum E { a: i32 }\nfn main() {\n  _ = E.a(..1)\n}\n",
            "struct",
        ),
        // Piping into a struct update.
        (
            "struct Body { x: i32\n y: i32 }\nfn main() {\n  b = Body(x: 1, y: 2)\n  _ = b |> Body(..b, x: 3)\n}\n",
            "pipe",
        ),
        // Non-Copy struct update copying non-Copy field without `take`.
        (
            "struct State { items: List[i32]\n step: i32 }\nfn main() <Alloc> {\n  s = State(items: [1], step: 0)\n  _ = State(..s, step: 1)\n}\n",
            "take",
        ),
        // Use after `..take s`.
        (
            "struct State { items: List[i32]\n step: i32 }\nfn main() <Alloc> {\n  s = State(items: [1], step: 0)\n  s2 = State(..take s, step: 1)\n  _ = s.step + s2.step\n}\n",
            "given away",
        ),
        // Moving a lent non-Copy parameter via `..take s`.
        (
            "struct State { items: List[i32]\n step: i32 }\nfn bad(s: State) -> State {\n  State(..take s, step: 1)\n}\nfn main() <Alloc> {\n  s = State(items: [1], step: 0)\n  _ = bad(s)\n}\n",
            "lent",
        ),
        // Updating a struct with private fields from another module (`std.text.Text`).
        (
            "use std.text as text\nfn main() <Alloc> {\n  t = text.new()\n  _ = text.Text(..take t)\n}\n",
            "private",
        ),
    ];
    for (src, expected) in cases {
        let errs = check(src.as_bytes()).expect_err("invalid struct update must fail");
        assert!(
            errs.iter().any(|e| e.message.contains(expected)),
            "expected error containing `{expected}` for:\n{src}\ngot: {errs:?}"
        );
    }
}

/// Struct updates preserve proof soundness (simple statement proof fields
/// carry base facts for unchanged fields and re-verify overridden fields;
/// compound proof fields must be re-supplied), linearity (`without Discard`
/// fields cannot be silently dropped by an override on consuming updates),
/// and borrow/evaluation-order soundness (overrides may read the base but
/// cannot mutate or move from it).
fn struct_update_preserves_proof_discard_and_borrow_soundness() {
    // Positive: updating an unrelated field of a struct with a simple proof
    // field succeeds because `p.x > 0` holds from `p`.
    let positive_simple_proof = r#"
use std.console (Console, print)

struct Pos {
  x: i32
  y: i32
  ok: x > 0
}

fn move_y(p: Pos) -> Pos {
  Pos(..p, y: 42)
}

fn main() <Console, Alloc> {
  p = Pos(x: 7, y: 1)
  p2 = move_y(p)
  print("{p2.x} {p2.y}")
}
"#;
    assert_eq!(run(positive_simple_proof), says(&["7 42"]));

    // Negative cases covering all 3 soundness properties.
    let refused = [
        // Blocker 1a: Forged compound proof field (`Sorted(..take s, xs: [10, 1])`).
        (
            r#"
struct Sorted {
  xs: List[Byte]
  ordered: fn(i: Nat, j: Nat, p: i < j and j < xs.size) -> xs[i] <= xs[j]
}

fn main() <Alloc> {
  xs: List[Byte] = [1]
  s = Sorted(
    xs: xs,
    ordered: fn(i: Nat, j: Nat, p: i < j and j < xs.size) -> xs[i] <= xs[j] { arith },
  )
  _ = Sorted(..take s, xs: [10, 1])
}
"#,
            "ordered",
        ),
        // Blocker 1b: Violated simple proof field (`Pos(..p, x: -5)`).
        (
            r#"
struct Pos {
  x: i32
  y: i32
  ok: x > 0
}

fn bad(p: Pos) -> Pos {
  Pos(..p, x: -5)
}

fn main() {
  _ = bad(Pos(x: 1, y: 2))
}
"#,
            "-5 > 0",
        ),
        // Blocker 2a: Overriding a `without Discard` field on `..take h`.
        (
            r#"
struct Key {
  id: i32
}

without Copy for Key
without Discard for Key

struct Holder {
  k: Key
  tag: i32
}

fn bad(h: take Holder) -> Holder {
  Holder(..take h, k: Key(id: 2))
}

fn main() {
  h = bad(Holder(k: Key(id: 1), tag: 0))
  _ = h.tag
}
"#,
            "replacing it discards it",
        ),
        // Blocker 2b: Overriding a `without Discard` field on a temporary `..make_holder()`.
        (
            r#"
struct Key {
  id: i32
}

without Copy for Key
without Discard for Key

struct Holder {
  k: Key
  tag: i32
}

fn make_holder() -> Holder {
  Holder(k: Key(id: 1), tag: 0)
}

fn bad() -> Holder {
  Holder(..make_holder(), k: Key(id: 2))
}

fn main() {
  h = bad()
  _ = h.tag
}
"#,
            "Discard",
        ),
        // Blocker 3a: Mutating `s.items` inside an override while `..take s` reads `s`.
        (
            r#"
struct State {
  items: List[i32]
  step: i32
}

fn main() <Alloc> {
  mut s = State(items: [1, 2], step: 0)
  _ = State(..take s, step: if true {
    push(mut s.items, 10)
    99
  } else {
    0
  })
}
"#,
            "base",
        ),
        // Blocker 3b: Moving `take s.items` inside an override while `..take s` reads `s`.
        (
            r#"
struct State {
  items: List[i32]
  step: i32
}

fn bad(s: take State) -> State {
  State(..take s, items: take s.items)
}

fn main() <Alloc> {
  _ = bad(State(items: [1, 2], step: 0))
}
"#,
            "base",
        ),
    ];
    for (src, expected) in refused {
        let errs = check(src.as_bytes()).expect_err("unsound struct update must fail");
        assert!(
            errs.iter().any(|e| e.message.contains(expected)),
            "expected error containing `{expected}` for:\n{src}\ngot: {errs:?}"
        );
    }
}

/// Struct update compiles and runs identically to the evaluator on every
/// runnable target.
fn struct_update_evaluates_identically_on_every_runnable_target() {
    let source = r#"
use std.console (Console, print)
use std.int (wrapping_add)

struct Body {
  x: i32
  y: i32
  vx: i32
  vy: i32
  radius: i32
  brightness: i32
}

struct State {
  items: List[i32]
  tag: str
  step: i32
}

fn make_body() -> Body <Console> {
  print("once")
  Body(x: 1, y: 2, vx: 3, vy: 4, radius: 5, brightness: 6)
}

fn first_or_zero(xs: List[i32]) -> i32 {
  if xs.size > 0 { xs[0] } else { 0 }
}

fn main() <Console, Alloc> {
  b = Body(..make_body(), x: 10, vx: 30)
  print("{b.x} {b.y} {b.vx} {b.vy} {b.radius} {b.brightness}")

  s0 = State(items: [1, 2, 3], tag: "ok", step: 4)
  s1 = State(..take s0, step: wrapping_add(s0.step, 1))
  s2 = State(..take s1, items: [99])
  print("{s2.items.size} {first_or_zero(s2.items)} {s2.tag} {s2.step}")
}
"#;
    let expected = run(source);
    assert_eq!(expected, says(&["once", "10 2 30 4 5 6", "1 99 ok 5"]));
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &expected);
    }
}

fn large_boxed_struct_deserialize_indexed_array_and_closure_capture() {
    let mut src = String::from(
        r#"use std.console (Console, print)
use std.deserialize (ReadError)
use std.int (wrapping_add)
use std.json (from_json)

struct BigJson {
"#,
    );
    for i in 0..132 {
        src.push_str(&format!("  f{i}: i32 = {i}\n"));
    }
    src.push_str("}\n\nstruct BigArr {\n  arr: [4]i32 = [1, 2, 3, 4]\n");
    for i in 0..128 {
        src.push_str(&format!("  p{i}: i32 = 0\n"));
    }
    src.push_str(
        r#"}

fn parse_big(text: str) -> Result[BigJson, ReadError] <Alloc> {
  from_json(text)
}

fn apply(f: fn(i32) -> i32, x: i32) -> i32 {
  f(x)
}

fn main() <Console, Alloc> {
  match parse_big("\{\"f0\":42,\"f131\":99\}") {
    .ok(v) { print("{v.f0} {v.f65} {v.f131}") }
    .err(_) { print("err") }
  }

  mut b = BigArr()
  b.arr[0] = 10
  mut idx: 0..4 = 2
  b.arr[idx] = 30
  print("{b.arr[0]} {b.arr[1]} {b.arr[2]} {b.arr[3]}")

  captured: [128]i32 = for i { i }
  extra: i32 = 10
  add_captured = fn(x: i32) -> i32 {
    wrapping_add(wrapping_add(wrapping_add(x, captured[1]), captured[127]), extra)
  }
  print("{apply(add_captured, 5)}")
}
"#,
    );
    let expected = run(&src);
    assert_eq!(expected, says(&["42 65 99", "10 2 30 4", "143"]));
}

