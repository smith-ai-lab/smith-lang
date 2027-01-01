//! `strip_prefix`, `split_once`, `trim`, `trim_start`, `trim_end`, `next_word`,
//! and `split_whitespace` of `std.text`, including `decode` and `encode`.

use smith::scalar::{self, Constant, Function, Op, Outcome};
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "examples_of_text_md_and_utf8_md_compile_and_give_what_the_pages_say",
        examples_of_text_md_and_utf8_md_compile_and_give_what_the_pages_say,
    ),
    (
        "split_once_and_strip_prefix_match_rust_and_starts_with_on_generated_text",
        split_once_and_strip_prefix_match_rust_and_starts_with_on_generated_text,
    ),
    (
        "split_once_and_strip_prefix_carry_no_alloc_and_request_no_memory",
        split_once_and_strip_prefix_carry_no_alloc_and_request_no_memory,
    ),
    (
        "encode_matches_unicode_scalar_values_and_roundtrips_with_decode",
        encode_matches_unicode_scalar_values_and_roundtrips_with_decode,
    ),
    (
        "decode_matches_rust_on_generated_bytes_and_positions",
        decode_matches_rust_on_generated_bytes_and_positions,
    ),
    (
        "decode_width_range_proves_bounds_and_loop_progress",
        decode_width_range_proves_bounds_and_loop_progress,
    ),
    (
        "program_functions_named_like_text_and_utf8_are_called_as_written",
        program_functions_named_like_text_and_utf8_are_called_as_written,
    ),
    (
        "examples_of_next_word_and_split_whitespace_in_text_md_compile_and_match",
        examples_of_next_word_and_split_whitespace_in_text_md_compile_and_match,
    ),
    (
        "next_word_and_split_whitespace_match_ascii_words_on_generated_and_edge_text",
        next_word_and_split_whitespace_match_ascii_words_on_generated_and_edge_text,
    ),
    (
        "next_word_carries_no_alloc_and_requests_no_memory",
        next_word_carries_no_alloc_and_requests_no_memory,
    ),
    (
        "words_iterates_same_sequence_as_split_whitespace_on_generated_and_edge_text",
        words_iterates_same_sequence_as_split_whitespace_on_generated_and_edge_text,
    ),
    (
        "words_carries_no_alloc_requests_no_memory_and_supports_break_and_return",
        words_carries_no_alloc_requests_no_memory_and_supports_break_and_return,
    ),
    (
        "words_loop_inlines_single_site_helper_above_leaf_bound",
        words_loop_inlines_single_site_helper_above_leaf_bound,
    ),
    (
        "words_loop_matches_split_whitespace_and_stops_on_break_and_return",
        words_loop_matches_split_whitespace_and_stops_on_break_and_return,
    ),
    (
        "trim_functions_carry_no_alloc_request_no_memory_and_match_text_md_examples",
        trim_functions_carry_no_alloc_request_no_memory_and_match_text_md_examples,
    ),
    (
        "trim_functions_match_ascii_trim_on_generated_and_edge_text",
        trim_functions_match_ascii_trim_on_generated_and_edge_text,
    ),
];

fn prints(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0, "nonzero status for {source}");
    String::from_utf8(outcome.stdout).unwrap()
}

fn examples_of_text_md_and_utf8_md_compile_and_give_what_the_pages_say() {
    let source = r#"use std.console (Console, print)
use std.text (append, append_ascii, decode, encode, finish, new, split_once, strip_prefix)


fn flag_name(arg: str) -> Option[str] { strip_prefix(arg, "--") }

fn setting(line: str) -> Option[(str, str)] { split_once(line, "=") }

fn pair(name: str, value: str) -> str <Alloc> {
  mut t = new()
  append(mut t, name)
  append_ascii(mut t, '=')
  append(mut t, value)
  finish(take t)
}

fn demo_decode() -> (Option[(u32, 1..5)], Option[(u32, 1..5)], Option[(u32, 1..5)]) {
  (decode("abc", 1), decode("é", 0), decode("a€", 1))
}

fn demo_encode() -> (Option[str], Option[str], Option[str]) <Alloc> {
  (encode(97), encode(233), encode(55296))
}

fn main() <Console, Alloc> {
  print("{flag_name("--out")} {flag_name("out")}")
  print("{strip_prefix("out", "")} {strip_prefix("", "--")}")
  print("{setting("depth=3")}")
  print("{setting("a=b=c")}")
  print("{setting("depth")}")
  print("{setting("=3")}")
  print("{setting("depth=")}")
  print("{split_once("depth", "")}")
  print("{pair("depth", "3")}")
  print("{demo_decode()}")
  empty: List[Byte] = []
  print("{decode("abc", 3)} {decode(empty, 0)} {decode("é", 1)}")
  print("{demo_encode()}")
  print("{encode(57343)} {encode(1114112)}")
}
"#;
    let expected = concat!(
        ".some(\"out\") .none\n",
        ".some(\"out\") .none\n",
        ".some((\"depth\", \"3\"))\n",
        ".some((\"a\", \"b=c\"))\n",
        ".none\n",
        ".some((\"\", \"3\"))\n",
        ".some((\"depth\", \"\"))\n",
        ".some((\"\", \"depth\"))\n",
        "depth=3\n",
        "(.some((98, 1)), .some((233, 2)), .some((8364, 3)))\n",
        ".none .none .none\n",
        "(.some(\"a\"), .some(\"é\"), .none)\n",
        ".none .none\n",
    );
    assert_eq!(prints(source), expected);
}

const CHARS: &[char] = &['a', 'b', '=', ' ', 'é', '€', '中', '\u{1F600}'];

fn draw_text(g: &mut Gen, max_chars: usize) -> String {
    (0..g.below(max_chars + 1))
        .map(|_| *g.pick(CHARS))
        .collect()
}

#[derive(Debug)]
struct TextCase {
    s: String,
    sep: String,
}

fn text_batch(g: &mut Gen) -> Vec<TextCase> {
    (0..12)
        .map(|_| {
            let s = draw_text(g, 6);
            let sep = match g.below(5) {
                0 => String::new(),
                1 if !s.is_empty() => {
                    let boundaries: Vec<usize> = s
                        .char_indices()
                        .map(|(i, _)| i)
                        .chain([s.len()])
                        .collect();
                    let a = g.below(boundaries.len());
                    let b = a + g.below(boundaries.len() - a);
                    s[boundaries[a]..boundaries[b]].to_string()
                }
                2 if !s.is_empty() => {
                    let boundaries: Vec<usize> = s
                        .char_indices()
                        .map(|(i, _)| i)
                        .chain([s.len()])
                        .collect();
                    let b = g.below(boundaries.len());
                    s[..boundaries[b]].to_string()
                }
                _ => draw_text(g, 4),
            };
            TextCase { s, sep }
        })
        .collect()
}

fn split_once_and_strip_prefix_match_rust_and_starts_with_on_generated_text() {
    generate::check(3090, 4, text_batch, |cases| {
        let mut body = String::new();
        let mut expected = String::new();
        for (idx, c) in cases.iter().enumerate() {
            let split_check = match c.s.split_once(&c.sep) {
                None => format!("split_once(\"{}\", \"{}\") == .none", c.s, c.sep),
                Some((before, rest)) => {
                    assert_eq!(format!("{before}{}{rest}", c.sep), c.s);
                    if !c.sep.is_empty() {
                        assert!(!before.contains(&c.sep));
                    } else {
                        assert!(before.is_empty());
                    }
                    format!(
                        "split_once(\"{}\", \"{}\") == .some((\"{before}\", \"{rest}\"))",
                        c.s, c.sep
                    )
                }
            };
            let strip_check = match c.s.strip_prefix(&c.sep) {
                None => format!("strip_prefix(\"{}\", \"{}\") == .none", c.s, c.sep),
                Some(rest) => format!(
                    "strip_prefix(\"{}\", \"{}\") == .some(\"{rest}\")",
                    c.s, c.sep
                ),
            };
            body += &format!(
                "  agrees{idx} = match strip_prefix(\"{}\", \"{}\") {{\n    .some(_) {{ starts_with(\"{}\", \"{}\") }}\n    .none {{ not starts_with(\"{}\", \"{}\") }}\n  }}\n  print(\"{{{split_check}}} {{{strip_check}}} {{agrees{idx}}}\")\n",
                c.s, c.sep, c.s, c.sep, c.s, c.sep
            );
            expected += "true true true\n";
        }
        let source = format!(
            "use std.console (Console, print)\nuse std.list (starts_with)\nuse std.text (split_once, strip_prefix)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
        );
        assert_eq!(prints(&source), expected, "for {source}");
    });
}

fn split_once_and_strip_prefix_carry_no_alloc_and_request_no_memory() {
    let pure = r#"use std.text (split_once, strip_prefix)

fn check_pure(s: str, p: str, sep: str) -> bool {
  a = strip_prefix(s, p)
  b = split_once(s, sep)
  c = strip_prefix("é€a", "é")
  d = split_once("é€a", "€")
  e = split_once("depth", "")
  f = strip_prefix("out", "--")
  a == .some("out") and b == .some(("depth", "3")) and c == .some("€a") and d == .some(("é", "a")) and e == .some(("", "depth")) and f == .none
}

fn main() {
  ok = check_pure("--out", "--", "=")
  if not ok { }
}
"#;
    assert_eq!(check(pure.as_bytes()).err().unwrap_or_default(), Vec::new());
    let program = lower(pure.as_bytes()).unwrap();
    let (outcome, taken) = scalar::run_taking(&scalar::passes(&program), usize::MAX);
    assert_eq!(outcome.status, 0);
    assert!(
        taken.is_empty(),
        "strip_prefix/split_once allocated memory: {taken:?}"
    );
}

fn code_batch(g: &mut Gen) -> Vec<u32> {
    (0..20)
        .map(|_| match g.below(7) {
            0 => g.below(128) as u32,
            1 => 128 + g.below(2048 - 128) as u32,
            2 => 2048 + g.below(55296 - 2048) as u32,
            3 => 55296 + g.below(57344 - 55296) as u32,
            4 => 57344 + g.below(65536 - 57344) as u32,
            5 => 65536 + g.below(1114112 - 65536) as u32,
            _ => 1114112 + g.below(u32::MAX as usize - 1114112) as u32,
        })
        .collect()
}

fn run_encode_batch(codes: &[u32]) {
    let mut body = String::new();
    let mut expected = String::new();
    for (idx, &code) in codes.iter().enumerate() {
        match char::from_u32(code) {
            Some(ch) => {
                let mut buf = [0u8; 4];
                let bytes = ch.encode_utf8(&mut buf).as_bytes();
                let byte_checks: String = bytes
                    .iter()
                    .enumerate()
                    .map(|(i, b)| format!("s[{i}] == {b}"))
                    .collect::<Vec<_>>()
                    .join(" and ");
                body += &format!(
                    "  ok{idx} = match encode({code}) {{\n    .none {{ false }}\n    .some(s) {{ s.size == {} and {byte_checks} and decode(s, 0) == .some(({code}, {})) }}\n  }}\n  print(\"{{ok{idx}}}\")\n",
                    bytes.len(),
                    bytes.len()
                );
            }
            None => {
                body += &format!("  print(\"{{encode({code}) == .none}}\")\n");
            }
        }
        expected += "true\n";
    }
    let source = format!(
        "use std.console (Console, print)\nuse std.text (decode, encode)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
    );
    assert_eq!(prints(&source), expected, "for {source}");
}

fn encode_matches_unicode_scalar_values_and_roundtrips_with_decode() {
    run_encode_batch(&[
        0,
        1,
        127,
        128,
        233,
        2047,
        2048,
        8364,
        55295,
        55296,
        56320,
        57343,
        57344,
        65535,
        65536,
        0x1F600,
        1114111,
        1114112,
        u32::MAX,
    ]);
    generate::check(3091, 4, code_batch, |codes| {
        run_encode_batch(codes);
    });
}

fn model_decode(bytes: &[u8], at: usize) -> Option<(u32, usize)> {
    let tail = bytes.get(at..)?;
    if tail.is_empty() {
        return None;
    }
    let valid_prefix = match std::str::from_utf8(tail) {
        Ok(s) => s,
        Err(e) => {
            if e.valid_up_to() == 0 {
                return None;
            }
            std::str::from_utf8(&tail[..e.valid_up_to()]).unwrap()
        }
    };
    let ch = valid_prefix.chars().next()?;
    Some((ch as u32, ch.len_utf8()))
}

fn byte_list_literal(bytes: &[u8]) -> String {
    let items: Vec<String> = bytes.iter().map(u8::to_string).collect();
    format!("[{}]", items.join(", "))
}

#[derive(Debug)]
struct DecodeCase {
    bytes: Vec<u8>,
    at: usize,
}

fn decode_batch(g: &mut Gen) -> Vec<DecodeCase> {
    let defects: &[&[u8]] = &[
        &[0x80],
        &[0xBF],
        &[0xC0, 0x80],
        &[0xC1, 0xBF],
        &[0xC2],
        &[0xC2, 0x7F],
        &[0xC2, 0xC0],
        &[0xE0, 0x80, 0x80],
        &[0xE0, 0x9F, 0xBF],
        &[0xED, 0xA0, 0x80],
        &[0xED, 0xBF, 0xBF],
        &[0xE2, 0x82],
        &[0xF0, 0x80, 0x80, 0x80],
        &[0xF0, 0x8F, 0xBF, 0xBF],
        &[0xF4, 0x90, 0x80, 0x80],
        &[0xF5, 0x80, 0x80, 0x80],
        &[0xF0, 0x90, 0x80],
        &[0xFF],
    ];
    (0..16)
        .map(|_| {
            let bytes = match g.below(3) {
                0 => draw_text(g, 4).into_bytes(),
                1 => {
                    let mut v = draw_text(g, 3).into_bytes();
                    let at = g.below(v.len() + 1);
                    let defect = *g.pick(defects);
                    v.splice(at..at, defect.iter().copied());
                    v
                }
                _ => (0..g.below(6)).map(|_| g.below(256) as u8).collect(),
            };
            let at = g.below(bytes.len() + 2);
            DecodeCase { bytes, at }
        })
        .collect()
}

fn run_decode_batch(cases: &[DecodeCase]) {
    let mut body = String::new();
    let mut expected = String::new();
    for (idx, c) in cases.iter().enumerate() {
        let lit = byte_list_literal(&c.bytes);
        let want = match model_decode(&c.bytes, c.at) {
            None => ".none".to_string(),
            Some((code, len)) => format!(".some(({code}, {len}))"),
        };
        body += &format!(
            "  b{idx}: List[Byte] = {lit}\n  print(\"{{decode(b{idx}, {}) == {want}}}\")\n",
            c.at
        );
        expected += "true\n";
    }
    let source = format!(
        "use std.console (Console, print)\nuse std.text (decode)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
    );
    assert_eq!(prints(&source), expected, "for {source}");
}

fn decode_matches_rust_on_generated_bytes_and_positions() {
    let edge_cases: Vec<DecodeCase> = vec![
        DecodeCase { bytes: vec![], at: 0 },
        DecodeCase { bytes: vec![b'a'], at: 1 },
        DecodeCase { bytes: vec![b'a'], at: 5 },
        DecodeCase { bytes: vec![0x80], at: 0 },
        DecodeCase { bytes: vec![0xBF], at: 0 },
        DecodeCase { bytes: vec![0xC0, 0x80], at: 0 },
        DecodeCase { bytes: vec![0xC1, 0xBF], at: 0 },
        DecodeCase { bytes: vec![0xC2, 0x80], at: 0 },
        DecodeCase { bytes: vec![0xC2, 0x80], at: 1 },
        DecodeCase { bytes: vec![0xC2], at: 0 },
        DecodeCase { bytes: vec![0xDF, 0xBF], at: 0 },
        DecodeCase { bytes: vec![0xE0, 0x9F, 0xBF], at: 0 },
        DecodeCase { bytes: vec![0xE0, 0xA0, 0x80], at: 0 },
        DecodeCase { bytes: vec![0xED, 0x9F, 0xBF], at: 0 },
        DecodeCase { bytes: vec![0xED, 0xA0, 0x80], at: 0 },
        DecodeCase { bytes: vec![0xED, 0xBF, 0xBF], at: 0 },
        DecodeCase { bytes: vec![0xEE, 0x80, 0x80], at: 0 },
        DecodeCase { bytes: vec![0xF0, 0x8F, 0xBF, 0xBF], at: 0 },
        DecodeCase { bytes: vec![0xF0, 0x90, 0x80, 0x80], at: 0 },
        DecodeCase { bytes: vec![0xF4, 0x8F, 0xBF, 0xBF], at: 0 },
        DecodeCase { bytes: vec![0xF4, 0x90, 0x80, 0x80], at: 0 },
        DecodeCase { bytes: vec![0xF5, 0x80, 0x80, 0x80], at: 0 },
        DecodeCase { bytes: vec![0xFF], at: 0 },
    ];
    run_decode_batch(&edge_cases);
    generate::check(3092, 4, decode_batch, |cases| {
        run_decode_batch(cases);
    });
}

fn decode_width_range_proves_bounds_and_loop_progress() {
    let source = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.text (decode)

fn accept_width(w: Nat) -> Nat
  requires w >= 1 and w <= 4
{
  w
}

fn walk_bytes(bs: List[Byte]) -> (Nat, Nat, Nat) {
  mut pos: Nat = 0
  mut valid: Nat = 0
  mut invalid: Nat = 0
  mut width_sum: Nat = 0
  loop decreases bs.size - pos {
    if pos >= bs.size { break }
    match decode(bs, pos) {
      .some((cp, width)) {
        narrowed: 1..5 = width
        as_nat: Nat = accept_width(narrowed)
        piece = bs[pos..pos + width]
        if piece.size == as_nat and cp > 0 {
          valid = saturating_add(valid, 1)
          width_sum = saturating_add(width_sum, as_nat)
        }
        pos = pos + width
      }
      .none {
        invalid = saturating_add(invalid, 1)
        pos = pos + 1
      }
    }
  }
  (valid, invalid, width_sum)
}

fn main() <Console, Alloc> {
  // 1-byte 'a', 2-byte 'é', 3-byte '中', 4-byte '😀'
  print("{walk_bytes("aé中😀")}")
  // Mix of valid UTF-8 and invalid bytes (0x80, 0xFF)
  mixed: List[Byte] = [97, 128, 195, 169, 255, 228, 184, 173]
  print("{walk_bytes(mixed)}")
}
"#;
    assert_eq!(prints(source), "(4, 0, 10)\n(3, 2, 6)\n");
}

fn program_functions_named_like_text_and_utf8_are_called_as_written() {
    let source = r#"use std.console (Console, print)

fn strip_prefix(a: Byte, b: Byte) -> Byte { a }
fn split_once(a: Byte, b: Byte) -> Byte { b }
fn decode(a: Byte, b: Byte) -> Byte { a }
fn encode(a: Byte) -> Byte { a }

fn main() <Console, Alloc> {
  print("{strip_prefix(1, 2)} {split_once(3, 4)} {decode(5, 6)} {encode(7)}")
}
"#;
    assert_eq!(prints(source), "1 4 5 7\n");
}

fn examples_of_next_word_and_split_whitespace_in_text_md_compile_and_match() {
    let source = r#"use std.console (Console, print)
use std.text (append, append_ascii, finish, next_word, split_whitespace, new)

fn first_word(line: str) -> Option[str] {
  match next_word(line) {
    .some((word, _)) { .some(word) }
    .none { .none }
  }
}

fn join_cr(parts: List[str]) -> str <Alloc> {
  mut t = new()
  loop i in 0..parts.size {
    if i > 0 { append_ascii(mut t, 13) }
    append(mut t, parts[i])
  }
  finish(take t)
}

fn main() <Console, Alloc> {
  print("{first_word("  57\t55\n76  ") == .some("57")}")
  print("{first_word(" \t\n ") == .none}")
  print("{next_word("  57\t55\n76  ") == .some(("57", "\t55\n76  "))}")
  expected: List[str] = ["57", "55", "76"]
  empty: List[str] = []
  print("{split_whitespace("  57\t55\n76  ") == expected}")
  ws_cr = join_cr([" \t", "\n "])
  print("{split_whitespace(ws_cr) == empty}")
  print("{next_word(ws_cr) == .none}")
  with_cr = join_cr(["", "\n57", "55"])
  expected_cr: List[str] = ["57", "55"]
  print("{split_whitespace(with_cr) == expected_cr}")
  print("{next_word(with_cr) == .some(("57", join_cr(["", "55"])))}")
}
"#;
    assert_eq!(prints(source), "true\ntrue\ntrue\ntrue\ntrue\ntrue\ntrue\ntrue\n");
}

const WORD_CHARS: &[char] = &[
    'a',
    '5',
    ' ',
    '\t',
    '\n',
    '\r',
    'é',
    '€',
    '中',
    '\u{00A0}',
    '\u{1F600}',
];

fn word_batch(g: &mut Gen) -> Vec<String> {
    (0..12)
        .map(|_| {
            (0..g.below(9))
                .map(|_| *g.pick(WORD_CHARS))
                .collect()
        })
        .collect()
}

fn smith_literal(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn smith_str_expr(s: &str) -> String {
    if !s.contains('\r') {
        return smith_literal(s);
    }
    let parts: Vec<String> = s.split('\r').map(smith_literal).collect();
    format!("join_cr([{}])", parts.join(", "))
}

fn is_ascii_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn rust_next_word(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut start = 0;
    while start < bytes.len() && is_ascii_ws(bytes[start]) {
        start += 1;
    }
    if start == bytes.len() {
        return None;
    }
    let mut end = start;
    while end < bytes.len() && !is_ascii_ws(bytes[end]) {
        end += 1;
    }
    Some((&s[start..end], &s[end..]))
}

fn run_word_batch(cases: &[String]) {
    let mut body = String::new();
    let mut expected = String::new();
    for (idx, s) in cases.iter().enumerate() {
        let words: Vec<&str> = s
            .split([' ', '\t', '\r', '\n'])
            .filter(|w| !w.is_empty())
            .collect();
        for w in &words {
            assert!(!w.is_empty());
            assert!(!w.bytes().any(is_ascii_ws));
        }
        let s_expr = smith_str_expr(s);
        let words_expr = format!(
            "[{}]",
            words
                .iter()
                .map(|w| smith_str_expr(w))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let first_check = match rust_next_word(s) {
            None => format!("next_word(s{idx}) == .none"),
            Some((word, rest)) => format!(
                "next_word(s{idx}) == .some(({}, {}))",
                smith_str_expr(word),
                smith_str_expr(rest)
            ),
        };
        body += &format!(
            "  s{idx} = {s_expr}\n  want{idx}: List[str] = {words_expr}\n  got{idx} = split_whitespace(s{idx})\n  stream{idx} = collect_words(s{idx})\n  print(\"{{got{idx} == want{idx}}} {{stream{idx} == got{idx}}} {{{first_check}}}\")\n"
        );
        expected += "true true true\n";
    }
    let source = format!(
        r#"use std.console (Console, print)
use std.list (push)
use std.text (append, append_ascii, finish, next_word, split_whitespace, new)

fn join_cr(parts: List[str]) -> str <Alloc> {{
  mut t = new()
  loop i in 0..parts.size {{
    if i > 0 {{ append_ascii(mut t, 13) }}
    append(mut t, parts[i])
  }}
  finish(take t)
}}

fn collect_words(s: str) -> List[str] <Alloc> {{
  mut words: List[str] = []
  mut cur = s
  loop _ in 0..s.size + 1 {{
    match next_word(cur) {{
      .some((word, rest)) {{
        push(mut words, word)
        cur = rest
      }}
      .none {{ break }}
    }}
  }}
  words
}}

fn main() <Console, Alloc> {{
{body}}}
"#
    );
    assert_eq!(prints(&source), expected, "for {source}");
}

fn next_word_and_split_whitespace_match_ascii_words_on_generated_and_edge_text() {
    let edge_cases: Vec<String> = [
        "",
        " ",
        " \t\r\n ",
        "a",
        "  57\t55\n76  ",
        "\r\na\r\nb\r",
        "é\u{00A0}€\t中\n\u{1F600}",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    run_word_batch(&edge_cases);
    generate::check(3093, 4, word_batch, |cases| {
        run_word_batch(cases);
    });
}

fn next_word_carries_no_alloc_and_requests_no_memory() {
    let pure = r#"use std.text (next_word)

fn check_pure(s: str) -> bool {
  a = next_word(s)
  b = next_word(" \t\n ")
  c = next_word("")
  d = next_word("é€")
  e = match next_word("  57\t55\n76  ") {
    .some((w1, r1)) {
      match next_word(r1) {
        .some((w2, r2)) {
          match next_word(r2) {
            .some((w3, r3)) {
              w1 == "57" and w2 == "55" and w3 == "76" and next_word(r3) == .none
            }
            .none { false }
          }
        }
        .none { false }
      }
    }
    .none { false }
  }
  a == .some(("57", "\t55")) and b == .none and c == .none and d == .some(("é€", "")) and e
}

fn main() {
  ok = check_pure("  57\t55")
  if not ok { }
}
"#;
    assert_eq!(check(pure.as_bytes()).err().unwrap_or_default(), Vec::new());
    let program = lower(pure.as_bytes()).unwrap();
    let (outcome, taken) = scalar::run_taking(&scalar::passes(&program), usize::MAX);
    assert_eq!(outcome.status, 0);
    assert!(
        taken.is_empty(),
        "next_word allocated memory: {taken:?}"
    );
}

fn run_words_iterate_batch(cases: &[String]) {
    let mut body = String::new();
    let mut expected = String::new();
    for (idx, s) in cases.iter().enumerate() {
        let s_expr = smith_str_expr(s);
        body += &format!(
            "  s{idx} = {s_expr}\n  print(\"{{collect_via_words(s{idx}) == split_whitespace(s{idx})}}\")\n"
        );
        expected += "true\n";
    }
    let source = format!(
        r#"use std.console (Console, print)
use std.list (push)
use std.text (append, append_ascii, finish, split_whitespace, new, words)

fn join_cr(parts: List[str]) -> str <Alloc> {{
  mut t = new()
  loop i in 0..parts.size {{
    if i > 0 {{ append_ascii(mut t, 13) }}
    append(mut t, parts[i])
  }}
  finish(take t)
}}

fn collect_via_words(s: str) -> List[str] <Alloc> {{
  mut result: List[str] = []
  loop w in words(s) {{
    push(mut result, w)
  }}
  result
}}

fn main() <Console, Alloc> {{
{body}}}
"#
    );
    assert_eq!(prints(&source), expected, "for {source}");
}

fn words_iterates_same_sequence_as_split_whitespace_on_generated_and_edge_text() {
    let edge_cases: Vec<String> = [
        "",
        " ",
        " \t\r\n ",
        "a",
        "  57\t55\n76  ",
        "\r\na\r\nb\r",
        "é\u{00A0}€\t中\n\u{1F600}",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    run_words_iterate_batch(&edge_cases);
    generate::check(3094, 4, word_batch, |cases| {
        run_words_iterate_batch(cases);
    });
}

fn words_carries_no_alloc_requests_no_memory_and_supports_break_and_return() {
    let pure = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.text (words)

fn count_words(s: str) -> Nat {
  mut n: Nat = 0
  loop _ in words(s) {
    n = saturating_add(n, 1)
  }
  n
}

fn count_until(s: str, stop: str) -> Nat {
  mut n: Nat = 0
  loop w in words(s) {
    if w == stop { break }
    n = saturating_add(n, 1)
  }
  n
}

fn has_word(s: str, target: str) -> bool {
  loop w in words(s) {
    if w == target { return true }
  }
  false
}

fn second_word(s: str) -> Option[str] {
  mut seen: Nat = 0
  loop w in words(s) {
    seen = saturating_add(seen, 1)
    if seen == 2 { return .some(w) }
  }
  .none
}

fn stopped_early(s: str, target: str) -> bool {
  match Iterate.each(words(s), fn(w) { if w == target { .stop } else { .go } }) {
    .stop { true }
    .go { false }
  }
}

fn main() <Console> {
  ok = count_words("") == 0 and
    count_words(" \t\n ") == 0 and
    count_words("  57\t55\n76  ") == 3 and
    count_words("é€ 中") == 2 and
    count_until("alpha beta gamma", "beta") == 1 and
    count_until("alpha beta gamma", "gamma") == 2 and
    count_until("alpha beta gamma", "delta") == 3 and
    has_word("alpha beta gamma", "alpha") and
    has_word("alpha beta gamma", "gamma") and
    not has_word("alpha beta gamma", "delta") and
    not has_word("   ", "a") and
    second_word("  one\ttwo\nthree") == .some("two") and
    second_word("only") == .none and
    stopped_early("a b c", "b") and
    not stopped_early("a b c", "z")
  if ok { print("ok") } else { print("fail") }
}
"#;
    assert_eq!(check(pure.as_bytes()).err().unwrap_or_default(), Vec::new());
    let program = lower(pure.as_bytes()).unwrap();
    let (outcome, taken) = scalar::run_taking(&scalar::passes(&program), usize::MAX);
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "ok\n");
    assert!(
        taken.is_empty(),
        "loop over words(s) allocated memory: {taken:?}"
    );
}

const WORDS_HELPER_MARK: u64 = 7_654_321;

fn holds_words_mark(f: &Function) -> bool {
    f.blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .any(|i| i.op == Op::Constant(Constant::Int(WORDS_HELPER_MARK)))
}

fn words_loop_inlines_single_site_helper_above_leaf_bound() {
    let mut helper_body = format!("  mut acc: u64 = wrapping_add(w.size, {WORDS_HELPER_MARK})\n");
    for step in 1..=25u64 {
        helper_body.push_str(&format!(
            "  acc = wrapping_add(wrapping_mul(acc, 3), {step})\n"
        ));
    }
    helper_body.push_str("  acc\n");

    let source = format!(
        r#"use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.text

fn score(w: str) -> u64 {{
{helper_body}}}

fn main() <Console, Alloc> {{
  mut total: u64 = 0
  loop w in text.words("  alpha\tbeta\ngamma") {{
    total = wrapping_add(total, score(w))
  }}
  print("{{total}}")
}}
"#
    );

    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let before = scalar::tail(lowered.clone());
    let helper_before = before
        .functions
        .iter()
        .enumerate()
        .find(|&(idx, f)| idx != before.main && holds_words_mark(f))
        .expect("helper `score` should exist out-of-line before inlining");
    assert!(
        scalar::size(helper_before.1) > scalar::LEAF_BOUND,
        "helper size {} must exceed LEAF_BOUND ({})",
        scalar::size(helper_before.1),
        scalar::LEAF_BOUND
    );

    let after = scalar::inline(before);
    scalar::check(&after).expect("inlined scalar program is well-formed");
    assert!(
        !after
            .functions
            .iter()
            .enumerate()
            .any(|(idx, f)| idx != after.main && holds_words_mark(f)),
        "expected no out-of-line copy of `score` after scalar::inline(scalar::tail(program))"
    );
    assert!(
        holds_words_mark(&after.functions[after.main]),
        "expected `score` to be inlined into `main`"
    );

    let expected = scalar::run(&lowered);
    assert_eq!(expected.status, 0);
    assert_eq!(scalar::run(&after), expected);

    let final_program = scalar::passes(&lowered);
    assert!(
        !final_program
            .functions
            .iter()
            .enumerate()
            .any(|(idx, f)| idx != final_program.main && holds_words_mark(f)),
        "expected no out-of-line copy of `score` after scalar::passes"
    );
    assert_eq!(scalar::run(&final_program), expected);
}

fn ascii_word_string(g: &mut Gen) -> String {
    const CHARS: &[char] = &[' ', '\t', '\n', '\r', 'a', 'b', 'c', '0', '1', '-'];
    let len = g.below(18);
    let mut s = String::with_capacity(len);
    for _ in 0..len {
        s.push(*g.pick(CHARS));
    }
    s
}

fn ascii_word_batch(g: &mut Gen) -> Vec<String> {
    let count = 1 + g.below(8);
    (0..count).map(|_| ascii_word_string(g)).collect()
}

fn run_words_break_return_batch(cases: &[String]) {
    let mut body = String::new();
    let mut expected_out = String::new();

    for (idx, s) in cases.iter().enumerate() {
        let words: Vec<&str> = s
            .split([' ', '\t', '\n', '\r'])
            .filter(|w| !w.is_empty())
            .collect();
        let s_expr = smith_str_expr(s);

        let mut targets: Vec<&str> = Vec::new();
        if let Some(&last) = words.last() {
            targets.push(last);
        }
        if let Some(&first) = words.first()
            && !targets.contains(&first)
        {
            targets.push(first);
        }
        targets.push("!");

        body += &format!(
            "  s{idx} = {s_expr}\n  ok{idx} = collect_words(s{idx}) == text.split_whitespace(s{idx})\n"
        );
        for (t_idx, target) in targets.iter().enumerate() {
            let t_expr = smith_str_expr(target);
            let pos = words.iter().position(|w| w == target);
            let prefix_words: Vec<&str> = match pos {
                Some(p) => words[..p].to_vec(),
                None => words.clone(),
            };
            let prefix_expr = format!(
                "[{}]",
                prefix_words
                    .iter()
                    .map(|w| smith_str_expr(w))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let ret_expr = match pos {
                Some(p) => format!(".some({p})"),
                None => ".none".to_string(),
            };
            body += &format!(
                "  b{idx}_{t_idx} = take_until(s{idx}, {t_expr}) == {prefix_expr}\n  r{idx}_{t_idx} = find_word_index(s{idx}, {t_expr}) == {ret_expr}\n"
            );
            body += &format!(
                "  print(\"{{ok{idx}}} {{b{idx}_{t_idx}}} {{r{idx}_{t_idx}}}\")\n"
            );
            expected_out += "true true true\n";
        }
    }

    let source = format!(
        r#"use std.console (Console, print)
use std.int (saturating_add)
use std.list (push)
use std.text

fn join_cr(parts: List[str]) -> str <Alloc> {{
  mut t = text.new()
  loop i in 0..parts.size {{
    if i > 0 {{ text.append_ascii(mut t, 13) }}
    text.append(mut t, parts[i])
  }}
  text.finish(take t)
}}

fn collect_words(s: str) -> List[str] <Alloc> {{
  mut result: List[str] = []
  loop w in text.words(s) {{
    push(mut result, w)
  }}
  result
}}

fn take_until(s: str, target: str) -> List[str] <Alloc> {{
  mut result: List[str] = []
  loop w in text.words(s) {{
    if w == target {{ break }}
    push(mut result, w)
  }}
  result
}}

fn find_word_index(s: str, target: str) -> Option[Nat] {{
  mut idx: Nat = 0
  loop w in text.words(s) {{
    if w == target {{ return .some(idx) }}
    idx = saturating_add(idx, 1)
  }}
  .none
}}

fn main() <Console, Alloc> {{
{body}}}
"#
    );

    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(
        outcome,
        Outcome {
            stdout: expected_out.into_bytes(),
            status: 0,
        },
        "for {source}"
    );
}

fn words_loop_matches_split_whitespace_and_stops_on_break_and_return() {
    let edge_cases: Vec<String> = [
        "",
        " ",
        " \t\n\r ",
        "a",
        "  a  ",
        "a b",
        "a b c",
        "\t\r\nfoo\r\nbar baz",
        "first\tsecond\nthird\rfourth",
        "dup x dup",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    run_words_break_return_batch(&edge_cases);

    generate::check(141701, 5, ascii_word_batch, |cases| {
        run_words_break_return_batch(cases);
    });
}

fn rust_trim_start(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut start = 0;
    while start < bytes.len() && is_ascii_ws(bytes[start]) {
        start += 1;
    }
    assert!(s.is_char_boundary(start));
    &s[start..]
}

fn rust_trim_end(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut end = bytes.len();
    while end > 0 && is_ascii_ws(bytes[end - 1]) {
        end -= 1;
    }
    assert!(s.is_char_boundary(end));
    &s[..end]
}

fn rust_trim(s: &str) -> &str {
    rust_trim_end(rust_trim_start(s))
}

fn trim_functions_carry_no_alloc_request_no_memory_and_match_text_md_examples() {
    let nbsp = "\u{00A0}";
    let pure = format!(
        r#"use std.console (Console, print)
use std.text

fn clean(line: str) -> str {{ text.trim(line) }}

fn main() <Console> {{
  ok = clean("  \t\nhello world\n ") == "hello world" and
    text.trim_start("  hi  ") == "hi  " and
    text.trim_end("  hi  ") == "  hi" and
    text.trim("  café  ") == "café" and
    text.trim("") == "" and
    text.trim_start("") == "" and
    text.trim_end("") == "" and
    text.trim(" \t\n ") == "" and
    text.trim_start(" \t\n ") == "" and
    text.trim_end(" \t\n ") == "" and
    text.trim("hello") == "hello" and
    text.trim_start("hello") == "hello" and
    text.trim_end("hello") == "hello" and
    text.trim(" {nbsp}café{nbsp} ") == "{nbsp}café{nbsp}"
  if ok {{ print("ok") }} else {{ print("fail") }}
}}
"#
    );
    assert_eq!(check(pure.as_bytes()).err().unwrap_or_default(), Vec::new());
    let program = lower(pure.as_bytes()).unwrap();
    let (outcome, taken) = scalar::run_taking(&scalar::passes(&program), usize::MAX);
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "ok\n");
    assert!(
        taken.is_empty(),
        "trim/trim_start/trim_end allocated memory: {taken:?}"
    );
}

fn run_trim_batch(cases: &[String]) {
    let mut body = String::new();
    let mut expected = String::new();
    for (idx, s) in cases.iter().enumerate() {
        let s_expr = smith_str_expr(s);
        let want_start = smith_str_expr(rust_trim_start(s));
        let want_end = smith_str_expr(rust_trim_end(s));
        let want_both = smith_str_expr(rust_trim(s));
        body += &format!(
            "  s{idx} = {s_expr}\n  t{idx} = trim(s{idx})\n  ts{idx} = trim_start(s{idx})\n  te{idx} = trim_end(s{idx})\n  print(\"{{t{idx} == {want_both}}} {{ts{idx} == {want_start}}} {{te{idx} == {want_end}}} {{t{idx} == trim_start(te{idx})}}\")\n"
        );
        expected += "true true true true\n";
    }
    let source = format!(
        r#"use std.console (Console, print)
use std.text (append, append_ascii, finish, new, trim, trim_end, trim_start)

fn join_cr(parts: List[str]) -> str <Alloc> {{
  mut t = new()
  loop i in 0..parts.size {{
    if i > 0 {{ append_ascii(mut t, 13) }}
    append(mut t, parts[i])
  }}
  finish(take t)
}}

fn main() <Console, Alloc> {{
{body}}}
"#
    );
    assert_eq!(prints(&source), expected, "for {source}");
}

fn trim_functions_match_ascii_trim_on_generated_and_edge_text() {
    let edge_cases: Vec<String> = [
        "",
        " ",
        " \t\r\n ",
        "a",
        "hello",
        "  \t\nhello world\n ",
        "  hi  ",
        "\r\n\t a \t\r\n",
        "  café  ",
        "\t\r\n  é€中\u{1F600}  \r\n\t",
        " \u{00A0}é\u{00A0} ",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    run_trim_batch(&edge_cases);
    generate::check(3095, 4, word_batch, |cases| {
        run_trim_batch(cases);
    });
}



