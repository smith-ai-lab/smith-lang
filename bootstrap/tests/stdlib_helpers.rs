//! Tests for `std.list.get`, `std.text.from_utf8_bytes`, and `std.time.elapsed_ms`.

use smith::scalar;
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "list_get_property_matches_bounds_for_every_index",
        list_get_property_matches_bounds_for_every_index,
    ),
    (
        "list_get_works_on_lists_slices_and_str_without_alloc",
        list_get_works_on_lists_slices_and_str_without_alloc,
    ),
    (
        "text_from_utf8_bytes_handles_empty_valid_and_invalid_utf8",
        text_from_utf8_bytes_handles_empty_valid_and_invalid_utf8,
    ),
    (
        "time_elapsed_ms_matches_scripted_clock_for_forward_equal_and_backward",
        time_elapsed_ms_matches_scripted_clock_for_forward_equal_and_backward,
    ),
];

pub const MACHINE: &[Test] = &[(
    "stdlib_helpers_native_matches_evaluator",
    stdlib_helpers_native_matches_evaluator,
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

fn list_get_property_matches_bounds_for_every_index() {
    let cases = |g: &mut Gen| {
        let len = g.below(8);
        let xs: Vec<usize> = (0..len).map(|_| g.below(1000)).collect();
        let idx = g.below(12);
        (xs, idx)
    };
    generate::check(9687, 16, cases, |(xs, idx)| {
        let list_lit = xs
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let expected = match xs.get(*idx) {
            Some(v) => format!(".some({v})\n"),
            None => ".none\n".to_string(),
        };
        let source = format!(
            "use std.console (Console, print)\n\
             use std.list (get)\n\n\
             fn main() <Console, Alloc> {{\n\
               xs: List[u64] = [{list_lit}]\n\
               print(\"{{get(xs, {idx})}}\")\n\
             }}\n"
        );
        assert_eq!(eval_stdout(&source), expected, "for xs={xs:?} idx={idx}");
    });
}

fn list_get_works_on_lists_slices_and_str_without_alloc() {
    // Pure function using `list.get` needs no `Alloc`.
    let pure = r#"use std.list (get)

fn first_byte(s: str) -> Option[Byte] {
  get(s, 0)
}

fn at_slice(s: Slice[u64], i: Nat) -> Option[u64] {
  get(s, i)
}

fn main() {
  _ = first_byte("hi")
  s: Slice[u64] = [10, 20]
  _ = at_slice(s, 1)
}
"#;
    check(pure.as_bytes()).unwrap_or_else(|e| panic!("expected pure list.get to check: {e:?}"));

    let source = r#"use std.console (Console, print)
use std.list (get)

fn main() <Console, Alloc> {
  empty: List[str] = []
  words: List[str] = ["alpha", "beta"]
  slice: Slice[u64] = [7, 8, 9]
  print("{get(empty, 0)} {get(words, 0)} {get(words, 1)} {get(words, 2)}")
  print("{get(slice, 0)} {get(slice, 2)} {get(slice, 3)}")
  print("{get("abc", 0)} {get("abc", 2)} {get("abc", 3)}")
}
"#;
    let expected = concat!(
        ".none .some(\"alpha\") .some(\"beta\") .none\n",
        ".some(7) .some(9) .none\n",
        ".some(97) .some(99) .none\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn text_from_utf8_bytes_handles_empty_valid_and_invalid_utf8() {
    // Pure wrapper taking a `List[Byte]` needs no `Alloc`.
    let pure = r#"use std.text (Utf8Error, from_utf8_bytes)

fn convert(bytes: take List[Byte]) -> Result[str, Utf8Error] {
  from_utf8_bytes(take bytes)
}

fn main() {
  _ = convert([])
}
"#;
    check(pure.as_bytes())
        .unwrap_or_else(|e| panic!("expected pure from_utf8_bytes to check: {e:?}"));

    let source = r#"use std.console (Console, print)
use std.list (push)
use std.text (from_utf8_bytes)

fn main() <Console, Alloc> {
  empty: List[Byte] = []
  print("empty:{from_utf8_bytes(take empty)}")

  mut ascii: List[Byte] = []
  push(mut ascii, 'h')
  push(mut ascii, 'i')
  print("ascii:{from_utf8_bytes(take ascii)}")

  // "café" = [99, 97, 102, 195, 169]
  mut utf8: List[Byte] = [99, 97, 102, 195, 169]
  print("utf8:{from_utf8_bytes(take utf8)}")

  // Invalid continuation byte at index 1.
  mut bad: List[Byte] = [97, 255, 98]
  match from_utf8_bytes(take bad) {
    .ok(s) { print("bad:ok:{s}") }
    .err(e) { print("bad:err:{e.at}") }
  }

  // Truncated 2-byte sequence at index 0.
  mut trunc: List[Byte] = [195]
  match from_utf8_bytes(take trunc) {
    .ok(s) { print("trunc:ok:{s}") }
    .err(e) { print("trunc:err:{e.at}") }
  }
}
"#;
    let expected = concat!(
        "empty:.ok(\"\")\n",
        "ascii:.ok(\"hi\")\n",
        "utf8:.ok(\"café\")\n",
        "bad:err:1\n",
        "trunc:err:0\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn time_elapsed_ms_matches_scripted_clock_for_forward_equal_and_backward() {
    let cases = |g: &mut Gen| (g.below(10_000), g.below(10_000));
    generate::check(9688, 12, cases, |(start_ms, now_ms)| {
        let expected = now_ms.saturating_sub(*start_ms);
        let source = format!(
            "use std.console (Console, print)\n\
             use std.time (Time, elapsed_ms, instant, now)\n\n\
             fn main() <Console, Alloc> {{\n\
               mut calls: u64 = 0\n\
               measured = Time(\n\
                 now: {{\n\
                   c = calls\n\
                   calls = if c == 0 {{ 1 }} else {{ 2 }}\n\
                   if c == 0 {{ instant({start_ms}) }} else {{ instant({now_ms}) }}\n\
                 }},\n\
                 sleep: fn(_d) {{ }},\n\
                 body: {{\n\
                   t0 = now()\n\
                   elapsed_ms(t0)\n\
                 }},\n\
               )\n\
               print(\"{{measured}}\")\n\
             }}\n"
        );
        assert_eq!(
            eval_stdout(&source),
            format!("{expected}\n"),
            "for start_ms={start_ms} now_ms={now_ms}"
        );
    });
}

const PARITY_PROGRAM: &str = r#"use std.console (Console, print)
use std.list (get, push)
use std.text (from_utf8_bytes)
use std.time (Time, elapsed_ms, instant, now)

fn main() <Console, Alloc> {
  xs: List[u64] = [10, 20, 30]
  print("get:{get(xs, 0)}:{get(xs, 2)}:{get(xs, 3)}")

  mut buf: List[Byte] = []
  push(mut buf, 'o')
  push(mut buf, 'k')
  print("utf8:{from_utf8_bytes(take buf) ?? ""}")

  mut bad: List[Byte] = [65, 255]
  match from_utf8_bytes(take bad) {
    .ok(_) { print("bad:ok") }
    .err(e) { print("bad:err:{e.at}") }
  }

  mut step: u64 = 0
  dt = Time(
    now: {
      s = step
      step = if s == 0 { 1 } else { 2 }
      if s == 0 { instant(1000) } else { instant(1250) }
    },
    sleep: fn(_d) { },
    body: {
      t0 = now()
      elapsed_ms(t0)
    },
  )
  print("elapsed:{dt}")
}
"#;

fn stdlib_helpers_native_matches_evaluator() {
    let program = lower(PARITY_PROGRAM.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    for target in runnable() {
        runs_as(PARITY_PROGRAM.as_bytes(), target, &outcome);
    }
}
