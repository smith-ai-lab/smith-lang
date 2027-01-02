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

#[path = "crates/smith-check/src/cache/sha256.rs"]
mod sha256;

/// The groups, as the constant a file declares and the function that gives
/// every test of the group.
const GROUPS: &[(&str, &str)] = &[("ONCE", "once"), ("MACHINE", "machine"), ("RUNS", "hang")];

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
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
    println!("cargo:rerun-if-changed=crates");
    collect_files(
        &root.join("crates"),
        "crates",
        &["rs", "smith", "toml"],
        &mut files,
    );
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
