//! `Serialize` and `Deserialize` for `Map[str, T]` in `std.json` and `std.map`.

use smith::{lower, scalar};

use crate::Test;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "json_map_encode_and_decode_roundtrip",
        json_map_encode_and_decode_roundtrip,
    ),
    (
        "json_map_in_structs_and_enums_with_settings",
        json_map_in_structs_and_enums_with_settings,
    ),
    (
        "json_map_errors_on_non_object_and_malformed_input",
        json_map_errors_on_non_object_and_malformed_input,
    ),
];

pub const MACHINE: &[Test] = &[(
    "json_map_cross_target_parity",
    json_map_cross_target_parity,
)];

fn run_stdout(source: &str) -> scalar::Outcome {
    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for:\n{source}"));
    let outcome = scalar::run(&lowered);
    assert_eq!(outcome.status, 0, "non-zero status for:\n{source}");
    outcome
}

fn printed(source: &str) -> Vec<String> {
    let outcome = run_stdout(source);
    String::from_utf8(outcome.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

fn json_map_encode_and_decode_roundtrip() {
    let source = r#"
use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (encode, from_json)
use std.map (Map, insert)

fn main() <Console, Alloc> {
  // Empty map
  empty: Map[str, str] = []
  print(encode(empty))
  dec_empty: Result[Map[str, str], ReadError] = from_json(" \{ \} ")
  match dec_empty {
    .ok(m) { print("{m.size}") }
    .err(_) { print("err") }
  }

  // Map[str, str] with insertion order and escapes
  mut strings: Map[str, str] = []
  insert(mut strings, "first", "one")
  insert(mut strings, "a\"b\\c\nd", "line1\nline2\t\"q\"")
  insert(mut strings, "", "empty_key")
  insert(mut strings, "café", "🚀")
  enc_str = encode(strings)
  print(enc_str)
  dec_str: Result[Map[str, str], ReadError] = from_json(enc_str)
  match dec_str {
    .ok(m) {
      print("{m.size}")
      print(encode(m))
    }
    .err(_) { print("err") }
  }

  // \uXXXX escaped key
  dec_u: Result[Map[str, Int], ReadError] = from_json("\{\"\\u0041\\u0042\":7,\"\\u0063\":-3\}")
  match dec_u {
    .ok(m) { print(encode(m)) }
    .err(_) { print("err") }
  }

  // Duplicate keys: last-write-wins
  dec_dup: Result[Map[str, Int], ReadError] = from_json("\{\"a\":1,\"b\":2,\"a\":9\}")
  match dec_dup {
    .ok(m) {
      print("{m.size}")
      print(encode(m))
    }
    .err(_) { print("err") }
  }

  // Map[str, List[str]] and nested Map[str, Map[str, Int]] and Map[str, Option[str]]
  mut lists: Map[str, List[str]] = []
  insert(mut lists, "fruits", ["apple", "pear"])
  insert(mut lists, "empty", [])
  enc_lists = encode(lists)
  print(enc_lists)
  dec_lists: Result[Map[str, List[str]], ReadError] = from_json(enc_lists)
  match dec_lists {
    .ok(m) { print(encode(m)) }
    .err(_) { print("err") }
  }

  mut inner: Map[str, Int] = []
  insert(mut inner, "x", 10)
  insert(mut inner, "y", -20)
  mut nested: Map[str, Map[str, Int]] = []
  insert(mut nested, "p", take inner)
  enc_nested = encode(nested)
  print(enc_nested)
  dec_nested: Result[Map[str, Map[str, Int]], ReadError] = from_json(enc_nested)
  match dec_nested {
    .ok(m) { print(encode(m)) }
    .err(_) { print("err") }
  }

  mut opts: Map[str, Option[str]] = []
  insert(mut opts, "present", .some("ok"))
  insert(mut opts, "missing", .none)
  enc_opts = encode(opts)
  print(enc_opts)
  dec_opts: Result[Map[str, Option[str]], ReadError] = from_json(enc_opts)
  match dec_opts {
    .ok(m) { print(encode(m)) }
    .err(_) { print("err") }
  }
}
"#;
    let lines = printed(source);
    let expected = vec![
        "{}",
        "0",
        r#"{"first":"one","a\"b\\c\nd":"line1\nline2\t\"q\"","":"empty_key","café":"🚀"}"#,
        "4",
        r#"{"first":"one","a\"b\\c\nd":"line1\nline2\t\"q\"","":"empty_key","café":"🚀"}"#,
        r#"{"AB":7,"c":-3}"#,
        "2",
        r#"{"a":9,"b":2}"#,
        r#"{"fruits":["apple","pear"],"empty":[]}"#,
        r#"{"fruits":["apple","pear"],"empty":[]}"#,
        r#"{"p":{"x":10,"y":-20}}"#,
        r#"{"p":{"x":10,"y":-20}}"#,
        r#"{"present":"ok","missing":null}"#,
        r#"{"present":"ok","missing":null}"#,
    ];
    assert_eq!(lines, expected);
}

fn json_map_in_structs_and_enums_with_settings() {
    let source = r#"
use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (Clash, Json, encode, encode_as, from_json, from_json_as)
use std.map (Map, insert)

struct Preview {
  my_title: str
  my_summaries: Map[str, str]
  counts: Map[str, Int]
  tags: Map[str, List[str]]
}

enum Payload {
  dict: Map[str, Int]
  empty
}

fn show_enc(r: Result[str, Clash]) <Console, Alloc> {
  match r {
    .ok(s) { print(s) }
    .err(c) { print("clash {c.of} {c.case} {c.member}") }
  }
}

fn main() <Console, Alloc> {
  mut sums: Map[str, str] = []
  insert(mut sums, "snake_key", "val_one")
  insert(mut sums, "camelKey", "valTwo")
  mut cnts: Map[str, Int] = []
  insert(mut cnts, "unread", 5)
  mut tgs: Map[str, List[str]] = []
  insert(mut tgs, "inbox", ["a", "b"])
  p = Preview(my_title: "mail", my_summaries: sums, counts: cnts, tags: tgs)

  // Default settings
  enc1 = encode(p)
  print(enc1)
  dec1: Result[Preview, ReadError] = from_json(enc1)
  match dec1 {
    .ok(p2) { print(encode(p2)) }
    .err(_) { print("err") }
  }

  // Camel field names: struct fields camelCased, map keys stay verbatim!
  camel = Json(cases: .tag("type"), names: .camel)
  match encode_as(p, camel) {
    .ok(enc2) {
      print(enc2)
      dec2: Result[Preview, ReadError] = from_json_as(enc2, camel)
      match dec2 {
        .ok(p2) { show_enc(encode_as(p2, camel)) }
        .err(_) { print("err") }
      }
    }
    .err(_) { print("clash") }
  }

  // Enum holding Map[str, Int] under Cases.tag("type") wraps under "value"
  mut d: Map[str, Int] = []
  insert(mut d, "k_1", 42)
  pl = Payload.dict(d)
  match encode_as(pl, camel) {
    .ok(enc3) {
      print(enc3)
      dec3: Result[Payload, ReadError] = from_json_as(enc3, camel)
      match dec3 {
        .ok(pl2) { show_enc(encode_as(pl2, camel)) }
        .err(_) { print("err") }
      }
    }
    .err(_) { print("clash") }
  }

  // Tag "value" clashes with enum case holding a Map
  mut d2: Map[str, Int] = []
  insert(mut d2, "a", 1)
  show_enc(encode_as(Payload.dict(d2), Json(cases: .tag("value"), names: .written)))
}
"#;
    let lines = printed(source);
    let expected = vec![
        r#"{"my_title":"mail","my_summaries":{"snake_key":"val_one","camelKey":"valTwo"},"counts":{"unread":5},"tags":{"inbox":["a","b"]}}"#,
        r#"{"my_title":"mail","my_summaries":{"snake_key":"val_one","camelKey":"valTwo"},"counts":{"unread":5},"tags":{"inbox":["a","b"]}}"#,
        r#"{"myTitle":"mail","mySummaries":{"snake_key":"val_one","camelKey":"valTwo"},"counts":{"unread":5},"tags":{"inbox":["a","b"]}}"#,
        r#"{"myTitle":"mail","mySummaries":{"snake_key":"val_one","camelKey":"valTwo"},"counts":{"unread":5},"tags":{"inbox":["a","b"]}}"#,
        r#"{"type":"dict","value":{"k_1":42}}"#,
        r#"{"type":"dict","value":{"k_1":42}}"#,
        "clash Payload dict value",
    ];
    assert_eq!(lines, expected);
}

fn json_map_errors_on_non_object_and_malformed_input() {
    let source = r#"
use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (from_json)
use std.map (Map)

fn kind(text: str) -> str <Alloc> {
  r: Result[Map[str, Int], ReadError] = from_json(text)
  match r {
    .ok(_) { "ok" }
    .err(e) {
      match e.problem {
        .malformed { "malformed" }
        .shape((wanted, _)) { "shape:{e.path}:{wanted}" }
        _ { "other" }
      }
    }
  }
}

fn main() <Console, Alloc> {
  print(kind("[]"))
  print(kind("123"))
  print(kind("\"text\""))
  print(kind("true"))
  print(kind("null"))
  print(kind("\{\"a\":1,\}"))
  print(kind("\{,\"a\":1\}"))
  print(kind("\{\"a\":1 \"b\":2\}"))
  print(kind("\{\"a\":1"))
  print(kind("\{1:2\}"))
  print(kind("\{\"bad\":\"nope\"\}"))
}
"#;
    let lines = printed(source);
    let expected = vec![
        "shape::an object",
        "shape::an object",
        "shape::an object",
        "shape::an object",
        "shape::an object",
        "malformed",
        "malformed",
        "malformed",
        "malformed",
        "malformed",
        "shape:bad:a whole number",
    ];
    assert_eq!(lines, expected);
}

fn json_map_cross_target_parity() {
    let source = r#"
use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (encode, from_json)
use std.map (Map, insert)

struct Boxed {
  summaries: Map[str, str]
  counts: Map[str, Int]
}

fn main() <Console, Alloc> {
  mut s: Map[str, str] = []
  insert(mut s, "a\"b", "x\ny")
  insert(mut s, "k", "v")
  mut c: Map[str, Int] = []
  insert(mut c, "one", 1)
  insert(mut c, "two", -2)
  b = Boxed(summaries: s, counts: c)
  encoded = encode(b)
  print(encoded)
  decoded: Result[Boxed, ReadError] = from_json(encoded)
  match decoded {
    .ok(b2) { print(encode(b2)) }
    .err(_) { print("err") }
  }
  empty_res: Result[Map[str, Int], ReadError] = from_json("\{\}")
  match empty_res {
    .ok(m) { print("{m.size}") }
    .err(_) { print("err") }
  }
  dup_res: Result[Map[str, Int], ReadError] = from_json("\{\"x\":1,\"x\":2\}")
  match dup_res {
    .ok(m) { print(encode(m)) }
    .err(_) { print("err") }
  }
  bad_res: Result[Map[str, Int], ReadError] = from_json("[1,2]")
  match bad_res {
    .ok(_) { print("ok") }
    .err(_) { print("err_non_object") }
  }
}
"#;
    let said = run_stdout(source);
    assert_eq!(
        String::from_utf8(said.stdout.clone()).unwrap(),
        concat!(
            "{\"summaries\":{\"a\\\"b\":\"x\\ny\",\"k\":\"v\"},\"counts\":{\"one\":1,\"two\":-2}}\n",
            "{\"summaries\":{\"a\\\"b\":\"x\\ny\",\"k\":\"v\"},\"counts\":{\"one\":1,\"two\":-2}}\n",
            "0\n",
            "{\"x\":2}\n",
            "err_non_object\n",
        )
    );
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &said);
    }
}
