//! Tests for `std.text` ASCII case helpers: `to_ascii_lower`, `to_ascii_upper`,
//! `eq_ignore_ascii_case`, and `contains_ignore_ascii_case`.

use smith::lower;
use smith::scalar::{self, Op};

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "text_ascii_case_to_lower_and_to_upper_handle_empty_boundaries_mixed_and_utf8",
        text_ascii_case_to_lower_and_to_upper_handle_empty_boundaries_mixed_and_utf8,
    ),
    (
        "text_ascii_case_eq_and_contains_handle_empty_boundaries_utf8_and_lengths",
        text_ascii_case_eq_and_contains_handle_empty_boundaries_utf8_and_lengths,
    ),
    (
        "text_ascii_case_eq_and_contains_perform_zero_heap_allocation",
        text_ascii_case_eq_and_contains_perform_zero_heap_allocation,
    ),
];

pub const MACHINE: &[Test] = &[(
    "every_executable_runs_text_ascii_case_as_the_evaluator_does",
    every_executable_runs_text_ascii_case_as_the_evaluator_does,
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

const FOLD_PROGRAM: &str = r##"use std.console (Console, print)
use std.text (to_ascii_lower, to_ascii_upper)

fn main() <Console, Alloc> {
  // Empty strings.
  print("empty:[{to_ascii_lower("")}],[{to_ascii_upper("")}]")

  // Mixed ASCII with digits and punctuation.
  print("mixed_lo:{to_ascii_lower("Hello, World! 123")}")
  print("mixed_up:{to_ascii_upper("Hello, World! 123")}")

  // Exact ASCII boundary characters: '@'(64), 'A'(65), 'Z'(90), '['(91), '`'(96), 'a'(97), 'z'(122), '{'(123).
  bounds = #"@AZ[`az{"#
  print("bounds_lo:{to_ascii_lower(bounds)}")
  print("bounds_up:{to_ascii_upper(bounds)}")

  // Multi-byte UTF-8 preservation.
  print("cafe:{to_ascii_lower("Café")}|{to_ascii_upper("Café")}")
  print("uber:{to_ascii_lower("ÜBER")}|{to_ascii_upper("ÜBER")}")
  print("emoji:{to_ascii_lower("Hello 🌍🚀 Café")}|{to_ascii_upper("Hello 🌍🚀 Café")}")
  print("cjk:{to_ascii_lower("日本語AbC")}|{to_ascii_upper("日本語AbC")}")
}
"##;

const COMPARE_PROGRAM: &str = r##"use std.console (Console, print)
use std.text (contains_ignore_ascii_case, eq_ignore_ascii_case)

fn main() <Console, Alloc> {
  // eq_ignore_ascii_case: empty and length mismatch.
  print("eq_empty:{eq_ignore_ascii_case("", "")},{eq_ignore_ascii_case("", "a")},{eq_ignore_ascii_case("a", "")}")
  print("eq_mixed:{eq_ignore_ascii_case("Content-Type", "content-type")},{eq_ignore_ascii_case("GET", "get")},{eq_ignore_ascii_case("abc", "abcd")}")

  // eq_ignore_ascii_case: ASCII boundaries ('@' + 32 == '`', '[' + 32 == '{').
  print("eq_bounds:{eq_ignore_ascii_case("@", "`")},{eq_ignore_ascii_case("[", #"{ "#)},{eq_ignore_ascii_case("[", #"{"#)},{eq_ignore_ascii_case("AZ", "az")},{eq_ignore_ascii_case(#"@AZ[`az{"#, #"@az[`AZ{"#)}")

  // eq_ignore_ascii_case: multi-byte UTF-8 bytes are not case-folded.
  print("eq_utf8:{eq_ignore_ascii_case("Café", "CAFé")},{eq_ignore_ascii_case("Café", "CAFÉ")},{eq_ignore_ascii_case("ÜBER", "ÜbeR")},{eq_ignore_ascii_case("ÜBER", "über")},{eq_ignore_ascii_case("🚀Go", "🚀gO")}")

  // contains_ignore_ascii_case: empty needle and longer needle than haystack.
  print("ct_empty:{contains_ignore_ascii_case("abc", "")},{contains_ignore_ascii_case("", "")}")
  print("ct_longer:{contains_ignore_ascii_case("", "a")},{contains_ignore_ascii_case("ab", "abc")}")

  // contains_ignore_ascii_case: exact, start, middle, end, miss.
  print("ct_pos:{contains_ignore_ascii_case("Hello World", "hello world")},{contains_ignore_ascii_case("Hello World", "HELLO")},{contains_ignore_ascii_case("Hello World", "o w")},{contains_ignore_ascii_case("Hello World", "WORLD")},{contains_ignore_ascii_case("Hello World", "wrold")}")

  // contains_ignore_ascii_case: ASCII boundaries.
  print("ct_bounds:{contains_ignore_ascii_case("@[", #"`{"#)},{contains_ignore_ascii_case("a@AZ[z", "@az[")}")

  // contains_ignore_ascii_case: multi-byte UTF-8.
  print("ct_utf8:{contains_ignore_ascii_case("Café Latte", "fé l")},{contains_ignore_ascii_case("Café Latte", "FÉ L")},{contains_ignore_ascii_case("ÜBER Alles", "Übe")},{contains_ignore_ascii_case("🚀Hello🎉", "hElLo")},{contains_ignore_ascii_case("🚀Hello🎉", "🎉")}")
}
"##;

fn text_ascii_case_to_lower_and_to_upper_handle_empty_boundaries_mixed_and_utf8() {
    let out = eval_stdout(FOLD_PROGRAM);
    let expected = "\
empty:[],[]
mixed_lo:hello, world! 123
mixed_up:HELLO, WORLD! 123
bounds_lo:@az[`az{
bounds_up:@AZ[`AZ{
cafe:café|CAFé
uber:Über|ÜBER
emoji:hello 🌍🚀 café|HELLO 🌍🚀 CAFé
cjk:日本語abc|日本語ABC
";
    assert_eq!(out, expected);
}

fn text_ascii_case_eq_and_contains_handle_empty_boundaries_utf8_and_lengths() {
    let out = eval_stdout(COMPARE_PROGRAM);
    let expected = "\
eq_empty:true,false,false
eq_mixed:true,true,false
eq_bounds:false,false,false,true,true
eq_utf8:true,false,true,false,true
ct_empty:true,true
ct_longer:false,false
ct_pos:true,true,true,true,false
ct_bounds:false,true
ct_utf8:true,false,true,true,true
";
    assert_eq!(out, expected);
}

fn text_ascii_case_eq_and_contains_perform_zero_heap_allocation() {
    let source = r#"use std.text (contains_ignore_ascii_case, eq_ignore_ascii_case)

fn check_headers(h: str, needle: str) -> bool {
  eq_ignore_ascii_case(h, "Content-Type") or contains_ignore_ascii_case(h, needle)
}

fn main() {
  _ = check_headers("content-type", "TYPE")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let optimized = scalar::passes(&program);
    let has_alloc = optimized.functions.iter().any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|inst| {
                matches!(
                    inst.op,
                    Op::System {
                        call: scalar::System::Allocate,
                        ..
                    }
                )
            })
    });
    assert!(
        !has_alloc,
        "eq_ignore_ascii_case and contains_ignore_ascii_case must perform zero heap allocation in lowered IR"
    );
}

fn every_executable_runs_text_ascii_case_as_the_evaluator_does() {
    for source in [FOLD_PROGRAM, COMPARE_PROGRAM] {
        let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
        let outcome = scalar::run(&scalar::passes(&program));
        assert_eq!(outcome.status, 0);
        for target in runnable() {
            runs_as(source.as_bytes(), target, &outcome);
        }
    }
}
