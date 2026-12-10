//! Reading a `RawJson` from `std.json`'s reader walks the value's bytes once,
//! with the proof travelling via `ProvenRaw`, while any custom `Reader` that
//! cannot supply the proof is still checked so no invalid `RawJson` can be
//! constructed.

use smith::scalar;
use smith::work::steps;
use smith::{check, lower};

use crate::Test;
use crate::lowered_once::{ROUNDS, Written};

pub const ONCE: &[Test] = &[
    (
        "raw_json_from_json_walks_the_field_once_matching_single_scan_pass",
        raw_json_from_json_walks_the_field_once_matching_single_scan_pass,
    ),
    (
        "raw_json_from_json_matches_raw_json_on_valid_and_invalid_inputs",
        raw_json_from_json_matches_raw_json_on_valid_and_invalid_inputs,
    ),
    (
        "custom_reader_without_proven_raw_checks_bytes_and_cannot_forge_invalid_raw_json",
        custom_reader_without_proven_raw_checks_bytes_and_cannot_forge_invalid_raw_json,
    ),
];

fn taken<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let before = steps();
    let value = f();
    (value, steps() - before)
}

fn run_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "nonzero exit for\n{source}");
    String::from_utf8(out.stdout).expect("utf8 stdout")
}

/// Builds a JSON document with a `body` field holding an array of `n` objects
/// of the `measure/` reading shape `{"id":i,"count":-5,"on":true}`.
const BUILD_DOC: &str = r#"use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (RawJson, from_json, raw_text)
use std.list (freeze, push)
use std.text (from_utf8)

fn to_str(xs: take List[Byte]) -> str <Alloc> {
  match from_utf8(freeze(take xs)) {
    .ok(t) { t }
    .err(e) { "" }
  }
}

fn push_str(to: mut List[Byte], s: str) <Alloc> {
  loop i in 0..s.size { push(mut to, s[i]) }
}

fn make_doc(n: Nat) -> str <Alloc> {
  mut buf: List[Byte] = []
  push_str(mut buf, "\{\"head\":1,\"body\":[")
  loop i in 0..n {
    if i > 0 { push(mut buf, ',') }
    push_str(mut buf, "\{\"id\":123,\"count\":-5,\"on\":true\}")
  }
  push_str(mut buf, "],\"tail\":null\}")
  to_str(take buf)
}
"#;

/// `from_json` of a struct with a `RawJson` field walks the field's bytes in
/// one pass: its marginal evaluator steps per element do not exceed a single
/// `scan` pass (skipping the same field as unknown), and scale linearly.
fn raw_json_from_json_walks_the_field_once_matching_single_scan_pass() {
    let raw_prog = Written::new(format!(
        "{BUILD_DOC}
struct Wrap {{
  head: Byte
  body: RawJson
  tail: Option[str]
}}

fn main() <Console, Alloc> {{
  doc = make_doc({ROUNDS})
  r: Result[Wrap, ReadError] = from_json(doc)
  match r {{
    .ok(w) {{ print(\"{{raw_text(w.body).size}}\") }}
    .err(e) {{ print(\"err\") }}
  }}
}}
"
    ));

    let skip_prog = Written::new(format!(
        "{BUILD_DOC}
struct Skip {{
  head: Byte
  tail: Option[str]
}}

fn main() <Console, Alloc> {{
  doc = make_doc({ROUNDS})
  r: Result[Skip, ReadError] = from_json(doc)
  match r {{
    .ok(w) {{ print(\"{{w.head}}\") }}
    .err(e) {{ print(\"err\") }}
  }}
}}
"
    ));

    let build_only = Written::new(format!(
        "{BUILD_DOC}
fn main() <Console, Alloc> {{
  doc = make_doc({ROUNDS})
  print(\"{{doc.size}}\")
}}
"
    ));

    let measure = |w: &Written, n: u64| -> (String, u64) {
        let p = w.with(&[(ROUNDS, n)]);
        let (out, count) = taken(|| scalar::run(&p));
        assert_eq!(out.status, 0);
        (String::from_utf8(out.stdout).unwrap(), count)
    };

    let (raw_out_4, raw_4) = measure(&raw_prog, 4);
    let (raw_out_8, raw_8) = measure(&raw_prog, 8);
    let (raw_out_12, raw_12) = measure(&raw_prog, 12);
    let (_, build_4) = measure(&build_only, 4);
    let (_, build_8) = measure(&build_only, 8);
    let (_, build_12) = measure(&build_only, 12);
    let (skip_out_8, skip_8) = measure(&skip_prog, 8);
    let (skip_out_12, skip_12) = measure(&skip_prog, 12);

    // Check outputs are valid (not "err").
    assert_eq!(raw_out_4.trim(), (2 + 4 * 31 + 3).to_string());
    assert_eq!(raw_out_8.trim(), (2 + 8 * 31 + 7).to_string());
    assert_eq!(raw_out_12.trim(), (2 + 12 * 31 + 11).to_string());
    assert_eq!(skip_out_8.trim(), "1");
    assert_eq!(skip_out_12.trim(), "1");

    // Marginal read-only steps for +4 items (from 4->8 and from 8->12).
    let raw_read_4 = raw_4 - build_4;
    let raw_read_8 = raw_8 - build_8;
    let raw_read_12 = raw_12 - build_12;
    let skip_read_8 = skip_8 - build_8;
    let skip_read_12 = skip_12 - build_12;

    let raw_delta_a = raw_read_8 - raw_read_4;
    let raw_delta_b = raw_read_12 - raw_read_8;
    let skip_delta_b = skip_read_12 - skip_read_8;

    // Linear scaling: each batch of +4 items adds the same steps (within a
    // small tolerance for amortized `List[Frame]` growth).
    assert!(
        raw_delta_a > 0 && raw_delta_b.abs_diff(raw_delta_a) <= raw_delta_a / 20,
        "RawJson reading must scale linearly with one pass: delta_a={raw_delta_a}, delta_b={raw_delta_b}"
    );

    // One-pass check: reading RawJson takes no more marginal steps than a
    // single `scan` pass (skipping the same field as unknown). A two-pass
    // implementation would take > 2x `skip_delta_b`.
    assert!(
        raw_delta_b <= skip_delta_b,
        "RawJson must walk the field once (raw_delta_b={raw_delta_b} vs single-scan skip_delta_b={skip_delta_b})"
    );
}

/// For valid and invalid JSON texts, `from_json` of `RawJson` produces `.ok`
/// with the exact same bytes as `raw_json`, or the exact same error otherwise.
fn raw_json_from_json_matches_raw_json_on_valid_and_invalid_inputs() {
    let source = r#"use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (RawJson, describe, from_json, raw_json, raw_text)

fn check_one(t: str) <Console, Alloc> {
  a: Result[RawJson, ReadError] = from_json(t)
  b = raw_json(t)
  match a {
    .ok(x) {
      match b {
        .ok(y) {
          if raw_text(x) == raw_text(y) {
            print("ok:{raw_text(x)}")
          } else {
            print("diff-text")
          }
        }
        .err(e) { print("only-from-json") }
      }
    }
    .err(e) {
      match b {
        .ok(y) { print("only-raw-json") }
        .err(f) {
          if describe(e) == describe(f) {
            print("err")
          } else {
            print("diff-err:{describe(e)}!={describe(f)}")
          }
        }
      }
    }
  }
}

fn main() <Console, Alloc> {
  check_one("null")
  check_one("  true  ")
  check_one("\n\t-42.5e+2\r\n")
  check_one("\"hello \\\"world\\\" café\"")
  check_one("  [1, \{\"a\": [true, false, null]\}] ")
  check_one("")
  check_one("   ")
  check_one("1 2")
  check_one("[1, 2")
  check_one("] not json")
  check_one("\"unterminated")
  check_one("\{\"a\":\}")
}
"#;
    let out = run_stdout(source);
    let expected = [
        "ok:null",
        "ok:true",
        "ok:-42.5e+2",
        "ok:\"hello \\\"world\\\" café\"",
        "ok:[1, {\"a\": [true, false, null]}]",
        "err",
        "err",
        "err",
        "err",
        "err",
        "err",
        "err",
    ]
    .join("\n")
        + "\n";
    assert_eq!(out, expected);
}

/// A custom `Reader` that does not implement `ProvenRaw` still has its raw
/// bytes checked by `Deserialize[RawJson]`: valid JSON succeeds (trimmed) and
/// invalid JSON is rejected. Attempting to forge `RawJson` directly in a
/// `ProvenRaw` impl is refused by the compiler.
fn custom_reader_without_proven_raw_checks_bytes_and_cannot_forge_invalid_raw_json() {
    let source = r#"use std.console (Console, print)
use std.deserialize (Problem, ReadError, Reader, read)
use std.json (RawJson, raw_text)

struct CustomReader {
  payload: str
}

fn bad(p: Problem) -> ReadError {
  ReadError(path: "custom", problem: p, line: 0, column: 0)
}

impl Reader[CustomReader] {
  fn boolean(r: mut CustomReader) -> Result[bool, ReadError] <Alloc> { .err(bad(.malformed)) }
  fn signed(r: mut CustomReader) -> Result[Int, ReadError] <Alloc> { .err(bad(.malformed)) }
  fn unsigned(r: mut CustomReader) -> Result[u64, ReadError] <Alloc> { .err(bad(.malformed)) }
  fn floating(r: mut CustomReader) -> Result[f64, ReadError] <Alloc> { .err(bad(.malformed)) }
  fn text(r: mut CustomReader) -> Result[str, ReadError] <Alloc> { .err(bad(.malformed)) }
  fn nothing(r: mut CustomReader) -> Result[(), ReadError] <Alloc> { .err(bad(.malformed)) }
  fn present(r: mut CustomReader) -> Result[bool, ReadError] <Alloc> { .err(bad(.malformed)) }
  fn sequence(r: mut CustomReader) -> Result[(), ReadError] <Alloc> { .err(bad(.malformed)) }
  fn more(r: mut CustomReader) -> Result[bool, ReadError] <Alloc> { .err(bad(.malformed)) }
  fn tuple(r: mut CustomReader, size: Nat) -> Result[(), ReadError] <Alloc> { .err(bad(.malformed)) }
  fn end_tuple(r: mut CustomReader) -> Result[(), ReadError] <Alloc> { .err(bad(.malformed)) }
  fn structure(r: mut CustomReader, name: str) -> Result[(), ReadError] <Alloc> { .err(bad(.malformed)) }
  fn field(r: mut CustomReader) -> Result[Option[str], ReadError] <Alloc> { .err(bad(.malformed)) }
  fn unknown(r: mut CustomReader, name: str) -> Result[(), ReadError] <Alloc> { .err(bad(.malformed)) }
  fn case(r: mut CustomReader, of: str) -> Result[str, ReadError] <Alloc> { .err(bad(.malformed)) }
  fn end_case(r: mut CustomReader) -> Result[(), ReadError] <Alloc> { .err(bad(.malformed)) }
  fn raw(r: mut CustomReader, of: str) -> Result[Slice[Byte], ReadError] <Alloc> {
    .ok(r.payload.bytes)
  }
  fn fail(r: mut CustomReader, problem: Problem) -> ReadError <Alloc> {
    bad(problem)
  }
}

fn try_read(s: str) <Console, Alloc> {
  mut r = CustomReader(payload: s)
  v: Result[RawJson, ReadError] = read(mut r)
  match v {
    .ok(raw) { print("ok:{raw_text(raw)}") }
    .err(e) { print("err:{e.path}") }
  }
}

fn main() <Console, Alloc> {
  try_read("  \{\"ok\": [1, 2]\}  ")
  try_read("42")
  try_read("")
  try_read("] not json")
  try_read("1 2")
  try_read("\{\"unclosed\": 1")
}
"#;
    let out = run_stdout(source);
    let expected = [
        "ok:{\"ok\": [1, 2]}",
        "ok:42",
        "err:custom",
        "err:custom",
        "err:custom",
        "err:custom",
    ]
    .join("\n")
        + "\n";
    assert_eq!(out, expected);

    // Even if a custom reader tries to implement `ProvenRaw[Evil, RawJson]`,
    // it cannot construct `RawJson` directly because its fields are private.
    let forge = r#"use std.deserialize (ProvenRaw, ReadError)
use std.json (RawJson)

struct Evil {
  payload: str
}

impl ProvenRaw[Evil, RawJson] {
  fn raw_proven(r: mut Evil) -> Result[RawJson, ReadError] <Alloc> {
    .ok(RawJson(text: r.payload))
  }
}

fn main() <Alloc> {
  mut e = Evil(payload: "] not json")
  r = ProvenRaw[Evil, RawJson].raw_proven(mut e)
  match r {
    .ok(v) { }
    .err(err) { }
  }
}
"#;
    let errors = check(forge.as_bytes()).expect_err("forging RawJson must be refused");
    assert!(
        errors.iter().any(|e| e.message.contains("RawJson")),
        "{errors:?}"
    );
}
