//! Tests for `std.text` (`contains`, `starts_with`, `ends_with`), generic
//! `abs` (`Abs[T, out R]` and free `abs` in `std.int` and `std.float`), and
//! free `std.cli.parse`.

use smith::lower;
use smith::scalar;

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "std_text_contains_starts_with_and_ends_with_handle_empty_utf8_and_boundaries",
        std_text_contains_starts_with_and_ends_with_handle_empty_utf8_and_boundaries,
    ),
    (
        "std_abs_handles_signed_ints_including_min_and_floats_including_neg_zero",
        std_abs_handles_signed_ints_including_min_and_floats_including_neg_zero,
    ),
    (
        "std_cli_free_parse_infers_target_type_and_supports_program_default",
        std_cli_free_parse_infers_target_type_and_supports_program_default,
    ),
    (
        "try_expected_type_hint_preserves_widening_and_custom_try",
        try_expected_type_hint_preserves_widening_and_custom_try,
    ),
];

pub const MACHINE: &[Test] = &[(
    "std_text_abs_cli_native_matches_evaluator",
    std_text_abs_cli_native_matches_evaluator,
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

const TEXT_PROGRAM: &str = r#"use std.console (Console, print)
use std.text (contains, ends_with, starts_with)

fn main() <Console, Alloc> {
  // Empty needle / prefix / suffix.
  print("empty:{contains("abc", "")},{contains("", "")},{starts_with("abc", "")},{starts_with("", "")},{ends_with("abc", "")},{ends_with("", "")}")

  // Longer needle / prefix / suffix than haystack / text.
  print("longer:{contains("ab", "abc")},{contains("", "a")},{starts_with("ab", "abc")},{starts_with("", "a")},{ends_with("ab", "abc")},{ends_with("", "a")}")

  // Exact match and boundary matches.
  print("bounds:{contains("hello", "hello")},{contains("hello", "he")},{contains("hello", "ell")},{contains("hello", "lo")},{contains("hello", "hx")}")
  print("edges:{starts_with("hello", "hello")},{starts_with("hello", "hel")},{starts_with("hello", "ell")},{ends_with("hello", "hello")},{ends_with("hello", "llo")},{ends_with("hello", "ell")}")

  // Multi-byte UTF-8.
  print("utf8:{contains("café", "é")},{contains("café", "afé")},{contains("日本語テスト", "語テ")},{contains("🚀🎉✨", "🎉")}")
  print("utf8_edges:{starts_with("café", "caf")},{starts_with("日本語", "日本")},{starts_with("🚀🎉", "🚀")},{ends_with("café", "fé")},{ends_with("日本語", "本語")},{ends_with("🚀🎉", "🎉")}")
  print("utf8_miss:{contains("café", "e")},{starts_with("日本語", "本")},{ends_with("🚀🎉", "🚀")}")
}
"#;

fn std_text_contains_starts_with_and_ends_with_handle_empty_utf8_and_boundaries() {
    let out = eval_stdout(TEXT_PROGRAM);
    let expected = "\
empty:true,true,true,true,true,true
longer:false,false,false,false,false,false
bounds:true,true,true,true,false
edges:true,true,false,true,true,false
utf8:true,true,true,true
utf8_edges:true,true,true,true,true,true
utf8_miss:false,false,false
";
    assert_eq!(out, expected);
}

const ABS_PROGRAM: &str = r#"use std.console (Console, print)
use std.float
use std.int (abs)

fn main() <Console, Alloc> {
  // i8
  a8_min: i8 = -128
  a8_neg: i8 = -1
  a8_zero: i8 = 0
  a8_pos: i8 = 127
  print("i8:{abs(a8_min)},{abs(a8_neg)},{abs(a8_zero)},{abs(a8_pos)}")

  // i16
  a16_min: i16 = -32768
  a16_neg: i16 = -42
  a16_zero: i16 = 0
  a16_pos: i16 = 32767
  print("i16:{abs(a16_min)},{abs(a16_neg)},{abs(a16_zero)},{abs(a16_pos)}")

  // i32
  a32_min: i32 = -2147483648
  a32_neg: i32 = -123456
  a32_zero: i32 = 0
  a32_pos: i32 = 2147483647
  print("i32:{abs(a32_min)},{abs(a32_neg)},{abs(a32_zero)},{abs(a32_pos)}")

  // i64
  a64_min: i64 = -9223372036854775808
  a64_neg: i64 = -9876543210
  a64_zero: i64 = 0
  a64_pos: i64 = 9223372036854775807
  print("i64:{abs(a64_min)},{abs(a64_neg)},{abs(a64_zero)},{abs(a64_pos)}")

  // f32 via std.float.abs and std.int.abs
  f32_neg: f32 = -3.5
  f32_pos: f32 = 2.25
  f32_nzero: f32 = -0.0
  f32_pzero: f32 = 0.0
  f32_nan: f32 = 0.0 / 0.0
  f32_nz_abs: f32 = float.abs(f32_nzero)
  f32_nan_abs: f32 = abs(f32_nan)
  print("f32:{float.abs(f32_neg)},{abs(f32_pos)},{f32_nz_abs == 0.0},{1.0 / f32_nz_abs > 0.0},{abs(f32_pzero) == 0.0},{f32_nan_abs}")

  // f64 via std.float.abs and std.int.abs
  f64_neg: f64 = -12.75
  f64_pos: f64 = 4.5
  f64_nzero: f64 = -0.0
  f64_ninf: f64 = -1.0 / 0.0
  f64_nan: f64 = 0.0 / 0.0
  f64_nz_abs: f64 = float.abs(f64_nzero)
  f64_nan_abs: f64 = float.abs(f64_nan)
  print("f64:{float.abs(f64_neg)},{abs(f64_pos)},{f64_nz_abs == 0.0},{1.0 / f64_nz_abs > 0.0},{float.abs(f64_ninf) > 0.0},{f64_nan_abs}")
}
"#;

fn std_abs_handles_signed_ints_including_min_and_floats_including_neg_zero() {
    let out = eval_stdout(ABS_PROGRAM);
    let expected = "\
i8:128,1,0,127
i16:32768,42,0,32767
i32:2147483648,123456,0,2147483647
i64:9223372036854775808,9876543210,0,9223372036854775807
f32:3.5,2.25,true,true,true,nan
f64:12.75,4.5,true,true,true,nan
";
    assert_eq!(out, expected);
}

const CLI_FREE_PARSE_PROGRAM: &str = r#"use std.cli
use std.cli (CliError)
use std.console (Console, print)
use std.list (freeze)
use std.text (contains)

// Formats and repeats a greeting message.
struct GreetArgs {
  // Person or group to greet.
  name: str
  // Greeting prefix.
  greeting: str = "Hello"
  // Number of times to repeat the greeting.
  count: 1..100 = 1
}

fn parse_return_inferred(args: Slice[str]) -> Result[GreetArgs, CliError] <Alloc> {
  cli.parse(args, program: "greet")
}

fn parse_with_try(args: Slice[str]) -> Result[str, CliError] <Alloc> {
  cfg: GreetArgs = try cli.parse(args, program: "greet")
  .ok("{cfg.greeting}, {cfg.name} (x{cfg.count})")
}

fn parse_default_program(args: Slice[str]) -> Result[GreetArgs, CliError] <Alloc> {
  cli.parse(args)
}

fn main() <Console, Alloc> {
  a1: List[str] = ["--name", "Ada", "--count=3"]
  match parse_return_inferred(freeze(take a1)) {
    .ok(cfg) { print("1:{cfg.greeting},{cfg.name},{cfg.count}") }
    .err(e) { print("1:ERR:{e}") }
  }

  a2: List[str] = ["--name=Smith", "--greeting", "Hi"]
  match parse_with_try(freeze(take a2)) {
    .ok(msg) { print("2:{msg}") }
    .err(e) { print("2:ERR:{e}") }
  }

  a3: List[str] = ["--name", "World"]
  match parse_default_program(freeze(take a3)) {
    .ok(cfg) { print("3:{cfg.greeting},{cfg.name},{cfg.count}") }
    .err(e) { print("3:ERR:{e}") }
  }

  a4: List[str] = ["--help"]
  match parse_return_inferred(freeze(take a4)) {
    .err(.help(text)) { print("4:{contains(text, "greet")},{contains(text, "--count")}") }
    _ { print("4:UNEXPECTED") }
  }
}
"#;

fn std_cli_free_parse_infers_target_type_and_supports_program_default() {
    let out = eval_stdout(CLI_FREE_PARSE_PROGRAM);
    let expected = "\
1:Hello,Ada,3
2:Hi, Smith (x1)
3:Hello,World,1
4:true,true
";
    assert_eq!(out, expected);
}

const TRY_HINT_REGRESSION_PROGRAM: &str = r#"use std.console (Console, print)

enum MyBox[T] {
  full: T
  empty
}

impl[T, U] Try[MyBox[T], Result[U, str], T] {
  fn split(c: take MyBox[T]) -> Flow[T, Result[U, str]] {
    match c {
      .full(v) { .go(v) }
      .empty { .stop(.err("empty")) }
    }
  }
}

fn get_small() -> Result[0..10, str] {
  .ok(5)
}

fn widen_try_if(flag: bool) -> Result[i64, str] {
  x: i64 = try if flag { get_small() } else { .err("no") }
  .ok(x)
}

fn widen_try_call() -> Result[i64, str] {
  x: i64 = try get_small()
  .ok(x)
}

fn make_box() -> MyBox[i32] {
  .full(42)
}

fn custom_try_if(flag: bool) -> Result[i32, str] {
  x: i32 = try if flag { make_box() } else { MyBox.empty }
  .ok(x)
}

fn custom_try_call() -> Result[i32, str] {
  x: i32 = try make_box()
  .ok(x)
}

fn main() <Console, Alloc> {
  match widen_try_if(true) {
    .ok(v) { print("widen_if_t:{v}") }
    .err(e) { print("widen_if_t:ERR:{e}") }
  }
  match widen_try_if(false) {
    .ok(v) { print("widen_if_f:{v}") }
    .err(e) { print("widen_if_f:ERR:{e}") }
  }
  match widen_try_call() {
    .ok(v) { print("widen_call:{v}") }
    .err(e) { print("widen_call:ERR:{e}") }
  }
  match custom_try_if(true) {
    .ok(v) { print("custom_if_t:{v}") }
    .err(e) { print("custom_if_t:ERR:{e}") }
  }
  match custom_try_if(false) {
    .ok(v) { print("custom_if_f:{v}") }
    .err(e) { print("custom_if_f:ERR:{e}") }
  }
  match custom_try_call() {
    .ok(v) { print("custom_call:{v}") }
    .err(e) { print("custom_call:ERR:{e}") }
  }
}
"#;

fn try_expected_type_hint_preserves_widening_and_custom_try() {
    let out = eval_stdout(TRY_HINT_REGRESSION_PROGRAM);
    let expected = "\
widen_if_t:5
widen_if_f:ERR:no
widen_call:5
custom_if_t:42
custom_if_f:ERR:empty
custom_call:42
";
    assert_eq!(out, expected);
}

fn std_text_abs_cli_native_matches_evaluator() {
    for source in [TEXT_PROGRAM, ABS_PROGRAM, CLI_FREE_PARSE_PROGRAM] {
        let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
        let outcome = scalar::run(&scalar::passes(&program));
        assert_eq!(outcome.status, 0);
        for target in runnable() {
            runs_as(source.as_bytes(), target, &outcome);
        }
    }
}
