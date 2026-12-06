//! A name is in a file only when the file defines it, imports it, or the
//! prelude holds it. A name of the standard library that is none of these is
//! one error, at its first use, whose fix names the module that holds it, and
//! importing an effect brings the effect's name and nothing else.

use std::path::Path;

use smith::diag::{Error, Pos};

use crate::Test;
use crate::cli::{folder, smith, stderr};
use crate::programs::pos_after;

pub const ONCE: &[Test] = &[
    (
        "a_program_with_no_use_is_one_error_for_each_missing_name_at_its_first_use",
        a_program_with_no_use_is_one_error_for_each_missing_name_at_its_first_use,
    ),
    (
        "each_name_of_the_library_used_with_no_import_is_one_error_at_its_first_use_naming_its_module_part_1_of_2",
        || each_name_of_the_library_used_with_no_import_is_one_error_at_its_first_use_naming_its_module(0),
    ),
    (
        "each_name_of_the_library_used_with_no_import_is_one_error_at_its_first_use_naming_its_module_part_2_of_2",
        || each_name_of_the_library_used_with_no_import_is_one_error_at_its_first_use_naming_its_module(1),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_1_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(0),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_2_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(1),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_3_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(2),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_4_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(3),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_5_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(4),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_6_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(5),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_7_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(6),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_8_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(7),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_9_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(8),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_10_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(9),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_11_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(10),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_12_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(11),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_13_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(12),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_14_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(13),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_15_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(14),
    ),
    (
        "each_name_of_the_library_that_the_file_imports_is_not_refused_part_16_of_16",
        || each_name_of_the_library_that_the_file_imports_is_not_refused(15),
    ),
    (
        "an_effect_that_is_listed_and_not_imported_is_one_error_the_missing_import",
        an_effect_that_is_listed_and_not_imported_is_one_error_the_missing_import,
    ),
    (
        "a_caller_of_a_function_whose_effect_is_not_imported_is_told_to_list_the_effect_once",
        a_caller_of_a_function_whose_effect_is_not_imported_is_told_to_list_the_effect_once,
    ),
    (
        "a_listed_effect_satisfies_a_needed_one_only_when_they_are_the_same_effect",
        a_listed_effect_satisfies_a_needed_one_only_when_they_are_the_same_effect,
    ),
    (
        "importing_an_effect_brings_its_name_alone",
        importing_an_effect_brings_its_name_alone,
    ),
    (
        "a_name_the_file_binds_defines_or_only_writes_as_a_field_is_not_refused",
        a_name_the_file_binds_defines_or_only_writes_as_a_field_is_not_refused,
    ),
    (
        "the_names_of_sizes_are_imported_and_int_byte_and_nat_are_not",
        the_names_of_sizes_are_imported_and_int_byte_and_nat_are_not,
    ),
    (
        "slice_is_in_every_file_and_freeze_is_imported_from_std_list",
        slice_is_in_every_file_and_freeze_is_imported_from_std_list,
    ),
];

/// A name outside the prelude and the module of `std` that holds it, written
/// as after `std.`.
type Held = (String, &'static str);

/// The names of the standard library outside the prelude, read from `std/`: the
/// items written with `pub`, the functions of the traits written with `pub`,
/// the effect `console`, and the names of sizes.
fn names() -> &'static [Held] {
    static NAMES: crate::shared::Once<Vec<Held>> = crate::shared::Once::new();
    NAMES.get(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../std");
        let mut modules: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "smith"))
            .filter(|p| p.file_stem().is_some_and(|s| s != "prelude"))
            .collect();
        modules.sort();
        let mut found: Vec<Held> = Vec::new();
        for path in modules {
            let module: &'static str =
                Box::leak(path.file_stem().unwrap().to_str().unwrap().to_string().into_boxed_str());
            let text = std::fs::read_to_string(&path).unwrap();
            let mut in_trait = false;
            let mut in_effect = false;
            for line in text.lines() {
                let word = |rest: &str| -> String {
                    rest.chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect()
                };
                if let Some(rest) = line.strip_prefix("pub trait ") {
                    found.push((word(rest), module));
                    in_trait = true;
                } else if line.starts_with("pub effect ") {
                    in_effect = true;
                } else if in_effect && line == "}" {
                    in_effect = false;
                } else if in_effect && let Some(rest) = line.trim_start().strip_prefix("pub fn ") {
                    found.push((word(rest), module));
                } else if let Some(rest) = ["pub fn ", "pub struct ", "pub enum "]
                    .iter()
                    .find_map(|k| line.strip_prefix(k))
                {
                    found.push((word(rest), module));
                } else if in_trait && line == "}" {
                    in_trait = false;
                } else if in_trait && let Some(rest) = line.trim_start().strip_prefix("fn ") {
                    found.push((word(rest), module));
                }
            }
        }
        found.push(("Console".to_string(), "console"));
        // An operation of an effect, which the lines above do not read, and
        // which `std.html` has a function of the name of too.
        found.push(("input".to_string(), "console"));
        // The effect of task groups, and its two operations, one of which a
        // function of `std.text` has the name of too.
        for name in ["Tasks", "start", "finish"] {
            found.push((name.to_string(), "task"));
        }
        // A name that two modules export, as `boolean` of `Reader` and of
        // `Writer`, is told to come from the first of them.
        found.sort();
        found.dedup_by(|b, a| a.0 == b.0);
        found
    })
}

/// The errors that say a name is not imported.
fn missing(source: &str) -> Vec<Error> {
    match smith::check(source.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors
            .into_iter()
            .filter(|e| e.message.contains("does not import it"))
            .collect(),
    }
}

fn mentions(e: &Error, name: &str, module: &str) -> bool {
    e.message.contains(&format!("`{name}`"))
        && e.message.contains(&format!("`std.{module}`"))
        && e.fix.as_deref().is_some_and(|fix| fix.contains(&format!("use std.{module} ({name})")))
}

/// `fn main() <Console> { print("hi") }` with no `use` is refused with one
/// error for each name it lacks, at the name's first use.
fn a_program_with_no_use_is_one_error_for_each_missing_name_at_its_first_use() {
    let before_console = "fn main() <";
    let before_print = "fn main() <Console> { ";
    let source = "fn main() <Console> { print(\"hi\") }\n";
    let said = missing(source);
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(said[0].pos, pos_after(before_console));
    assert!(mentions(&said[0], "Console", "console"), "{:?}", said[0]);
    assert_eq!(said[1].pos, pos_after(before_print));
    assert!(mentions(&said[1], "print", "console"), "{:?}", said[1]);
}

/// A way to write a name, and the text before its first use.
struct Shape {
    /// The program, with `NAME` where the name is written, twice.
    program: &'static str,
}

const SHAPES: &[Shape] = &[
    Shape {
        program: "fn main() {\n  x = NAME(1)\n  y = NAME(2)\n}\n",
    },
    Shape {
        program: "fn f(first: NAME, second: NAME) { }\n\nfn main() { }\n",
    },
    Shape {
        program: "fn main() <Alloc> {\n  s = \"{NAME(1)} and {NAME(2)}\"\n}\n",
    },
];

/// Where the first `NAME` of the program is.
fn first_use(program: &str) -> Pos {
    pos_after(&program[..program.find("NAME").unwrap()])
}

/// Every name of the standard library outside the prelude, written in any of
/// the ways a name is written with no import, is one error at its first
/// use, however many times it is written, and its fix names the module. The
/// part is the names that many places from its own, of two, so that every name
/// is in one.
fn each_name_of_the_library_used_with_no_import_is_one_error_at_its_first_use_naming_its_module(part: usize) {
    for (name, module) in names().iter().skip(part).step_by(2) {
        // Built-in array reductions (`sum`, `mean`) are available without a
        // `use`, so they are never flagged as unimported library names.
        if matches!(name.as_str(), "sum" | "mean") {
            continue;
        }
        for shape in SHAPES {
            let program = shape.program.replace("NAME", name);
            let said: Vec<Error> = missing(&program)
                .into_iter()
                .filter(|e| e.message.contains(&format!("`{name}`")))
                .collect();
            assert_eq!(said.len(), 1, "{name} in\n{program}\n{said:?}");
            assert_eq!(said[0].pos, first_use(shape.program), "{name}");
            assert!(mentions(&said[0], name, module), "{name}: {:?}", said[0]);
        }
    }
}

/// How many parts the modules are in, which the names of the tests say.
const PARTS: usize = 16;

/// The most names of one module that a program imports and calls.
const NAMES_AT_ONCE: usize = 2;

/// The same programs with the name imported are not refused for it. The names
/// of a module are imported by one `use` and written in one program, which is
/// checked once, and not once for each name, as the module is read each time.
/// The modules are dealt out to the parts from the largest file to the least, so
/// that the few that take long to read are in parts of their own, and every name
/// is in one.
fn each_name_of_the_library_that_the_file_imports_is_not_refused(part: usize) {
    let mut modules: Vec<(&str, Vec<&str>)> = Vec::new();
    for (name, module) in names() {
        match modules.iter_mut().find(|(m, _)| m == module) {
            Some((_, held)) => held.push(name),
            None => modules.push((module, vec![name])),
        }
    }
    let size = |module: &str| {
        std::fs::metadata(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../std/{module}.smith")))
            .map_or(0, |m| m.len())
    };
    modules.sort_by_key(|(module, _)| (std::cmp::Reverse(size(module)), *module));
    // The names of a module are checked a few at a time, as a call that is not
    // right for its function costs the check more the more of them a program
    // holds, so that the module of `std.fetch` is in more than one part. A
    // function costs the check about six times what a type does, and the pieces
    // are dealt, the dearest first, each to the part that holds the least yet,
    // so that no part is the one that holds the dear ones.
    let cost = |names: &[&str]| -> usize {
        names.iter().map(|n| if n.starts_with(|c: char| c.is_ascii_lowercase()) { 6 } else { 1 }).sum::<usize>() + 2
    };
    let mut pieces: Vec<(usize, &str, &[&str])> = modules
        .iter()
        .flat_map(|(module, held)| held.chunks(NAMES_AT_ONCE).map(move |names| (*module, names)))
        .map(|(module, names)| (cost(names), module, names))
        .collect();
    pieces.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)).then(a.2.cmp(b.2)));
    let mut load = [0usize; PARTS];
    let mut mine: Vec<(&str, &[&str])> = Vec::new();
    for (cost, module, names) in pieces {
        let lightest = (0..PARTS).min_by_key(|p| load[*p]).unwrap();
        load[lightest] += cost;
        if lightest == part {
            mine.push((module, names));
        }
    }
    for (module, held) in mine {
        let uses = format!("use std.{module} ({})\n\n", held.join(", "));
        let mut program = String::from("fn main() {\n");
        for (i, name) in held.iter().enumerate() {
            program += &format!("  x{i} = {name}(1)\n  y{i} = {name}(2)\n");
        }
        program += "}\n";
        let source = format!("{uses}{program}");
        let said: Vec<Error> = missing(&source);
        assert!(said.is_empty(), "{module}: {said:?}\n{source}");
    }
}

/// Every error of a program, as the compiler says them.
fn errors_of(source: &str) -> Vec<Error> {
    smith::check(source.as_bytes()).err().unwrap_or_default()
}

/// A function that lists `console` and calls what it needs, with the effect not
/// imported, is one error: the missing import, at `console` in the signature.
/// No error says the listed effect is undeclared or lists an effect twice.
fn an_effect_that_is_listed_and_not_imported_is_one_error_the_missing_import() {
    let bodies = ["print(\"hi\")", "print(\"a\")\n  print(\"b\")", "x = \"{1}\"\n  print(x)"];
    let signatures = ["fn hi() <Console> ", "pub fn hi() <Console> "];
    for signature in signatures {
        for body in bodies {
            let source = format!("use std.console (print)\n\n{signature}{{\n  {body}\n}}\n\nfn main() {{ }}\n");
            let said = errors_of(&source);
            assert_eq!(said.len(), 1, "{said:?}\n{source}");
            let before = &source[..source.find("Console> {").unwrap()];
            assert_eq!(said[0].pos, pos_after(before), "{source}");
            assert!(mentions(&said[0], "Console", "console"), "{:?}", said[0]);
            for e in &said {
                assert!(!e.message.contains("does not declare"), "{e:?}");
                assert!(!e.fix.as_deref().unwrap_or("").contains("Console, Console"), "{e:?}");
            }
        }
    }
}

/// The caller of such a function is still told that it does not declare the
/// effect, and the fix lists the effect once.
fn a_caller_of_a_function_whose_effect_is_not_imported_is_told_to_list_the_effect_once() {
    let source = "use std.console (print)\n\nfn hi() <Console> { print(\"hi\") }\n\nfn main() { hi() }\n";
    let said = errors_of(source);
    let undeclared: Vec<&Error> = said.iter().filter(|e| e.message.contains("does not declare")).collect();
    assert_eq!(undeclared.len(), 1, "{said:?}");
    assert!(undeclared[0].message.contains("`hi`"), "{:?}", undeclared[0]);
    let fix = undeclared[0].fix.as_deref().unwrap();
    assert_eq!(fix.matches("Console").count(), 1, "{fix}");
}

/// Two modules that each declare an effect of one name have two effects. A
/// function that lists one of them does not carry the other, so the call of a
/// function that needs the other is refused, at the call, as it is when the
/// effect is imported by its name.
fn a_listed_effect_satisfies_a_needed_one_only_when_they_are_the_same_effect() {
    let dir = folder("two-effects-one-name");
    let effect = "pub effect log {\n  pub fn note(n: Int)\n}\n";
    let files = [
        ("a.smith", effect.to_string()),
        ("b.smith", format!("{effect}\npub fn shout() <log> {{ note(1) }}\n")),
        (
            "main.smith",
            "use a (log)\nuse b (shout)\n\nfn go() <log> {\n  shout()\n}\n\nfn main() <log> { go() }\n".to_string(),
        ),
    ];
    for (file, text) in &files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let checked = smith(&dir, &["check", "main.smith"]);
    let err = stderr(&checked);
    assert!(!checked.status.success(), "{err}");
    assert!(err.contains("`shout` needs the `log` effect, which `go` does not declare"), "{err}");
}

/// Importing `Console` brings the effect and not `print`, and importing
/// `print` brings the function and not the effect.
fn importing_an_effect_brings_its_name_alone() {
    let body = "fn main() <Console> { print(\"hi\") }\n";
    let said = missing(&format!("use std.console (Console)\n\n{body}"));
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(mentions(&said[0], "print", "console"), "{:?}", said[0]);
    let said = missing(&format!("use std.console (print)\n\n{body}"));
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(mentions(&said[0], "Console", "console"), "{:?}", said[0]);
    let said = missing(&format!("use std.console (Console, print)\n\n{body}"));
    assert!(said.is_empty(), "{said:?}");
}

/// A name the file defines, binds, or writes where a field or a named argument
/// is written is its own, so no import is asked for it.
fn a_name_the_file_binds_defines_or_only_writes_as_a_field_is_not_refused() {
    for (name, _) in names() {
        if name == "Console" {
            continue;
        }
        let programs = [
            // Defined by the file.
            format!("fn {name}(x: Int) -> Int {{ x }}\n\nfn main() {{\n  y = {name}(1)\n}}\n"),
            // A parameter, and a binding.
            format!("fn f({name}: Int) -> Int {{ {name} }}\n\nfn main() {{\n  y = f(1)\n}}\n"),
            format!("fn main() {{\n  {name} = 1\n  y = {name}\n}}\n"),
            // A field, written and read, and a named argument.
            format!(
                "struct S {{\n  {name}: Int\n}}\n\nfn g({name}: Int) -> Int {{ {name} }}\n\n\
                 fn main() {{\n  s = S({name}: 1)\n  y = s.{name}\n  z = g({name}: 2)\n}}\n"
            ),
        ];
        for program in programs {
            let said = missing(&program);
            assert!(said.is_empty(), "{name}: {said:?}\n{program}");
        }
    }
}

/// `u8`..`u128`, `i8`..`i128`, `Int`, `Byte`, and `Nat` are in the prelude,
/// while bitwise operations remain in `std.bits`.
fn the_names_of_sizes_are_imported_and_int_byte_and_nat_are_not() {
    for size in [
        "u8", "u16", "u32", "u64", "u128", "i8", "i16", "i32", "i64", "i128",
    ] {
        let program = format!("fn f(x: {size}) -> {size} {{ x }}\n\nfn main() {{ }}\n");
        let said = missing(&program);
        assert!(said.is_empty(), "{size}: {said:?}");
    }
    let program = "fn f(a: Int, b: Byte, c: Nat) -> Int { a }\n\nfn main() { }\n";
    assert!(missing(program).is_empty());
    let bit_call = "fn f(x: u32) -> u32 { bit_and(x, 255) }\n\nfn main() { }\n";
    let said = missing(bit_call);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(mentions(&said[0], "bit_and", "bits"), "{:?}", said[0]);
    assert!(missing(&format!("use std.bits (bit_and)\n\n{bit_call}")).is_empty());
}

/// `Slice` is in the prelude, as a piece of a list written `x[a..b]` means it,
/// so a file writes it with no import and is refused for importing it, and
/// `freeze`, which no syntax means, is imported from `std.list`.
fn slice_is_in_every_file_and_freeze_is_imported_from_std_list() {
    let program = "fn f(s: Slice[Byte]) -> Nat { s.size }\n\nfn main() { }\n";
    assert!(missing(program).is_empty());
    let said = match smith::check(b"use std.list (Slice)\n\nfn main() { }\n") {
        Ok(_) => String::new(),
        Err(e) => format!("{e:?}"),
    };
    assert!(said.contains("is in the prelude"), "{said}");
    let call = "fn f(xs: take List[Byte]) -> Slice[Byte] { freeze(xs) }\n\nfn main() { }\n";
    let said = missing(call);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(mentions(&said[0], "freeze", "list"), "{:?}", said[0]);
    assert!(missing(&format!("use std.list (freeze)\n\n{call}")).is_empty());
}
