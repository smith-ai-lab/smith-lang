//! Self-hosted parser parity tests for `compiler/parser.smith`.
//!
//! Verifies that `compiler/parser.smith`:
//! 1. Compiles cleanly with `smith::check` (zero errors, zero warnings).
//! 2. Parses `compiler/lexer.smith`, `compiler/parser.smith` itself, and
//!    representative `std/` modules with zero errors.
//! 3. Matches `bootstrap/src/parser.rs` on parse success/failure and top-level
//!    item counts and names across valid and invalid Smith snippets.

use std::process::Command;
use std::time::Duration;

use smith::target::Target;

use crate::Test;
use crate::cli;
use crate::clock;
use crate::shared;
use crate::targets;

pub const ONCE: &[Test] = &[(
    "self_hosted_parser_compiles_without_errors_or_warnings",
    self_hosted_parser_compiles_without_errors_or_warnings,
)];

pub const MACHINE: &[Test] = &[
    (
        "self_hosted_parser_parses_compiler_modules",
        self_hosted_parser_parses_compiler_modules,
    ),
    (
        "self_hosted_parser_parses_std_modules",
        self_hosted_parser_parses_std_modules,
    ),
    (
        "self_hosted_parser_matches_bootstrap_parser_on_valid_and_invalid_cases",
        self_hosted_parser_matches_bootstrap_parser_on_valid_and_invalid_cases,
    ),
];

const INPUT_END: &str = "===SMITH_PARSER_INPUT_END===";

/// Concatenates `compiler/lexer.smith` (without its `main`) and
/// `compiler/parser.smith` (without its duplicate `use` lines).
fn parser_source() -> &'static str {
    static PARSER: shared::Once<String> = shared::Once::new();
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

fn run_parse_bytes(src: Slice[Byte]) <Console, Alloc> {
  print("input")
  lx = Lexer(src: src, at: 0, pos: Pos(line: 1, col: 1), tokens: [], errors: [], line_has_token: false)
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

const STDIN_MAIN: &str = r#"
fn main() <Console, Alloc, Diverge> {
  mut src: List[Byte] = []
  loop {
    match input() {
      .some(line) {
        if line == "===SMITH_PARSER_INPUT_END===" {
          run_parse_bytes(freeze(take src))
          src = []
        } else {
          append(mut src, line.bytes)
          push(mut src, 10)
        }
      }
      .none { break }
    }
  }
}
"#;

/// Full self-hosted parser driver program that reads sentinel-delimited Smith
/// sources from standard input, built once per target and shared by all tests.
fn driver_source() -> &'static str {
    static SOURCE: shared::Once<String> = shared::Once::new();
    SOURCE.get(|| {
        let base = parser_source()
            .replacen(
                "use std.console (Console, print)",
                "use std.console (Console, input, print)",
                1,
            )
            .replacen(
                "use std.list (freeze, index_of, push, starts_with)",
                "use std.list (append, freeze, index_of, push, starts_with)",
                1,
            );
        format!("{base}{DRIVER}{STDIN_MAIN}")
    })
}

/// Builds the self-hosted parser executable once per target. Uses `smith build`
/// with an extended wall-clock limit during normal runs so slow debug runners
/// do not trip the 12s hang watchdog, and `targets::build` when fingerprinting.
fn parser_executable(target: Target) -> Vec<u8> {
    static BUILT: shared::Keyed<Target, Vec<u8>> = shared::Keyed::new();
    BUILT.get(target, || {
        if targets::fingerprinting() {
            targets::build(driver_source().as_bytes(), target)
                .unwrap_or_else(|e| panic!("{e:?}"))
        } else {
            let dir = cli::folder(&format!("self_hosted_parser_{}", target.name()));
            std::fs::write(dir.join("parser.smith"), driver_source()).unwrap();
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_smith"));
            cmd.args(["build", "--target", target.name(), "parser.smith"])
                .current_dir(&dir);
            let built = clock::output_within_limit(&mut cmd, Duration::from_secs(60), true)
                .unwrap();
            assert!(built.status.success(), "{}", cli::stderr(&built));
            std::fs::read(dir.join(target.executable_name("parser"))).unwrap()
        }
    })
}

fn run_inputs(inputs: &[&str]) -> Vec<Vec<String>> {
    let mut stdin = String::new();
    for text in inputs {
        assert!(
            !text.contains(INPUT_END),
            "test input unexpectedly contains sentinel"
        );
        stdin.push_str(text);
        if !text.ends_with('\n') {
            stdin.push('\n');
        }
        stdin.push_str(INPUT_END);
        stdin.push('\n');
    }

    let mut first_output: Option<Vec<Vec<String>>> = None;
    for target in targets::runnable()
        .into_iter()
        .filter(|t| t.is_machine_code() && !t.is_freestanding())
    {
        let bytes = parser_executable(target);
        targets::record(target, &[&bytes, stdin.as_bytes()]);
        if targets::fingerprinting() {
            continue;
        }
        let said = targets::run_given(&bytes, stdin.as_bytes());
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

fn assert_modules_parse_cleanly(named_inputs: &[(&str, &str)], results: &[Vec<String>]) {
    assert_eq!(results.len(), named_inputs.len());
    for ((name, _), lines) in named_inputs.iter().zip(results) {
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
}

fn self_hosted_parser_compiles_without_errors_or_warnings() {
    let mut source = String::from(parser_source());
    source.push_str(DRIVER);
    source.push_str(
        "\nfn main() <Console, Alloc> {\n  run_parse_bytes(\"fn ok() -> i32 { 1 }\\n\".bytes)\n  match lex(['f', 'n', ' ', 'a', '(', ')', ' ', '{', '}', '\\n']) {\n    .ok(toks) {\n      r = parse_uses(take toks)\n      print(\"{r.uses.size} {r.errors.size}\")\n    }\n    .err(errs) { print(\"{errs.size}\") }\n  }\n}\n",
    );
    let warnings = smith::check(source.as_bytes())
        .unwrap_or_else(|errs| panic!("compiler/parser.smith failed to check: {errs:#?}"));
    assert!(
        warnings.is_empty(),
        "compiler/parser.smith produced warnings: {warnings:#?}"
    );
}

fn self_hosted_parser_parses_compiler_modules() {
    let lexer_src = include_str!("../../compiler/lexer.smith");
    let parser_src = include_str!("../../compiler/parser.smith");
    let named_inputs = [
        ("compiler/lexer.smith", lexer_src),
        ("compiler/parser.smith", parser_src),
    ];

    let inputs: Vec<&str> = named_inputs.iter().map(|(_, src)| *src).collect();
    let results = run_inputs(&inputs);
    if targets::fingerprinting() {
        return;
    }
    assert_modules_parse_cleanly(&named_inputs, &results);

    // Spot-check key items in `compiler/parser.smith`.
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
}

fn self_hosted_parser_parses_std_modules() {
    let url_src = include_str!("../../std/url.smith");
    let bits_src = include_str!("../../std/bits.smith");
    let int_src = include_str!("../../std/int.smith");
    let named_inputs = [
        ("std/url.smith", url_src),
        ("std/bits.smith", bits_src),
        ("std/int.smith", int_src),
    ];

    let inputs: Vec<&str> = named_inputs.iter().map(|(_, src)| *src).collect();
    let results = run_inputs(&inputs);
    if targets::fingerprinting() {
        return;
    }
    assert_modules_parse_cleanly(&named_inputs, &results);

    // Spot-check key items in `std/bits.smith`.
    let bits_items: Vec<&str> = results[1]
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
}

fn self_hosted_parser_matches_bootstrap_parser_on_valid_and_invalid_cases() {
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
    for (src, _) in valid_cases {
        all_inputs.push(src);
    }
    for src in invalid_cases {
        all_inputs.push(src);
    }

    let results = run_inputs(&all_inputs);
    if targets::fingerprinting() {
        return;
    }
    assert_eq!(results.len(), all_inputs.len());

    // Valid cases: both bootstrap parser (`smith::item_comments`) and self-hosted parser
    // succeed and top-level item counts & names match.
    for (offset, (src, expected_items)) in valid_cases.iter().enumerate() {
        let rust_res = smith::item_comments(src.as_bytes());
        assert!(
            rust_res.is_ok(),
            "bootstrap parser unexpectedly rejected valid case {offset}: {rust_res:?}\n{src}"
        );
        let lines = &results[offset];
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

    let invalid_base = valid_cases.len();
    // Invalid cases: both bootstrap parser and self-hosted parser report errors.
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
