//! Bidirectional `List[T]` inference on both sides of `==` and `!=`,
//! including empty `[]`, nested `List[List[T]]`, `List[str]`, `List[Struct]`,
//! inside `expect { ... }`, fixed-size array equality, mismatched element
//! refusal, and leak-free drop safety under `poison_freed` + bounded memory.

use smith::{check, lower, scalar};
use smith::scalar::handler;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "list_eq_bidirectional_in_expressions_and_expect",
        list_eq_bidirectional_in_expressions_and_expect,
    ),
    (
        "list_eq_expect_failure_reports_both_sides",
        list_eq_expect_failure_reports_both_sides,
    ),
    (
        "list_eq_refuses_mismatched_element_type",
        list_eq_refuses_mismatched_element_type,
    ),
    (
        "fixed_size_array_equality_still_works",
        fixed_size_array_equality_still_works,
    ),
    (
        "list_eq_temporary_literals_drop_without_leak_or_uaf",
        list_eq_temporary_literals_drop_without_leak_or_uaf,
    ),
];

fn list_eq_bidirectional_in_expressions_and_expect() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect)

struct Item {
  id: Int
  label: str
}

fn rows() -> List[Int] <Alloc> { [3, 4, 3] }

fn empty_rows() -> List[Int] { [] }

fn words() -> List[str] <Alloc> { ["alpha", "beta"] }

fn empty_words() -> List[str] { [] }

fn items() -> List[Item] <Alloc> {
  [Item(id: 1, label: "one"), Item(id: 2, label: "two")]
}

fn nested() -> List[List[Int]] <Alloc> { [[1, 2], [], [3]] }

fn check_all() -> Result[(), Failed] <Alloc> {
  // LHS is List[T], RHS is list literal or [].
  a1 = rows() == [3, 4, 3]
  a2 = rows() != [3, 4, 2]
  a3 = empty_rows() == []
  a4 = rows() != []
  a5 = words() == ["alpha", "beta"]
  a6 = empty_words() == []
  a7 = items() == [Item(id: 1, label: "one"), Item(id: 2, label: "two")]
  a8 = nested() == [[1, 2], [], [3]]

  // Symmetric: LHS is list literal or [], RHS is List[T].
  b1 = [3, 4, 3] == rows()
  b2 = [3, 4, 2] != rows()
  b3 = [] == empty_rows()
  b4 = [] != rows()
  b5 = ["alpha", "beta"] == words()
  b6 = [] == empty_words()
  b7 = [Item(id: 1, label: "one"), Item(id: 2, label: "two")] == items()
  b8 = [[1, 2], [], [3]] == nested()

  try expect { a1 and a2 and a3 and a4 and a5 and a6 and a7 and a8 }
  try expect { b1 and b2 and b3 and b4 and b5 and b6 and b7 and b8 }

  // Direct comparisons inside expect { ... } in both orders.
  try expect { rows() == [3, 4, 3] }
  try expect { rows() != [3, 4, 2] }
  try expect { empty_rows() == [] }
  try expect { rows() != [] }
  try expect { [3, 4, 3] == rows() }
  try expect { [3, 4, 2] != rows() }
  try expect { [] == empty_rows() }
  try expect { [] != rows() }
  try expect { words() == ["alpha", "beta"] }
  try expect { ["alpha", "beta"] == words() }
  try expect { items() == [Item(id: 1, label: "one"), Item(id: 2, label: "two")] }
  try expect { nested() == [[1, 2], [], [3]] }
  expect { [[1, 2], [], [3]] == nested() }
}

fn main() <Console, Alloc> {
  match check_all() {
    .ok(_) { print("ok") }
    .err(f) { print("err: {f.check}") }
  }
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n");
}

fn list_eq_expect_failure_reports_both_sides() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect)

fn rows() -> List[Int] <Alloc> { [3, 4, 3] }

fn fail_rhs() -> Result[(), Failed] <Alloc> {
  expect { rows() == [3, 5] }
}

fn fail_rhs_empty() -> Result[(), Failed] <Alloc> {
  expect { rows() == [] }
}

fn fail_lhs() -> Result[(), Failed] <Alloc> {
  expect { [1, 2] == rows() }
}

fn fail_lhs_empty() -> Result[(), Failed] <Alloc> {
  expect { [] == rows() }
}

fn fail_ne() -> Result[(), Failed] <Alloc> {
  expect { rows() != [3, 4, 3] }
}

fn show(tag: str, r: Result[(), Failed]) <Console, Alloc> {
  match r {
    .ok(_) { print("{tag}:unexpected") }
    .err(f) {
      match f.sides {
        .some(s) { print("{tag}:{s.left}|{s.right}") }
        .none { print("{tag}:none") }
      }
    }
  }
}

fn main() <Console, Alloc> {
  show("r", fail_rhs())
  show("re", fail_rhs_empty())
  show("l", fail_lhs())
  show("le", fail_lhs_empty())
  show("ne", fail_ne())
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(out.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "r:[3, 4, 3]|[3, 5]\nre:[3, 4, 3]|[]\nl:[1, 2]|[3, 4, 3]\nle:[]|[3, 4, 3]\nne:[3, 4, 3]|[3, 4, 3]\n"
    );
}

fn list_eq_refuses_mismatched_element_type() {
    let cases = [
        // RHS list literal has wrong element type.
        r#"fn main() <Alloc> {
  xs: List[Int] = [1, 2]
  _ = xs == ["a"]
}
"#,
        // LHS list literal has wrong element type.
        r#"fn main() <Alloc> {
  xs: List[Int] = [1, 2]
  _ = ["a"] == xs
}
"#,
        // Nested list literal has wrong inner element type.
        r#"fn main() <Alloc> {
  xs: List[List[Int]] = [[1]]
  _ = xs == [["a"]]
}
"#,
        // Inside expect { ... } (RHS).
        r#"use std.test (expect)

fn main() <Alloc> {
  xs: List[Int] = [1, 2]
  _ = expect { xs == ["a"] }
}
"#,
        // Inside expect { ... } (LHS).
        r#"use std.test (expect)

fn main() <Alloc> {
  xs: List[Int] = [1, 2]
  _ = expect { ["a"] == xs }
}
"#,
    ];
    for source in cases {
        let err = check(source.as_bytes())
            .expect_err(&format!("expected type error for:\n{source}"));
        let text = format!("{err:?}");
        assert!(
            (text.contains("text") || text.contains("str")) && text.contains("Int"),
            "expected element type mismatch naming `text`/`str` and `Int`, got:\n{text}\nfor:\n{source}"
        );
    }
}

fn fixed_size_array_equality_still_works() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect)

fn check_arrays() -> Result[(), Failed] {
  a = [1, 2] == [1, 2]
  b = [1, 2] != [1, 2]
  arr: [2]Int = [1, 2]
  c = arr == [1, 2]
  d = arr != [1, 3]
  e = [1, 2] == arr
  f = [1, 3] != arr
  try expect { a and not b and c and d and e and f }
  try expect { [1, 2] == [1, 2] }
  try expect { arr == [1, 2] }
  expect { [1, 3] != arr }
}

fn main() <Console, Alloc> {
  match check_arrays() {
    .ok(_) { print("ok") }
    .err(f) { print("err: {f.check}") }
  }
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n");
}

fn list_eq_temporary_literals_drop_without_leak_or_uaf() {
    let program_for = |rounds: u64| {
        format!(
            r#"use std.console (Console, print)
use std.int (wrapping_add)

fn rows() -> List[Int] <Alloc> {{ [3, 4, 3, 5, 6, 7, 8, 9] }}

fn nested() -> List[List[Int]] <Alloc> {{ [[1, 2, 3], [4, 5, 6]] }}

fn words() -> List[str] <Alloc> {{ ["alpha", "beta", "gamma"] }}

fn main() <Console, Alloc> {{
  mut hits: u64 = 0
  loop _ in 0..{rounds} {{
    if rows() == [3, 4, 3, 5, 6, 7, 8, 9] {{ hits = wrapping_add(hits, 1) }}
    if [3, 4, 3, 5, 6, 7, 8, 9] == rows() {{ hits = wrapping_add(hits, 1) }}
    if rows() != [1, 2, 3] {{ hits = wrapping_add(hits, 1) }}
    if [1, 2, 3] != rows() {{ hits = wrapping_add(hits, 1) }}
    if rows() != [] {{ hits = wrapping_add(hits, 1) }}
    if [] != rows() {{ hits = wrapping_add(hits, 1) }}
    if nested() == [[1, 2, 3], [4, 5, 6]] {{ hits = wrapping_add(hits, 1) }}
    if [[1, 2, 3], [4, 5, 6]] == nested() {{ hits = wrapping_add(hits, 1) }}
    if words() == ["alpha", "beta", "gamma"] {{ hits = wrapping_add(hits, 1) }}
    if ["alpha", "beta", "gamma"] == words() {{ hits = wrapping_add(hits, 1) }}
  }}
  print("{{hits}}")
}}
"#
        )
    };

    let run_checked = |rounds: u64| -> (Vec<u8>, usize) {
        let source = program_for(rounds);
        let mut program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(scalar::check(&program), Ok(()));
        let (plain, peak) = scalar::run_peak_memory(&program, usize::MAX);
        assert_eq!(plain.status, 0);
        handler::poison_freed(&mut program);
        assert_eq!(scalar::check(&program), Ok(()));
        let (poisoned, _) = scalar::run_poisoning_freed_frames(&program, usize::MAX);
        assert_eq!(poisoned.status, 0);
        assert_eq!(poisoned.stdout, plain.stdout);
        (plain.stdout, peak)
    };

    let (out_small, peak_small) = run_checked(5);
    let (out_large, peak_large) = run_checked(80);
    assert_eq!(String::from_utf8_lossy(&out_small), "50\n");
    assert_eq!(String::from_utf8_lossy(&out_large), "800\n");
    assert!(
        peak_large <= peak_small * 2 + 4096,
        "temporary list literals in ==/!= leaked memory across loop rounds: small={peak_small}B, large={peak_large}B"
    );
}
