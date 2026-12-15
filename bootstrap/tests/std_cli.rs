//! `std.cli`: `Cli[T].parse` and `Cli[T].help` built on `Deserialize` and
//! `Describe`, checked in the evaluator and in every runnable native target.

use smith::lower;
use smith::scalar;

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "std_cli_parses_all_supported_types_and_flag_forms",
        std_cli_parses_all_supported_types_and_flag_forms,
    ),
    (
        "std_cli_help_renders_doc_comments_types_and_optionality",
        std_cli_help_renders_doc_comments_types_and_optionality,
    ),
    (
        "std_cli_help_flag_returns_help_error_without_unknown_flag",
        std_cli_help_flag_returns_help_error_without_unknown_flag,
    ),
    (
        "std_cli_reports_clear_errors_for_invalid_inputs",
        std_cli_reports_clear_errors_for_invalid_inputs,
    ),
    (
        "std_cli_property_round_trips_generated_flags",
        std_cli_property_round_trips_generated_flags,
    ),
    (
        "std_cli_accepts_list_and_slice_directly_and_exposes_free_help",
        std_cli_accepts_list_and_slice_directly_and_exposes_free_help,
    ),
];

pub const MACHINE: &[Test] = &[(
    "std_cli_native_matches_evaluator",
    std_cli_native_matches_evaluator,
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

const ALL_TYPES_PROGRAM: &str = r#"use std.cli (Cli, CliError)
use std.console (Console, print)
use std.list (freeze)

enum Format {
  plain
  json
  fast_mode
}

// Searches files for a pattern.
struct Config {
  // Pattern to search for.
  pattern: str
  // Signed offset value.
  offset: i32 = -1
  // Maximum number of matches.
  max_count: u64 = 100
  // Sampling rate.
  rate: f64 = 1.5
  // Enable verbose output.
  verbose: bool = false
  // Enable color output.
  color: bool = true
  // Dry run flag.
  dry_run: bool = true
  // Debug flag.
  debug: bool = false
  // Output format.
  format: Format = .plain
  // Optional output path.
  output: Option[str]
  // Optional limit.
  limit: Option[Nat]
  // Tags to include.
  tags: List[str] = []
}

fn show(c: Config) -> str <Alloc> {
  out_path = match c.output {
    .some(s) { s }
    .none { "none" }
  }
  lim = match c.limit {
    .some(n) { "{n}" }
    .none { "none" }
  }
  fmt = match c.format {
    .plain { "plain" }
    .json { "json" }
    .fast_mode { "fast_mode" }
  }
  "{c.pattern}|{c.offset}|{c.max_count}|{c.rate}|{c.verbose}|{c.color}|{c.dry_run}|{c.debug}|{fmt}|{out_path}|{lim}|{c.tags.size}"
}

fn main() <Console, Alloc> {
  // 1. All defaults except required field.
  a1: List[str] = ["--pattern", "abc"]
  match Cli[Config].parse(freeze(take a1)) {
    .ok(c) { print("1:{show(c)}") }
    .err(e) { print("1:ERR:{e}") }
  }

  // 2. Explicit flags with --kebab value, --kebab=value, --flag, --no-flag, negative numbers, floats, enums, Option, List.
  a2: List[str] = [
    "--pattern=hello",
    "--offset", "-42",
    "--max-count=500",
    "--rate", "-0.25",
    "--verbose",
    "--no-color",
    "--dry-run=false",
    "--debug", "true",
    "--format", "fast-mode",
    "--output", "/tmp/out.txt",
    "--limit=7",
    "--tags", "alpha,beta,gamma",
  ]
  match Cli[Config].parse(freeze(take a2)) {
    .ok(c) { print("2:{show(c)}") }
    .err(e) { print("2:ERR:{e}") }
  }

  // 3. snake_case flag names also work.
  a3: List[str] = ["--pattern", "s", "--max_count", "9", "--dry_run", "false", "--format=json"]
  match Cli[Config].parse(freeze(take a3)) {
    .ok(c) { print("3:{show(c)}") }
    .err(e) { print("3:ERR:{e}") }
  }
}
"#;

fn std_cli_parses_all_supported_types_and_flag_forms() {
    let out = eval_stdout(ALL_TYPES_PROGRAM);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert_eq!(lines[0], "1:abc|-1|100|1.5|false|true|true|false|plain|none|none|0");
    assert_eq!(
        lines[1],
        "2:hello|-42|500|-0.25|true|false|false|true|fast_mode|/tmp/out.txt|7|3"
    );
    assert_eq!(lines[2], "3:s|-1|9|1.5|false|true|false|false|json|none|none|0");
}

fn std_cli_help_renders_doc_comments_types_and_optionality() {
    let source = r#"use std.cli (Cli)
use std.console (Console, print)

enum Format {
  plain
  json
}

// Searches files for a pattern.
struct SearchArgs {
  // Pattern to search for.
  pattern: str
  // Maximum number of matches.
  max_count: u32 = 100
  // Sampling rate.
  rate: f64 = 1.0
  // Output format.
  format: Format = .plain
  // Enable verbose logging.
  verbose: bool = false
  // Optional output path.
  output: Option[str]
}

fn main() <Console, Alloc> {
  print(Cli[SearchArgs].help("search"))
}
"#;
    let out = eval_stdout(source);
    assert!(out.contains("Usage: search [OPTIONS]"), "{out}");
    assert!(out.contains("Searches files for a pattern."), "{out}");
    assert!(out.contains("--pattern <str>"), "{out}");
    assert!(out.contains("Pattern to search for. (required)"), "{out}");
    assert!(out.contains("--max-count <u32>"), "{out}");
    assert!(out.contains("Maximum number of matches. (optional)"), "{out}");
    assert!(out.contains("--rate <f64>"), "{out}");
    assert!(out.contains("--format <plain|json>"), "{out}");
    assert!(out.contains("--verbose <bool>"), "{out}");
    assert!(out.contains("--output <str>"), "{out}");
    assert!(out.contains("Optional output path. (optional)"), "{out}");
    assert!(out.contains("-h, --help"), "{out}");
}

fn std_cli_help_flag_returns_help_error_without_unknown_flag() {
    let source = r#"use std.cli (Cli, CliError)
use std.console (Console, print)
use std.list (freeze)

// Runs the tool.
struct ToolArgs {
  // Required input file.
  input: str
}

fn check(raw: take List[str]) -> str <Alloc> {
  match Cli[ToolArgs].parse(freeze(take raw), program: "tool") {
    .ok(_) { "OK" }
    .err(.help(text)) { "HELP:{text}" }
    .err(other) { "OTHER:{other}" }
  }
}

fn main() <Console, Alloc> {
  a1: List[str] = ["--help"]
  a2: List[str] = ["-h"]
  a3: List[str] = ["--input", "foo.txt", "--help"]
  print(check(take a1))
  print("---")
  print(check(take a2))
  print("---")
  print(check(take a3))
}
"#;
    let out = eval_stdout(source);
    let parts: Vec<&str> = out.split("\n---\n").collect();
    assert_eq!(parts.len(), 3, "{out}");
    for part in parts {
        assert!(part.starts_with("HELP:Usage: tool [OPTIONS]"), "{part}");
        assert!(part.contains("Runs the tool."), "{part}");
        assert!(part.contains("--input <str>"), "{part}");
        assert!(part.contains("Required input file. (required)"), "{part}");
    }
}

fn std_cli_reports_clear_errors_for_invalid_inputs() {
    let source = r#"use std.cli (Cli, CliError)
use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (from_json)
use std.list (freeze)

enum Mode {
  fast
  slow
}

struct Args {
  name: str
  port: u16 = 8080
  rate: f64 = 1.0
  small: f32 = 1.0
  verbose: bool = false
  mode: Mode = .fast
}

fn tag(raw: take List[str]) -> str <Alloc> {
  match Cli[Args].parse(freeze(take raw)) {
    .ok(_) { "ok" }
    .err(e) {
      kind = match e {
        .help(_) { "help" }
        .unknown_flag(f) { "unknown:{f}" }
        .missing_value(f) { "missing_val:{f}" }
        .missing_required(n) { "missing_req:{n}" }
        .duplicate_flag(n) { "dup:{n}" }
        .invalid_value((f, v, _)) { "invalid:{f}={v}" }
        .unexpected_arg(a) { "unexpected:{a}" }
        .bad_schema(_) { "schema" }
      }
      "{kind}|{e}"
    }
  }
}

fn main() <Console, Alloc> {
  c1: List[str] = ["--name", "a", "--bogus", "1"]
  print(tag(take c1))
  c2: List[str] = ["--name"]
  print(tag(take c2))
  c3: List[str] = ["--name", "--verbose"]
  print(tag(take c3))
  c4: List[str] = ["--port", "80"]
  print(tag(take c4))
  c5: List[str] = ["--name", "a", "--name", "b"]
  print(tag(take c5))
  c6: List[str] = ["--name", "a", "--port", "abc"]
  print(tag(take c6))
  c7: List[str] = ["--name", "a", "--port", "70000"]
  print(tag(take c7))
  c8: List[str] = ["--name", "a", "--rate", "nope"]
  print(tag(take c8))
  c9: List[str] = ["--name", "a", "--verbose=maybe"]
  print(tag(take c9))
  c10: List[str] = ["--name", "a", "--mode", "turbo"]
  print(tag(take c10))
  c11: List[str] = ["--name", "a", "extra"]
  print(tag(take c11))
  c12: List[str] = ["--name", "a", "--rate", "2e308"]
  print(tag(take c12))
  c13: List[str] = ["--name", "a", "--rate", "1.8e308"]
  print(tag(take c13))
  c14: List[str] = ["--name", "a", "--small", "1e100"]
  print(tag(take c14))
  c15: List[str] = ["--name", "a", "--no-verbose=true"]
  print(tag(take c15))
  j1: Result[f64, ReadError] = from_json("2e308")
  match j1 {
    .ok(_) { print("j1:ok") }
    .err(e) {
      match e.problem {
        .range(t) { print("j1:range:{t}") }
        _ { print("j1:other") }
      }
    }
  }
  j2: Result[f32, ReadError] = from_json("1e100")
  match j2 {
    .ok(_) { print("j2:ok") }
    .err(e) {
      match e.problem {
        .range(t) { print("j2:range:{t}") }
        _ { print("j2:other") }
      }
    }
  }
}
"#;
    let out = eval_stdout(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 17, "{out}");
    assert!(lines[0].starts_with("unknown:--bogus|"), "{}", lines[0]);
    assert!(lines[1].starts_with("missing_val:--name|"), "{}", lines[1]);
    assert!(lines[2].starts_with("missing_val:--name|"), "{}", lines[2]);
    assert!(lines[3].starts_with("missing_req:name|"), "{}", lines[3]);
    assert!(lines[4].starts_with("dup:name|"), "{}", lines[4]);
    assert!(lines[5].starts_with("invalid:--port=abc|"), "{}", lines[5]);
    assert!(lines[6].starts_with("invalid:--port=70000|"), "{}", lines[6]);
    assert!(lines[7].starts_with("invalid:--rate=nope|"), "{}", lines[7]);
    assert!(lines[8].starts_with("invalid:--verbose=maybe|"), "{}", lines[8]);
    assert!(lines[9].starts_with("invalid:--mode=turbo|"), "{}", lines[9]);
    assert!(lines[10].starts_with("unexpected:extra|"), "{}", lines[10]);
    assert!(lines[11].starts_with("invalid:--rate=2e308|"), "{}", lines[11]);
    assert!(lines[12].starts_with("invalid:--rate=1.8e308|"), "{}", lines[12]);
    assert!(
        lines[13].starts_with("invalid:--small=1e100|") && lines[13].contains("f32"),
        "{}",
        lines[13]
    );
    assert!(
        lines[14].starts_with("invalid:--no-verbose=true|") && lines[14].contains("negated"),
        "{}",
        lines[14]
    );
    assert_eq!(lines[15], "j1:range:f64");
    assert_eq!(lines[16], "j2:range:f32");
}

#[derive(Debug)]
struct FlagCase {
    name: &'static str,
    signed: i32,
    unsigned: u64,
    rate_tenths: i32,
    verbose: bool,
    note: Option<&'static str>,
    use_equals: bool,
    use_default_count: bool,
}

const NAMES: &[&str] = &["alpha", "beta", "gamma", "delta"];

fn gen_case(g: &mut Gen) -> FlagCase {
    FlagCase {
        name: NAMES[g.below(NAMES.len())],
        signed: g.below(201) as i32 - 100,
        unsigned: g.below(10_000) as u64,
        rate_tenths: g.below(201) as i32 - 100,
        verbose: g.one_in(2),
        note: if g.one_in(2) {
            Some(NAMES[g.below(NAMES.len())])
        } else {
            None
        },
        use_equals: g.one_in(2),
        use_default_count: g.one_in(2),
    }
}

fn std_cli_property_round_trips_generated_flags() {
    generate::check(42, 4, gen_case, |c| {
        let rate_str = if c.rate_tenths < 0 {
            let abs = -c.rate_tenths;
            format!("-{}.{}", abs / 10, abs % 10)
        } else {
            format!("{}.{}", c.rate_tenths / 10, c.rate_tenths % 10)
        };
        let mut tokens: Vec<String> = Vec::new();
        if c.use_equals {
            tokens.push(format!("\"--name={}\"", c.name));
            tokens.push(format!("\"--offset={}\"", c.signed));
            tokens.push(format!("\"--rate={rate_str}\""));
        } else {
            tokens.push("\"--name\"".into());
            tokens.push(format!("\"{}\"", c.name));
            tokens.push("\"--offset\"".into());
            tokens.push(format!("\"{}\"", c.signed));
            tokens.push("\"--rate\"".into());
            tokens.push(format!("\"{rate_str}\""));
        }
        if !c.use_default_count {
            tokens.push(format!("\"--max-count={}\"", c.unsigned));
        }
        if c.verbose {
            tokens.push("\"--verbose\"".into());
        } else {
            tokens.push("\"--no-verbose\"".into());
        }
        if let Some(note) = c.note {
            tokens.push("\"--note\"".into());
            tokens.push(format!("\"{note}\""));
        }
        let expected_count = if c.use_default_count { 77 } else { c.unsigned };
        let expected_note = c.note.unwrap_or("none");
        let expected_rate: f64 = f64::from(c.rate_tenths) / 10.0;
        let expected_rate_str = if expected_rate == 0.0 {
            "0.0".to_string()
        } else {
            format!("{expected_rate}")
        };

        let source = format!(
            r#"use std.cli (Cli)
use std.console (Console, print)
use std.list (freeze)

struct Args {{
  name: str
  offset: i32
  max_count: u64 = 77
  rate: f64
  verbose: bool = false
  note: Option[str]
}}

fn main() <Console, Alloc> {{
  raw: List[str] = [{}]
  match Cli[Args].parse(freeze(take raw)) {{
    .ok(a) {{
      n = match a.note {{
        .some(s) {{ s }}
        .none {{ "none" }}
      }}
      print("{{a.name}}|{{a.offset}}|{{a.max_count}}|{{a.rate}}|{{a.verbose}}|{{n}}")
    }}
    .err(e) {{ print("ERR:{{e}}") }}
  }}
}}
"#,
            tokens.join(", ")
        );
        let out = eval_stdout(&source);
        let line = out.trim_end();
        let expected_prefix = format!("{}|{}|{}|", c.name, c.signed, expected_count);
        let expected_suffix = format!("|{}|{}", c.verbose, expected_note);
        assert!(
            line.starts_with(&expected_prefix) && line.ends_with(&expected_suffix),
            "got {line:?}, expected {expected_prefix}{expected_rate_str}{expected_suffix}"
        );
        let mid = &line[expected_prefix.len()..line.len() - expected_suffix.len()];
        let parsed_rate: f64 = mid.parse().unwrap_or_else(|e| panic!("bad float {mid:?}: {e}"));
        assert!(
            (parsed_rate - expected_rate).abs() < 1e-12,
            "rate mismatch: got {parsed_rate}, expected {expected_rate}"
        );
    });
}

const LIST_AND_FREE_HELP_PROGRAM: &str = r#"use std.cli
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

fn parse_list(args: List[str]) -> Result[GreetArgs, cli.CliError] <Alloc> {
  cli.parse(args, program: "greet")
}

fn parse_slice(args: Slice[str]) -> Result[GreetArgs, cli.CliError] <Alloc> {
  cli.parse(args, program: "greet")
}

fn main() <Console, Alloc> {
  // 1. Direct List[str] without freeze(take ...).
  raw_list: List[str] = ["--name", "Ada", "--count=3"]
  match parse_list(raw_list) {
    .ok(cfg) { print("list:{cfg.greeting},{cfg.name},{cfg.count}") }
    .err(e) { print("list:ERR:{e}") }
  }

  // 2. Backwards compatibility: Slice[str] still works.
  raw_for_slice: List[str] = ["--name=Smith", "--greeting", "Hi"]
  match parse_slice(freeze(take raw_for_slice)) {
    .ok(cfg) { print("slice:{cfg.greeting},{cfg.name},{cfg.count}") }
    .err(e) { print("slice:ERR:{e}") }
  }

  // 3. Free cli.help[T] works without importing the Cli trait and matches --help.
  help_named = cli.help[GreetArgs]("greet")
  help_default = cli.help[GreetArgs]()
  help_from_flag = match parse_list(["--help"]) {
    .err(.help(t)) { t }
    _ { "" }
  }
  print("help_eq:{help_named == help_from_flag},{contains(help_named, "greet")},{contains(help_named, "Person or group to greet.")},{contains(help_default, "--count")}")

  // 4. Error cases on direct List[str] input.
  missing_ok = parse_list([]) is .err(.missing_required(_))
  unknown_ok = parse_list(["--name", "Ada", "--bogus"]) is .err(.unknown_flag(_))
  invalid_ok = parse_list(["--name", "Ada", "--count", "999"]) is .err(.invalid_value(_))
  print("errs:{missing_ok},{unknown_ok},{invalid_ok}")
}
"#;

fn std_cli_accepts_list_and_slice_directly_and_exposes_free_help() {
    let out = eval_stdout(LIST_AND_FREE_HELP_PROGRAM);
    let expected = "\
list:Hello,Ada,3
slice:Hi,Smith,1
help_eq:true,true,true,true
errs:true,true,true
";
    assert_eq!(out, expected);
}

fn std_cli_native_matches_evaluator() {
    let targets = runnable();
    if targets.is_empty() {
        return;
    }
    for source in [ALL_TYPES_PROGRAM, LIST_AND_FREE_HELP_PROGRAM] {
        let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        let expected = scalar::run(&scalar::passes(&program));
        assert_eq!(expected.status, 0);
        for &target in &targets {
            runs_as(source.as_bytes(), target, &expected);
        }
    }
}
