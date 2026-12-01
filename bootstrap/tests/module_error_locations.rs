//! An error in an imported module, whether of a project or of `std/`, is
//! reported at its place in the module's file, once, and nothing is reported
//! about the names the module could not give.

use smith::diag::{Error, Pos};
use smith::{library_text, lower_project};

use crate::Test;
use crate::generate::{self, Gen};
use crate::programs::pos_after;

pub const ONCE: &[Test] = &[
    (
        "smith_check_reports_an_imported_modules_error_at_its_line_and_nothing_about_its_names",
        smith_check_reports_an_imported_modules_error_at_its_line_and_nothing_about_its_names,
    ),
    (
        "a_mistake_in_an_imported_module_is_reported_at_its_place_once_with_no_missing_name",
        a_mistake_in_an_imported_module_is_reported_at_its_place_once_with_no_missing_name,
    ),
    (
        "a_mistake_in_a_library_module_given_to_lower_project_is_reported_at_its_place_once",
        a_mistake_in_a_library_module_given_to_lower_project_is_reported_at_its_place_once,
    ),
];

/// With `m.smith` whose third line is `x = 1 +`, and `main.smith` that has
/// `use m (f)` and calls `f()`, `smith check main.smith` prints the error of
/// `m.smith` at `m.smith:3`, and prints no "there is no function named" for
/// `f`.
fn smith_check_reports_an_imported_modules_error_at_its_line_and_nothing_about_its_names() {
    let dir = crate::cli::folder("module-error-line-3");
    std::fs::write(dir.join("m.smith"), "pub fn f() {\n}\nx = 1 +").unwrap();
    std::fs::write(
        dir.join("main.smith"),
        "use m (f)\n\nfn main() {\n  f()\n}\n",
    )
    .unwrap();
    let checked = crate::cli::smith(&dir, &["check", "main.smith"]);
    assert!(!checked.status.success());
    let said = crate::cli::stderr(&checked);
    assert!(said.contains("m.smith:3:"), "{said}");
    assert!(!said.contains("there is no function named"), "{said}");
}

/// The project module names the generator picks from.
const PROJECT_MODULES: &[&str] = &[
    "m",
    "geo",
    "shapes.circle",
    "util.math",
    "store.cart.line",
];

#[derive(Debug)]
struct ProjectCase {
    module_idx: usize,
    pad: usize,
    indent: usize,
    qualified: bool,
    mistake: usize,
}

/// Builds a project module with a lexical, grammar, or checker mistake at a
/// known place, and a `main` that imports and uses a name from it.
fn build_project_case(c: &ProjectCase) -> (&'static str, String, String, Pos) {
    let name = PROJECT_MODULES[c.module_idx];
    let pad = "\n".repeat(c.pad);
    let indent = " ".repeat(2 + c.indent);
    let header = "use std.bits (i32)\nuse std.console (print)\n\n";
    let (module, at) = match c.mistake {
        // Lexical: invalid character inside `f`.
        0 => {
            let before = format!("{header}{pad}pub fn f(n: i32) -> i32 {{\n{indent}");
            (format!("{before}$\n  n\n}}\n"), pos_after(&before))
        }
        // Lexical: bad escape sequence inside `f`.
        1 => {
            let before = format!("{header}{pad}pub fn f(n: i32) -> i32 {{\n{indent}s = \"");
            (format!("{before}\\q\"\n  n\n}}\n"), pos_after(&before))
        }
        // Lexical: unclosed string inside `f`.
        2 => {
            let before = format!("{header}{pad}pub fn f(n: i32) -> i32 {{\n{indent}s = ");
            (format!("{before}\"oops\n  n\n}}\n"), pos_after(&before))
        }
        // Lexical: carriage return inside `f`.
        3 => {
            let before = format!("{header}{pad}pub fn f(n: i32) -> i32 {{\n{indent}n");
            (format!("{before}\r\n}}\n"), pos_after(&before))
        }
        // Grammar: missing operand before `)` inside `f`.
        4 => {
            let before = format!("{header}{pad}pub fn f(n: i32) -> i32 {{\n{indent}x = 1 + ");
            (format!("{before})\n  n\n}}\n"), pos_after(&before))
        }
        // Grammar: incomplete expression at top level after `f`.
        5 => {
            let before = format!("{header}{pad}pub fn f(n: i32) -> i32 {{ n }}\nx = 1 +");
            let at = pos_after(&before);
            (before, at)
        }
        // Checker: call to an unknown function inside `f`.
        6 => {
            let before = format!("{header}{pad}pub fn f(n: i32) -> i32 {{\n{indent}");
            (format!("{before}nonesuch(n)\n}}\n"), pos_after(&before))
        }
        // Checker: wrong return type inside `f`.
        7 => {
            let before = format!("{header}{pad}pub fn f(n: i32) -> i32 {{\n{indent}");
            (format!("{before}\"wrong\"\n}}\n"), pos_after(&before))
        }
        // Checker: missing effect inside `f`.
        8 => {
            let before = format!("{header}{pad}pub fn f(n: i32) -> i32 {{\n{indent}");
            (format!("{before}print(\"hi\")\n  n\n}}\n"), pos_after(&before))
        }
        // Checker: unknown parameter type in `f`'s signature.
        _ => {
            let before = format!("{header}{pad}pub fn f(n: ");
            (format!("{before}NoSuchType) -> i32 {{ 0 }}\n"), pos_after(&before))
        }
    };
    let last = name.rsplit('.').next().unwrap();
    let main = if c.qualified {
        format!(
            "use {name}\nuse std.console (console, print)\n\nfn main() <console, alloc> {{\n  print(\"{{{last}.f(1)}}\")\n}}\n"
        )
    } else {
        format!(
            "use {name} (f)\nuse std.console (console, print)\n\nfn main() <console, alloc> {{\n  print(\"{{f(1)}}\")\n}}\n"
        )
    };
    (name, module, main, at)
}

/// For every generated project module and every lexical, grammar, or checker
/// mistake placed in it, a program that imports a name of it reports that
/// mistake at its place in the module's file, once, and reports nothing about
/// the names the module could not give.
fn a_mistake_in_an_imported_module_is_reported_at_its_place_once_with_no_missing_name() {
    generate::check(
        20,
        40,
        |g: &mut Gen| ProjectCase {
            module_idx: g.below(PROJECT_MODULES.len()),
            pad: g.below(4),
            indent: g.below(4),
            qualified: g.one_in(2),
            mistake: g.below(10),
        },
        |c| {
            let (name, module, main, at) = build_project_case(c);
            let expected_file = format!("{}.smith", name.replace('.', "/"));
            let Err(errors) = lower_project(main.as_bytes(), &[(name, &module)]) else {
                panic!("accepted module {name}:\n{module}");
            };
            assert_single_module_error(&errors, &expected_file, at, &module);
        },
    );
}

#[derive(Debug)]
struct StdCase {
    pad: usize,
    kind: usize,
}

/// For a copy of a module of `std/` given to `lower_project` in its place,
/// lexical, grammar, and checker mistakes (whether in a lazily read item, a
/// wrapper read in `read_divided`, or breaking `outline`) are each reported at
/// their place in that module, once, with nothing reported in `main`.
fn a_mistake_in_a_library_module_given_to_lower_project_is_reported_at_its_place_once() {
    generate::check(
        10,
        36,
        |g: &mut Gen| StdCase {
            pad: g.below(4),
            kind: g.below(8),
        },
        |c| {
            let pad = "\n".repeat(c.pad);
            let (short, broken, main, at) = match c.kind {
                // Lazy item in `std.ascii`: lexical error (`$`).
                0 => {
                    let orig = library_text("ascii");
                    let needle = "pub fn is_letter(b: Byte) -> bool {\n";
                    let idx = orig.find(needle).unwrap() + needle.len();
                    let before = format!("{}{pad}  ", &orig[..idx]);
                    let broken = format!("{before}$\n{}", &orig[idx..]);
                    let main = "use std.ascii (is_letter)\nuse std.console (console, print)\n\nfn main() <console, alloc> {\n  print(\"{is_letter('a')}\")\n}\n";
                    ("ascii", broken, main, pos_after(&before))
                }
                // Lazy item in `std.ascii`: lexical error (`\r`).
                1 => {
                    let orig = library_text("ascii");
                    let needle = "pub fn is_letter(b: Byte) -> bool {\n";
                    let idx = orig.find(needle).unwrap() + needle.len();
                    let before = format!("{}{pad}  ", &orig[..idx]);
                    let broken = format!("{before}\r\n{}", &orig[idx..]);
                    let main = "use std.ascii (is_letter)\nuse std.console (console, print)\n\nfn main() <console, alloc> {\n  print(\"{is_letter('a')}\")\n}\n";
                    ("ascii", broken, main, pos_after(&before))
                }
                // Whole-file fallback in `std.ascii`: unclosed string breaks `outline`.
                2 => {
                    let orig = library_text("ascii");
                    let needle = "pub fn is_letter(b: Byte) -> bool {\n";
                    let idx = orig.find(needle).unwrap() + needle.len();
                    let before = format!("{}{pad}  s = ", &orig[..idx]);
                    let broken = format!("{before}\"oops\n{}", &orig[idx..]);
                    let main = "use std.ascii (is_letter)\nuse std.console (console, print)\n\nfn main() <console, alloc> {\n  print(\"{is_letter('a')}\")\n}\n";
                    ("ascii", broken, main, pos_after(&before))
                }
                // Lazy item in `std.ascii`: grammar error (`x = 1 + )`).
                3 => {
                    let orig = library_text("ascii");
                    let needle = "pub fn is_letter(b: Byte) -> bool {\n";
                    let idx = orig.find(needle).unwrap() + needle.len();
                    let before = format!("{}{pad}  x = 1 + ", &orig[..idx]);
                    let broken = format!("{before})\n{}", &orig[idx..]);
                    let main = "use std.ascii (is_letter)\nuse std.console (console, print)\n\nfn main() <console, alloc> {\n  print(\"{is_letter('a')}\")\n}\n";
                    ("ascii", broken, main, pos_after(&before))
                }
                // Whole-file fallback in `std.ascii`: top-level `x = 1 +` breaks `outline`.
                4 => {
                    let orig = library_text("ascii");
                    let before = format!("{orig}{pad}x = 1 +");
                    let at = pos_after(&before);
                    let main = "use std.ascii (is_letter)\nuse std.console (console, print)\n\nfn main() <console, alloc> {\n  print(\"{is_letter('a')}\")\n}\n";
                    ("ascii", before, main, at)
                }
                // Lazy item in `std.ascii`: checker error (unknown function).
                5 => {
                    let orig = library_text("ascii");
                    let needle = "pub fn is_letter(b: Byte) -> bool {\n";
                    let idx = orig.find(needle).unwrap() + needle.len();
                    let before = format!("{}{pad}  ", &orig[..idx]);
                    let broken = format!("{before}nonesuch(b)\n  {}", &orig[idx..]);
                    let main = "use std.ascii (is_letter)\nuse std.console (console, print)\n\nfn main() <console, alloc> {\n  print(\"{is_letter('a')}\")\n}\n";
                    ("ascii", broken, main, pos_after(&before))
                }
                // Wrapper item in `std.int` read by `read_divided`: lexical error (`$`).
                6 => {
                    let orig = library_text("int");
                    let needle = "pub fn wrapping_sub[T](a: T, b: T) -> T {\n";
                    let idx = orig.find(needle).unwrap() + needle.len();
                    let before = format!("{}{pad}  ", &orig[..idx]);
                    let broken = format!("{before}$\n{}", &orig[idx..]);
                    let main = "use std.bits (i32)\nuse std.console (console, print)\nuse std.int (wrapping_sub)\n\nfn main() <console, alloc> {\n  x: i32 = wrapping_sub(3, 1)\n  print(\"{x}\")\n}\n";
                    ("int", broken, main, pos_after(&before))
                }
                // Wrapper item in `std.int` read by `read_divided`: grammar error.
                _ => {
                    let orig = library_text("int");
                    let needle = "pub fn wrapping_sub[T](a: T, b: T) -> T {\n";
                    let idx = orig.find(needle).unwrap() + needle.len();
                    let before = format!("{}{pad}  x = 1 + ", &orig[..idx]);
                    let broken = format!("{before})\n{}", &orig[idx..]);
                    let main = "use std.bits (i32)\nuse std.console (console, print)\nuse std.int (wrapping_sub)\n\nfn main() <console, alloc> {\n  x: i32 = wrapping_sub(3, 1)\n  print(\"{x}\")\n}\n";
                    ("int", broken, main, pos_after(&before))
                }
            };
            let full = format!("std.{short}");
            let Err(errors) = lower_project(main.as_bytes(), &[(&full, &broken)]) else {
                panic!("accepted broken {full}:\n{broken}");
            };
            assert_single_module_error(&errors, short, at, &broken);
        },
    );
}

fn assert_single_module_error(errors: &[Error], expected_module: &str, at: Pos, source: &str) {
    assert!(!errors.is_empty(), "expected error in {expected_module}");
    assert!(
        errors
            .iter()
            .all(|e| e.module.as_deref() == Some(expected_module)),
        "expected only errors in {expected_module}, got: {errors:?}\nfor:\n{source}"
    );
    assert_eq!(
        errors.len(),
        1,
        "expected one error at {at:?}, got: {errors:?}\nfor:\n{source}"
    );
    assert_eq!(
        errors[0].pos, at,
        "wrong position in {expected_module}: {errors:?}\nfor:\n{source}"
    );
}
