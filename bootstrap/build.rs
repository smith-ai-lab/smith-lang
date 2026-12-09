//! Finds the compiler's tests, so that adding a file of tests adds a line to
//! no file that another file of tests also adds to.
//!
//! Every `.rs` file in `tests/`, except `main.rs`, is a file of tests, and
//! says which group each of its tests is in by declaring `pub const ONCE`,
//! `MACHINE`, or `RUNS`, as `main.rs` says. A file that declares none is an
//! error, so that no test is left out of every run. Code that tests share, and
//! holds no test, is in `tests/support/`, and every file there is a module too.
//! A file whose first lines are `#![cfg(..)]` is a module only where they hold.
//!
//! The result is `tests.rs` in the build folder, which `main.rs` includes.

use std::fmt::Write;
use std::path::{Path, PathBuf};

#[path = "src/divide.rs"]
mod divide;
#[path = "src/cache/sha256.rs"]
mod sha256;

/// The groups, as the constant a file declares and the function that gives
/// every test of the group.
const GROUPS: &[(&str, &str)] = &[("ONCE", "once"), ("MACHINE", "machine"), ("RUNS", "hang")];

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let numeric = prelude(&root);
    standard_library(&root, &numeric);
    emit_build_id(&root);
    let tests = root.join("tests");
    println!("cargo:rerun-if-changed=tests");
    println!("cargo:rerun-if-changed=build.rs");

    let files = rust_files(&tests);
    let support = rust_files(&tests.join("support"));
    let mut modules = String::new();
    let mut groups: Vec<(&str, String)> = GROUPS.iter().map(|(_, f)| (*f, String::new())).collect();
    for (file, is_test) in files
        .iter()
        .filter(|f| f.file_name().unwrap() != "main.rs")
        .map(|f| (f, true))
        .chain(support.iter().map(|f| (f, false)))
    {
        let name = file.file_stem().unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(file).unwrap();
        let cfg: String = text
            .lines()
            .take_while(|l| l.trim().is_empty() || l.starts_with("//!") || l.starts_with("#!["))
            .filter(|l| l.starts_with("#![cfg("))
            .filter_map(|l| l.strip_prefix("#!"))
            .map(|l| format!("#{l}\n"))
            .collect();
        writeln!(
            modules,
            "{cfg}#[path = {:?}]\nmod {name};",
            file.display().to_string()
        )
        .unwrap();
        let declared: Vec<usize> = GROUPS
            .iter()
            .enumerate()
            .filter(|(_, (constant, _))| {
                text.lines()
                    .any(|l| l.starts_with(&format!("pub const {constant}: &[Test]")))
            })
            .map(|(i, _)| i)
            .collect();
        if is_test && declared.is_empty() {
            panic!(
                "{} is in no group: it declares none of {}, and a file with no test in it \
                 belongs in tests/support/",
                file.display(),
                GROUPS
                    .iter()
                    .map(|(c, _)| *c)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if !is_test && !declared.is_empty() {
            panic!("{} is in tests/support/ and declares tests", file.display());
        }
        for i in declared {
            writeln!(
                groups[i].1,
                "{cfg}    all.extend_from_slice({name}::{});",
                GROUPS[i].0
            )
            .unwrap();
        }
    }
    let mut out = modules;
    for (function, body) in &groups {
        write!(
            out,
            "\n/// Every test of the group `{function}`.\n\
             pub fn {function}_tests() -> Vec<Test> {{\n    let mut all: Vec<Test> = Vec::new();\n\
             {body}    all\n}}\n"
        )
        .unwrap();
    }
    let dest = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("tests.rs");
    std::fs::write(dest, out).unwrap();
}

/// The `.rs` files directly in `dir`, in order of name.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .collect();
    found.sort();
    found
}

/// Holds the source of the standard library, which is the `.smith` files in
/// `std/` at the root of the repository, inside the executable. The result is
/// `std_modules.rs` in the build folder, a function that gives a module's
/// source by its name, so that looking one up does not depend on how many
/// there are, and one that is not looked up is never read.
fn standard_library(root: &Path, numeric: &[Vec<String>]) {
    let std = root.join("..").join("std");
    println!("cargo:rerun-if-changed=../std");
    let mut modules: Vec<(String, PathBuf)> = Vec::new();
    collect_std_modules(&std, "", &mut modules);
    modules.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = String::from(
        "/// The source of the module of the standard library with the name.\n\
         fn library_source(module: &str) -> Option<&'static str> {\n    match module {\n",
    );
    for (name, file) in &modules {
        writeln!(
            out,
            "        {name:?} => Some(include_str!({:?})),",
            file.canonicalize().unwrap().display().to_string()
        )
        .unwrap();
    }
    out.push_str("        _ => None,\n    }\n}\n");
    let names: Vec<String> = modules.iter().map(|(n, _)| format!("{n:?}")).collect();
    writeln!(
        out,
        "\n/// The names of the modules of the standard library, in order.\n\
         const LIBRARY_MODULES: &[&str] = &[{}];",
        names.join(", ")
    )
    .unwrap();
    // The names each module exports, so that a name used without an import
    // is told which module to import it from without reading any module.
    out.push_str(
        "\n/// The names each module of the standard library exports: those of its items\n\
         /// written with `pub`, and the functions of its traits.\n\
         const STD_EXPORTS: &[(&str, &[&str])] = &[\n",
    );
    for (name, file) in &modules {
        let exported = exports(&std::fs::read_to_string(file).unwrap());
        writeln!(out, "    ({name:?}, &{exported:?}),").unwrap();
    }
    out.push_str("];\n");
    // For each trait of numbers of the prelude, the modules that write its
    // name or the name of one of its functions, so that a program that imports
    // none of them reads no such trait.
    out.push_str(
        "\n/// For each trait of numbers of the prelude, the modules of the standard\n\
         /// library that write its name or one of its functions' names.\n\
         const NUMERIC_USERS: &[&[&str]] = &[\n",
    );
    let texts: Vec<String> = modules
        .iter()
        .map(|(_, f)| std::fs::read_to_string(f).unwrap())
        .collect();
    for names in numeric {
        let users: Vec<&str> = modules
            .iter()
            .zip(&texts)
            .filter(|(_, text)| {
                text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .any(|word| names.iter().any(|n| n == word))
            })
            .map(|((name, _), _)| name.as_str())
            .collect();
        writeln!(out, "    &{users:?},").unwrap();
    }
    out.push_str("];\n");
    // The modules that write the name of the trait `Function`, which ask that
    // a function of the program be given one.
    let users: Vec<&str> = modules
        .iter()
        .zip(&texts)
        .filter(|(_, text)| {
            text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|word| word == "Function")
        })
        .map(|((name, _), _)| name.as_str())
        .collect();
    writeln!(
        out,
        "\n/// The modules of the standard library that write `Function`.\n\
         const FUNCTION_USERS: &[&str] = &{users:?};"
    )
    .unwrap();
    let dest = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("std_modules.rs");
    std::fs::write(dest, out).unwrap();
}

/// Recursively collects `.smith` modules under `dir`, skipping `std/prelude.smith`,
/// returning `(dotted_module_name, path)` pairs.
fn collect_std_modules(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            let Some(seg) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let next_prefix = if prefix.is_empty() {
                seg.to_string()
            } else {
                format!("{prefix}.{seg}")
            };
            println!(
                "cargo:rerun-if-changed=../std/{}",
                next_prefix.replace('.', "/")
            );
            collect_std_modules(&path, &next_prefix, out);
        } else if path.extension().is_some_and(|e| e == "smith") {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            // The prelude is read with every program, not imported.
            if prefix.is_empty() && stem == "prelude" {
                continue;
            }
            let name = if prefix.is_empty() {
                stem.to_string()
            } else {
                format!("{prefix}.{stem}")
            };
            out.push((name, path));
        }
    }
}

/// The names of the items a module writes with `pub`, and of the functions of
/// its public traits and the operations of its public effects, read from the lines that start them.
fn exports(source: &str) -> Vec<String> {
    let name = |rest: &str| -> String {
        (rest.chars())
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect()
    };
    let mut found = Vec::new();
    // What the indented `fn` lines of the item that is open are: those of a
    // trait are all exported, and those of an effect are when they are `pub`.
    let mut open: Option<&str> = None;
    for line in source.lines() {
        if let Some(rest) = ["pub trait ", "pub effect "]
            .iter()
            .find_map(|k| line.strip_prefix(k))
        {
            found.push(name(rest));
            open = Some(if line.starts_with("pub trait ") {
                "fn "
            } else {
                "pub fn "
            });
        } else if let Some(rest) = ["pub fn ", "pub struct ", "pub enum "]
            .iter()
            .find_map(|k| line.strip_prefix(k))
        {
            found.push(name(rest));
        } else if open.is_some() && line == "}" {
            open = None;
        } else if let Some(start) = open
            && let Some(rest) = line.trim_start().strip_prefix(start)
        {
            found.push(name(rest));
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Divides the prelude, which is `std/prelude.smith`, into its items, so that
/// an `impl` is found by the trait and the types it is for and is read only
/// when a program reaches it. The result is `prelude.rs` in the build folder:
/// the text of the items that are not `impl`s, which every program reads, and
/// each `impl` with its names.
fn prelude(root: &Path) -> Vec<Vec<String>> {
    let file = root.join("..").join("std").join("prelude.smith");
    println!("cargo:rerun-if-changed=../std/prelude.smith");
    let source = std::fs::read_to_string(&file).unwrap();
    let divided = divide::divide(&source);
    let mut out = format!(
        "/// The prelude's items that are not `impl`s.\n\
         const PRELUDE_DECLARATIONS: &str = {:?};\n\n\
         /// The prelude's traits of numbers, each read for a program that calls for it.\n\
         const PRELUDE_NUMERIC: &[PreludeNumeric<'static>] = &[\n{}];\n\n\
         /// The prelude's `impl`s, in the order written.\n\
         const PRELUDE_IMPLS: &[PreludeImpl<'static>] = &[\n",
        divided.declarations,
        divided
            .numeric
            .iter()
            .map(|n| format!(
                "    PreludeNumeric {{ source: {:?}, names: &{:?} }},\n",
                n.source, n.names
            ))
            .collect::<String>()
    );
    for im in &divided.impls {
        writeln!(
            out,
            "    PreludeImpl {{ source: {:?}, name: {:?}, types: &{:?} }},",
            im.source, im.name, im.types
        )
        .unwrap();
    }
    out.push_str("];\n");
    let dest = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("prelude.rs");
    std::fs::write(dest, out).unwrap();
    (divided.numeric.iter())
        .map(|n| n.names.iter().map(|n| n.to_string()).collect())
        .collect()
}

/// Computes a deterministic SHA-256 fingerprint of the compiler sources,
/// `Cargo.toml`, `build.rs`, `SMITH_VERSION`, and `std/` sources, exposing it
/// as `SMITH_BUILD_ID` so any compiler rebuild automatically misses stale
/// on-disk module cache entries.
fn emit_build_id(root: &Path) {
    let mut hasher = sha256::Sha256::new();
    hasher.update(b"smith-build-id-v1");
    if let Ok(ver) = std::env::var("SMITH_VERSION") {
        hasher.update(b"ver:");
        hasher.update(ver.as_bytes());
    }
    println!("cargo:rerun-if-env-changed=SMITH_VERSION");

    let mut files = Vec::new();
    for top in ["Cargo.toml", "build.rs"] {
        let p = root.join(top);
        if p.is_file() {
            println!("cargo:rerun-if-changed={top}");
            files.push((top.to_string(), p));
        }
    }
    println!("cargo:rerun-if-changed=src");
    collect_files(&root.join("src"), "src", &["rs", "smith"], &mut files);
    collect_files(
        &root.join("..").join("std"),
        "../std",
        &["smith"],
        &mut files,
    );
    files.sort_by(|a, b| a.0.cmp(&b.0));

    for (rel, path) in &files {
        println!("cargo:rerun-if-changed={rel}");
        hasher.update(&(rel.len() as u64).to_le_bytes());
        hasher.update(rel.as_bytes());
        let bytes = std::fs::read(path).unwrap();
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    let id = sha256::hex(&hasher.finalize());
    println!("cargo:rustc-env=SMITH_BUILD_ID={id}");
}

fn collect_files(dir: &Path, prefix: &str, exts: &[&str], out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let rel = format!("{prefix}/{name}");
        if path.is_dir() {
            println!("cargo:rerun-if-changed={rel}");
            collect_files(&path, &rel, exts, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| exts.contains(&e))
        {
            out.push((rel, path));
        }
    }
}
