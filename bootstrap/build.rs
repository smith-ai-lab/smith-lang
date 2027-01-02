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
#[path = "crates/smith-scalar/src/sha256.rs"]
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

/// FNV-1a 32-bit hash used to build compile-time open-addressed lookup tables
/// for `std/` modules and exports with zero per-module pointer relocations.
fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Holds the source of the standard library, which is the `.smith` files in
/// `std/` at the root of the repository, inside the executable. The result is
/// `std_modules.rs` in the build folder (plus contiguous UTF-8 blobs for names,
/// sources, and export names), using pure-integer offset and hash tables so
/// that no module adds a dynamic relocation, looking a module or export up is
/// O(1), and an unimported module is never read.
fn standard_library(root: &Path, numeric: &[Vec<String>]) {
    assert!(
        numeric.len() <= 31,
        "STD_FLAGS uses bits 0..31 for numeric traits and bit 31 for Function"
    );
    let std = root.join("..").join("std");
    println!("cargo:rerun-if-changed=../std");
    let mut modules: Vec<(String, PathBuf)> = Vec::new();
    collect_std_modules(&std, "", &mut modules);
    modules.sort_by(|a, b| a.0.cmp(&b.0));

    let texts: Vec<String> = modules
        .iter()
        .map(|(_, f)| std::fs::read_to_string(f).unwrap())
        .collect();

    // Pack all module names and sources into two contiguous UTF-8 blobs with
    // pure u32 offset tuples so there are zero per-module pointer relocations.
    let mut names_blob = String::new();
    let mut sources_blob = String::new();
    let mut entries: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(modules.len());
    for ((name, _), text) in modules.iter().zip(&texts) {
        let ns = u32::try_from(names_blob.len()).unwrap();
        names_blob.push_str(name);
        let ne = u32::try_from(names_blob.len()).unwrap();
        let ss = u32::try_from(sources_blob.len()).unwrap();
        sources_blob.push_str(text);
        let se = u32::try_from(sources_blob.len()).unwrap();
        entries.push((ns, ne, ss, se));
    }

    // Open-addressed FNV-1a table mapping module name -> index in STD_MODULES.
    let mod_cap = (modules.len().max(1) * 2).next_power_of_two();
    let mod_mask = mod_cap - 1;
    let mut mod_table = vec![u32::MAX; mod_cap];
    for (idx, (name, _)) in modules.iter().enumerate() {
        let mut slot = (fnv1a_32(name.as_bytes()) as usize) & mod_mask;
        while mod_table[slot] != u32::MAX {
            slot = (slot + 1) & mod_mask;
        }
        mod_table[slot] = u32::try_from(idx).unwrap();
    }

    // Pack all unique exported names -> first owning module index into a
    // contiguous blob + pure-integer hash table for O(1) `std_home` lookup.
    let mut export_names_blob = String::new();
    let mut export_entries: Vec<(u32, u32, u32)> = Vec::new();
    let mut seen_exports = std::collections::HashSet::new();
    for (idx, text) in texts.iter().enumerate() {
        for exported in exports(text) {
            if seen_exports.insert(exported.clone()) {
                let es = u32::try_from(export_names_blob.len()).unwrap();
                export_names_blob.push_str(&exported);
                let ee = u32::try_from(export_names_blob.len()).unwrap();
                export_entries.push((es, ee, u32::try_from(idx).unwrap()));
            }
        }
    }
    let exp_cap = (export_entries.len().max(1) * 2).next_power_of_two();
    let exp_mask = exp_cap - 1;
    let mut exp_table = vec![u32::MAX; exp_cap];
    for (entry_idx, &(es, ee, _)) in export_entries.iter().enumerate() {
        let name = &export_names_blob[es as usize..ee as usize];
        let mut slot = (fnv1a_32(name.as_bytes()) as usize) & exp_mask;
        while exp_table[slot] != u32::MAX {
            slot = (slot + 1) & exp_mask;
        }
        exp_table[slot] = u32::try_from(entry_idx).unwrap();
    }

    // Per-module bitflags: bit i = uses prelude numeric trait i; bit 31 = writes `Function`.
    let mut flags: Vec<u32> = vec![0; modules.len()];
    for (idx, text) in texts.iter().enumerate() {
        let mut mask = 0u32;
        for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if word == "Function" {
                mask |= 1u32 << 31;
            }
            for (i, trait_names) in numeric.iter().enumerate() {
                if (mask & (1u32 << i)) == 0 && trait_names.iter().any(|n| n == word) {
                    mask |= 1u32 << i;
                }
            }
        }
        flags[idx] = mask;
    }

    // Precompute value-parameterized template names (`fn`/`struct` with `: Nat`
    // or `: Pos`) per built-in `std/` module so `values.rs` never line-scans
    // hundreds of KB of embedded stdlib source at runtime.
    let mut tmpl_blob = String::new();
    let mut tmpl_items: Vec<(u32, u32)> = Vec::new();
    let mut tmpl_ranges: Vec<(u32, u32)> = Vec::with_capacity(modules.len());
    for text in &texts {
        let start_item = u32::try_from(tmpl_items.len()).unwrap();
        let mut names = std::collections::BTreeSet::new();
        for line in text.lines() {
            let line = line.strip_prefix("pub ").unwrap_or(line);
            let Some(rest) = line
                .strip_prefix("fn ")
                .or_else(|| line.strip_prefix("struct "))
            else {
                continue;
            };
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let Some(inside) = rest[end..].strip_prefix('[') else {
                continue;
            };
            let inside = inside.split(']').next().unwrap_or(inside);
            if inside.contains(": Nat") || inside.contains(": Pos") {
                names.insert(&rest[..end]);
            }
        }
        for name in names {
            let ts = u32::try_from(tmpl_blob.len()).unwrap();
            tmpl_blob.push_str(name);
            let te = u32::try_from(tmpl_blob.len()).unwrap();
            tmpl_items.push((ts, te));
        }
        let end_item = u32::try_from(tmpl_items.len()).unwrap();
        tmpl_ranges.push((start_item, end_item));
    }

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out_dir.join("std_names.txt"), &names_blob).unwrap();
    std::fs::write(out_dir.join("std_sources.txt"), &sources_blob).unwrap();
    std::fs::write(out_dir.join("std_export_names.txt"), &export_names_blob).unwrap();
    std::fs::write(out_dir.join("std_template_names.txt"), &tmpl_blob).unwrap();

    let mut out = String::new();
    writeln!(
        out,
        "const STD_NAMES: &str = include_str!(concat!(env!(\"OUT_DIR\"), \"/std_names.txt\"));\n\
         const STD_SOURCES: &str = include_str!(concat!(env!(\"OUT_DIR\"), \"/std_sources.txt\"));\n\
         const STD_EXPORT_NAMES: &str = include_str!(concat!(env!(\"OUT_DIR\"), \"/std_export_names.txt\"));\n\
         const STD_TEMPLATE_NAMES: &str = include_str!(concat!(env!(\"OUT_DIR\"), \"/std_template_names.txt\"));\n\
         const STD_MODULE_COUNT: usize = {};\n\
         const STD_FLAG_FUNCTION: u32 = 1 << 31;\n",
        modules.len()
    )
    .unwrap();

    out.push_str("const STD_MODULES: &[(u32, u32, u32, u32)] = &[\n");
    for (ns, ne, ss, se) in &entries {
        writeln!(out, "    ({ns}, {ne}, {ss}, {se}),").unwrap();
    }
    out.push_str("];\n\n");

    out.push_str("const STD_MODULE_TABLE: &[u32] = &[\n");
    for chunk in mod_table.chunks(16) {
        out.push_str("    ");
        for &v in chunk {
            write!(out, "{v}, ").unwrap();
        }
        out.push('\n');
    }
    out.push_str("];\n\n");

    out.push_str("const STD_EXPORT_ENTRIES: &[(u32, u32, u32)] = &[\n");
    for (es, ee, mod_idx) in &export_entries {
        writeln!(out, "    ({es}, {ee}, {mod_idx}),").unwrap();
    }
    out.push_str("];\n\n");

    out.push_str("const STD_EXPORT_TABLE: &[u32] = &[\n");
    for chunk in exp_table.chunks(16) {
        out.push_str("    ");
        for &v in chunk {
            write!(out, "{v}, ").unwrap();
        }
        out.push('\n');
    }
    out.push_str("];\n\n");

    out.push_str("const STD_FLAGS: &[u32] = &[\n");
    for chunk in flags.chunks(16) {
        out.push_str("    ");
        for &v in chunk {
            write!(out, "{v}, ").unwrap();
        }
        out.push('\n');
    }
    out.push_str("];\n\n");

    out.push_str("const STD_TEMPLATE_ITEMS: &[(u32, u32)] = &[\n");
    for (ts, te) in &tmpl_items {
        writeln!(out, "    ({ts}, {te}),").unwrap();
    }
    out.push_str("];\n\n");

    out.push_str("const STD_TEMPLATE_RANGES: &[(u32, u32)] = &[\n");
    for (s, e) in &tmpl_ranges {
        writeln!(out, "    ({s}, {e}),").unwrap();
    }
    out.push_str("];\n\n");

    out.push_str(
        "fn fnv1a_32(bytes: &[u8]) -> u32 {\n\
             let mut h: u32 = 0x811c_9dc5;\n\
             for &b in bytes {\n\
                 h ^= u32::from(b);\n\
                 h = h.wrapping_mul(0x0100_0193);\n\
             }\n\
             h\n\
         }\n\n\
         /// The name of the standard library module at `idx`.\n\
         fn library_name(idx: usize) -> &'static str {\n\
             let (ns, ne, _, _) = STD_MODULES[idx];\n\
             &STD_NAMES[ns as usize..ne as usize]\n\
         }\n\n\
         /// The precomputed value-parameterized template names of built-in `std/` module `idx`.\n\
         pub(crate) fn builtin_std_template_names(idx: usize) -> impl Iterator<Item = &'static str> {\n\
             let (s, e) = STD_TEMPLATE_RANGES[idx];\n\
             STD_TEMPLATE_ITEMS[s as usize..e as usize]\n\
                 .iter()\n\
                 .map(|&(ts, te)| &STD_TEMPLATE_NAMES[ts as usize..te as usize])\n\
         }\n\n\
         /// The source of the standard library module at `idx`.\n\
         fn library_source_at(idx: usize) -> &'static str {\n\
             let (_, _, ss, se) = STD_MODULES[idx];\n\
             &STD_SOURCES[ss as usize..se as usize]\n\
         }\n\n\
         /// The names of the modules of the standard library, in order.\n\
         fn library_names() -> impl Iterator<Item = &'static str> {\n\
             (0..STD_MODULE_COUNT).map(library_name)\n\
         }\n\n\
         /// The index of the standard library module with `module` (without `std.`), in O(1).\n\
         fn library_index(module: &str) -> Option<usize> {\n\
             let mask = STD_MODULE_TABLE.len() - 1;\n\
             let mut slot = (fnv1a_32(module.as_bytes()) as usize) & mask;\n\
             loop {\n\
                 let idx = STD_MODULE_TABLE[slot];\n\
                 if idx == u32::MAX {\n\
                     return None;\n\
                 }\n\
                 let idx = idx as usize;\n\
                 if library_name(idx) == module {\n\
                     return Some(idx);\n\
                 }\n\
                 slot = (slot + 1) & mask;\n\
             }\n\
         }\n\n\
         /// The source of the module of the standard library with the name, in O(1).\n\
         fn library_source(module: &str) -> Option<&'static str> {\n\
             library_index(module).map(library_source_at)\n\
         }\n\n\
         /// The first module of the standard library that exports `name`, in O(1).\n\
         fn library_export_home(name: &str) -> Option<&'static str> {\n\
             let mask = STD_EXPORT_TABLE.len() - 1;\n\
             let mut slot = (fnv1a_32(name.as_bytes()) as usize) & mask;\n\
             loop {\n\
                 let entry_idx = STD_EXPORT_TABLE[slot];\n\
                 if entry_idx == u32::MAX {\n\
                     return None;\n\
                 }\n\
                 let (ns, ne, mod_idx) = STD_EXPORT_ENTRIES[entry_idx as usize];\n\
                 if &STD_EXPORT_NAMES[ns as usize..ne as usize] == name {\n\
                     return Some(library_name(mod_idx as usize));\n\
                 }\n\
                 slot = (slot + 1) & mask;\n\
             }\n\
         }\n",
    );

    std::fs::write(out_dir.join("std_modules.rs"), out).unwrap();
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
    println!("cargo:rerun-if-changed=crates");
    collect_files(&root.join("crates"), "crates", &["rs", "toml"], &mut files);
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
