//! Merkle key computation for Smith's content-addressed on-disk module cache.
//!
//! For every module `M` (user `.smith` or `std/`), its Merkle key is:
//! `sha256("smith-mod-v1", BUILD_ID, name, is_embedded, source_bytes, sorted[(dep, dep_key)])`.
//!
//! Dependencies are extracted from each module's leading `use` lines without
//! parsing the rest of the file, and cycles or missing modules cleanly return
//! `None` so the normal resolver handles diagnostics identically to a cold run.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::cache::{self, Sha256};
use crate::parser::Use;

use super::{Library, STD_MODULE_COUNT, library_name, library_source, library_source_at};

/// Cached source hash and direct `use` list for an unmodified built-in `std/`
/// module, computed at most once per process.
struct BuiltinStdMeta {
    source_hash: [u8; 32],
    uses: Vec<Use>,
}

static BUILTIN_STD_META: [OnceLock<Option<BuiltinStdMeta>>; STD_MODULE_COUNT] =
    [const { OnceLock::new() }; STD_MODULE_COUNT];

fn is_builtin_std_group(prefix: &str, names: &[&str]) -> bool {
    if prefix == "std" {
        return true;
    }
    let Some(short) = prefix.strip_prefix("std.") else {
        return false;
    };
    if library_source(short).is_some() {
        return false;
    }
    names
        .iter()
        .any(|name| library_source(&format!("{short}.{name}")).is_some())
}

fn builtin_std_meta(std_idx: usize) -> Option<&'static BuiltinStdMeta> {
    BUILTIN_STD_META[std_idx]
        .get_or_init(|| {
            let source = library_source_at(std_idx);
            // `BUILD_ID` already hashes every compiler and embedded `std/` source
            // at compile time, so `(BUILD_ID, std_idx)` uniquely identifies the
            // unmodified built-in module bytes without hashing ~380 KB of `std/sql.smith`
            // on every process startup.
            let mut h = Sha256::new();
            h.update(b"builtin-std-v1");
            h.update(&(std_idx as u64).to_le_bytes());
            let source_hash = h.finalize();
            let uses = parse_leading_uses(source, &is_builtin_std_group)?;
            Some(BuiltinStdMeta { source_hash, uses })
        })
        .as_ref()
}

/// Computes the deterministic Merkle key for a built-in `std/` module's
/// on-disk parsed-piece cache (`s-<build16>-<key>.scache`).
pub(super) fn builtin_std_disk_key(std_idx: usize) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"smith-std-disk-v1");
    h.update_len_prefixed(cache::build_id().as_bytes());
    h.update_len_prefixed(library_name(std_idx).as_bytes());
    h.finalize()
}

/// Computes the deterministic Merkle key for `std/prelude.smith`'s on-disk
/// parsed-item cache (`p-<build16>-<key>.scache`).
pub(super) fn prelude_disk_key() -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"smith-prelude-disk-v1");
    h.update_len_prefixed(cache::build_id().as_bytes());
    h.finalize()
}

/// Memoized Merkle key graph for a single `check_reading` invocation.
pub(super) struct MerkleGraph {
    keys: HashMap<String, Option<[u8; 32]>>,
    visiting: HashSet<String>,
}

impl MerkleGraph {
    pub(super) fn new() -> Self {
        Self {
            keys: HashMap::new(),
            visiting: HashSet::new(),
        }
    }

    /// Computes the entry-level Merkle key for a compilation of `entry_source`
    /// with `entry_uses`, `entry_path`, `build`, and `want_component` mode.
    /// Returns `None` if any dependency is missing, cyclic, or has an
    /// ambiguous/malformed `use`.
    pub(super) fn entry_key(
        &mut self,
        entry_source: &str,
        entry_uses: &[Use],
        entry_path: &str,
        build: bool,
        want_component: bool,
        library: &Library<'_>,
    ) -> Option<[u8; 32]> {
        let deps = direct_deps(entry_uses, library)?;
        let mut dep_keys: Vec<(String, [u8; 32])> = Vec::with_capacity(deps.len());
        for dep in deps {
            let key = self.module_key(&dep, library)?;
            dep_keys.push((dep, key));
        }
        dep_keys.sort_by(|a, b| a.0.cmp(&b.0));

        let mut h = Sha256::new();
        h.update(b"smith-chk-v2");
        h.update_len_prefixed(cache::build_id().as_bytes());
        h.update(&[u8::from(build), u8::from(want_component)]);
        h.update_len_prefixed(entry_path.as_bytes());
        h.update_len_prefixed(entry_source.as_bytes());
        for (dep_name, dep_key) in &dep_keys {
            h.update_len_prefixed(dep_name.as_bytes());
            h.update(dep_key);
        }
        Some(h.finalize())
    }

    /// Returns the Merkle key for module `name`, computing and memoizing it
    /// along with all transitive dependencies.
    pub(super) fn module_key(&mut self, name: &str, library: &Library<'_>) -> Option<[u8; 32]> {
        if let Some(&cached) = self.keys.get(name) {
            return cached;
        }
        if !self.visiting.insert(name.to_string()) {
            // Circular import: let Resolver report the exact cycle error.
            return None;
        }
        let computed = self.compute_module_key(name, library);
        self.visiting.remove(name);
        self.keys.insert(name.to_string(), computed);
        computed
    }

    fn compute_module_key(&mut self, name: &str, library: &Library<'_>) -> Option<[u8; 32]> {
        // When no `std/` module is overridden in `library`, every transitive
        // dependency of a built-in `std/` module is also an unmodified built-in
        // `std/` module already hashed into `BUILD_ID`. Return an O(1) key
        // without lexing or parsing leading `use` lines across 20+ std modules.
        if library.has_no_std_overrides()
            && let Some(std_idx) = library.builtin_std_index(name)
        {
            let mut h = Sha256::new();
            h.update(b"smith-builtin-std-mod-v1");
            h.update_len_prefixed(cache::build_id().as_bytes());
            h.update(&(std_idx as u64).to_le_bytes());
            return Some(h.finalize());
        }
        let (source_hash, uses_owned, uses_ref): ([u8; 32], Option<Vec<Use>>, Option<&[Use]>) =
            if let Some(std_idx) = library.builtin_std_index(name)
                && let Some(meta) = builtin_std_meta(std_idx)
            {
                (meta.source_hash, None, Some(meta.uses.as_slice()))
            } else {
                let source = library.source(name)?;
                let hash = cache::sha256::digest(source.as_bytes());
                let uses = parse_leading_uses(&source, &|p, n| library.is_module_group(p, n))?;
                (hash, Some(uses), None)
            };

        let uses = uses_ref.or(uses_owned.as_deref())?;
        let deps = direct_deps(uses, library)?;
        let mut dep_keys: Vec<(String, [u8; 32])> = Vec::with_capacity(deps.len());
        for dep in deps {
            let key = self.module_key(&dep, library)?;
            dep_keys.push((dep, key));
        }
        dep_keys.sort_by(|a, b| a.0.cmp(&b.0));

        let mut h = Sha256::new();
        h.update(b"smith-mod-v1");
        h.update_len_prefixed(cache::build_id().as_bytes());
        h.update_len_prefixed(name.as_bytes());
        h.update(&[u8::from(library.is_embedded(name))]);
        h.update(&source_hash);
        for (dep_name, dep_key) in &dep_keys {
            h.update_len_prefixed(dep_name.as_bytes());
            h.update(dep_key);
        }
        Some(h.finalize())
    }
}

/// Extracts and parses only the leading `use` declarations of a module's source
/// text without lexing or parsing any items that follow them.
fn parse_leading_uses(source: &str, is_group: &dyn Fn(&str, &[&str]) -> bool) -> Option<Vec<Use>> {
    let mut prefix = String::new();
    let mut paren_depth: i32 = 0;
    let mut in_use = false;
    for line in source.lines() {
        let trimmed = line.trim();
        if in_use {
            prefix.push_str(line);
            prefix.push('\n');
            paren_depth += paren_delta(line);
            if paren_depth <= 0 {
                paren_depth = 0;
                in_use = false;
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with("use ") || trimmed.starts_with("use\t") {
            prefix.push_str(line);
            prefix.push('\n');
            paren_depth = paren_delta(line);
            in_use = paren_depth > 0;
        } else {
            break;
        }
    }
    if prefix.is_empty() {
        return Some(Vec::new());
    }
    let tokens = crate::lexer::lex(prefix.as_bytes()).ok()?;
    let file = crate::parser::parse_library_with_groups(&tokens, is_group).ok()?;
    Some(file.uses)
}

fn paren_delta(line: &str) -> i32 {
    let mut delta = 0i32;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            break;
        }
        match bytes[i] {
            b'(' => delta += 1,
            b')' => delta -= 1,
            _ => {}
        }
        i += 1;
    }
    delta
}

/// Resolves the direct dependency module names from a file's `use` lines using
/// the same alias and module-group rules as `Resolver::resolve`. Returns `None`
/// on ambiguous imports so the normal resolver handles diagnostics.
fn direct_deps(uses: &[Use], library: &Library<'_>) -> Option<Vec<String>> {
    let mut named: Vec<(String, String)> = Vec::new();
    let mut deps: Vec<String> = Vec::new();
    for u in uses {
        let parts: Vec<&str> = u.module.iter().map(|(n, _)| n.as_str()).collect();
        let raw_module = parts.join(".");
        if !u.listed {
            let (called, _) = u.called();
            deps.push(raw_module.clone());
            named.push((called.to_string(), raw_module));
            continue;
        }
        let item_names: Vec<&str> = u.names.iter().map(|n| n.name.as_str()).collect();
        if u.names.is_empty() {
            return None;
        }
        let imported_qual = (u.module.len() == 1)
            .then(|| {
                named
                    .iter()
                    .find(|(n, _)| n == &raw_module)
                    .map(|(_, target)| target.clone())
            })
            .flatten();
        if let Some((alias, _)) = &u.alias {
            if imported_qual.as_deref().is_some_and(|t| t != raw_module)
                || library.is_module_group(&raw_module, &item_names)
            {
                return None;
            }
            deps.push(raw_module.clone());
            named.push((alias.clone(), raw_module));
            continue;
        }
        if let Some(target) = &imported_qual
            && target != &raw_module
        {
            if library.has_module(&raw_module) || library.is_module_group(&raw_module, &item_names)
            {
                return None;
            }
            deps.push(target.clone());
        } else if library.is_module_group(&raw_module, &item_names) {
            for item in &u.names {
                let sub = format!("{raw_module}.{}", item.name);
                let called = item
                    .alias
                    .as_ref()
                    .map_or(item.name.as_str(), |(a, _)| a.as_str());
                deps.push(sub.clone());
                named.push((called.to_string(), sub));
            }
        } else if let Some(target) = imported_qual {
            deps.push(target);
        } else {
            deps.push(raw_module);
        }
    }
    deps.sort();
    deps.dedup();
    Some(deps)
}
