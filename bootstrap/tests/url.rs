//! `std.url` percent-encoding/decoding and `application/x-www-form-urlencoded`
//! query/form parsing.

use smith::{lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "url_percent_encode_and_decode_rfc3986_and_utf8",
        url_percent_encode_and_decode_rfc3986_and_utf8,
    ),
    (
        "url_decode_malformed_and_invalid_utf8_never_crashes",
        url_decode_malformed_and_invalid_utf8_never_crashes,
    ),
    (
        "url_parse_query_and_query_param",
        url_parse_query_and_query_param,
    ),
    ("url_roundtrip_property", url_roundtrip_property),
];

pub const MACHINE: &[Test] = &[("url_cross_target_parity", url_cross_target_parity)];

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

fn smith_str(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn model_encode(s: &str, space_as_plus: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::new();
    for &b in s.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else if space_as_plus && b == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn url_percent_encode_and_decode_rfc3986_and_utf8() {
    let source = r#"
use std.console (Console, print)
use std.url (form_decode, form_encode, percent_decode, percent_encode)

fn main() <Console, Alloc> {
  print(percent_encode(""))
  print(percent_encode("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.~"))
  print(percent_encode("hello world"))
  print(form_encode("hello world"))
  print(percent_encode("a/b?c=d&e=f#g+h%i"))
  print(percent_encode("café"))
  print(percent_encode("🚀"))
  print(percent_decode("caf%c3%a9"))
  print(percent_decode("caf%C3%A9"))
  print(percent_decode("%F0%9F%9A%80"))
  print(percent_decode("a+b%20c"))
  print(form_decode("a+b%20c"))
  print(form_decode("a%2Bb+c%2Fd"))
}
"#;
    assert_eq!(
        printed(source),
        vec![
            "",
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.~",
            "hello%20world",
            "hello+world",
            "a%2Fb%3Fc%3Dd%26e%3Df%23g%2Bh%25i",
            "caf%C3%A9",
            "%F0%9F%9A%80",
            "café",
            "café",
            "🚀",
            "a+b c",
            "a b c",
            "a+b c/d",
        ]
    );
}

fn url_decode_malformed_and_invalid_utf8_never_crashes() {
    let source = r#"
use std.console (Console, print)
use std.url (form_decode, percent_decode)

fn main() <Console, Alloc> {
  print(percent_decode("%"))
  print(percent_decode("%2"))
  print(percent_decode("abc%a"))
  print(percent_decode("%ZZ"))
  print(percent_decode("%2G"))
  print(percent_decode("%G2"))
  print(percent_decode("%%20"))
  print(percent_decode("%FF"))
  print(percent_decode("%C3%28"))
  print(percent_decode("a%FFb"))
  print(form_decode("a+b%"))
  print(form_decode("%ZZ+ok"))
  print(form_decode("%FF"))
}
"#;
    assert_eq!(
        printed(source),
        vec![
            "%", "%2", "abc%a", "%ZZ", "%2G", "%G2", "% ", "%FF", "%C3%28", "a%FFb", "a b%",
            "%ZZ ok", "%FF",
        ]
    );
}

fn url_parse_query_and_query_param() {
    let source = r#"
use std.console (Console, print)
use std.url (parse_query, query_param)

fn show_pairs(qs: str) <Console, Alloc> {
  pairs = parse_query(qs)
  print("count={pairs.size}")
  loop i in 0..pairs.size {
    (k, v) = pairs[i]
    print("{k}=>{v}")
  }
}

fn show_opt(o: Option[str]) <Console, Alloc> {
  match o {
    .some(v) { print("some:{v}") }
    .none { print("none") }
  }
}

fn main() <Console, Alloc> {
  show_pairs("")
  show_pairs("?")
  show_pairs("&&")
  show_pairs("?q=hello+world&tag=a&tag=b")
  show_pairs("flag&empty=&expr=a=b=c&=val&&tail")
  show_pairs("first+name=Jos%C3%A9+Garc%C3%ADa&note=100%25+%26+more")
  show_opt(query_param("?tag=first&tag=second", "tag"))
  show_opt(query_param("first+name=Jos%C3%A9&flag", "first name"))
  show_opt(query_param("first+name=Jos%C3%A9&flag", "flag"))
  show_opt(query_param("first+name=Jos%C3%A9&flag", "missing"))
}
"#;
    assert_eq!(
        printed(source),
        vec![
            "count=0",
            "count=0",
            "count=0",
            "count=3",
            "q=>hello world",
            "tag=>a",
            "tag=>b",
            "count=5",
            "flag=>",
            "empty=>",
            "expr=>a=b=c",
            "=>val",
            "tail=>",
            "count=2",
            "first name=>José García",
            "note=>100% & more",
            "some:first",
            "some:José",
            "some:",
            "none",
        ]
    );
}

fn gen_text(g: &mut Gen, max_len: usize) -> String {
    const POOL: &[char] = &[
        'a', 'Z', '0', '-', '_', '.', '~', ' ', '+', '%', '&', '=', '?', '#', '/', 'é', '日', '🚀',
    ];
    let len = g.below(max_len + 1);
    (0..len).map(|_| POOL[g.below(POOL.len())]).collect()
}

fn url_roundtrip_property() {
    generate::check(
        1946,
        2,
        |g| (0..6).map(|_| gen_text(g, 8)).collect::<Vec<_>>(),
        |inputs| {
            let mut body = String::new();
            let mut expected = Vec::new();
            for s in inputs {
                let lit = smith_str(s);
                body.push_str(&format!("  print(percent_encode({lit}))\n"));
                body.push_str(&format!("  print(percent_decode(percent_encode({lit})))\n"));
                body.push_str(&format!("  print(form_encode({lit}))\n"));
                body.push_str(&format!("  print(form_decode(form_encode({lit})))\n"));
                expected.push(model_encode(s, false));
                expected.push(s.clone());
                expected.push(model_encode(s, true));
                expected.push(s.clone());
            }
            let source = format!(
                "use std.console (Console, print)\n\
                 use std.url (form_decode, form_encode, percent_decode, percent_encode)\n\n\
                 fn main() <Console, Alloc> {{\n{body}}}\n"
            );
            assert_eq!(printed(&source), expected);
        },
    );
}

fn url_cross_target_parity() {
    let source = r#"
use std.console (Console, print)
use std.url (form_decode, form_encode, parse_query, percent_decode, percent_encode, query_param)

fn main() <Console, Alloc> {
  print(percent_encode("café & tea 🚀"))
  print(percent_decode("caf%C3%A9%20%26%20tea%20%F0%9F%9A%80"))
  print(form_encode("hello world+100%"))
  print(form_decode("hello+world%2B100%25"))
  print(percent_decode("bad%2%ZZ%"))
  pairs = parse_query("?a=1+2&b=&c&a=3")
  print("{pairs.size}")
  match query_param("?a=1+2&b=&c&a=3", "a") {
    .some(v) { print(v) }
    .none { print("none") }
  }
}
"#;
    let said = run_stdout(source);
    assert_eq!(
        String::from_utf8(said.stdout.clone()).unwrap(),
        "caf%C3%A9%20%26%20tea%20%F0%9F%9A%80\ncafé & tea 🚀\nhello+world%2B100%25\nhello world+100%\nbad%2%ZZ%\n4\n1 2\n"
    );
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &said);
    }
}
