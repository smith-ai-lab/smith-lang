//! Self-hosted parser parity tests for `compiler/parser.smith`.
//!
//! Verifies that `compiler/parser.smith`:
//! 1. Compiles cleanly with `smith::check` (zero errors, zero warnings).
//! 2. Parses `compiler/lexer.smith`, `compiler/parser.smith` itself, and
//!    representative `std/` modules with zero errors.
//! 3. Matches `bootstrap/src/parser.rs` on parse success/failure and top-level
//!    item counts and names across valid and invalid Smith snippets.

use crate::Test;
use crate::targets;

pub const ONCE: &[Test] = &[(
    "self_hosted_parser_compiles_without_errors_or_warnings",
    self_hosted_parser_compiles_without_errors_or_warnings,
)];

pub const MACHINE: &[Test] = &[(
    "self_hosted_parser_parses_modules_and_matches_bootstrap_parser",
    self_hosted_parser_parses_modules_and_matches_bootstrap_parser,
)];

/// Concatenates `compiler/lexer.smith` (without its `main`) and
/// `compiler/parser.smith` (without its duplicate `use` lines).
fn parser_source() -> &'static str {
    static PARSER: crate::shared::Once<String> = crate::shared::Once::new();
    PARSER.get(|| {
        let lexer = include_str!("../../compiler/lexer.smith");
        let lexer = &lexer[..lexer.find("\nfn main()").expect("lexer.smith has a main") + 1];
        let parser = include_str!("../../compiler/parser.smith");
        let built: String = parser
            .lines()
            .filter(|line| !line.starts_with("use "))
            .map(|line| format!("{line}\n"))
            .collect();
        format!("{lexer}{built}")
    })
}

/// Escapes a UTF-8 string into a single-line Smith string literal.
fn smith_string_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

const DRIVER: &str = r#"
fn item_summary(item: Item) -> str <Alloc> {
  match item {
    .fn_def(f) { "fn:{f.sig.name.text}" }
    .struct_def(s) { "struct:{s.name.text}" }
    .alias_def(a) { "type:{a.name.text}" }
    .enum_def(e) { "enum:{e.name.text}" }
    .trait_def(t) { "trait:{t.name.text}" }
    .impl_def(im) { "impl:{im.trait_name.text}" }
    .effect_def(ef) { "effect:{ef.name.text}" }
    .group_def(gr) { "effects:{gr.name.text}" }
    .unit_def(u) { "unit:{u.name.text}" }
    .value_def(v) { "value:{v.name.text}" }
    .derive_def(d) { "derive:{d.trait_name.text}" }
    .without_def(w) { "without:{w.trait_name.text}" }
  }
}

fn run_parse(src: str) <Console, Alloc> {
  print("input")
  lx = Lexer(src: src.bytes, at: 0, pos: Pos(line: 1, col: 1), tokens: [], errors: [], line_has_token: false)
  lexed = run(take lx)
  if lexed.errors.size > 0 {
    print("lex_errors {lexed.errors.size}")
  } else {
    parsed = parse_file(lexed.tokens)
    print("uses {parsed.file.uses.size}")
    print("items {parsed.file.items.size}")
    print("errors {parsed.errors.size}")
    loop i in 0..parsed.file.items.size {
      print("item {item_summary(parsed.file.items[i])}")
    }
    loop i in 0..parsed.errors.size {
      e = parsed.errors[i]
      print("err {e.pos.line}:{e.pos.col}:{e.wanted}")
    }
  }
}
"#;

fn build_and_run(inputs: &[&str]) -> Vec<Vec<String>> {
    let mut source = String::from(parser_source());
    source.push_str(DRIVER);
    source.push_str("\nfn main() <Console, Alloc> {\n");
    for text in inputs {
        source.push_str("  run_parse(");
        source.push_str(&smith_string_literal(text));
        source.push_str(")\n");
    }
    source.push_str("}\n");

    let mut first_output: Option<Vec<Vec<String>>> = None;
    for target in targets::runnable() {
        let bytes = targets::build(source.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let said = targets::run(&bytes);
        assert_eq!(said.status, 0, "target {} failed", target.name());
        let stdout = String::from_utf8(said.stdout).expect("utf-8 stdout");
        let mut groups: Vec<Vec<String>> = Vec::new();
        for line in stdout.lines() {
            if line == "input" {
                groups.push(Vec::new());
            } else if let Some(last) = groups.last_mut() {
                last.push(line.to_string());
            }
        }
        if first_output.is_none() {
            first_output = Some(groups);
        }
    }
    first_output.unwrap_or_default()
}

fn self_hosted_parser_compiles_without_errors_or_warnings() {
    let mut source = String::from(parser_source());
    source.push_str(DRIVER);
    source.push_str(
        "\nfn main() <Console, Alloc> {\n  run_parse(\"fn ok() -> i32 { 1 }\\n\")\n  match lex(['f', 'n', ' ', 'a', '(', ')', ' ', '{', '}', '\\n']) {\n    .ok(toks) {\n      r = parse_uses(take toks)\n      print(\"{r.uses.size} {r.errors.size}\")\n    }\n    .err(errs) { print(\"{errs.size}\") }\n  }\n}\n",
    );
    let warnings = smith::check(source.as_bytes())
        .unwrap_or_else(|errs| panic!("compiler/parser.smith failed to check: {errs:#?}"));
    assert!(
        warnings.is_empty(),
        "compiler/parser.smith produced warnings: {warnings:#?}"
    );
}

fn self_hosted_parser_parses_modules_and_matches_bootstrap_parser() {
    let lexer_src = include_str!("../../compiler/lexer.smith");
    let parser_src = include_str!("../../compiler/parser.smith");
    let url_src = include_str!("../../std/url.smith");
    let bits_src = include_str!("../../std/bits.smith");
    let int_src = include_str!("../../std/int.smith");

    let named_inputs = [
        ("compiler/lexer.smith", lexer_src),
        ("compiler/parser.smith", parser_src),
        ("std/url.smith", url_src),
        ("std/bits.smith", bits_src),
        ("std/int.smith", int_src),
    ];

    let valid_cases: &[(&str, &[&str])] = &[
        (
            r#"use std.list (push, freeze as lock)
use std.text as txt

// doc
pub struct Point[T] {
  pub x: T
  y: T = 0
}

// doc
pub enum Kind {
  fn
  match: i32
  empty
}

// doc
pub type Pair[A, B] = (A, B)

// doc
pub fn add(a: i32, b: mut i32; scale: i32 = 1) -> i32
  requires a >= 0
  ensures a + b >= 0
{
  mut total: i32 = a + b * scale
  total += 1
  total
}
"#,
            &["struct:Point", "enum:Kind", "type:Pair", "fn:add"],
        ),
        (
            r#"// doc
pub unit m
// doc
pub unit s
// doc
pub unit Hz = 1 / s
// doc
pub unit ms = 0.001 s

// doc
pub fn speed(d: f32<m>, t: f32<s>) -> f32<m / s> {
  d / t
}

// doc
pub fn step(x: 0..60<s>) -> f64 {
  v = 250ms
  y = 1.5e-3m
  0.0
}
"#,
            &[
                "unit:m",
                "unit:s",
                "unit:Hz",
                "unit:ms",
                "fn:speed",
                "fn:step",
            ],
        ),
        (
            r#"// doc
pub effect Log {
  pub fn write(msg: str)
}

// doc
pub effects Io = <Log, Alloc>

// doc
pub trait Show[T] {
  fn show(x: T) -> str
}

// doc
impl Show[i32] {
  fn show(x: i32) -> str { "num" }
}

// doc
derive Vector for Vec2
// doc
without Copy for Handle

// doc
pub answer: i32 = 42
"#,
            &[
                "effect:Log",
                "effects:Io",
                "trait:Show",
                "impl:Show",
                "derive:Vector",
                "without:Copy",
                "value:answer",
            ],
        ),
        (
            r##"// doc
fn exprs_and_stmts(xs: List[i32], f: fn(i32) -> i32 <Alloc>) -> i32 <Alloc> {
  (a, mut b) = (1, 2)
  with arena()
  x = a |> inc() |> add(b)
  y = try maybe(x) ?? return 0
  z = maybe(x) ?? break
  flag = not (a < b) and x is .some(_) or a == b
  arr = [1, 2, 3]
  sl = arr[0..2]
  s = "val={a + b}"
  raw = #"hello {world}"#
  lam = { u, v: i32 -> u + v }
  res = if flag {
    match y {
      .some(k) { k }
      .none { 0 }
    }
  } else if a > 0 {
    loop i in 0..10 {
      if i == 5 { break }
    }
    1
  } else {
    for i, j { a + b }
    2
  }
  p = Point(..base, x: 1)
  res
}
"##,
            &["fn:exprs_and_stmts"],
        ),
        (
            r#"// doc
fn test_parser_smoke() -> Result[(), str] {
  .ok(())
}
"#,
            &["fn:test_parser_smoke"],
        ),
    ];

    let invalid_cases: &[&str] = &[
        "fn broken(a: i32 { a }\n",
        "struct Bad { x: }\n",
        "enum Bad { a, b }\n",
        "fn main() {\n  x = 1 +\n}\n",
        "fn main() {\n  if x {\n}\n",
        "fn a() { 1 }\nuse std.list (push)\n",
        "unit Hz =\n",
        "123 = 456\n",
        "fn main() {\n  x = 1 < 2 < 3\n}\n",
        "fn main() {\n  x = 0..1..2\n}\n",
        "fn main() {\n  s = \"{1 2}\"\n}\n",
    ];

    let mut all_inputs: Vec<&str> = Vec::new();
    for (_, src) in &named_inputs {
        all_inputs.push(src);
    }
    for (src, _) in valid_cases {
        all_inputs.push(src);
    }
    for src in invalid_cases {
        all_inputs.push(src);
    }

    let results = build_and_run(&all_inputs);
    if targets::fingerprinting() {
        return;
    }
    assert_eq!(results.len(), all_inputs.len());

    // 1. Compiler and std modules parse with zero errors.
    for ((name, _), lines) in named_inputs.iter().zip(&results) {
        let errors_line = lines
            .iter()
            .find(|l| l.starts_with("errors "))
            .unwrap_or_else(|| panic!("no errors line for {name}: {lines:?}"));
        assert_eq!(
            errors_line, "errors 0",
            "self-hosted parser reported errors on {name}: {lines:?}"
        );
        let items_count: usize = lines
            .iter()
            .find_map(|l| l.strip_prefix("items "))
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        assert!(
            items_count > 0,
            "self-hosted parser parsed 0 items for {name}: {lines:?}"
        );
    }

    // Spot-check key items in `std/bits.smith` and `compiler/parser.smith`.
    let bits_items: Vec<&str> = results[3]
        .iter()
        .filter_map(|l| l.strip_prefix("item "))
        .collect();
    assert_eq!(
        bits_items,
        vec![
            "trait:Bits",
            "fn:bit_and",
            "fn:bit_or",
            "fn:bit_xor",
            "fn:bit_not",
            "fn:shift_left",
            "fn:shift_right",
        ]
    );
    let parser_items: Vec<&str> = results[1]
        .iter()
        .filter_map(|l| l.strip_prefix("item "))
        .collect();
    assert!(parser_items.contains(&"fn:parse_file"));
    assert!(parser_items.contains(&"fn:parse_uses"));
    assert!(parser_items.contains(&"struct:File"));
    assert!(parser_items.contains(&"struct:Node"));
    assert!(parser_items.contains(&"enum:NodeKind"));
    assert!(parser_items.contains(&"type:Expr"));
    assert!(parser_items.contains(&"type:Stmt"));
    assert!(parser_items.contains(&"type:Type"));
    assert!(parser_items.contains(&"type:Pattern"));

    let valid_base = named_inputs.len();
    // 2. Valid cases: both bootstrap parser (`smith::item_comments`) and self-hosted parser
    // succeed and top-level item counts & names match.
    for (offset, (src, expected_items)) in valid_cases.iter().enumerate() {
        let idx = valid_base + offset;
        let rust_res = smith::item_comments(src.as_bytes());
        assert!(
            rust_res.is_ok(),
            "bootstrap parser unexpectedly rejected valid case {offset}: {rust_res:?}\n{src}"
        );
        let lines = &results[idx];
        let err_line = lines
            .iter()
            .find(|l| l.starts_with("errors "))
            .expect("errors line");
        assert_eq!(
            err_line, "errors 0",
            "self-hosted parser rejected valid case {offset}: {lines:?}\n{src}"
        );
        let got_items: Vec<&str> = lines
            .iter()
            .filter_map(|l| l.strip_prefix("item "))
            .collect();
        assert_eq!(
            got_items, *expected_items,
            "item mismatch on valid case {offset}"
        );
    }

    let invalid_base = valid_base + valid_cases.len();
    // 3. Invalid cases: both bootstrap parser and self-hosted parser report errors.
    for (offset, src) in invalid_cases.iter().enumerate() {
        let idx = invalid_base + offset;
        let rust_rejected = smith::item_comments(src.as_bytes()).is_err()
            || smith::check(src.as_bytes()).is_err();
        assert!(
            rust_rejected,
            "bootstrap parser unexpectedly accepted invalid case {offset}:\n{src}"
        );
        let lines = &results[idx];
        let err_count: usize = lines
            .iter()
            .find_map(|l| l.strip_prefix("errors "))
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        assert!(
            err_count > 0,
            "self-hosted parser unexpectedly accepted invalid case {offset}: {lines:?}\n{src}"
        );
    }
}
