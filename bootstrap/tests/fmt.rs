//! Tests for `smith fmt` and `smith fmt --check`.

use std::path::{Path, PathBuf};

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "fmt_canonical_indentation_spacing_and_comments",
        fmt_canonical_indentation_spacing_and_comments,
    ),
    (
        "fmt_effect_lists_and_contract_continuations",
        fmt_effect_lists_and_contract_continuations,
    ),
    (
        "fmt_preserves_strings_raw_strings_and_interpolation",
        fmt_preserves_strings_raw_strings_and_interpolation,
    ),
    (
        "fmt_normalizes_line_endings_blank_lines_and_trailing_whitespace",
        fmt_normalizes_line_endings_blank_lines_and_trailing_whitespace,
    ),
    (
        "fmt_cli_in_place_and_check_mode",
        fmt_cli_in_place_and_check_mode,
    ),
    (
        "fmt_cli_directory_traversal_skips_hidden_and_build_dirs",
        fmt_cli_directory_traversal_skips_hidden_and_build_dirs,
    ),
    (
        "fmt_cli_refuses_parse_error_without_modifying_file",
        fmt_cli_refuses_parse_error_without_modifying_file,
    ),
    (
        "fmt_cli_flag_errors",
        fmt_cli_flag_errors,
    ),
    (
        "fmt_round_trip_and_idempotent_across_std_and_examples",
        fmt_round_trip_and_idempotent_across_std_and_examples,
    ),
];

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn fmt_canonical_indentation_spacing_and_comments() {
    let messy = concat!(
        "use   std.console(Console,print)\n",
        "use std.list  ( freeze , push )\n",
        "\n",
        "  // A point in 2D.\n",
        "pub struct Point{\n",
        "    pub x:i32\n",
        "  pub y : i32 = -1\n",
        "}\n",
        "\n",
        "impl[T:Copy]  Eq[List[T]]{\n",
        "fn eq(a:List[T],b:List[T])->bool{true}\n",
        "}\n",
        "\n",
        "// Divides safely.\n",
        "fn div(a:i32,b:i32)->i32\n",
        "    // b must not be zero\n",
        "  requires b!=0\n",
        "{\n",
        "if a<0 and b>0{\n",
        "    return -a\n",
        "  }else if a==0{\n",
        "return 0\n",
        "}else{\n",
        "  a+b*2- -1\n",
        "}\n",
        "}\n",
        "\n",
        "fn pipe_demo(xs:List[i32])->List[i32]<Alloc>{\n",
        "    xs\n",
        "  |>filter{x->x>0}\n",
        "        |>map(fn(x:i32)->i32{x+1})\n",
        "}\n",
        "\n",
        "fn arrays[n:Pos](a:[n]f32,s:str)->[n]f32{\n",
        "  _ = s[0..s.size]\n",
        "  _ = Point(..Point(x:1,y:2),x:3)\n",
        "  match a{\n",
        "    _ { }\n",
        "  }\n",
        "  a\n",
        "}\n",
    );

    let expected = concat!(
        "use std.console (Console, print)\n",
        "use std.list (freeze, push)\n",
        "\n",
        "// A point in 2D.\n",
        "pub struct Point {\n",
        "  pub x: i32\n",
        "  pub y: i32 = -1\n",
        "}\n",
        "\n",
        "impl[T: Copy] Eq[List[T]] {\n",
        "  fn eq(a: List[T], b: List[T]) -> bool { true }\n",
        "}\n",
        "\n",
        "// Divides safely.\n",
        "fn div(a: i32, b: i32) -> i32\n",
        "  // b must not be zero\n",
        "  requires b != 0\n",
        "{\n",
        "  if a < 0 and b > 0 {\n",
        "    return -a\n",
        "  } else if a == 0 {\n",
        "    return 0\n",
        "  } else {\n",
        "    a + b * 2 - -1\n",
        "  }\n",
        "}\n",
        "\n",
        "fn pipe_demo(xs: List[i32]) -> List[i32] <Alloc> {\n",
        "  xs\n",
        "    |> filter { x -> x > 0 }\n",
        "    |> map(fn(x: i32) -> i32 { x + 1 })\n",
        "}\n",
        "\n",
        "fn arrays[n: Pos](a: [n]f32, s: str) -> [n]f32 {\n",
        "  _ = s[0..s.size]\n",
        "  _ = Point(..Point(x: 1, y: 2), x: 3)\n",
        "  match a {\n",
        "    _ { }\n",
        "  }\n",
        "  a\n",
        "}\n",
    );

    let formatted = smith::fmt::format(messy.as_bytes()).expect("valid Smith source");
    assert_eq!(formatted, expected);

    // Strict idempotence.
    let twice = smith::fmt::format(formatted.as_bytes()).expect("formatted source is valid");
    assert_eq!(twice, formatted);
}

fn fmt_effect_lists_and_contract_continuations() {
    let messy = concat!(
        "fn apply(f:fn()<Console>;x:i32)<Console>{\n",
        "  _=x\n",
        "  f()\n",
        "}\n",
        "\n",
        "fn bounded()->0..10<Console>{\n",
        "  0\n",
        "}\n",
        "\n",
        "fn runner(g:fn(fn()<Console>)->()<Console>)<Console>{\n",
        "  g({f:fn()<Console>->f()})\n",
        "}\n",
        "\n",
        "fn countdown(n:Nat)->Nat\n",
        "decreases n\n",
        "{\n",
        "  mut i:Nat=0\n",
        "  loop k in 0..n\n",
        "  invariant i<=k\n",
        "  {\n",
        "    i=k\n",
        "  }\n",
        "  i\n",
        "}\n",
    );

    let expected = concat!(
        "fn apply(f: fn() <Console>; x: i32) <Console> {\n",
        "  _ = x\n",
        "  f()\n",
        "}\n",
        "\n",
        "fn bounded() -> 0..10 <Console> {\n",
        "  0\n",
        "}\n",
        "\n",
        "fn runner(g: fn(fn() <Console>) -> () <Console>) <Console> {\n",
        "  g({ f: fn() <Console> -> f() })\n",
        "}\n",
        "\n",
        "fn countdown(n: Nat) -> Nat\n",
        "  decreases n\n",
        "{\n",
        "  mut i: Nat = 0\n",
        "  loop k in 0..n\n",
        "    invariant i <= k\n",
        "  {\n",
        "    i = k\n",
        "  }\n",
        "  i\n",
        "}\n",
    );

    let formatted = smith::fmt::format(messy.as_bytes()).expect("valid Smith source");
    assert_eq!(formatted, expected);
    assert_eq!(
        smith::fmt::format(formatted.as_bytes()).expect("idempotent"),
        formatted
    );
}

fn fmt_preserves_strings_raw_strings_and_interpolation() {
    let source = concat!(
        "fn main() {\n",
        "  a=\"hello\\nworld\\t\\{not_interp\\}\"\n",
        "  b=#\"raw \"string\" with {braces} and \\backslash\"#\n",
        "  c=##\"nested \"# raw\"##\n",
        "  d=\"sum is {1+2*3} and {f(a,b)}\"\n",
        "  e='\\n'\n",
        "  _ = (a,b,c,d,e)\n",
        "}\n",
    );
    let expected = concat!(
        "fn main() {\n",
        "  a = \"hello\\nworld\\t\\{not_interp\\}\"\n",
        "  b = #\"raw \"string\" with {braces} and \\backslash\"#\n",
        "  c = ##\"nested \"# raw\"##\n",
        "  d = \"sum is {1 + 2 * 3} and {f(a, b)}\"\n",
        "  e = '\\n'\n",
        "  _ = (a, b, c, d, e)\n",
        "}\n",
    );

    let formatted = smith::fmt::format(source.as_bytes()).expect("valid strings");
    assert_eq!(formatted, expected);
    assert_eq!(
        smith::fmt::format(formatted.as_bytes()).expect("idempotent"),
        formatted
    );
}

fn fmt_normalizes_line_endings_blank_lines_and_trailing_whitespace() {
    let source = "\r\n\r\nfn main() {   \r\n\t  x=1   \r\n\r\n\r\n  _ = x\t\r\n}\r\n\r\n";
    let expected = "fn main() {\n  x = 1\n\n  _ = x\n}\n";

    let formatted = smith::fmt::format(source.as_bytes()).expect("valid after CRLF normalize");
    assert_eq!(formatted, expected);
    assert_eq!(
        smith::fmt::format(formatted.as_bytes()).expect("idempotent"),
        formatted
    );

    // Empty / whitespace-only files format to empty string.
    assert_eq!(smith::fmt::format(b"").unwrap(), "");
    assert_eq!(smith::fmt::format(b"   \n\t\n").unwrap(), "");
}

fn fmt_cli_in_place_and_check_mode() {
    let dir = folder("fmt_cli");
    let file = dir.join("sample.smith");
    let unformatted = "fn main(){\n  x=1+2\n  _=x\n}\n";
    std::fs::write(&file, unformatted).unwrap();

    // `--check` exits non-zero, prints the unformatted path, and does NOT modify the file.
    let check_before = smith(&dir, &["fmt", "--check", "sample.smith"]);
    assert_eq!(
        check_before.status.code(),
        Some(1),
        "stderr: {}",
        stderr(&check_before)
    );
    let listed = stdout(&check_before);
    assert!(
        listed.lines().any(|l| l.trim() == "sample.smith"),
        "expected sample.smith in stdout, got: {listed:?}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), unformatted);

    // `smith fmt sample.smith` formats in-place and exits 0.
    let formatted_run = smith(&dir, &["fmt", "sample.smith"]);
    assert_eq!(
        formatted_run.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&formatted_run)
    );
    let after = std::fs::read_to_string(&file).unwrap();
    assert_eq!(after, "fn main() {\n  x = 1 + 2\n  _ = x\n}\n");

    // `--check` now exits 0 with empty stdout.
    let check_after = smith(&dir, &["fmt", "--check", "sample.smith"]);
    assert_eq!(
        check_after.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&check_after)
    );
    assert!(stdout(&check_after).is_empty());
}

fn fmt_cli_directory_traversal_skips_hidden_and_build_dirs() {
    let dir = folder("fmt_dir");
    let root_file = dir.join("main.smith");
    let nested_file = dir.join("sub").join("helper.smith");
    let hidden_file = dir.join(".git").join("ignored.smith");
    let target_file = dir.join("target").join("ignored.smith");
    let node_modules_file = dir.join("node_modules").join("ignored.smith");

    for path in [
        &root_file,
        &nested_file,
        &hidden_file,
        &target_file,
        &node_modules_file,
    ] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    }

    let messy = "fn f()->i32{1+2}\n";
    let clean = "fn f() -> i32 { 1 + 2 }\n";
    std::fs::write(&root_file, messy).unwrap();
    std::fs::write(&nested_file, messy).unwrap();
    std::fs::write(&hidden_file, messy).unwrap();
    std::fs::write(&target_file, messy).unwrap();
    std::fs::write(&node_modules_file, messy).unwrap();

    // Omitted path formats current directory recursively.
    let ran = smith(&dir, &["fmt"]);
    assert_eq!(ran.status.code(), Some(0), "stderr: {}", stderr(&ran));

    assert_eq!(std::fs::read_to_string(&root_file).unwrap(), clean);
    assert_eq!(std::fs::read_to_string(&nested_file).unwrap(), clean);
    // Skipped directories must remain untouched.
    assert_eq!(std::fs::read_to_string(&hidden_file).unwrap(), messy);
    assert_eq!(std::fs::read_to_string(&target_file).unwrap(), messy);
    assert_eq!(std::fs::read_to_string(&node_modules_file).unwrap(), messy);

    // `--check` on `.` exits 0 now (still skipping ignored dirs).
    let checked = smith(&dir, &["fmt", "--check"]);
    assert_eq!(
        checked.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        stdout(&checked),
        stderr(&checked)
    );
}

fn fmt_cli_refuses_parse_error_without_modifying_file() {
    let dir = folder("fmt_broken");
    let file = dir.join("broken.smith");
    let broken = "fn main( {\n  x = 1 +\n}\n";
    std::fs::write(&file, broken).unwrap();

    let ran = smith(&dir, &["fmt", "broken.smith"]);
    assert_eq!(ran.status.code(), Some(1));
    assert!(
        !stderr(&ran).is_empty(),
        "expected parse error on stderr"
    );
    // File must remain byte-for-byte untouched.
    assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
}

fn fmt_cli_flag_errors() {
    let dir = folder("fmt_flags");

    let timings_after = smith(&dir, &["fmt", "--timings"]);
    assert_eq!(timings_after.status.code(), Some(1));
    assert!(stderr(&timings_after).contains("--timings"));

    let dup_check = smith(&dir, &["fmt", "--check", "--check"]);
    assert_eq!(dup_check.status.code(), Some(1));
    assert!(stderr(&dup_check).contains("--check"));

    let unknown = smith(&dir, &["fmt", "--nope"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(stderr(&unknown).contains("--nope"));
}

/// Strips line/column numbers and newline tokens from `smith::lex_plain` output
/// so we can assert every non-newline token is preserved identically.
fn token_kinds_and_values(plain: &str) -> Vec<String> {
    plain
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, ' ');
            let kind = parts.next()?;
            if kind == "newline" {
                return None;
            }
            let _line = parts.next()?;
            let _col = parts.next()?;
            let rest = parts.next().unwrap_or("");
            Some(format!("{kind} {rest}"))
        })
        .collect()
}

fn collect_smith_files_in(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.starts_with('.') && name != "target" && name != "node_modules" {
                collect_smith_files_in(&path, out);
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some("smith") {
            out.push(path);
        }
    }
}

fn fmt_round_trip_and_idempotent_across_std_and_examples() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("bootstrap/ has repo root parent");
    let mut files = Vec::new();
    collect_smith_files_in(&repo_root.join("std"), &mut files);
    collect_smith_files_in(&repo_root.join("examples"), &mut files);
    assert!(
        !files.is_empty(),
        "expected .smith files under std/ and examples/"
    );

    for path in &files {
        let bytes = std::fs::read(path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let orig_plain = smith::lex_plain(&bytes)
            .unwrap_or_else(|e| panic!("failed to lex {}: {e:?}", path.display()));

        let formatted = smith::fmt::format(&bytes)
            .unwrap_or_else(|e| panic!("failed to format {}: {e:?}", path.display()));

        // Strict idempotence.
        let twice = smith::fmt::format(formatted.as_bytes()).unwrap_or_else(|e| {
            panic!("formatted output of {} failed to re-format: {e:?}", path.display())
        });
        assert_eq!(
            formatted,
            twice,
            "formatter is not idempotent on {}",
            path.display()
        );

        // Token-level soundness: every non-newline token must be preserved identically.
        let fmt_plain = smith::lex_plain(formatted.as_bytes()).unwrap_or_else(|e| {
            panic!("formatted output of {} failed to lex: {e:?}", path.display())
        });
        assert_eq!(
            token_kinds_and_values(&orig_plain),
            token_kinds_and_values(&fmt_plain),
            "formatter altered tokens in {}",
            path.display()
        );
    }
}
