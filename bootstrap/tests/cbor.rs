//! `std.cbor` reads CBOR (RFC 8949) without floats or semantic tags, as
//! `knowledge/library/cbor.md` says.

use smith::{lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::with_header;

pub const ONCE: &[Test] = &[
    (
        "cbor_reads_every_rfc_8949_appendix_a_example_without_floats_or_tags",
        cbor_reads_every_rfc_8949_appendix_a_example_without_floats_or_tags,
    ),
    (
        "cbor_refuses_indefinite_lengths_deep_nesting_bad_lengths_floats_tags_and_trailing",
        cbor_refuses_indefinite_lengths_deep_nesting_bad_lengths_floats_tags_and_trailing,
    ),
    (
        "cbor_gives_a_value_or_an_error_with_offset_for_any_bytes",
        cbor_gives_a_value_or_an_error_with_offset_for_any_bytes,
    ),
];

fn slice_literal(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        "\"\".bytes".to_string()
    } else {
        let items: Vec<String> = bytes.iter().map(u8::to_string).collect();
        format!("[{}]", items.join(", "))
    }
}

fn from_hex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0);
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn run_cbor_program(body: &str) -> Vec<String> {
    let helper = r#"use std.cbor (Value, read, value)

fn hex_bytes(bs: Slice[Byte]) -> str <Alloc> {
  mut res = ""
  loop b in bs {
    res = "{res}{b},"
  }
  res
}

fn show(v: Value, depth: 0..20) -> str <Alloc>
  decreases 19 - depth
{
  match v {
    .unsigned(n) { "u:{n}" }
    .negative(n) { "n:{n}" }
    .bytes(bs) { "b:[{hex_bytes(bs)}]" }
    .text(t) { "t:{t}" }
    .array(items) {
      if depth >= 19 { return "..." }
      mut res = "a:["
      mut first = true
      loop item in items {
        if not first { res = "{res}," }
        first = false
        res = "{res}{show(item, depth + 1)}"
      }
      "{res}]"
    }
    .map(entries) {
      if depth >= 19 { return "..." }
      mut res = "m:\{"
      mut first = true
      loop pair in entries {
        (k, val) = pair
        if not first { res = "{res}," }
        first = false
        res = "{res}{show(k, depth + 1)}=>{show(val, depth + 1)}"
      }
      "{res}\}"
    }
    .boolean(b) { if b { "true" } else { "false" } }
    .null { "null" }
    .undefined { "undef" }
    .simple(s) { "s:{s}" }
  }
}

fn main() <Console, Alloc> {
"#;
    let source = with_header(format!("{helper}{body}}}\n"));
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

/// Every RFC 8949 Appendix A example that has no floats, tags, or indefinite
/// lengths decodes to the expected value.
fn cbor_reads_every_rfc_8949_appendix_a_example_without_floats_or_tags() {
    let vectors: &[(&str, &str)] = &[
        // Unsigned integers
        ("00", "u:0"),
        ("01", "u:1"),
        ("0a", "u:10"),
        ("17", "u:23"),
        ("1818", "u:24"),
        ("1819", "u:25"),
        ("1864", "u:100"),
        ("1903e8", "u:1000"),
        ("1a000f4240", "u:1000000"),
        ("1b000000e8d4a51000", "u:1000000000000"),
        ("1bffffffffffffffff", "u:18446744073709551615"),
        // Negative integers
        ("20", "n:-1"),
        ("29", "n:-10"),
        ("3863", "n:-100"),
        ("3903e7", "n:-1000"),
        ("3bffffffffffffffff", "n:-18446744073709551616"),
        // Simple values
        ("f4", "false"),
        ("f5", "true"),
        ("f6", "null"),
        ("f7", "undef"),
        ("f0", "s:16"),
        ("f8ff", "s:255"),
        // Byte strings
        ("40", "b:[]"),
        ("4401020304", "b:[1,2,3,4,]"),
        // Text strings
        ("60", "t:"),
        ("6161", "t:a"),
        ("6449455446", "t:IETF"),
        ("62225c", "t:\"\\"),
        ("62c3bc", "t:\u{00fc}"),
        ("63e6b0b4", "t:\u{6c34}"),
        ("64f0908591", "t:\u{10151}"),
        // Arrays
        ("80", "a:[]"),
        ("83010203", "a:[u:1,u:2,u:3]"),
        ("8301820203820405", "a:[u:1,a:[u:2,u:3],a:[u:4,u:5]]"),
        (
            "98190102030405060708090a0b0c0d0e0f101112131415161718181819",
            "a:[u:1,u:2,u:3,u:4,u:5,u:6,u:7,u:8,u:9,u:10,u:11,u:12,u:13,u:14,u:15,u:16,u:17,u:18,u:19,u:20,u:21,u:22,u:23,u:24,u:25]",
        ),
        // Maps
        ("a0", "m:{}"),
        ("a201020304", "m:{u:1=>u:2,u:3=>u:4}"),
        ("a26161016162820203", "m:{t:a=>u:1,t:b=>a:[u:2,u:3]}"),
        ("826161a161626163", "a:[t:a,m:{t:b=>t:c}]"),
        (
            "a56161614161626142616361436164614461656145",
            "m:{t:a=>t:A,t:b=>t:B,t:c=>t:C,t:d=>t:D,t:e=>t:E}",
        ),
    ];

    let mut body = String::new();
    for (i, (hex, _)) in vectors.iter().enumerate() {
        let bytes = from_hex(hex);
        body += &format!(
            "  b{i}: Slice[Byte] = {}\n  match read(b{i}) {{\n    .ok(v) {{ print(show(v, 0)) }}\n    .err(e) {{ print(\"err:{{e.offset}}\") }}\n  }}\n",
            slice_literal(&bytes)
        );
    }
    let got = run_cbor_program(&body);
    assert_eq!(got.len(), vectors.len());
    for ((hex, want), actual) in vectors.iter().zip(&got) {
        assert_eq!(actual, want, "for CBOR {hex}");
    }
}

/// Indefinite lengths, nesting deeper than 16, lengths past the input, floats,
/// tags, invalid UTF-8, invalid simple values, and trailing bytes are refused
/// with the byte offset where reading failed.
fn cbor_refuses_indefinite_lengths_deep_nesting_bad_lengths_floats_tags_and_trailing() {
    // 16 levels of nesting is accepted; 17 levels is refused at offset 16.
    let mut nest16 = vec![0x81u8; 16];
    nest16.push(0x00);
    let mut nest17 = vec![0x81u8; 17];
    nest17.push(0x00);

    let cases: Vec<(Vec<u8>, Option<usize>, &str)> = vec![
        // Empty input
        (vec![], Some(0), "empty"),
        // Indefinite-length byte string, text string, array, map
        (from_hex("5f420102ff"), Some(0), "indef bytes"),
        (from_hex("7f6161ff"), Some(0), "indef text"),
        (from_hex("9f0102ff"), Some(0), "indef array"),
        (from_hex("bf616101ff"), Some(0), "indef map"),
        // Lone break code
        (from_hex("ff"), Some(0), "break"),
        // Floats (half, single, double)
        (from_hex("f90000"), Some(0), "float16"),
        (from_hex("fa47c35000"), Some(0), "float32"),
        (from_hex("fb3ff199999999999a"), Some(0), "float64"),
        // Semantic tag
        (from_hex("c074323031332d30332d32315432303a30343a30305a"), Some(0), "tag 0"),
        (from_hex("d82060"), Some(0), "tag 32"),
        // Lengths past end of input
        (from_hex("450102"), Some(0), "bstr too short"),
        (from_hex("656162"), Some(0), "tstr too short"),
        (from_hex("830102"), Some(0), "array count past input"),
        (from_hex("820118"), Some(2), "array truncated item"),
        (from_hex("9bffffffffffffffff"), Some(0), "array huge count"),
        (from_hex("bbffffffffffffffff"), Some(0), "map huge count"),
        (from_hex("18"), Some(0), "u8 truncated"),
        (from_hex("1901"), Some(0), "u16 truncated"),
        (from_hex("1a010203"), Some(0), "u32 truncated"),
        (from_hex("1b01020304050607"), Some(0), "u64 truncated"),
        // Invalid UTF-8 in text string
        (from_hex("62c328"), Some(1), "invalid utf8"),
        // Invalid 1-byte simple value (< 32)
        (from_hex("f818"), Some(0), "simple < 32"),
        // Trailing bytes in `read`
        (from_hex("0102"), Some(1), "trailing byte"),
        // Nesting boundary: 16 ok, 17 refused at byte 16
        (nest16, None, "nesting 16 ok"),
        (nest17, Some(16), "nesting 17 refused"),
    ];

    let mut body = String::new();
    for (i, (bytes, _, _)) in cases.iter().enumerate() {
        body += &format!(
            "  b{i}: Slice[Byte] = {}\n  match read(b{i}) {{\n    .ok(v) {{ print(\"ok\") }}\n    .err(e) {{ print(\"err:{{e.offset}}\") }}\n  }}\n",
            slice_literal(bytes)
        );
    }
    let got = run_cbor_program(&body);
    assert_eq!(got.len(), cases.len());
    for ((_, want_err, label), actual) in cases.iter().zip(&got) {
        match want_err {
            None => assert_eq!(actual, "ok", "for {label}"),
            Some(off) => assert_eq!(actual, &format!("err:{off}"), "for {label}"),
        }
    }
}

/// Random and malformed byte sequences always produce either a value or an error
/// whose offset is within `0..=bytes.size`, never panicking or reading past the end.
fn cbor_gives_a_value_or_an_error_with_offset_for_any_bytes() {
    generate::check(
        8949,
        4,
        |g: &mut Gen| {
            (0..24)
                .map(|_| {
                    let len = g.below(32);
                    (0..len).map(|_| g.below(256) as u8).collect::<Vec<u8>>()
                })
                .collect::<Vec<_>>()
        },
        |inputs| {
            let mut body = String::new();
            for (i, bytes) in inputs.iter().enumerate() {
                body += &format!(
                    "  b{i}: Slice[Byte] = {}\n  match value(b{i}) {{\n    .ok((v, rest)) {{ print(\"ok:{{rest.size}}\") }}\n    .err(e) {{ print(\"err:{{e.offset}}\") }}\n  }}\n",
                    slice_literal(bytes)
                );
            }
            let got = run_cbor_program(&body);
            assert_eq!(got.len(), inputs.len());
            for (bytes, line) in inputs.iter().zip(&got) {
                if let Some(rest) = line.strip_prefix("ok:") {
                    let rem: usize = rest.parse().unwrap();
                    assert!(rem <= bytes.len(), "rest {rem} > len {}", bytes.len());
                } else if let Some(off) = line.strip_prefix("err:") {
                    let offset: usize = off.parse().unwrap();
                    assert!(offset <= bytes.len(), "offset {offset} > len {}", bytes.len());
                } else {
                    panic!("unexpected output: {line}");
                }
            }
        },
    );
}
