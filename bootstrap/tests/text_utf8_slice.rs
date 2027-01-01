//! Tests for `std.text` bounded UTF-8 slicing and truncation helpers:
//! `truncate_bytes`, `char_count`, `slice_chars`, and `take_chars`.

use smith::scalar;
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "text_utf8_slice_examples_and_edge_cases_compile_and_match",
        text_utf8_slice_examples_and_edge_cases_compile_and_match,
    ),
    (
        "text_utf8_slice_matches_rust_on_generated_utf8_strings",
        text_utf8_slice_matches_rust_on_generated_utf8_strings,
    ),
    (
        "text_utf8_slice_carries_no_alloc_and_requests_no_memory",
        text_utf8_slice_carries_no_alloc_and_requests_no_memory,
    ),
];

pub const MACHINE: &[Test] = &[(
    "every_executable_runs_text_utf8_slice_as_the_evaluator_does",
    every_executable_runs_text_utf8_slice_as_the_evaluator_does,
)];

fn eval_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(
        outcome.status,
        0,
        "status={} stdout={}",
        outcome.status,
        String::from_utf8_lossy(&outcome.stdout)
    );
    String::from_utf8(outcome.stdout).expect("utf-8 stdout")
}

const EDGE_PROGRAM: &str = r#"use std.console (Console, print)
use std.text (char_count, slice_chars, take_chars, truncate_bytes)

fn preview(s: str) -> (str, str, str, Nat) {
  (truncate_bytes(s, 4), slice_chars(s, 1, 3), take_chars(s, 2), char_count(s))
}

fn check_ensures(s: str) -> Nat {
  c = char_count(s)
  s.size - c
}

fn main() <Console, Alloc> {
  // Doc example from knowledge/library/text.md.
  print("preview:{preview("aé中😀")}")

  // Ensures postcondition of char_count usable by arith without runtime checks.
  print("ensures:{check_ensures("aé中😀")}")

  // Empty string.
  print("empty:{truncate_bytes("", 0)}|{truncate_bytes("", 5)}|{char_count("")}|{slice_chars("", 0, 0)}|{slice_chars("", 0, 5)}|{take_chars("", 3)}")

  // ASCII string.
  print("ascii:{truncate_bytes("hello", 0)}|{truncate_bytes("hello", 3)}|{truncate_bytes("hello", 5)}|{truncate_bytes("hello", 99)}|{char_count("hello")}")
  print("ascii_slice:{slice_chars("hello", 1, 4)}|{slice_chars("hello", 3, 2)}|{slice_chars("hello", 5, 8)}|{take_chars("hello", 0)}|{take_chars("hello", 3)}|{take_chars("hello", 99)}")

  // Every byte boundary of "aé中😀" (1 + 2 + 3 + 4 = 10 bytes).
  s = "aé中😀"
  print("tb0:{truncate_bytes(s, 0)}|tb1:{truncate_bytes(s, 1)}|tb2:{truncate_bytes(s, 2)}|tb3:{truncate_bytes(s, 3)}|tb4:{truncate_bytes(s, 4)}|tb5:{truncate_bytes(s, 5)}")
  print("tb6:{truncate_bytes(s, 6)}|tb7:{truncate_bytes(s, 7)}|tb8:{truncate_bytes(s, 8)}|tb9:{truncate_bytes(s, 9)}|tb10:{truncate_bytes(s, 10)}|tb99:{truncate_bytes(s, 99)}")

  // Single multi-byte characters truncated below their byte length.
  print("single:{truncate_bytes("é", 1)}|{truncate_bytes("中", 2)}|{truncate_bytes("😀", 3)}|{truncate_bytes("😀", 4)}")

  // Char slicing with clamping and inverted ranges.
  print("sc:{slice_chars(s, 0, 0)}|{slice_chars(s, 0, 1)}|{slice_chars(s, 0, 4)}|{slice_chars(s, 0, 10)}|{slice_chars(s, 2, 4)}|{slice_chars(s, 3, 9)}|{slice_chars(s, 4, 8)}|{slice_chars(s, 3, 1)}")
  print("tk:{take_chars(s, 0)}|{take_chars(s, 1)}|{take_chars(s, 3)}|{take_chars(s, 4)}|{take_chars(s, 10)}")
}
"#;

fn text_utf8_slice_examples_and_edge_cases_compile_and_match() {
    let expected = concat!(
        "preview:(\"aé\", \"é中\", \"aé\", 4)\n",
        "ensures:6\n",
        "empty:||0|||\n",
        "ascii:|hel|hello|hello|5\n",
        "ascii_slice:ell||||hel|hello\n",
        "tb0:|tb1:a|tb2:a|tb3:aé|tb4:aé|tb5:aé\n",
        "tb6:aé中|tb7:aé中|tb8:aé中|tb9:aé中|tb10:aé中😀|tb99:aé中😀\n",
        "single:|||😀\n",
        "sc:|a|aé中😀|aé中😀|中😀|😀||\n",
        "tk:|a|aé中|aé中😀|aé中😀\n",
    );
    assert_eq!(eval_stdout(EDGE_PROGRAM), expected);
}

const CHARS: &[char] = &['a', 'b', ' ', 'é', '€', '中', '\u{1F600}'];

#[derive(Debug)]
struct SliceCase {
    s: String,
    max_bytes: usize,
    start: usize,
    end: usize,
    count: usize,
}

fn slice_batch(g: &mut Gen) -> Vec<SliceCase> {
    (0..12)
        .map(|_| {
            let s: String = (0..g.below(7)).map(|_| *g.pick(CHARS)).collect();
            let char_len = s.chars().count();
            let max_bytes = g.below(s.len() + 3);
            let start = g.below(char_len + 3);
            let end = g.below(char_len + 3);
            let count = g.below(char_len + 3);
            SliceCase {
                s,
                max_bytes,
                start,
                end,
                count,
            }
        })
        .collect()
}

fn rust_truncate_bytes(s: &str, max_bytes: usize) -> &str {
    if max_bytes >= s.len() {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn rust_slice_chars(s: &str, start: usize, end: usize) -> String {
    if start >= end {
        return String::new();
    }
    s.chars().skip(start).take(end - start).collect()
}

fn text_utf8_slice_matches_rust_on_generated_utf8_strings() {
    generate::check(3104, 4, slice_batch, |cases| {
        let mut body = String::new();
        let mut expected = String::new();
        for (idx, c) in cases.iter().enumerate() {
            let want_tb = rust_truncate_bytes(&c.s, c.max_bytes);
            let want_cc = c.s.chars().count();
            let want_sc = rust_slice_chars(&c.s, c.start, c.end);
            let want_tk = rust_slice_chars(&c.s, 0, c.count);
            body += &format!(
                "  s{idx} = \"{}\"\n  print(\"{{truncate_bytes(s{idx}, {}) == \"{want_tb}\"}} {{char_count(s{idx}) == {want_cc}}} {{slice_chars(s{idx}, {}, {}) == \"{want_sc}\"}} {{take_chars(s{idx}, {}) == \"{want_tk}\"}}\")\n",
                c.s, c.max_bytes, c.start, c.end, c.count
            );
            expected += "true true true true\n";
        }
        let source = format!(
            "use std.console (Console, print)\nuse std.text (char_count, slice_chars, take_chars, truncate_bytes)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
        );
        assert_eq!(eval_stdout(&source), expected, "for {source}");
    });
}

fn text_utf8_slice_carries_no_alloc_and_requests_no_memory() {
    let pure = r#"use std.text (char_count, slice_chars, take_chars, truncate_bytes)

fn check_pure(s: str) -> bool {
  a = truncate_bytes(s, 4)
  b = truncate_bytes(s, 1)
  c = char_count(s)
  d = slice_chars(s, 1, 3)
  e = take_chars(s, 2)
  a == "aé" and b == "a" and c == 4 and d == "é中" and e == "aé"
}

fn main() {
  ok = check_pure("aé中😀")
  if not ok { }
}
"#;
    assert_eq!(check(pure.as_bytes()).err().unwrap_or_default(), Vec::new());
    let program = lower(pure.as_bytes()).unwrap();
    let (outcome, taken) = scalar::run_taking(&scalar::passes(&program), usize::MAX);
    assert_eq!(outcome.status, 0);
    assert!(
        taken.is_empty(),
        "truncate_bytes/char_count/slice_chars/take_chars allocated memory: {taken:?}"
    );
}

fn every_executable_runs_text_utf8_slice_as_the_evaluator_does() {
    let program = lower(EDGE_PROGRAM.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    for target in runnable() {
        runs_as(EDGE_PROGRAM.as_bytes(), target, &outcome);
    }
}
