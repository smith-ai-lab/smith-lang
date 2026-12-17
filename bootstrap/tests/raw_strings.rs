//! Swift-style single-line raw string literals (`#"..."#`, `##"..."##`, ...).
//!
//! Raw strings disable `\` escapes and `{...}` interpolation, match the exact
//! opening `#` count on the closing delimiter, reject newlines/CR/EOF before
//! closing, and work anywhere a plain string literal works across evaluator
//! and native targets.

use smith::scalar::{self, Outcome};
use smith::{check, library_text, lower, lower_in};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "raw_string_json_multi_hash_and_patterns",
        raw_string_json_multi_hash_and_patterns,
    ),
    (
        "every_single_line_utf8_raw_string_evaluates_byte_for_byte",
        every_single_line_utf8_raw_string_evaluates_byte_for_byte,
    ),
    ("raw_string_lexical_errors", raw_string_lexical_errors),
    (
        "raw_strings_in_module_outline",
        raw_strings_in_module_outline,
    ),
];

pub const MACHINE: &[Test] = &[(
    "raw_strings_match_across_evaluator_and_native_targets",
    raw_strings_match_across_evaluator_and_native_targets,
)];

fn eval(source: &str) -> Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    scalar::run(&program)
}

fn raw_string_json_multi_hash_and_patterns() {
    let source = r####"use std.console (Console, print)

fn classify(s: str) -> str {
  match s {
    #"{"jsonrpc":"2.0","id":1}"# { "rpc" }
    ##"contains "# inside"## { "multi" }
    _ { "other" }
  }
}

fn main() <Console> {
  json = #"{"jsonrpc":"2.0","id":1}"#
  nested = ##"contains "# inside"##
  deeper = ###"say "## and "# and " end"###
  escapes = #"a\nb\tc\"d\\e\{f\}g{x}h}"#
  empty1 = #""#
  empty2 = ##""##
  print(json)
  print(nested)
  print(deeper)
  print(escapes)
  print(empty1)
  print(empty2)
  print(classify(json))
  print(classify(nested))
  if json is #"{"jsonrpc":"2.0","id":1}"# { print("is-ok") }
  if not (nested is #"{"jsonrpc":"2.0","id":1}"#) { print("is-no") }
}
"####;
    let expected = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1}\n",
        "contains \"# inside\n",
        "say \"## and \"# and \" end\n",
        "a\\nb\\tc\\\"d\\\\e\\{f\\}g{x}h}\n",
        "\n",
        "\n",
        "rpc\n",
        "multi\n",
        "is-ok\n",
        "is-no\n",
    );
    assert_eq!(
        eval(source),
        Outcome {
            stdout: expected.as_bytes().to_vec(),
            status: 0,
        }
    );

    // Raw string nested inside an interpolated string.
    let interp = r##"use std.console (Console, print)

fn main() <Console, Alloc> {
  print("wrapped:{#"{"a":1}"#}")
}
"##;
    assert_eq!(
        eval(interp),
        Outcome {
            stdout: b"wrapped:{\"a\":1}\n".to_vec(),
            status: 0,
        }
    );
}

/// Pieces used to generate arbitrary single-line UTF-8 strings containing
/// quotes, hashes, backslashes, braces, and multi-byte UTF-8 characters.
const PIECES: &[&str] = &[
    "a",
    " ",
    "\"",
    "#",
    "\"#",
    "\"##",
    "\\",
    "\\n",
    "\\t",
    "\\\"",
    "\\\\",
    "{",
    "}",
    "{x}",
    "é",
    "€",
    "中",
    "\u{1F600}",
];

/// Returns the smallest `#` count (>= 1) such that `"` followed by that many
/// `#` characters does not appear in `s`.
fn delimiter_hashes(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut max_after_quote = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] == b'#' {
                j += 1;
            }
            max_after_quote = max_after_quote.max(j - (i + 1));
            i = j;
        } else {
            i += 1;
        }
    }
    max_after_quote + 1
}

fn raw_sample(g: &mut Gen) -> (String, usize) {
    let mut s = String::new();
    for _ in 0..g.below(10) {
        s.push_str(g.pick(PIECES));
    }
    let min_hashes = delimiter_hashes(&s);
    let hashes = min_hashes + g.below(3);
    (s, hashes)
}

fn every_single_line_utf8_raw_string_evaluates_byte_for_byte() {
    generate::check(167601, 20, raw_sample, |(s, hashes)| {
        let delim = "#".repeat(*hashes);
        let source = format!(
            "use std.console (Console, print)\n\nfn main() <Console> {{\n  print({delim}\"{s}\"{delim})\n}}\n"
        );
        let mut expected = s.as_bytes().to_vec();
        expected.push(b'\n');
        assert_eq!(
            eval(&source),
            Outcome {
                stdout: expected,
                status: 0,
            },
            "hashes={hashes}, s={s:?}"
        );
    });
}

fn raw_string_lexical_errors() {
    // Unclosed at EOF (no quote, quote with too few hashes, empty body).
    for bad in [
        "fn main() {\n  s = #\"unclosed",
        "fn main() {\n  s = #\"unclosed\"",
        "fn main() {\n  s = ##\"unclosed\"#",
        "fn main() {\n  s = #\"",
    ] {
        let errs = check(bad.as_bytes()).expect_err(bad);
        assert!(
            errs.iter().any(|e| e.message.contains("no closing quote")),
            "expected unclosed error on {bad:?}, got {errs:?}"
        );
    }

    // Newline inside raw string is rejected (single-line only).
    let multiline = "fn main() {\n  s = #\"line1\nline2\"#\n}\n";
    let errs = check(multiline.as_bytes()).expect_err("multiline raw string");
    assert!(
        errs.iter().any(|e| e.message.contains("no closing quote")),
        "{errs:?}"
    );

    // Carriage return inside raw string is rejected.
    let cr = "fn main() {\n  s = #\"a\rb\"#\n}\n";
    let errs = check(cr.as_bytes()).expect_err("CR in raw string");
    assert!(
        errs.iter().any(|e| e.message.contains("carriage return")),
        "{errs:?}"
    );

    // Bare `#` or `##` not followed by `"` remains an unexpected character error.
    for bad in [
        "fn main() {\n  x = #foo\n}\n",
        "fn main() {\n  x = ##foo\n}\n",
        "fn main() {\n  x = #\n}\n",
        // Trailing `#` after closing delimiter is an unexpected character.
        "fn main() {\n  x = #\"ok\"##\n}\n",
    ] {
        let errs = check(bad.as_bytes()).expect_err(bad);
        assert!(
            errs.iter().any(|e| e.message.contains("unexpected character")),
            "expected unexpected character on {bad:?}, got {errs:?}"
        );
    }
}

fn raw_strings_match_across_evaluator_and_native_targets() {
    let source = r####"use std.console (Console, print)

fn main() <Console> {
  a = #"{"jsonrpc":"2.0","id":1}"#
  b = ##"contains "# and \n and {x} and é"##
  c = ###"quote" and "# and "## inside"###
  print(a)
  print(b)
  print(c)
  if a is #"{"jsonrpc":"2.0","id":1}"# { print("matched") }
}
"####;
    let said = eval(source);
    let expected = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1}\n",
        "contains \"# and \\n and {x} and é\n",
        "quote\" and \"# and \"## inside\n",
        "matched\n",
    );
    assert_eq!(
        said,
        Outcome {
            stdout: expected.as_bytes().to_vec(),
            status: 0,
        }
    );
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &said);
    }
}

/// A library module divided by `outline()` keeps items separated when raw
/// strings contain braces, quotes, backslashes, or inner `"#` sequences, both
/// at top level and inside `{...}` string interpolation, without falling back
/// to whole-file reading.
fn raw_strings_in_module_outline() {
    let module = r####"pub fn a() -> str {
  #""{""#
}

pub fn b() -> str {
  "ok"
}

pub fn c() -> str {
  #""}""#
}

pub fn d() -> str {
  #"\"#
}

pub fn e() -> str {
  ##"a"#}"##
}

pub fn f() -> str <Alloc> {
  "{#""}""#}"
}

pub fn unused_broken() -> i32 {
  "not an int"
}
"####;
    let main = r#"use std.console (Console, print)
use std.rawmod (a, b, c, d, e, f)

fn main() <Console, Alloc> {
  print(a())
  print(b())
  print(c())
  print(d())
  print(e())
  print(f())
}
"#;
    let library = [
        ("console", library_text("console")),
        ("rawmod", module),
    ];
    let program = lower_in(main.as_bytes(), &library).unwrap_or_else(|e| panic!("{e:?}"));
    let expected = concat!("\"{", "\"\n", "ok\n", "\"}", "\"\n", "\\\n", "a\"#}\n", "\"}", "\"\n");
    assert_eq!(
        scalar::run(&program),
        Outcome {
            stdout: expected.as_bytes().to_vec(),
            status: 0,
        }
    );

    // An unclosed raw string makes `outline()` fall back to whole-file reading
    // so the lexical error is reported.
    let broken = "pub fn a() -> str {\n  \"ok\"\n}\n\npub fn bad() -> str {\n  #\"unclosed\n}\n";
    let main_a = "use std.rawmod (a)\n\nfn main() {\n  _ = a()\n}\n";
    let errs = lower_in(main_a.as_bytes(), &[("rawmod", broken)]).expect_err("unclosed raw string");
    assert!(
        errs.iter().any(|e| e.message.contains("no closing quote")),
        "expected unclosed error, got {errs:?}"
    );
}
