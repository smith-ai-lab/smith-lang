//! A value that nothing uses is refused, and `_ = e` throws one away on
//! purpose. Where a statement is not the last of its block, it compiles exactly
//! when its value is `()` or it is `_ = e`, and the same holds for the end of
//! a block that is not read: the block of an `if` with no `else`, of a `match`
//! written as a statement, and of a `loop`.
//!
//! The generator picks what a function gives and where its call is written,
//! and the expectation comes from that choice alone.

use smith::check;
use smith::diag::Error;
use smith::{lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::with_header;

pub const ONCE: &[Test] = &[
    (
        "a_statement_compiles_exactly_when_its_value_is_nothing_or_it_is_thrown_away",
        a_statement_compiles_exactly_when_its_value_is_nothing_or_it_is_thrown_away,
    ),
    (
        "a_result_that_nothing_uses_says_that_a_failure_would_be_dropped",
        a_result_that_nothing_uses_says_that_a_failure_would_be_dropped,
    ),
    (
        "throwing_a_value_away_prints_what_binding_it_prints",
        throwing_a_value_away_prints_what_binding_it_prints,
    ),
    (
        "an_underscore_defines_no_name_and_any_number_may_stand_in_a_block",
        an_underscore_defines_no_name_and_any_number_may_stand_in_a_block,
    ),
    (
        "throwing_away_a_value_without_discard_is_refused_as_any_drop_is",
        throwing_away_a_value_without_discard_is_refused_as_any_drop_is,
    ),
    (
        "an_underscore_in_any_pattern_runs_as_a_fresh_name_that_is_never_read",
        an_underscore_in_any_pattern_runs_as_a_fresh_name_that_is_never_read,
    ),
    (
        "an_underscore_in_patterns_still_drops_each_value_and_refuses_no_discard",
        an_underscore_in_patterns_still_drops_each_value_and_refuses_no_discard,
    ),
];

/// What a function may give, as its type and a value of it. `()` has none.
const GIVES: &[(&str, &str)] = &[
    ("str", "\"hey\""),
    ("u64", "7"),
    ("bool", "true"),
    ("Result[str, str]", ".ok(\"hey\")"),
    ("()", ""),
];

/// Where the statement under test is written.
const PLACES: &[&str] = &["not_last", "if", "match", "loop"];

/// How the statement under test is written.
const FORMS: &[&str] = &["alone", "thrown_away", "bound"];

fn errors(source: &str) -> Vec<Error> {
    check(source.as_bytes()).err().unwrap_or_default()
}

/// A program whose `main` holds `statement` in `place`, calling `make`, which
/// gives `ty`.
fn program(ty: &str, value: &str, place: &str, form: &str) -> String {
    let make = if ty == "()" {
        "fn make() { }\n".to_string()
    } else {
        format!("fn make() -> {ty} {{ {value} }}\n")
    };
    let statement = match form {
        "alone" => "make()",
        "thrown_away" => "_ = make()",
        _ => "kept = make()",
    };
    let body = match place {
        "not_last" => format!("  {statement}\n  print(\"done\")\n"),
        "if" => format!("  if true {{ {statement} }}\n  print(\"done\")\n"),
        "match" => format!(
            "  match Light.red {{\n    .red {{ {statement} }}\n    .green {{ }}\n  }}\n  print(\"done\")\n"
        ),
        _ => format!("  loop i in 0..1 {{ {statement} }}\n  print(\"done\")\n"),
    };
    with_header(format!(
        "enum Light {{\n  red\n  green\n}}\n\n{make}\nfn main() <Console> {{\n{body}}}\n"
    ))
}

/// A statement is refused for its value exactly when it is written alone and
/// its value is not `()`. A block that ends in it is the same, and so is one
/// that is bound, which gives `()`.
fn a_statement_compiles_exactly_when_its_value_is_nothing_or_it_is_thrown_away() {
    generate::check(
        8101,
        60,
        |g: &mut Gen| (g.below(GIVES.len()), g.below(PLACES.len()), g.below(FORMS.len())),
        |(gives, place, form)| {
            let (ty, value) = GIVES[*gives];
            let source = program(ty, value, PLACES[*place], FORMS[*form]);
            let found = errors(&source);
            let refused = FORMS[*form] == "alone" && ty != "()";
            assert_eq!(!found.is_empty(), refused, "{found:?}\n{source}");
            if refused {
                assert_eq!(found.len(), 1, "{found:?}\n{source}");
                assert!(found[0].message.contains("which nothing uses"), "{found:?}");
                assert!(found[0].message.contains(&format!("`{ty}`")), "{found:?}");
                let fix = found[0].fix.as_deref().expect("a fix");
                assert!(fix.contains("`_ =`"), "{fix}");
            }
        },
    );
}

fn a_result_that_nothing_uses_says_that_a_failure_would_be_dropped() {
    for place in PLACES {
        let source = program("Result[str, str]", ".ok(\"hey\")", place, "alone");
        let found = errors(&source);
        assert_eq!(found.len(), 1, "{found:?}\n{source}");
        assert!(found[0].message.contains("a failure would be dropped"), "{found:?}");
        let fix = found[0].fix.as_deref().expect("a fix");
        assert!(fix.contains("`try`") && fix.contains("`_ =`"), "{fix}");
    }
}

fn run(source: &str) -> scalar::Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    scalar::run(&program)
}

/// `shout()` alone is refused, and `_ = shout()` prints what `x = shout()`
/// does, which is what the program printed before the value was refused.
fn throwing_a_value_away_prints_what_binding_it_prints() {
    for (ty, value) in GIVES.iter().filter(|(t, _)| *t != "()") {
        let thrown = program(ty, value, "not_last", "thrown_away");
        let bound = program(ty, value, "not_last", "bound");
        assert_eq!(errors(&thrown), Vec::new(), "{thrown}");
        assert_eq!(run(&thrown), run(&bound), "{thrown}");
        assert_eq!(run(&thrown).stdout, b"done\n".to_vec(), "{thrown}");
    }
}

fn an_underscore_defines_no_name_and_any_number_may_stand_in_a_block() {
    generate::check(
        8102,
        12,
        |g: &mut Gen| 1 + g.below(5),
        |count| {
            let lines = "  _ = make()\n".repeat(*count);
            let source = with_header(format!(
                "fn make() -> str {{ \"hey\" }}\n\nfn main() <Console> {{\n{lines}  print(\"done\")\n}}\n"
            ));
            assert_eq!(errors(&source), Vec::new(), "{source}");
            assert_eq!(run(&source).stdout, b"done\n".to_vec(), "{source}");
            // The name `_` cannot be read.
            let read = with_header(format!(
                "fn make() -> str {{ \"hey\" }}\n\nfn main() <Console> {{\n{lines}  print(_)\n}}\n"
            ));
            assert!(!errors(&read).is_empty(), "{read}");
        },
    );
}

fn throwing_away_a_value_without_discard_is_refused_as_any_drop_is() {
    let source = with_header(
        "struct Ticket {\n  id: u64\n}\n\nwithout Discard for Ticket\n\nfn open() -> Ticket { Ticket(id: 1) }\n\nfn main() <Console> {\n  _ = open()\n  print(\"done\")\n}\n"
            .to_string(),
    );
    let found = errors(&source);
    assert_eq!(found.len(), 1, "{found:?}\n{source}");
    let message = &found[0].message;
    assert!(message.contains("`_ =` throws this `Ticket` away"), "{found:?}");
    assert!(message.contains("no `Discard`"), "{found:?}");
    assert!(!message.contains("`_` is"), "{found:?}");
    let fix = found[0].fix.as_deref().expect("a fix");
    assert!(fix.contains("takes it"), "{fix}");
}

/// One statement in a generated body that throws values away through `_` in a
/// pattern or `_ = e`, parameterized by how each discarded slot is written.
#[derive(Clone, Copy, Debug)]
enum DiscardStep {
    /// `_ = bump(mut c)`
    MutCall(u64),
    /// `(c, _) = step(c, k)`
    TupleAssign(u64),
    /// `(_, _) = pair(c, k)` (drops two values, one a `List[u64]`)
    BothDiscard(u64),
    /// `(_, (c, _)) = nested(c, k)`
    Nested(u64),
    /// `_ = [c, k]`
    PlainList(u64),
    /// `match tag(c) { .pair(_, _) { ... } .one(_) { ... } }`
    Match(u64),
    /// `loop (_, v) in [(1, k), (2, 1)] { ... }`
    Loop(u64),
}

fn discard_program(steps: &[DiscardStep], fresh: bool) -> String {
    let mut next = 0usize;
    let mut slot = || -> String {
        if fresh {
            let name = format!("d{next}");
            next += 1;
            name
        } else {
            "_".to_string()
        }
    };
    let mut body = String::from("  mut c: u64 = 1\n");
    for step in steps {
        match *step {
            DiscardStep::MutCall(k) => {
                let s = slot();
                body.push_str(&format!("  {s} = bump(mut c, {k})\n"));
            }
            DiscardStep::TupleAssign(k) => {
                let s = slot();
                body.push_str(&format!("  (c, {s}) = step(c, {k})\n"));
            }
            DiscardStep::BothDiscard(k) => {
                let s1 = slot();
                let s2 = slot();
                body.push_str(&format!("  ({s1}, {s2}) = pair(c, {k})\n"));
            }
            DiscardStep::Nested(k) => {
                let s1 = slot();
                let s2 = slot();
                body.push_str(&format!("  ({s1}, (c, {s2})) = nested(c, {k})\n"));
            }
            DiscardStep::PlainList(k) => {
                let s = slot();
                body.push_str(&format!("  {s} = [c, {k}]\n"));
            }
            DiscardStep::Match(k) => {
                let s1 = slot();
                let s2 = slot();
                let s3 = slot();
                body.push_str(&format!(
                    "  match tag(c) {{\n    .pair(({s1}, {s2})) {{ c = wrapping_add(c, {k}) }}\n    .one({s3}) {{ c = wrapping_add(c, 1) }}\n  }}\n"
                ));
            }
            DiscardStep::Loop(k) => {
                let s = slot();
                body.push_str(&format!(
                    "  loop ({s}, v) in pairs({k}) {{ c = wrapping_add(c, v) }}\n"
                ));
            }
        }
    }
    body.push_str("  print(\"{c}\")\n");
    with_header(format!(
        "use std.int (wrapping_add)

enum Tag {{
  pair: (u64, u64)
  one: u64
}}

fn bump(c: mut u64, k: u64) -> u64 {{
  c = wrapping_add(c, k)
  c
}}

fn step(c: u64, k: u64) -> (u64, u64) {{
  (wrapping_add(c, k), k)
}}

fn pair(c: u64, k: u64) -> (List[u64], u64) <Alloc> {{
  ([c, k], k)
}}

fn nested(c: u64, k: u64) -> (u64, (u64, List[u64])) <Alloc> {{
  (k, (wrapping_add(c, k), [c]))
}}

fn pairs(k: u64) -> List[(u64, u64)] <Alloc> {{
  [(1, k), (2, 1)]
}}

fn tag(c: u64) -> Tag {{
  if c % 2 == 0 {{ .pair((c, 1)) }} else {{ .one(c) }}
}}

fn main() <Console, Alloc> {{
{body}}}
"
    ))
}

fn an_underscore_in_any_pattern_runs_as_a_fresh_name_that_is_never_read() {
    generate::check(
        8103,
        20,
        |g: &mut Gen| {
            let n = 2 + g.below(4);
            (0..n)
                .map(|_| {
                    let k = 1 + g.below(7) as u64;
                    match g.below(7) {
                        0 => DiscardStep::MutCall(k),
                        1 => DiscardStep::TupleAssign(k),
                        2 => DiscardStep::BothDiscard(k),
                        3 => DiscardStep::Nested(k),
                        4 => DiscardStep::PlainList(k),
                        5 => DiscardStep::Match(k),
                        _ => DiscardStep::Loop(k),
                    }
                })
                .collect::<Vec<_>>()
        },
        |steps| {
            let with_discard = discard_program(steps, false);
            let with_fresh = discard_program(steps, true);
            assert_eq!(errors(&with_discard), Vec::new(), "{with_discard}");
            assert_eq!(run(&with_discard), run(&with_fresh), "{with_discard}");
        },
    );
}

fn an_underscore_in_patterns_still_drops_each_value_and_refuses_no_discard() {
    let header = "struct Ticket {\n  id: u64\n}\n\nwithout Discard for Ticket\n\nfn open() -> Ticket { Ticket(id: 1) }\n\n";
    let cases = [
        // Two `_ = e` statements both report the drop.
        "fn main() <Console> {\n  _ = open()\n  _ = open()\n  print(\"done\")\n}\n",
        // Two tuple patterns with `_` both report the drop.
        "fn main() <Console> {\n  (a, _) = (1, open())\n  (b, _) = (2, open())\n  print(\"done\")\n}\n",
        // Two `_` in a single tuple pattern both report the drop.
        "fn main() <Console> {\n  (_, _) = (open(), open())\n  print(\"done\")\n}\n",
    ];
    for body in cases {
        let source = with_header(format!("{header}{body}"));
        let found = errors(&source);
        assert_eq!(found.len(), 2, "{found:?}\n{source}");
        for err in &found {
            assert!(
                err.message.contains("`_ =` throws this `Ticket` away"),
                "{err:?}\n{source}"
            );
            assert!(err.message.contains("no `Discard`"), "{err:?}\n{source}");
            assert!(!err.message.contains("_@"), "{err:?}\n{source}");
        }
    }
    // `_` in a tuple pattern binds no name and cannot be read.
    let read = with_header(
        "fn main() <Console> {\n  (a, _) = (\"a\", \"b\")\n  print(_)\n}\n".to_string(),
    );
    assert!(!errors(&read).is_empty(), "{read}");

    // `mut _` in statements and patterns stays consistent between checking,
    // ownership, and lowering.
    let mut_cases = [
        ("fn main() <Console, Alloc> {\n  mut _ = 1\n  print(\"{_}\")\n}\n", "1\n"),
        (
            "fn main() <Console, Alloc> {\n  (mut _, a) = (1, 2)\n  print(\"{_} {a}\")\n}\n",
            "1 2\n",
        ),
        (
            "fn main() <Console, Alloc> {\n  match (1, 2) {\n    (mut _, a) { print(\"{_} {a}\") }\n  }\n}\n",
            "1 2\n",
        ),
        (
            "fn main() <Console, Alloc> {\n  mut _ = 1\n  _ = 2\n  (_, b) = (3, 4)\n  print(\"{_} {b}\")\n}\n",
            "1 4\n",
        ),
    ];
    for (body, expected) in mut_cases {
        let source = with_header(body.to_string());
        assert_eq!(errors(&source), Vec::new(), "{source}");
        assert_eq!(run(&source).stdout, expected.as_bytes().to_vec(), "{source}");
    }
}
