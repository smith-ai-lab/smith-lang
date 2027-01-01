//! Checks a parsed program against the rules of the language and lowers it
//! to the scalar form.
//!
//! It collects every signature, then checks each definition `main`
//! reaches: the body of each function, each struct and trait those name,
//! and every implementation of those traits or for those structs. A
//! definition that `main` does not reach is parsed and not checked.
//!
//! It also finds what `smith check` warns of: each definition `main` does
//! not reach, and each binding whose name is never read.
//!
//! A function with type parameters is checked once, with its parameters
//! standing for any type that meets their bounds. It is lowered once for
//! each choice of types a call makes, and a call of a trait's function
//! becomes a call of the implementation the types choose, so no trait is
//! left when the program runs. A struct is lowered to its fields, and a
//! tuple to its elements, one after another, until only texts are left, and
//! an enum to which case it holds, followed by the texts of that case, in as
//! many places as its largest case takes. The scalar form holds integers and
//! addresses alone.
//!
//! The type of each expression is recorded as it is checked, among the
//! type parameters of the definition it is written in, so lowering a copy
//! of a function reads the types of its expressions with its type
//! parameters replaced.
//!
//! A default is filled in where the call or construction that leaves it out
//! is written, so it is lowered as if it were written there, and no copy of
//! a function knows which of its arguments were left out.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

mod arith;
pub(crate) use arith::record_proofs;
mod code;
mod core_term;
mod effects_with_and_try;
mod for_arrays;
mod frames;
mod functions_calls_and_lambdas;
mod infer;
mod lists_and_text;
mod loops;
mod match_and_patterns;
mod module_cache;
mod mut_parameters;
mod names;
mod numbers_and_operators;
mod ownership;
mod proof;
mod proof_functions;
mod scope;
mod statements;
mod structs_tuples_and_enums;
mod to_scalar;
mod traits;
mod units;
mod values;

use units::{Dim, ResolvedUnit, eval_type_unit, resolve_all_units, resolve_unit_name, scale_ratio};

use crate::core;
use crate::diag::{Error, Pos};
use crate::hash::{Map, Set};
use crate::parser::outline::{Kind as PieceKind, Piece, outline};
use crate::parser::{
    Arg, ArithOp, Arm, Bound, Call, Enum, Expr, File, Form, Function, Generic, Impl, Lambda, Loop,
    Match, Over, Param, Part, Pattern, Qualified, Range, Stmt, Struct, Trait, Type, Use,
};
use effects_with_and_try::{
    BUILT, BUILT_IN_EFFECTS, ComptimeSite, Effect, LIBRARY_EFFECTS, ResolvedCall, check_groups,
    declarations, is_arena_call, is_comptime_immutable, is_device_call, is_gpu_cpu_call,
    provided_by, resolve_effect_index,
};
use lists_and_text::{as_read, is_freeze, is_push, is_utf8, is_with_capacity};
use match_and_patterns::{pattern_names, pattern_types_in};
use names::{Naming, Resolution, ScopeTable};
use numbers_and_operators::{
    Int, Narrowing, Numbers, flexible, flexible_range, is_float_call, literal_blocks, narrowing,
    own_range,
};
use proof_functions::Held;
use structs_tuples_and_enums::{Def, alias_cycles, construction_as_call, cycles, head};
use traits::{
    Found, ImplInfo, PRELUDE_TRAITS, Requirement, TRAITS_NOT_BUILT, bounds_named, derives,
    impl_info, needs_named, overlaps, split_needs, withouts,
};

include!(concat!(env!("OUT_DIR"), "/std_modules.rs"));

/// The names that are in scope in every file with no `use`, as the page of
/// the prelude lists them, which a `use` is refused for.
const PRELUDE_LISTED: &[&str] = &[
    "Int",
    "Byte",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "f16",
    "bf16",
    "f32",
    "f64",
    "bool",
    "str",
    "Nat",
    "Pos",
    "List",
    "Slice",
    "Option",
    "Result",
    "Try",
    "Order",
    "Eq",
    "Ord",
    "Add",
    "Sub",
    "Mul",
    "Div",
    "Rem",
    "Pow",
    "Neg",
    "Index",
    "Call",
    "Iterate",
    "Flow",
    "Code",
    "Exit",
    "Fmt",
    "Repr",
    "Convert",
    "Hash",
    "Copy",
    "Discard",
    "FromInt",
    "FromFloat",
    "FromString",
    "FromArray",
    "Alloc",
    "Gpu",
    "Diverge",
    "Exec",
];

/// The one type the prelude defines that the compiler builds so far.
const TEXT: &str = "str";

/// The types the language and its library define that the compiler does
/// not build yet.
const TYPES_NOT_BUILT: &[&str] = &["f16", "bf16"];

/// The trait `Random` of `std.random`, by its place in the file's traits, when
/// what the program reaches holds it.
fn random_reached(file: &File, reached: &[Item]) -> Option<usize> {
    (reached.iter()).find_map(|item| match item {
        Item::Trait(k) if file.traits[*k].name == "Random" && of_std(file.traits[*k].pos) => {
            Some(*k)
        }
        _ => None,
    })
}

/// The functions of `std.random` that the `Random` a type is given draws
/// with, which are read with the trait and checked when a program reaches it.
const RANDOM_DRAWS: &[&str] = &["split", "bits", "random_offset", "random_float_bits"];

/// The functions of `std.random` that random array fills (`normal`/`uniform`)
/// and `split_n` indexing lower to, selected based on which `std.random` items
/// the program actually reaches.
fn random_array_helpers_needed(
    file: &File,
    reached: &[Item],
) -> Option<(usize, Pos, Vec<&'static str>)> {
    let mut home = None;
    let mut helpers: Vec<&'static str> = Vec::new();
    let mut add = |name: &'static str| {
        if !helpers.contains(&name) {
            helpers.push(name);
        }
    };
    for item in reached {
        match *item {
            Item::Fn(i) => {
                let f = &file.functions[i];
                if !of_std(f.pos) {
                    continue;
                }
                match written_name(&f.name) {
                    "uniform" => {
                        home.get_or_insert((module_of(f.pos), f.pos));
                        add("split_at");
                        add("uniform_f64");
                    }
                    "normal" | "standard_normal" => {
                        home.get_or_insert((module_of(f.pos), f.pos));
                        add("split_at");
                        add("standard_normal");
                        add("normal_f64");
                    }
                    "split_n" => {
                        home.get_or_insert((module_of(f.pos), f.pos));
                        add("split_at");
                    }
                    _ => {}
                }
            }
            Item::Struct(s) => {
                let s = &file.structs[s];
                if of_std(s.pos) && s.name == "SplitKeys" {
                    home.get_or_insert((module_of(s.pos), s.pos));
                    add("split_at");
                }
            }
            _ => {}
        }
    }
    home.map(|(m, pos)| (m, pos, helpers))
}

/// Which distribution a random array fill draws from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RandomFillKind {
    Uniform,
    Normal,
}

/// The items of the standard library that the compiler finds by name, as
/// `library_item` does, and so are read with their module.
const LEANED_ON: &[(&str, &str)] = &[
    ("std.deserialize", "ReadError"),
    ("std.deserialize", "Problem"),
    ("std.gpu", "Vec2"),
    ("std.gpu", "Vec3"),
    ("std.gpu", "Vec4"),
    ("std.map", "Map"),
    ("std.random", "SplitKeys"),
    ("std.secret", "Secret"),
    ("std.set", "Set"),
    ("std.task", "Frame"),
    ("std.task", "Task"),
    ("std.task", "Poll"),
    ("std.task", "Wait"),
];

/// The names of the types `PRELUDE` defines.
const PRELUDE_TYPES: &[&str] = &[
    TEXT,
    "Option",
    "Result",
    "bool",
    "Order",
    "Flow",
    "Utf8Error",
    "Int",
    "Byte",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
];

/// Whether the type, or a type inside it, is one that is not built yet.
fn writes_unbuilt(t: &Type) -> bool {
    t.unbuilt() || t.args.iter().any(writes_unbuilt)
}

/// Whether a definition is the prelude's.
fn of_prelude(pos: Pos) -> bool {
    pos.line == 0
}

include!(concat!(env!("OUT_DIR"), "/prelude.rs"));

/// An `impl` of the prelude, whole, with the names its header holds, which is
/// all of it that is read before a program reaches it.
pub(crate) struct PreludeImpl<'a> {
    source: &'a str,
    /// The trait it is for.
    name: &'a str,
    /// The names after the trait's: the types it is for, and its generics.
    types: &'a [&'a str],
}

/// A trait of the prelude that a program reads only when it calls for it: it
/// writes the trait's name or the name of one of its functions, or imports a
/// module that does.
pub(crate) struct PreludeNumeric<'a> {
    source: &'a str,
    /// The trait's name, and then the names of its functions.
    names: &'a [&'a str],
}

/// What is read of the prelude's source, `std/prelude.smith`, which
/// `build.rs` divides into its items when the compiler is built. Every program
/// reads the types and traits, which the checker finds by name wherever syntax
/// means them, and an `impl` is read when the program reaches its trait or a
/// type it is for. The text is at line 0, which no file has, so nothing in a
/// file can be confused with it.
pub(crate) struct Prelude<'a> {
    declarations: &'a str,
    /// The traits of numbers, each read for a program that calls for it.
    numeric: &'a [PreludeNumeric<'a>],
    impls: &'a [PreludeImpl<'a>],
    /// The items read so far in the process, when the prelude is the one the
    /// compiler holds, so that a process that checks many programs reads each
    /// item once.
    parsed: Option<&'static Parsed>,
}

/// The prelude's types and traits, shared and not copied.
struct Declared {
    enums: Vec<Arc<Enum>>,
    structs: Vec<Arc<Struct>>,
    traits: Vec<Arc<Trait>>,
}

/// The items of the prelude's own, parsed once in a process. Raw encoded bytes
/// loaded from `p-*.scache` are kept in `disk_*` and decoded lazily only when
/// an item is actually reached.
struct Parsed {
    declarations: OnceLock<File>,
    numeric: [OnceLock<File>; PRELUDE_NUMERIC.len()],
    impls: [OnceLock<Arc<Impl>>; PRELUDE_IMPLS.len()],
    disk_declarations: OnceLock<Vec<u8>>,
    disk_numeric: [OnceLock<Vec<u8>>; PRELUDE_NUMERIC.len()],
    disk_impls: [OnceLock<Vec<u8>>; PRELUDE_IMPLS.len()],
}

static PARSED: Parsed = Parsed {
    declarations: OnceLock::new(),
    numeric: [const { OnceLock::new() }; PRELUDE_NUMERIC.len()],
    impls: [const { OnceLock::new() }; PRELUDE_IMPLS.len()],
    disk_declarations: OnceLock::new(),
    disk_numeric: [const { OnceLock::new() }; PRELUDE_NUMERIC.len()],
    disk_impls: [const { OnceLock::new() }; PRELUDE_IMPLS.len()],
};

static PRELUDE_DISK_LOADED: OnceLock<()> = OnceLock::new();
static PRELUDE_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn ensure_prelude_disk_loaded() {
    if crate::cache::is_disabled() {
        return;
    }
    PRELUDE_DISK_LOADED.get_or_init(|| {
        let key = module_cache::prelude_disk_key();
        if let Some(disk) = crate::cache::load_prelude_disk(&key) {
            if let Some(decl) = disk.declarations {
                let _ = PARSED.disk_declarations.set(decl);
            }
            for (i, raw) in disk.numeric {
                if let Some(slot) = PARSED.disk_numeric.get(i) {
                    let _ = slot.set(raw);
                }
            }
            for (i, raw) in disk.impls {
                if let Some(slot) = PARSED.disk_impls.get(i) {
                    let _ = slot.set(raw);
                }
            }
        }
    });
}

fn flush_prelude_disk() -> bool {
    if crate::cache::is_disabled()
        || !PRELUDE_DIRTY.swap(false, std::sync::atomic::Ordering::Relaxed)
    {
        return false;
    }
    let key = module_cache::prelude_disk_key();
    let existing = crate::cache::read_prelude_disk_silent(&key);
    let mut existing_numeric: std::collections::BTreeMap<usize, Vec<u8>> = existing
        .as_ref()
        .map(|d| d.numeric.iter().cloned().collect())
        .unwrap_or_default();
    let mut existing_impls: std::collections::BTreeMap<usize, Vec<u8>> = existing
        .as_ref()
        .map(|d| d.impls.iter().cloned().collect())
        .unwrap_or_default();

    let declarations = PARSED
        .disk_declarations
        .get()
        .cloned()
        .or_else(|| {
            PARSED
                .declarations
                .get()
                .map(crate::cache::ast_codec::encode_file_bytes)
        })
        .or_else(|| existing.and_then(|d| d.declarations));

    for i in 0..PRELUDE_NUMERIC.len() {
        if let Some(raw) = PARSED.disk_numeric[i].get() {
            existing_numeric.entry(i).or_insert_with(|| raw.clone());
        } else if let Some(file) = PARSED.numeric[i].get() {
            existing_numeric
                .entry(i)
                .or_insert_with(|| crate::cache::ast_codec::encode_file_bytes(file));
        }
    }
    for i in 0..PRELUDE_IMPLS.len() {
        if let Some(raw) = PARSED.disk_impls[i].get() {
            existing_impls.entry(i).or_insert_with(|| raw.clone());
        } else if let Some(im) = PARSED.impls[i].get() {
            existing_impls
                .entry(i)
                .or_insert_with(|| crate::cache::ast_codec::encode_impl_bytes(im));
        }
    }

    crate::cache::store_prelude_disk(
        &key,
        &crate::cache::CachedPreludeDisk {
            declarations,
            numeric: existing_numeric.into_iter().collect(),
            impls: existing_impls.into_iter().collect(),
        },
    )
}

/// The prelude the compiler holds.
const PRELUDE: Prelude<'static> = Prelude {
    declarations: PRELUDE_DECLARATIONS,
    numeric: PRELUDE_NUMERIC,
    impls: PRELUDE_IMPLS,
    parsed: Some(&PARSED),
};

/// A parsed piece of a built-in embedded `std/` module, shared across
/// compilations in the same process.
struct CachedStdPiece {
    functions: Vec<Arc<Function>>,
    structs: Vec<Arc<Struct>>,
    enums: Vec<Arc<Enum>>,
    traits: Vec<Arc<Trait>>,
    effects: Vec<crate::parser::EffectDef>,
    units: Vec<Arc<crate::parser::UnitDef>>,
    impls: Vec<Arc<Impl>>,
    withouts: Vec<crate::parser::Without>,
    derives: Vec<crate::parser::Derive>,
    uses: Vec<crate::parser::Use>,
    exports: Vec<String>,
    floats: bool,
    unbuilt: Vec<Error>,
}

impl CachedStdPiece {
    fn from_file(file: File) -> Self {
        Self {
            functions: file.functions,
            structs: file.structs,
            enums: file.enums,
            traits: file.traits,
            effects: file.effects,
            units: file.units,
            impls: file.impls,
            withouts: file.withouts,
            derives: file.derives,
            uses: file.uses,
            exports: file.exports,
            floats: file.floats,
            unbuilt: file.unbuilt,
        }
    }

    fn to_file(&self) -> File {
        File {
            functions: self.functions.clone(),
            structs: self.structs.clone(),
            enums: self.enums.clone(),
            traits: self.traits.clone(),
            effects: self.effects.clone(),
            units: self.units.clone(),
            impls: self.impls.clone(),
            withouts: self.withouts.clone(),
            derives: self.derives.clone(),
            uses: self.uses.clone(),
            exports: self.exports.clone(),
            floats: self.floats,
            unbuilt: self.unbuilt.clone(),
            ..File::default()
        }
    }
}

/// The outline and parsed items of a built-in embedded `std/` module, each
/// piece lexed and parsed at most once per process and shared by `Arc`.
/// Pre-encoded piece bytes loaded from `s-*.scache` are decoded lazily on
/// demand only for pieces actually reached.
struct CachedStdModule {
    std_idx: usize,
    source: &'static str,
    number: usize,
    pieces: Vec<Piece>,
    aliases: Vec<(String, String)>,
    traits: Vec<String>,
    base_uses_template: OnceLock<bool>,
    disk_items: Vec<OnceLock<Vec<u8>>>,
    items: Vec<OnceLock<Option<CachedStdPiece>>>,
    parses: Vec<std::sync::atomic::AtomicUsize>,
    dirty: std::sync::atomic::AtomicBool,
}

static STD_CACHE: [OnceLock<Option<CachedStdModule>>; STD_MODULE_COUNT] =
    [const { OnceLock::new() }; STD_MODULE_COUNT];

/// Returns the cached `base_uses_template` result for built-in `std/` module
/// `std_idx`, if already known in memory or on disk.
pub(crate) fn cached_std_base_uses_template(std_idx: usize) -> Option<bool> {
    cached_std_module(std_idx)?
        .base_uses_template
        .get()
        .copied()
}

/// Records `base_uses_template` for built-in `std/` module `std_idx` so future
/// invocations skip lexing the module when no importer asks for its templates.
pub(crate) fn record_std_base_uses_template(std_idx: usize, uses: bool) {
    if let Some(cached) = cached_std_module(std_idx)
        && cached.base_uses_template.set(uses).is_ok()
    {
        cached
            .dirty
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if !uses {
            cached.flush_disk();
        }
    }
}

/// The names of the traits declared in `std/prelude.smith`, collected from its
/// source without parsing unused numeric traits.
fn prelude_trait_names() -> Vec<String> {
    let mut names: Vec<String> = PRELUDE_DECLARATIONS
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("trait ")?;
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            Some(rest[..end].to_string())
        })
        .collect();
    for n in PRELUDE_NUMERIC {
        if let Some(first) = n.names.first() {
            names.push((*first).to_string());
        }
    }
    names
}

/// The per-process cache entry for the built-in embedded `std/` module at
/// `std_idx` in `STD_MODULES`.
fn cached_std_module(std_idx: usize) -> Option<&'static CachedStdModule> {
    STD_CACHE[std_idx]
        .get_or_init(|| {
            let source = library_source_at(std_idx);
            let number = std_idx + 1;
            if !crate::cache::is_disabled() {
                let key = module_cache::builtin_std_disk_key(std_idx);
                if let Some(disk) = crate::cache::load_std_disk(&key) {
                    let count = disk.pieces.len();
                    let disk_items: Vec<OnceLock<Vec<u8>>> =
                        (0..count).map(|_| OnceLock::new()).collect();
                    let items: Vec<OnceLock<Option<CachedStdPiece>>> =
                        (0..count).map(|_| OnceLock::new()).collect();
                    let parses: Vec<std::sync::atomic::AtomicUsize> = (0..count)
                        .map(|_| std::sync::atomic::AtomicUsize::new(0))
                        .collect();
                    for (at, raw) in disk.parsed {
                        if let Some(slot) = disk_items.get(at) {
                            let _ = slot.set(raw);
                        }
                    }
                    let base_uses_template = OnceLock::new();
                    if let Some(uses) = disk.base_uses_template {
                        let _ = base_uses_template.set(uses);
                    }
                    return Some(CachedStdModule {
                        std_idx,
                        source,
                        number,
                        pieces: disk.pieces,
                        aliases: disk.aliases,
                        traits: disk.traits,
                        base_uses_template,
                        disk_items,
                        items,
                        parses,
                        dirty: std::sync::atomic::AtomicBool::new(false),
                    });
                }
            }
            let pieces = outline(source)?;
            let mut aliases = Vec::new();
            let mut traits = prelude_trait_names();
            let disk_items: Vec<OnceLock<Vec<u8>>> =
                (0..pieces.len()).map(|_| OnceLock::new()).collect();
            let items: Vec<OnceLock<Option<CachedStdPiece>>> =
                (0..pieces.len()).map(|_| OnceLock::new()).collect();
            let parses: Vec<std::sync::atomic::AtomicUsize> = (0..pieces.len())
                .map(|_| std::sync::atomic::AtomicUsize::new(0))
                .collect();
            for p in &pieces {
                if p.kind == PieceKind::Trait {
                    traits.push(source[p.name.0..p.name.1].to_string());
                }
            }
            for (at, p) in pieces.iter().enumerate() {
                if p.kind != PieceKind::Use {
                    continue;
                }
                let text = &source[p.text.0..p.text.1];
                let Ok(tokens) = crate::lexer::lex(text.as_bytes()) else {
                    continue;
                };
                let tokens = shifted(&tokens, number * STEP + p.line);
                let Ok(found) = crate::parser::parse_library(&tokens) else {
                    continue;
                };
                for u in &found.uses {
                    let mod_name: String = u
                        .module
                        .iter()
                        .map(|(s, _)| s.as_str())
                        .collect::<Vec<_>>()
                        .join(".");
                    if !u.listed {
                        let alias = u.alias.as_ref().map_or_else(
                            || u.module.last().map(|(s, _)| s.clone()).unwrap_or_default(),
                            |(a, _)| a.clone(),
                        );
                        aliases.push((alias, mod_name));
                    } else if mod_name == "std" && u.alias.is_none() {
                        for listed in &u.names {
                            let alias = listed
                                .alias
                                .as_ref()
                                .map_or_else(|| listed.name.clone(), |(a, _)| a.clone());
                            aliases.push((alias, format!("std.{}", listed.name)));
                        }
                    } else {
                        if let Some((alias, _)) = &u.alias {
                            aliases.push((alias.clone(), mod_name.clone()));
                        }
                        let resolved = if u.module.len() == 1 {
                            aliases
                                .iter()
                                .find(|(a, _)| a == &mod_name)
                                .map_or(mod_name.as_str(), |(_, target)| target.as_str())
                        } else {
                            mod_name.as_str()
                        };
                        if let Some(target_short) = resolved.strip_prefix("std.")
                            && let Some(target_src) = library_source(target_short)
                        {
                            for listed in &u.names {
                                let is_trait = target_src.lines().any(|line| {
                                    line.strip_prefix("pub trait ").is_some_and(|rest| {
                                        let end = rest
                                            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                                            .unwrap_or(rest.len());
                                        rest[..end] == listed.name
                                    })
                                });
                                if is_trait {
                                    let written = listed
                                        .alias
                                        .as_ref()
                                        .map_or(listed.name.as_str(), |(a, _)| a.as_str());
                                    traits.push(written.to_string());
                                }
                            }
                        }
                    }
                }
                parses[at].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let _ = items[at].set(Some(CachedStdPiece::from_file(found)));
            }
            Some(CachedStdModule {
                std_idx,
                source,
                number,
                pieces,
                aliases,
                traits,
                base_uses_template: OnceLock::new(),
                disk_items,
                items,
                parses,
                dirty: std::sync::atomic::AtomicBool::new(true),
            })
        })
        .as_ref()
}

impl CachedStdModule {
    /// Returns the parsed piece at `at`, decoding from disk bytes or lexing
    /// and parsing on the first request in the process and sharing thereafter.
    fn item(&self, at: usize) -> Option<&CachedStdPiece> {
        self.items[at]
            .get_or_init(|| {
                if let Some(raw) = self.disk_items[at].get()
                    && let Some(file) = crate::cache::ast_codec::decode_file_bytes(raw)
                {
                    return Some(CachedStdPiece::from_file(file));
                }
                self.parses[at].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let piece = self.pieces[at];
                let text = &self.source[piece.text.0..piece.text.1];
                let tokens = crate::lexer::lex(text.as_bytes()).ok()?;
                let tokens = shifted(&tokens, self.number * STEP + piece.line);
                let mut found = crate::parser::parse_library_with(&tokens, &self.aliases).ok()?;
                traits::split_functions_needs(&mut found.functions, &self.traits);
                self.dirty.store(true, std::sync::atomic::Ordering::Relaxed);
                Some(CachedStdPiece::from_file(found))
            })
            .as_ref()
    }

    fn flush_disk(&self) -> bool {
        if crate::cache::is_disabled()
            || !self.dirty.swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            return false;
        }
        let key = module_cache::builtin_std_disk_key(self.std_idx);
        let existing = crate::cache::read_std_disk_silent(&key);
        let mut merged: std::collections::BTreeMap<usize, Vec<u8>> = existing
            .as_ref()
            .map(|d| d.parsed.iter().cloned().collect())
            .unwrap_or_default();
        for at in 0..self.pieces.len() {
            if let Some(raw) = self.disk_items[at].get() {
                merged.entry(at).or_insert_with(|| raw.clone());
            } else if let Some(Some(piece)) = self.items[at].get() {
                merged.entry(at).or_insert_with(|| {
                    crate::cache::ast_codec::encode_file_bytes(&piece.to_file())
                });
            }
        }
        let base_uses_template = self
            .base_uses_template
            .get()
            .copied()
            .or_else(|| existing.and_then(|d| d.base_uses_template));
        crate::cache::store_std_disk(
            &key,
            &crate::cache::CachedStdDisk {
                pieces: self.pieces.clone(),
                aliases: self.aliases.clone(),
                traits: self.traits.clone(),
                base_uses_template,
                parsed: merged.into_iter().collect(),
            },
        )
    }
}

fn flush_dirty_std_modules(indices: &[usize]) -> bool {
    if crate::cache::is_disabled() {
        return false;
    }
    let mut wrote = false;
    for &std_idx in indices {
        if let Some(Some(cached)) = STD_CACHE[std_idx].get() {
            wrote |= cached.flush_disk();
        }
    }
    wrote
}

/// How many times the named item of an embedded `std/` module (given as
/// `"std.text"` or `"text"`) has been lexed and parsed into the per-process
/// cache so far.
pub fn std_item_parse_count(module: &str, item: &str) -> usize {
    let short = module.strip_prefix("std.").unwrap_or(module);
    let Some(std_idx) = library_index(short) else {
        return 0;
    };
    let Some(Some(cached)) = STD_CACHE[std_idx].get() else {
        return 0;
    };
    cached
        .pieces
        .iter()
        .enumerate()
        .filter(|(_, p)| &cached.source[p.name.0..p.name.1] == item)
        .map(|(i, _)| cached.parses[i].load(std::sync::atomic::Ordering::Relaxed))
        .sum()
}

impl Prelude<'_> {
    /// The prelude's types and traits, which every program reads, and the
    /// traits of numbers that `wanted` says the program calls for.
    fn declared(&self, wanted: &[bool]) -> Declared {
        let of = |items: &File, out: &mut Declared| {
            out.enums.extend(items.enums.iter().cloned());
            out.structs.extend(items.structs.iter().cloned());
            out.traits.extend(items.traits.iter().cloned());
        };
        let mut out = Declared {
            enums: Vec::new(),
            structs: Vec::new(),
            traits: Vec::new(),
        };
        let parse = |text: &str| split_needs(prelude_file(text));
        match self.parsed {
            Some(parsed) => {
                ensure_prelude_disk_loaded();
                of(
                    parsed.declarations.get_or_init(|| {
                        if let Some(raw) = parsed.disk_declarations.get()
                            && let Some(file) = crate::cache::ast_codec::decode_file_bytes(raw)
                        {
                            return file;
                        }
                        PRELUDE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
                        parse(self.declarations)
                    }),
                    &mut out,
                );
                for (i, n) in self.numeric.iter().enumerate().filter(|(i, _)| wanted[*i]) {
                    of(
                        parsed.numeric[i].get_or_init(|| {
                            if let Some(raw) = parsed.disk_numeric[i].get()
                                && let Some(file) = crate::cache::ast_codec::decode_file_bytes(raw)
                            {
                                return file;
                            }
                            PRELUDE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
                            parse(n.source)
                        }),
                        &mut out,
                    );
                }
            }
            None => {
                of(&parse(self.declarations), &mut out);
                for n in self
                    .numeric
                    .iter()
                    .zip(wanted)
                    .filter(|(_, w)| **w)
                    .map(|(n, _)| n)
                {
                    of(&parse(n.source), &mut out);
                }
            }
        }
        out
    }

    /// Which traits of numbers a name calls for: the trait, or one of its
    /// functions.
    fn call_for(&self, name: &str, wanted: &mut [bool]) {
        for (i, n) in self.numeric.iter().enumerate() {
            if n.names.contains(&name) {
                wanted[i] = true;
            }
        }
    }

    /// The `impl` at the place in the prelude's source.
    fn impl_at(&self, i: usize) -> Arc<Impl> {
        let parse = || {
            let mut file = prelude_file(self.impls[i].source);
            file.impls.pop().expect("the prelude holds an impl here")
        };
        match self.parsed {
            Some(parsed) => {
                ensure_prelude_disk_loaded();
                parsed.impls[i]
                    .get_or_init(|| {
                        if let Some(raw) = parsed.disk_impls[i].get()
                            && let Some(im) = crate::cache::ast_codec::decode_impl_bytes(raw)
                        {
                            return Arc::new(im);
                        }
                        PRELUDE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
                        parse()
                    })
                    .clone()
            }
            None => parse(),
        }
    }

    /// The `impl`s of the prelude that the items `reached` in the file call
    /// for, which are those of a trait reached and those for a type reached,
    /// without the ones already `loaded`.
    fn wanted(&self, file: &File, reached: &[Item], loaded: &[usize]) -> Vec<usize> {
        let mut traits: Set<&str> = Set::default();
        let mut types: Set<&str> = Set::default();
        for item in reached {
            match *item {
                Item::Trait(k) => {
                    traits.insert(&file.traits[k].name);
                }
                Item::Struct(s) => {
                    types.insert(&file.structs[s].name);
                }
                Item::Enum(e) => {
                    types.insert(&file.enums[e].name);
                }
                Item::Fn(_) | Item::Impl(_) => {}
            }
        }
        (self.impls.iter().enumerate())
            .filter(|(i, im)| {
                !loaded.contains(i)
                    // An `impl` for floats is read for a program that writes one.
                    && (file.floats
                        || im.types.is_empty()
                        || !im.types.iter().all(|t| matches!(*t, "f32" | "f64")))
                    && (traits.contains(im.name) || im.types.iter().any(|t| types.contains(t)))
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// The definitions in the source of the prelude, at line 0, which no file has.
fn prelude_file(source: &str) -> File {
    let mut tokens = crate::lexer::lex(source.as_bytes()).expect("the prelude lexes");
    for t in &mut tokens {
        t.pos.line = 0;
    }
    crate::parser::parse(&tokens).expect("the prelude parses")
}

/// The file with the prelude's types and traits before its own, and the
/// `impl`s of the prelude at the places `loaded` gives.
fn with_prelude(mut file: File, prelude: &Prelude, loaded: &[usize], wanted: &[bool]) -> File {
    let declared = prelude.declared(wanted);
    let mut start = prelude_file(&start_function(&file));
    if let Some(wrapper) = start.functions.first_mut()
        && let Some(main) = file.functions.iter().find(|f| {
            !of_library(f.pos) && !of_prelude(f.pos) && f.name == "main" && f.result.is_some()
        })
    {
        let wrapper = std::sync::Arc::make_mut(wrapper);
        for (name, _) in &main.effects {
            if name == "Console"
                || name == "Alloc"
                || name == "Console@std.console"
                || wrapper.effects.iter().any(|(e, _)| e == name)
            {
                continue;
            }
            wrapper
                .effects
                .push((name.clone(), Pos { line: 0, col: 0 }));
        }
    }
    file.enums.splice(0..0, declared.enums);
    file.structs.splice(0..0, declared.structs);
    file.traits.splice(0..0, declared.traits);
    file.impls
        .splice(0..0, loaded.iter().map(|&i| prelude.impl_at(i)));
    file.functions.splice(0..0, start.functions);
    file
}

/// The name of the function the program starts at when `main` gives a
/// status.
const START: &str = "__main";

/// The function that starts a program whose `main` returns a type: it calls
/// `main` and ends the program with the status that the `Exit` of what
/// `main` returns gives. It lists the effects of `main`, and the two that
/// `Exit` carries. A program whose `main` returns nothing starts at `main`.
fn start_function(file: &File) -> String {
    let Some(main) = file.functions.iter().find(|f| {
        !of_library(f.pos) && !of_prelude(f.pos) && f.name == "main" && f.result.is_some()
    }) else {
        return String::new();
    };
    let (params, args) = if main.params.is_empty() {
        ("", "")
    } else {
        ("args: List[str]", "args")
    };
    format!("\nfn {START}({params}) <Console, Alloc> {{\n  __end(Exit.exit(main({args})))\n}}\n")
}

/// What an expression gives.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Ty {
    Text,
    /// A whole number type.
    Int(Int),
    /// A float type.
    Float(Float),
    /// A numeric type (`Ty::Int` or `Ty::Float`) tagged with a non-empty
    /// compile-time physical dimension. Erases completely to its inner type
    /// during scalar lowering.
    Unit(Box<Ty>, Dim),
    /// A struct, by its place in the file's structs, with a type for each
    /// of its type parameters.
    Struct(usize, Vec<Ty>),
    /// An enum, by its place in the file's enums, with a type for each of
    /// its type parameters.
    Enum(usize, Vec<Ty>),
    /// A tuple of two values or more, with the type of each.
    Tuple(Vec<Ty>),
    /// A `List`, which holds its one element type.
    List(Vec<Ty>),
    /// A `Slice`, a run of elements that cannot change, which holds its one
    /// element type.
    Slice(Vec<Ty>),
    /// An array of a size written as a number, which holds its one element
    /// type and its size, and is held in place.
    Array(Vec<Ty>, u64),
    /// A matrix, an array with a size for each of two axes or more, which
    /// holds its one element type and its sizes, and is held in place as an
    /// array of all its elements, the last axis the one that changes first.
    Matrix(Vec<Ty>, Vec<u64>),
    /// A runtime-dimensioned (dependent) array or matrix `[d0, d1, ...]T`,
    /// where at least one dimension is an immutable runtime `Nat`/`Pos`
    /// binding. Always represented as a single `Type::Address` pointer to a
    /// contiguous row-major region-allocated buffer.
    DynArray(Vec<Ty>, Vec<DynDim>),
    /// A function: the types of its parameters, followed by the type it
    /// gives.
    Fn(Vec<Ty>),
    /// The type whose one value is the function with the name, by its place
    /// among the file's functions, where a function's name is written where a
    /// type is expected.
    Named(usize),
    /// A type parameter of the function, the implementation, the struct,
    /// or the trait the type is written in, by its place among them.
    Param(usize),
    /// The empty tuple, `()`, which a function with no return type gives.
    Nothing,
    /// A proof of a statement, which is erased before code generation.
    Proof,
    /// A whole number bound to a name, whose type the uses of the name have
    /// not yet decided, by its place among those of the function. It exists
    /// only while the uses are looked at, before the body is checked.
    Flex(usize),
    /// The expression holds a mistake already reported, so what it gives
    /// is not known and nothing about it is reported again. A type that
    /// holds an unknown type is itself unknown.
    Unknown,
}

/// A dimension of a runtime-dimensioned array or matrix (`Ty::DynArray`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DynDim {
    Const(u64),
    Var(String),
}

impl DynDim {
    pub(crate) fn written(&self) -> String {
        match self {
            DynDim::Const(n) => n.to_string(),
            DynDim::Var(name) => name.clone(),
        }
    }

    pub(crate) fn subst(&self, map: &[(String, DynDim)]) -> DynDim {
        match self {
            DynDim::Const(n) => DynDim::Const(*n),
            DynDim::Var(name) => map
                .iter()
                .find(|(k, _)| k == name)
                .map_or_else(|| self.clone(), |(_, v)| v.clone()),
        }
    }
}

/// The root binding name of a runtime dimension path (`"h"` -> `"h"`,
/// `"img.h"` -> `"img"`).
fn dyn_dim_root(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// If `expr` is a plain binding or a chain of field reads rooted at a binding,
/// returns `(root_name, dotted_path)`.
fn expr_dyn_path(expr: &Expr) -> Option<(&str, String)> {
    match expr {
        Expr::Name { name, .. } => Some((name.as_str(), name.clone())),
        Expr::Field { of, name, .. } => {
            let (root, prefix) = expr_dyn_path(of)?;
            Some((root, format!("{prefix}.{name}")))
        }
        _ => None,
    }
}

/// Looks up the type of a runtime dimension path (`"h"` or `"img.h"` or
/// `"a.b.h"`) from a slice of `(name, Ty)` bindings.
fn dyn_dim_ty(defs: &Defs, names: &[(String, Ty)], dim_name: &str) -> Option<Ty> {
    let mut parts = dim_name.split('.');
    let root = parts.next()?;
    let mut ty = names.iter().rfind(|(n, _)| n == root)?.1.clone();
    for field in parts {
        let Ty::Struct(s, args) = ty else {
            return None;
        };
        let at = defs.file.structs[s]
            .fields
            .iter()
            .position(|f| f.name == field)?;
        ty = defs.fields[s][at].subst(&args);
    }
    Some(ty)
}

/// Builds a `DynDim` substitution mapping each field name of struct `s` to
/// `{prefix}.{field}` (or `DynDim::Const` if the field has a singleton
/// non-negative integer range).
fn struct_field_dim_map(defs: &Defs, s: usize, args: &[Ty], prefix: &str) -> Vec<(String, DynDim)> {
    let def = &defs.file.structs[s];
    def.fields
        .iter()
        .zip(&defs.fields[s])
        .filter_map(|(f, ft)| {
            let ft = ft.subst(args);
            match ft {
                Ty::Int(int) if int.min() >= 0 => {
                    if int.min() == int.max() {
                        Some((f.name.clone(), DynDim::Const(int.min() as u64)))
                    } else {
                        Some((f.name.clone(), DynDim::Var(format!("{prefix}.{}", f.name))))
                    }
                }
                _ => None,
            }
        })
        .collect()
}

/// The float types that are built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Float {
    F32,
    F64,
}

impl Float {
    /// The float type a name writes.
    fn named(name: &str) -> Option<Float> {
        match name {
            "f32" => Some(Float::F32),
            "f64" => Some(Float::F64),
            _ => None,
        }
    }

    /// How it is written.
    fn written(self) -> &'static str {
        match self {
            Float::F32 => "f32",
            Float::F64 => "f64",
        }
    }

    /// The bits of the float the text of a float literal says, rounded once,
    /// to the nearest, ties to even, with its sign flipped if `negative`. It
    /// is `None` where the number is too large for the type, as the literal
    /// is then an infinity, which no literal is.
    pub(crate) fn bits_of(self, text: &str, negative: bool) -> Option<u64> {
        let (num_text, _) = crate::lexer::split_number_suffix(text);
        let digits: String = num_text.chars().filter(|c| *c != '_').collect();
        let (bits, finite) = match self {
            Float::F32 => {
                let x: f32 = digits.parse().ok()?;
                (u64::from(x.to_bits()), x.is_finite())
            }
            Float::F64 => {
                let x: f64 = digits.parse().ok()?;
                (x.to_bits(), x.is_finite())
            }
        };
        let sign = match self {
            Float::F32 => 1u64 << 31,
            Float::F64 => 1u64 << 63,
        };
        finite.then_some(if negative { bits | sign } else { bits })
    }
}

impl Ty {
    /// Wraps a numeric type in a compile-time dimension, erasing directly to
    /// `inner` when `dim` is dimensionless (empty) or `inner` is unknown.
    pub(super) fn with_dim(inner: Ty, dim: Dim) -> Ty {
        if dim.is_empty() || inner.unknown() {
            inner
        } else {
            Ty::Unit(Box::new(inner), dim)
        }
    }

    /// Splits a type into its underlying numeric type and optional non-empty dimension.
    pub(super) fn split_unit(&self) -> (&Ty, Option<&Dim>) {
        match self {
            Ty::Unit(inner, dim) => (inner, Some(dim)),
            other => (other, None),
        }
    }

    /// Erases any compile-time unit wrapper, returning the underlying scalar type.
    pub(super) fn strip_unit(&self) -> &Ty {
        match self {
            Ty::Unit(inner, _) => inner,
            other => other,
        }
    }

    /// The struct `s` with these types, or unknown if one of them is.
    fn structure(s: usize, args: Vec<Ty>) -> Ty {
        if args.contains(&Ty::Unknown) {
            Ty::Unknown
        } else {
            Ty::Struct(s, args)
        }
    }

    /// The enum `e` with these types, or unknown if one of them is.
    fn enumeration(e: usize, args: Vec<Ty>) -> Ty {
        if args.contains(&Ty::Unknown) {
            Ty::Unknown
        } else {
            Ty::Enum(e, args)
        }
    }

    /// The list of this element type, or unknown if it is.
    fn list(element: Ty) -> Ty {
        if element.unknown() {
            Ty::Unknown
        } else {
            Ty::List(vec![element])
        }
    }

    /// The slice of this element type, or unknown if it is.
    fn slice(element: Ty) -> Ty {
        if element.unknown() {
            Ty::Unknown
        } else {
            Ty::Slice(vec![element])
        }
    }

    /// The tuple of these types: the empty tuple if there are none, and
    /// unknown if one of them is.
    fn tuple(items: Vec<Ty>) -> Ty {
        if items.is_empty() {
            Ty::Nothing
        } else if items.contains(&Ty::Unknown) {
            Ty::Unknown
        } else {
            Ty::Tuple(items)
        }
    }

    /// The function with parameters and a result of these types, the
    /// result last, or unknown if one of them is.
    fn func(items: Vec<Ty>) -> Ty {
        if items.contains(&Ty::Unknown) {
            Ty::Unknown
        } else {
            Ty::Fn(items)
        }
    }

    /// The types in its brackets, for a struct or an enum, the types of its
    /// elements, for a tuple, and those of its parameters and its result,
    /// for a function.
    fn args(&self) -> &[Ty] {
        match self {
            Ty::Struct(_, args)
            | Ty::Enum(_, args)
            | Ty::Tuple(args)
            | Ty::Fn(args)
            | Ty::List(args)
            | Ty::Slice(args)
            | Ty::Array(args, _)
            | Ty::Matrix(args, _)
            | Ty::DynArray(args, _) => args,
            _ => &[],
        }
    }

    /// The element of an array or a matrix and how many elements it holds,
    /// which for a matrix is the product of its sizes, as it is held as an
    /// array of all of them.
    fn elements(&self) -> Option<(&Ty, u64)> {
        match self {
            Ty::Array(of, n) => Some((&of[0], *n)),
            Ty::Matrix(of, sizes) => Some((&of[0], sizes.iter().product())),
            _ => None,
        }
    }

    /// Substitutes runtime dimension variable names in any `Ty::DynArray`
    /// occurring inside `self`.
    pub(super) fn subst_dims(&self, map: &[(String, DynDim)]) -> Ty {
        if map.is_empty() {
            return self.clone();
        }
        match self {
            Ty::DynArray(of, dims) => {
                let elem = of[0].subst_dims(map);
                let dims: Vec<DynDim> = dims.iter().map(|d| d.subst(map)).collect();
                Ty::DynArray(vec![elem], dims)
            }
            t => t.with_args(t.args().iter().map(|a| a.subst_dims(map)).collect()),
        }
    }

    /// Appends every runtime dimension variable name referenced in `self`
    /// (deduplicated, preserving order).
    pub(super) fn collect_dyn_vars(&self, out: &mut Vec<String>) {
        match self {
            Ty::DynArray(of, dims) => {
                for d in dims {
                    if let DynDim::Var(name) = d
                        && !out.iter().any(|existing| existing == name)
                    {
                        out.push(name.clone());
                    }
                }
                for a in of {
                    a.collect_dyn_vars(out);
                }
            }
            t => {
                for a in t.args() {
                    a.collect_dyn_vars(out);
                }
            }
        }
    }

    /// Replaces any `Ty::DynArray` that references a dimension variable in
    /// `bad` with `Ty::Unknown`, preventing unsubstituted callee dimension
    /// parameter names from leaking into the caller's scope.
    pub(super) fn scrub_dyn_vars(&self, bad: &[String]) -> Ty {
        if bad.is_empty() {
            return self.clone();
        }
        match self {
            Ty::DynArray(of, dims) => {
                if dims
                    .iter()
                    .any(|d| matches!(d, DynDim::Var(name) if bad.iter().any(|b| b == name)))
                {
                    Ty::Unknown
                } else {
                    Ty::DynArray(vec![of[0].scrub_dyn_vars(bad)], dims.clone())
                }
            }
            t => t.with_args(t.args().iter().map(|a| a.scrub_dyn_vars(bad)).collect()),
        }
    }

    /// The type with each undecided whole number made an `i64`, which is
    /// what it is when nothing decides it.
    fn concrete(&self) -> Ty {
        match self {
            Ty::Flex(_) => Ty::Int(Int::I64),
            t => t.with_args(t.args().iter().map(Ty::concrete).collect()),
        }
    }

    /// Whether it is a function, or holds one.
    /// Whether two types are the same but for the function a part of them
    /// holds, which is what a type of its own for each function makes of
    /// two values that hold different ones.
    fn differs_in_function(&self, other: &Ty) -> bool {
        match (self, other) {
            (Ty::Named(a), Ty::Named(b)) => a != b,
            (Ty::Struct(a, x), Ty::Struct(b, y)) | (Ty::Enum(a, x), Ty::Enum(b, y)) => {
                a == b && x.len() == y.len() && Ty::differ_in_function(x, y)
            }
            (Ty::Tuple(x), Ty::Tuple(y))
            | (Ty::List(x), Ty::List(y))
            | (Ty::Slice(x), Ty::Slice(y)) => x.len() == y.len() && Ty::differ_in_function(x, y),
            (Ty::Array(x, n), Ty::Array(y, m)) => n == m && Ty::differ_in_function(x, y),
            (Ty::Matrix(x, n), Ty::Matrix(y, m)) => n == m && Ty::differ_in_function(x, y),
            (Ty::DynArray(x, n), Ty::DynArray(y, m)) => n == m && Ty::differ_in_function(x, y),
            _ => false,
        }
    }

    /// Whether the types in `x` and `y` are each the same but for functions,
    /// and one differs in a function.
    fn differ_in_function(x: &[Ty], y: &[Ty]) -> bool {
        x.iter()
            .zip(y)
            .all(|(a, b)| a == b || a.differs_in_function(b))
            && x.iter().zip(y).any(|(a, b)| a != b)
    }

    fn holds_fn(&self) -> bool {
        matches!(self, Ty::Fn(_)) || self.args().iter().any(Ty::holds_fn)
    }

    /// The same kind of type, with these types in its brackets.
    fn with_args(&self, args: Vec<Ty>) -> Ty {
        match self {
            Ty::Struct(s, _) => Ty::structure(*s, args),
            Ty::Enum(e, _) => Ty::enumeration(*e, args),
            Ty::Tuple(_) => Ty::tuple(args),
            Ty::Fn(_) => Ty::func(args),
            Ty::List(_) => Ty::list(args.into_iter().next().expect("an element type")),
            Ty::Slice(_) => Ty::slice(args.into_iter().next().expect("an element type")),
            Ty::Array(_, n) => {
                let elem = args.into_iter().next().expect("an element type");
                if elem.unknown() {
                    Ty::Unknown
                } else {
                    Ty::Array(vec![elem], *n)
                }
            }
            Ty::Matrix(_, sizes) => {
                let elem = args.into_iter().next().expect("an element type");
                if elem.unknown() {
                    Ty::Unknown
                } else {
                    Ty::Matrix(vec![elem], sizes.clone())
                }
            }
            Ty::DynArray(_, dims) => {
                let elem = args.into_iter().next().expect("an element type");
                if elem.unknown() {
                    Ty::Unknown
                } else {
                    Ty::DynArray(vec![elem], dims.clone())
                }
            }
            t => t.clone(),
        }
    }

    /// The type with each type parameter moved `by` places on.
    fn shifted(&self, by: usize) -> Ty {
        match self {
            Ty::Param(i) => Ty::Param(i + by),
            t => t.with_args(t.args().iter().map(|t| t.shifted(by)).collect()),
        }
    }

    /// The type with each type parameter replaced by the type at its place
    /// in `args`.
    fn subst(&self, args: &[Ty]) -> Ty {
        match self {
            Ty::Param(i) => args[*i].clone(),
            t => t.with_args(t.args().iter().map(|t| t.subst(args)).collect()),
        }
    }

    /// The same, where a parameter with no type in `args` is unknown.
    fn solved(&self, args: &[Option<Ty>]) -> Ty {
        match self {
            Ty::Param(i) => args[*i].clone().unwrap_or(Ty::Unknown),
            t => t.with_args(t.args().iter().map(|t| t.solved(args)).collect()),
        }
    }

    /// The same, where a parameter with no type in `args` is unknown, and
    /// a type that holds an unknown type keeps what is known of it, so that
    /// what is expected of a value can be partly known.
    fn partial(&self, args: &[Option<Ty>]) -> Ty {
        match self {
            Ty::Param(i) => args[*i].clone().unwrap_or(Ty::Unknown),
            Ty::Struct(s, of) => Ty::Struct(*s, of.iter().map(|t| t.partial(args)).collect()),
            Ty::Enum(e, of) => Ty::Enum(*e, of.iter().map(|t| t.partial(args)).collect()),
            Ty::Tuple(of) => Ty::Tuple(of.iter().map(|t| t.partial(args)).collect()),
            Ty::List(of) => Ty::List(of.iter().map(|t| t.partial(args)).collect()),
            Ty::Slice(of) => Ty::Slice(of.iter().map(|t| t.partial(args)).collect()),
            Ty::Array(of, n) => Ty::Array(of.iter().map(|t| t.partial(args)).collect(), *n),
            Ty::Matrix(of, sizes) => {
                Ty::Matrix(of.iter().map(|t| t.partial(args)).collect(), sizes.clone())
            }
            Ty::DynArray(of, dims) => {
                Ty::DynArray(of.iter().map(|t| t.partial(args)).collect(), dims.clone())
            }
            Ty::Fn(of) => Ty::Fn(of.iter().map(|t| t.partial(args)).collect()),
            t => t.clone(),
        }
    }

    /// Whether some part of it is not known.
    fn unknown(&self) -> bool {
        *self == Ty::Unknown || self.args().iter().any(Ty::unknown)
    }

    /// Whether this type holds no `Param`, `Flex`, or `Unknown`.
    fn is_ground(&self) -> bool {
        !matches!(self, Ty::Param(_) | Ty::Flex(_) | Ty::Unknown)
            && self.args().iter().all(Ty::is_ground)
    }

    /// Whether this type holds a `Flex` or `Unknown`.
    fn has_flex_or_unknown(&self) -> bool {
        matches!(self, Ty::Flex(_) | Ty::Unknown) || self.args().iter().any(Ty::has_flex_or_unknown)
    }

    fn mentions(&self, p: usize) -> bool {
        match self {
            Ty::Param(i) => *i == p,
            t => t.args().iter().any(|t| t.mentions(p)),
        }
    }

    fn has_param(&self) -> bool {
        match self {
            Ty::Param(_) => true,
            t => t.args().iter().any(Ty::has_param),
        }
    }

    /// How many names it takes to write the type.
    fn size(&self) -> usize {
        1 + self.args().iter().map(Ty::size).sum::<usize>()
    }
}

/// Whether two types, either of which may be partly known, can be the
/// same.
fn agrees(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Unknown, _) | (_, Ty::Unknown) => true,
        (Ty::Struct(s, x), Ty::Struct(t, y)) | (Ty::Enum(s, x), Ty::Enum(t, y)) => {
            s == t && x.iter().zip(y).all(|(a, b)| agrees(a, b))
        }
        (Ty::Tuple(x), Ty::Tuple(y))
        | (Ty::Fn(x), Ty::Fn(y))
        | (Ty::List(x), Ty::List(y))
        | (Ty::Slice(x), Ty::Slice(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| agrees(a, b))
        }
        (a, b) => a == b,
    }
}

/// Matches `pattern`, whose type parameters stand for the types in `sol`,
/// against `given`, filling in `sol`. Gives whether they fit. A type
/// parameter of `given` stands only for itself.
fn unify(pattern: &Ty, given: &Ty, sol: &mut [Option<Ty>]) -> bool {
    match (pattern, given) {
        (_, Ty::Unknown) | (Ty::Unknown, _) => true,
        (Ty::Param(i), _) if *i >= sol.len() => true,
        (Ty::Param(i), given) => match &sol[*i] {
            None => {
                sol[*i] = Some(given.clone());
                true
            }
            Some(t) if *t == Ty::Unknown => true,
            Some(t) if t == given => true,
            Some(t) => {
                let agreed = flex_pair(t, given);
                if agreed && matches!(t, Ty::Flex(_)) {
                    sol[*i] = Some(given.clone());
                }
                agreed
            }
        },
        (a, b) if flex_pair(a, b) => true,
        (Ty::Struct(s, a), Ty::Struct(t, b)) | (Ty::Enum(s, a), Ty::Enum(t, b)) => {
            s == t && a.iter().zip(b).all(|(a, b)| unify(a, b, sol))
        }
        (Ty::Tuple(a), Ty::Tuple(b))
        | (Ty::Fn(a), Ty::Fn(b))
        | (Ty::List(a), Ty::List(b))
        | (Ty::Slice(a), Ty::Slice(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| unify(a, b, sol))
        }
        (Ty::Array(a, n), Ty::Array(b, m)) => n == m && unify(&a[0], &b[0], sol),
        (Ty::Matrix(a, sa), Ty::Matrix(b, sb)) => sa == sb && unify(&a[0], &b[0], sol),
        (Ty::DynArray(a, da), Ty::DynArray(b, db)) => da == db && unify(&a[0], &b[0], sol),
        (a, b) => a == b,
    }
}

/// What the uses of the whole numbers bound to names, whose types are not
/// yet decided, have asked of them while a body is looked at.
#[derive(Default)]
struct Uses {
    /// The place of the use being looked at.
    at: Option<Pos>,
    /// The type a use asked of a number, and where.
    wants: Vec<(usize, Int, Pos)>,
    /// Two numbers that must be of one type.
    same: Vec<(usize, usize)>,
}

thread_local! {
    static USES: std::cell::RefCell<Uses> = std::cell::RefCell::new(Uses::default());
}

/// Notes the place of the use that is looked at next.
fn use_at(pos: Pos) {
    USES.with(|u| u.borrow_mut().at = Some(pos));
}

/// Whether one of two types is an undecided whole number and the other asks
/// of it a whole number type or another undecided one, which is noted.
fn flex_pair(a: &Ty, b: &Ty) -> bool {
    if !matches!(a, Ty::Flex(_)) && !matches!(b, Ty::Flex(_)) {
        return false;
    }
    USES.with(|u| {
        let mut u = u.borrow_mut();
        let at = u.at.unwrap_or(Pos::START);
        match (a, b) {
            (Ty::Flex(k), Ty::Int(t)) | (Ty::Int(t), Ty::Flex(k)) => {
                u.wants.push((*k, *t, at));
                true
            }
            (Ty::Flex(j), Ty::Flex(k)) => {
                u.same.push((*j, *k));
                true
            }
            _ => false,
        }
    })
}

/// The type parameters a type is written among: their names, and what the
/// definition requires of them, as `T: Trait` and `requires Trait[T]` do.
#[derive(Clone, Debug, Default)]
struct Scope {
    names: Vec<String>,
    requires: Vec<Requirement>,
    /// Whether a requirement of each type parameter was reported as a
    /// mistake. Whatever it would allow is allowed, so nothing it explains
    /// is reported.
    invalid: Vec<bool>,
    /// Whether a bound or a `requires` line says that each type parameter has
    /// `Copy`, and the same for `Discard`. Nothing else is known of one.
    copy: Vec<bool>,
    discard: Vec<bool>,
    /// Where a struct that holds a function is written without the function,
    /// as `Pricing` is: the place of the first of the type parameters, which no
    /// source writes, that stand for the functions it holds.
    implicit_at: Map<Pos, usize>,
    /// Concrete type aliases in scope inside an implementation whose trait
    /// determines `out` parameters from a `requires` (e.g. `Args` and `R` from
    /// `requires Function[F, Args, R]`).
    aliases: Vec<(String, Ty)>,
}

/// Whether `expr` is a whole number literal that an `i64` holds.
fn fits_i64(expr: &Expr) -> bool {
    match expr {
        Expr::Number {
            magnitude,
            negative,
            ..
        } if *negative => *magnitude <= Int::I64.min().unsigned_abs(),
        Expr::Number { magnitude, .. } => *magnitude <= Int::I64.max() as u128,
        // A float is an `f64` where nothing decides.
        e => float_written(e),
    }
}

/// Whether the expression is a float written out, or an operation of floats
/// written out, whose type the place it is used decides.
pub(super) fn float_written(e: &Expr) -> bool {
    match e {
        Expr::Float { .. } => true,
        Expr::Arith {
            op,
            left,
            right,
            op_pos,
        } => {
            (numbers_and_operators::is_negation(*op, left, *op_pos) && float_written(right))
                || (float_written(left) && float_written(right))
        }
        _ => false,
    }
}

/// Fills in `sol` the type parameters of `pattern` that `given` says, where
/// `given` is wholly known and holds no whole number whose type is not yet
/// decided. Nothing is noted of a use, and a mismatch is left to the call.
fn seed(pattern: &Ty, given: &Ty, sol: &mut [Option<Ty>]) {
    match (pattern, given) {
        (Ty::Param(i), given) if sol[*i].is_none() && !given.unknown() && !has_flex(given) => {
            sol[*i] = Some(given.clone());
        }
        (Ty::Param(_), _) => {}
        (Ty::Struct(s, a), Ty::Struct(t, b)) | (Ty::Enum(s, a), Ty::Enum(t, b)) if s == t => {
            a.iter().zip(b).for_each(|(a, b)| seed(a, b, sol));
        }
        (Ty::Tuple(a), Ty::Tuple(b)) | (Ty::List(a), Ty::List(b)) if a.len() == b.len() => {
            a.iter().zip(b).for_each(|(a, b)| seed(a, b, sol));
        }
        _ => {}
    }
}

/// Whether a whole number whose type is not yet decided is part of `t`.
fn has_flex(t: &Ty) -> bool {
    matches!(t, Ty::Flex(_)) || t.args().iter().any(has_flex)
}

/// What a caller needs to know of a function.
#[derive(Clone)]
struct Signature {
    /// The type parameters its types are written among.
    scope: Scope,
    params: Vec<(String, Ty)>,
    /// How each parameter's type is written, in a file that has an alias.
    written: Vec<Option<String>>,
    /// Whether each parameter has a default, so that a call may leave it
    /// out.
    defaults: Vec<bool>,
    /// Whether each parameter's type is a statement, which takes a proof.
    proofs: Vec<bool>,
    /// Whether each parameter is `mut`.
    mutable: Vec<bool>,
    /// The type each type parameter takes when the arguments of a call do
    /// not settle it, among the type parameters, for those that have a
    /// default.
    param_defaults: Vec<Option<Ty>>,
    /// Where the parameters that a call gives by name only begin: those before
    /// it are given by position or by name, and those from it by name. A
    /// signature that is not a function's own, as a handler's, has none, and
    /// its parameters are given either way.
    named_from: Option<usize>,
    gives: Ty,
    /// The parameter of a function type that the function gives, when its
    /// result is one of its parameters: the function is that of the argument.
    gives_param: Option<usize>,
    /// For a result that is a struct that holds functions, the functions that
    /// are those of parameters: the place among the functions it holds, and the
    /// parameter, whose argument at each call is the function.
    gives_held: Vec<(usize, usize)>,
    /// The effects it carries that a caller must have, which are those it
    /// lists that the compiler builds.
    effects: Vec<Effect>,
    /// For each parameter that is a function with effects, the effects its
    /// function carries, which a lambda written for it may carry beside those
    /// of the function it is written in. A parameter that is not one has none.
    fn_effects: Vec<Vec<Effect>>,
}

impl Signature {
    /// How many of the parameters are given by position: those before the `;`.
    fn by_position(&self) -> usize {
        self.named_from.unwrap_or(self.params.len())
    }

    /// Whether parameter `i` is returned directly or stored in the returned struct.
    pub(super) fn keeps_param(&self, i: usize) -> bool {
        self.gives_param == Some(i) || self.gives_held.iter().any(|&(_, p)| p == i)
    }

    /// Whether parameter `i` is stored in more than one slot of the returned struct,
    /// which duplicates the closure value and therefore requires `Copy`.
    pub(super) fn duplicates_param(&self, i: usize) -> bool {
        self.gives_held.iter().filter(|&&(_, p)| p == i).count() > 1
    }

    /// What `__end` takes: the status, a byte.
    fn end() -> Signature {
        Signature {
            scope: Scope::default(),
            params: vec![("status".to_string(), Ty::Int(Int::U8))],
            written: Vec::new(),
            defaults: vec![false],
            proofs: Vec::new(),
            mutable: Vec::new(),
            param_defaults: Vec::new(),
            named_from: Some(1),
            gives: Ty::Nothing,
            gives_param: None,
            gives_held: Vec::new(),
            effects: Vec::new(),
            fn_effects: Vec::new(),
        }
    }

    fn print() -> Signature {
        Signature {
            scope: Scope::default(),
            params: vec![("text".to_string(), Ty::Text)],
            written: Vec::new(),
            defaults: vec![false],
            proofs: Vec::new(),
            mutable: Vec::new(),
            param_defaults: Vec::new(),
            named_from: Some(1),
            gives: Ty::Nothing,
            gives_param: None,
            gives_held: Vec::new(),
            effects: vec![Effect::Named("Console".to_string())],
            fn_effects: Vec::new(),
        }
    }
}

/// Outer type constructor of a trait implementation's first non-`out` argument,
/// used to index `Defs::impls_of[k]` and avoid scanning unrelated impls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ImplHead {
    Text,
    Int,
    Float,
    Struct(usize),
    Enum(usize),
    Tuple,
    List,
    Slice,
    Array,
    Matrix,
    DynArray,
    Fn,
    Named,
    Nothing,
    Proof,
}

fn impl_head(ty: &Ty) -> Option<ImplHead> {
    match ty {
        Ty::Text => Some(ImplHead::Text),
        Ty::Int(_) => Some(ImplHead::Int),
        Ty::Float(_) => Some(ImplHead::Float),
        Ty::Unit(inner, _) => impl_head(inner),
        Ty::Struct(s, _) => Some(ImplHead::Struct(*s)),
        Ty::Enum(e, _) => Some(ImplHead::Enum(*e)),
        Ty::Tuple(_) => Some(ImplHead::Tuple),
        Ty::List(_) => Some(ImplHead::List),
        Ty::Slice(_) => Some(ImplHead::Slice),
        Ty::Array(_, _) => Some(ImplHead::Array),
        Ty::Matrix(_, _) => Some(ImplHead::Matrix),
        Ty::DynArray(_, _) => Some(ImplHead::DynArray),
        Ty::Fn(_) => Some(ImplHead::Fn),
        Ty::Named(_) => Some(ImplHead::Named),
        Ty::Nothing => Some(ImplHead::Nothing),
        Ty::Proof => Some(ImplHead::Proof),
        Ty::Param(_) | Ty::Flex(_) | Ty::Unknown => None,
    }
}

/// Chosen implementations of one trait, indexed by the head constructor of its
/// first non-`out` parameter while preserving ascending source order.
#[derive(Default)]
struct ImplIndex {
    first_in: Option<usize>,
    by_head: Map<ImplHead, Vec<usize>>,
    wildcard: Vec<usize>,
}

type OwnershipCache = RefCell<Map<(usize, Ty), Result<(), Option<usize>>>>;

/// The definitions of a file, by name, and what is known of each before
/// any body is checked.
struct Defs<'a> {
    file: &'a File,
    /// For each struct, how many functions it holds that its type does not
    /// write: those of its own fields of a function type, and those of the
    /// structs its fields hold.
    implicit: Vec<usize>,
    /// Whether every item of the library is checked, as a check of the library
    /// does, and not those a program reaches.
    whole: bool,
    /// Module numbers of embedded `std/` modules whose function bodies were
    /// already verified when the library was checked, so proof checking inside
    /// their bodies is skipped on user builds. Empty when `whole` is true.
    skip_std_proofs: Set<usize>,
    /// Shifted `(start, end)` spans of functions and `impl`s in cache-hit user
    /// modules whose bodies were already verified with zero errors.
    verified_spans: Map<usize, Vec<(Pos, Pos)>>,
    /// How each module wrote its names, and what each calls what.
    resolution: Resolution,
    function_names: ScopeTable<'a, usize>,
    /// The structs, enums, and traits, keyed by `(defining_module, name)`.
    types: ScopeTable<'a, Item>,
    /// The declared effects and effect groups, keyed by `(defining_module, name)`.
    effect_names: ScopeTable<'a, usize>,
    /// The declared units of measure, keyed by `(defining_module, name)`.
    unit_names: ScopeTable<'a, usize>,
    /// Resolved dimensions and exact rational scaling factors for every `UnitDef`
    /// in `file.units`, indexed in parallel with `file.units`.
    resolved_units: Vec<ResolvedUnit>,
    /// The functions of traits with each name, as the trait and the
    /// function's place in it.
    trait_fns: Map<&'a str, Vec<(usize, usize)>>,
    /// Whether each struct is refused as an alias that names itself or as a
    /// type of which no value can be made, as already reported. A type that
    /// names one is not known.
    cyclic: Vec<bool>,
    /// The same, for each enum.
    cyclic_enums: Vec<bool>,
    /// Whether each struct holds itself with no `List` between, directly or
    /// through others, so that a value of it is the address of a node of its
    /// scalars.
    boxed: Vec<bool>,
    /// The same, for each enum.
    boxed_enums: Vec<bool>,
    struct_scopes: Vec<Scope>,
    /// The type of each field of each struct, among its type parameters.
    fields: Vec<Vec<Ty>>,
    /// For each struct that holds a proof, the function its construction is
    /// checked as: the fields are its parameters, and each proof field is a
    /// proof parameter with the default `arith`.
    constructions: Vec<Option<(Function, Signature)>>,
    /// For each field that holds a function, the function type it is written
    /// with, which is what a call of it is checked against while the function
    /// it holds is not known.
    field_items: Vec<Vec<Option<Vec<Ty>>>>,
    /// For each struct the parser made to hold what a lambda reads, the lambda,
    /// and the types of its parameters and of its result, the result last,
    /// among the type parameters of the function it is written in.
    env_lambdas: Vec<EnvLambda<'a>>,
    /// The struct of each lambda it is made for, by where the lambda is written.
    env_at: Map<Pos, usize>,
    /// The function each such struct's lambda is written in.
    env_owner: Vec<Option<usize>>,
    /// The types of the names that a lambda reads that its function defines, which
    /// the signature of a function that gives the lambda is made with, found by
    /// checking the body of the function.
    env_types: Map<usize, Vec<Ty>>,
    /// The calls that gave the parameters of each lambda that leaves types out,
    /// by the struct that holds it, with where each is and how it is written.
    env_calls: Map<usize, Vec<(Pos, String)>>,
    /// The lambdas that leave types out whose calls pass what the lambda gives,
    /// so that the types of its parameters do not settle.
    env_unsettled: Set<usize>,
    /// Parameter and result types inferred at the call site for `env@call@`
    /// lambdas that omit their types, among the enclosing function's type parameters.
    call_env_items: RefCell<Map<usize, Vec<Ty>>>,
    enum_scopes: Vec<Scope>,
    /// The type each case of each enum holds, if it holds one, among the
    /// enum's type parameters.
    cases: Vec<Vec<Option<Ty>>>,
    signatures: Vec<Signature>,
    /// Proven `(min, max)` integer bounds for top-level whole-number value
    /// functions, computed from their declared/inferred range and pure constant
    /// initializer expressions so `arith` can use them within and across modules.
    top_value_bounds: Map<usize, (i128, i128)>,
    /// The signature of each function of each trait, among the trait's
    /// types.
    trait_sigs: Vec<Vec<Signature>>,
    /// Which types of each trait are `out`.
    outs: Vec<Vec<bool>>,
    impls: Vec<Option<ImplInfo>>,
    /// The implementations of each trait, in the order they are written.
    impls_of: Vec<Vec<usize>>,
    /// Chosen implementations of each trait, indexed by head type constructor.
    impl_index: Vec<ImplIndex>,
    /// Set once `impls` (`chosen`) and `impl_index` are finalized, enabling
    /// `find_cache` and indexed impl lookup.
    cache_ready: bool,
    /// Memoized results of `Defs::find` for ground queries `(trait, non_out_types)`
    /// that do not depend on `Scope` or an active recursion cycle.
    find_cache: RefCell<Map<(usize, Vec<Ty>), Found>>,
    /// Memoized results of `ownership::has` for ground types `(COPY|DISCARD, ty)`.
    ownership_cache: OwnershipCache,
    /// Memoized results of `effects_with_and_try::is_comptime_immutable`.
    comptime_immutable_cache: RefCell<Map<Ty, bool>>,
    /// The prelude's `Fmt`, `Repr`, and `Eq`, which a type is given
    /// automatically, by their places in the file's traits.
    fmt: usize,
    repr: usize,
    eq: usize,
    /// The prelude's `Exit` and `Iterate`, by their places in the file's
    /// traits.
    exit: usize,
    iterate: usize,
    /// The prelude's `Ord`, `Hash`, `Convert`, and `Bits`, by their places in
    /// the file's traits.
    ord: usize,
    /// The traits of `+`, `-`, `*`, `/`, and `%`.
    operators: [usize; 5],
    hash: usize,
    /// The prelude's `Index`, which `x[i]` calls on a type of a program's own.
    index: usize,
    /// The prelude's `Call`, which `x(a)` calls on a callable value.
    call: usize,
    convert: usize,
    bits: usize,
    wrapping: usize,
    bounded: usize,
    /// The prelude's `Function`, which every function with a name is given.
    function: usize,
    /// The standard library's `Serialize` and `Writer`, which `std.serialize`
    /// defines, and its `Deserialize` and `Reader`, which `std.deserialize`
    /// defines, by their places in the file's traits, when the program has
    /// that module.
    serialize: Option<usize>,
    writer: Option<usize>,
    deserialize: Option<usize>,
    reader: Option<usize>,
    /// The standard library's `Describe` and `Describer`, which `std.describe`
    /// defines, by their places in the file's traits, when the program has
    /// that module.
    describe: Option<usize>,
    describer: Option<usize>,
    /// The standard library's `FromText`, which `std.text` defines, by its
    /// place in the file's traits, when the program has that module.
    from_text: Option<usize>,
    /// The standard library's `FromRequest`, which `std.http` defines, by its
    /// place in the file's traits, when the program has that module.
    from_request: Option<usize>,
    /// The standard library's `Random` and `Key`, which `std.random` defines,
    /// by their places in the file's traits and structs, when the program
    /// has that module.
    random: Option<usize>,
    key: Option<usize>,
    split_keys: Option<usize>,
    /// The standard library's `Map`, which `std.map` defines, by its place in
    /// the file's structs, when the program has that module.
    map: Option<usize>,
    /// The standard library's `Set`, which `std.set` defines, by its place in
    /// the file's structs, when the program has that module.
    set: Option<usize>,
    /// The standard library's `Secret`, which `std.secret` defines, by its
    /// place in the file's structs, when the program has that module.
    secret: Option<usize>,
    /// The `ReadError` and the `Problem` of `std.deserialize`, by their places
    /// in the file's structs and enums, when the program has that module.
    read_error: Option<usize>,
    problem: Option<usize>,
    /// The `Frame` of `std.task`, by its place in the file's structs, and its
    /// `Poll` and `Wait`, by their places in the file's enums, when the program
    /// has that module.
    frame: Option<usize>,
    task: Option<usize>,
    /// The `Buffer` and `HalfBuffer` of `std.gpu`, by their places in the
    /// file's structs, when the program has that module.
    gpu_buffer: Option<usize>,
    gpu_half_buffer: Option<usize>,
    gpu_mesh: Option<usize>,
    /// The structs of `std.net` that hold a handle the system opened, by their
    /// places in the file's structs, and the operation of `net` that ends each.
    handles: Vec<(usize, &'static str)>,
    /// The `ReadFile` and `WriteFile` of `std.fs`, by their places in the file's
    /// structs, and the operation of `fs` that ends each, when the program has
    /// that module.
    files: Vec<(usize, &'static str)>,
    poll: Option<usize>,
    wait: Option<usize>,
    /// The prelude's `bool`, `Order`, `Option`, `Flow`, `Code`, and `Result`, by their
    /// places in the file's enums.
    boolean: usize,
    order: usize,
    option: usize,
    flow: usize,
    code: usize,
    result: usize,
    /// The prelude's `Range`, which `a..b` written as a value builds.
    range: usize,
    /// Each trait taken away from a struct or an enum by `without`.
    withouts: Vec<(usize, Def)>,
    /// Each struct with a valid `derive Vector for T`, mapped to its scalar float width.
    vector_structs: HashMap<usize, Float>,
    /// How many defaults of type parameters are being resolved inside one
    /// another, so that a default that names its own type ends.
    default_depth: Cell<u8>,
    /// Whether the file has an alias, so that an error says a type as it is
    /// written where it is.
    has_alias: bool,
    /// `"Code"` and any `type` alias transitively resolving to `"Code"` in `file`.
    code_type_names: Set<&'a str>,
    /// The type a place needs and how the place writes it, while that place is
    /// checked, so that an error says the type as it is written there.
    written_here: RefCell<Option<(Ty, String)>>,
    /// How the program's own code wrote `i64` and `u8`, so that an error
    /// names a type as the program wrote it.
    spelled: Cell<Spelled>,
    /// Where each function whose signature writes a type that is not built
    /// is, from its name to its `}`. It is refused, so how it writes a whole
    /// number type is not how the program writes it.
    refused: Vec<(Pos, Pos)>,
    /// Places of qualified names refused by the import resolver, so that types
    /// and patterns at those places resolve to `Ty::Unknown` without cascading.
    refused_qualified: &'a [Pos],
    /// The names, types, and mutability of the parameters of the function whose
    /// signature is being read, which a bound of a range or an array size may be.
    bound_params: RefCell<Vec<(String, Type, bool)>>,
    /// The names, types, and mutability of local bindings in scope while
    /// resolving a type inside a function body.
    body_dims: RefCell<Option<Vec<(String, Ty, bool)>>>,
}

/// For each whole number type that has two names, whether the first name the
/// program wrote for it is the new one (`Int`, `Byte`), once it wrote one.
#[derive(Clone, Copy, Default)]
struct Spelled {
    int: Option<bool>,
    byte: Option<bool>,
    nat: Option<bool>,
    pos: Option<bool>,
}

impl<'a> Defs<'a> {
    /// The scalar float width (`f32` or `f64`) of `ty` if it is a struct with
    /// a valid `derive Vector for T`, or `None` otherwise.
    pub(super) fn vector_float(&self, ty: &Ty) -> Option<Float> {
        match ty {
            Ty::Struct(s, _) => self.vector_structs.get(s).copied(),
            _ => None,
        }
    }

    /// Whether `ty` is `Secret[Slice[_]]`.
    pub(super) fn is_secret_slice(&self, ty: &Ty) -> bool {
        matches!(
            ty,
            Ty::Struct(s, args)
                if self.secret == Some(*s) && matches!(args.first(), Some(Ty::Slice(_)))
        )
    }

    /// Whether `ty` is `Secret[[N]T]`.
    pub(super) fn is_secret_array(&self, ty: &Ty) -> bool {
        matches!(
            ty,
            Ty::Struct(s, args)
                if self.secret == Some(*s) && matches!(args.first(), Some(Ty::Array(..)))
        )
    }

    /// Whether `ty` has a dynamic `.size` (`List`, `Slice`, `Text`, or `Secret[Slice[_]]`).
    pub(super) fn is_sized(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::List(_) | Ty::Slice(_) | Ty::Text) || self.is_secret_slice(ty)
    }

    /// Whether `s` is `std.gpu.Vec2`, `std.gpu.Vec3`, or `std.gpu.Vec4`, returning
    /// its component count (2, 3, or 4).
    pub(super) fn gpu_vec_len(&self, s: usize) -> Option<usize> {
        let def = &self.file.structs[s];
        let len = match def.name.as_str() {
            "Vec2" => 2,
            "Vec3" => 3,
            "Vec4" => 4,
            _ => return None,
        };
        let is_std_gpu = self
            .file
            .modules
            .iter()
            .any(|(n, label)| *n == module_of(def.pos) && label == "std.gpu");
        is_std_gpu.then_some(len)
    }

    /// Returns the struct index for `std.gpu.Vec2`, `Vec3`, or `Vec4` by length.
    pub(super) fn gpu_vec_struct(&self, len: usize) -> Option<usize> {
        let target = match len {
            2 => "Vec2",
            3 => "Vec3",
            4 => "Vec4",
            _ => return None,
        };
        self.file.structs.iter().position(|s| {
            s.name == target
                && self
                    .file
                    .modules
                    .iter()
                    .any(|(n, label)| *n == module_of(s.pos) && label == "std.gpu")
        })
    }
}

/// Outcome of parsing a field name as a GLSL/MSL-style vector swizzle on
/// `std.gpu.Vec2`, `Vec3`, or `Vec4`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SwizzleParse {
    /// Valid swizzle of length 2..=4 with component indices in `0..vec_len`.
    Valid(Vec<u8>),
    /// Mixes `{x, y, z, w}` and `{r, g, b, a}` component sets.
    Mixed,
    /// Accesses a component index `>= vec_len` (e.g., `z` on `Vec2` or `w` on `Vec3`).
    OutOfBounds(char),
    /// Uses only valid swizzle letters from one set, but has more than 4 components.
    TooLong,
    /// Not a swizzle identifier.
    NotSwizzle,
}

/// Parses `field` as a read-only vector swizzle on a `vec_len`-component `std.gpu` vector.
/// Single-component accesses that are real struct fields (`x`, `y`, `z`, `w`) are matched
/// before calling this function; a single out-of-bounds `xyzw` letter (such as `z` on `Vec2`
/// or `w` on `Vec3`) reports `OutOfBounds`.
pub(super) fn parse_vec_swizzle(vec_len: usize, field: &str) -> SwizzleParse {
    if field.is_empty() {
        return SwizzleParse::NotSwizzle;
    }
    let mut has_xyzw = false;
    let mut has_rgba = false;
    for ch in field.chars() {
        match ch {
            'x' | 'y' | 'z' | 'w' => has_xyzw = true,
            'r' | 'g' | 'b' | 'a' => has_rgba = true,
            _ => return SwizzleParse::NotSwizzle,
        }
    }
    if field.len() == 1 {
        let ch = field.chars().next().expect("non-empty");
        if has_xyzw {
            let idx = match ch {
                'x' => 0,
                'y' => 1,
                'z' => 2,
                'w' => 3,
                _ => unreachable!(),
            };
            if idx >= vec_len {
                return SwizzleParse::OutOfBounds(ch);
            }
        }
        return SwizzleParse::NotSwizzle;
    }
    if has_xyzw && has_rgba {
        return SwizzleParse::Mixed;
    }
    if field.len() > 4 {
        return SwizzleParse::TooLong;
    }
    let mut indices = Vec::with_capacity(field.len());
    for ch in field.chars() {
        let idx: u8 = match ch {
            'x' | 'r' => 0,
            'y' | 'g' => 1,
            'z' | 'b' => 2,
            'w' | 'a' => 3,
            _ => unreachable!(),
        };
        if usize::from(idx) >= vec_len {
            return SwizzleParse::OutOfBounds(ch);
        }
        indices.push(idx);
    }
    SwizzleParse::Valid(indices)
}

impl<'a> Defs<'a> {
    /// Whether proof verification (`arith` / kernel) inside bodies at `pos` is
    /// skipped because `pos` is in an embedded `std/` module or in an already
    /// verified body of a cache-hit user module.
    #[inline]
    pub(super) fn skip_proofs(&self, pos: Pos) -> bool {
        if crate::values::grew() {
            return true;
        }
        if of_std(pos) && self.skip_std_proofs.contains(&module_of(pos)) {
            return true;
        }
        if let Some(spans) = self.verified_spans.get(&module_of(pos))
            && spans.iter().any(|&(s, e)| pos >= s && pos <= e)
        {
            crate::cache::record_proof_skip();
            return true;
        }
        false
    }

    #[inline]
    fn is_code_type_name(&self, name: &str) -> bool {
        name == "Code" || self.code_type_names.contains(name)
    }

    /// The function the name written at `pos` is: what the module that wrote
    /// it calls it, found among the file's functions.
    #[inline]
    fn function(&self, pos: Pos, name: &str) -> Option<usize> {
        self.function_names.get_at(&self.resolution, pos, name)
    }

    /// The top-level value function `name` written at `pos` refers to when
    /// imported from another module (via `use mod (name)`, `use mod (orig as name)`,
    /// or qualified `mod.name`).
    pub(super) fn imported_top_value(&self, pos: Pos, name: &str) -> Option<usize> {
        let here = module_of(pos);
        if let Some((home, orig)) = self.resolution.import_of(here, name)
            && let Some(f) = self
                .function_names
                .get_in(home, &crate::parser::top_value_fn_name(orig))
        {
            return Some(f);
        }
        if let Some((home, member)) = self.resolution.qualified(name)
            && let Some(f) = self
                .function_names
                .get_in(home, &crate::parser::top_value_fn_name(member))
        {
            return Some(f);
        }
        None
    }

    /// The top-level value function `name` written at `pos` refers to, whether
    /// imported from another module or defined in `pos`'s own module.
    pub(super) fn top_value_at(&self, pos: Pos, name: &str) -> Option<usize> {
        if let Some(f) = self.imported_top_value(pos, name) {
            return Some(f);
        }
        self.function_names
            .get_in(module_of(pos), &crate::parser::top_value_fn_name(name))
    }

    /// Proven `(min, max)` integer bounds for top-level value function `f`.
    pub(super) fn top_value_bounds(&self, f: usize) -> Option<(i128, i128)> {
        self.top_value_bounds.get(&f).copied()
    }

    /// The signature of a function, with the types of the names its lambdas read
    /// that it defines, once they are found.
    fn signature_of(&self, f: &Function) -> Signature {
        let mut scope = self.scope(&f.generics, &f.needs);
        let copy_struct = f
            .result
            .as_ref()
            .and_then(|r| self.implicit_result(r, &scope));
        self.add_implicit(&mut scope, f.params.iter().map(|p| &p.ty), copy_struct);
        self.signature(f, scope)
    }

    /// The struct that holds what a lambda bound to a name, stored in a field,
    /// or returned reads, if the parser made one for it.
    pub(crate) fn env_of(&self, l: &Lambda) -> Option<usize> {
        self.env_at.get(&l.pos).copied()
    }

    /// The lambda that struct `s` holds the values of what it reads, and the
    /// types of its parameters and of its result, the result last, among the
    /// type parameters of the struct that stand for those of its function.
    pub(crate) fn env_lambda(&self, s: usize) -> Option<&(&'a Lambda, Vec<Ty>)> {
        self.env_lambdas.get(s)?.as_ref()
    }

    /// Whether struct `s` is an `env@call@` struct created for a lambda passed
    /// as a call argument.
    pub(crate) fn is_call_env(&self, s: usize) -> bool {
        self.file
            .structs
            .get(s)
            .is_some_and(|def| def.name.starts_with("env@call@"))
    }

    /// The types of the parameters and of the result of the lambda that a value
    /// of struct `s`, with the type arguments `args`, holds, if `s` is one that
    /// holds what a lambda reads.
    pub(crate) fn env_items(&self, s: usize, args: &[Ty]) -> Option<Vec<Ty>> {
        let (_, items) = self.env_lambda(s)?;
        let def = &self.file.structs[s];
        let own = def.generics.len() - def.fields.len();
        if items.iter().any(Ty::unknown)
            && let Some(resolved) = self.call_env_items.borrow().get(&s)
        {
            return Some(resolved.iter().map(|t| t.subst(&args[..own])).collect());
        }
        Some(items.iter().map(|t| t.subst(&args[..own])).collect())
    }

    /// Resolves a type alias `s` to its underlying `Ty`, with any of its own
    /// type parameters erased to `Ty::Unknown`.
    fn resolve_alias(&self, s: usize) -> Option<Ty> {
        let def = &self.file.structs[s];
        let named = def.alias.as_ref()?;
        if self.cyclic[s] {
            return None;
        }
        let inner = self.quietly(named, &self.scope(&def.generics, &[]));
        let unknowns = vec![Ty::Unknown; def.generics.len()];
        Some(inner.subst(&unknowns))
    }

    /// The struct the name written at `pos` is, following type aliases, with
    /// any type arguments fixed by the alias.
    fn struct_with_args_at(&self, pos: Pos, name: &str) -> Option<(usize, Option<Vec<Ty>>)> {
        let Item::Struct(s) = self.type_at(pos, name)? else {
            return None;
        };
        if self.file.structs[s].alias.is_none() {
            return Some((s, None));
        }
        match self.resolve_alias(s)? {
            Ty::Struct(target, args) => Some((target, Some(args))),
            _ => None,
        }
    }

    /// The struct the name written at `pos` is, as `function` finds a function,
    /// following type aliases that resolve to a struct.
    fn struct_at(&self, pos: Pos, name: &str) -> Option<usize> {
        self.struct_with_args_at(pos, name).map(|(s, _)| s)
    }

    /// The enum the name written at `pos` is, following type aliases, with any
    /// type arguments fixed by the alias.
    fn enum_with_args_at(&self, pos: Pos, name: &str) -> Option<(usize, Option<Vec<Ty>>)> {
        match self.type_at(pos, name)? {
            Item::Enum(e) => Some((e, None)),
            Item::Struct(s) if self.file.structs[s].alias.is_some() => {
                match self.resolve_alias(s)? {
                    Ty::Enum(target, args) => Some((target, Some(args))),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The enum the name written at `pos` is, following type aliases.
    fn enum_at(&self, pos: Pos, name: &str) -> Option<usize> {
        self.enum_with_args_at(pos, name).map(|(e, _)| e)
    }

    /// The trait the name written at `pos` is.
    fn trait_at(&self, pos: Pos, name: &str) -> Option<usize> {
        match self.type_at(pos, name) {
            Some(Item::Trait(k)) => Some(k),
            _ => None,
        }
    }

    /// The struct that the prelude defines under `name`.
    fn struct_prelude(&self, name: &str) -> Option<usize> {
        match self.types.get_prelude(name) {
            Some(Item::Struct(s)) => Some(s),
            _ => None,
        }
    }

    /// The enum that the prelude defines under `name`.
    fn enum_prelude(&self, name: &str) -> Option<usize> {
        match self.types.get_prelude(name) {
            Some(Item::Enum(e)) => Some(e),
            _ => None,
        }
    }

    /// The struct, enum, or trait that the module that wrote `name` at `pos`
    /// calls it.
    #[inline]
    fn type_at(&self, pos: Pos, name: &str) -> Option<Item> {
        self.types.get_at(&self.resolution, pos, name)
    }

    /// The functions of traits that the module that wrote `name` at `pos` can
    /// call without writing the trait before them.
    fn trait_fns_at<'n>(
        &'n self,
        pos: Pos,
        name: &'n str,
    ) -> impl Iterator<Item = (usize, usize)> + 'n {
        let qualified = self.resolution.qualified(name);
        let key = qualified.map_or(name, |(_, member)| member);
        self.trait_fns
            .get(key)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |&(k, _)| match qualified {
                Some((home, _)) => {
                    let t = &self.file.traits[k];
                    if of_prelude(t.pos) {
                        prelude_trait_module(&t.name).is_some_and(|module| {
                            self.resolution
                                .modules
                                .get(&home)
                                .is_some_and(|m| m.name == module)
                        })
                    } else {
                        module_of(t.pos) == home
                    }
                }
                None => trait_fn_visible(self.file, &self.resolution, pos, name, k),
            })
    }

    /// The single function of a trait that the module that wrote `name` at
    /// `pos` can call without writing the trait before it, if there is one.
    fn only_trait_fn(&self, pos: Pos, name: &str) -> Option<(usize, usize)> {
        let mut found = self.trait_fns_at(pos, name);
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }

    /// The prelude traits (excluding the compiler's internal numeric traits)
    /// that declare a function named `name`.
    fn prelude_trait_fns(&self, name: &str) -> Vec<(usize, usize)> {
        self.trait_fns
            .get(name)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&(k, _)| {
                let t = &self.file.traits[k];
                of_prelude(t.pos) && !matches!(t.name.as_str(), "Wrapping" | "Bits" | "Float")
            })
            .collect()
    }

    /// The number a bound of the range type `t` stands for where only the
    /// range of the bound is known: a number is itself, and a name is the
    /// least number of its parameter if it is the first bound of the range
    /// and the greatest if it is the end.
    fn bound_value(
        &self,
        bound: &Bound,
        first: bool,
        t: &Type,
        scope: &Scope,
        errors: &mut Vec<Error>,
    ) -> Option<i128> {
        let name = match bound {
            Bound::Number(n) => return Some(*n),
            // The size of a name is a `Nat`, whatever the name is.
            Bound::Size(_) => return Some(if first { 0 } else { u64::MAX as i128 }),
            Bound::Name(name) => name,
        };
        let params = self.bound_params.take();
        let found = params
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, t, _)| t.clone());
        let ty = found.map(|p| self.resolve(&p, scope, errors));
        *self.bound_params.borrow_mut() = params;
        match ty {
            Some(Ty::Int(int)) => Some(if first { int.min() } else { int.max() }),
            Some(Ty::Unknown) | None => None,
            Some(_) => {
                errors.push(Error::new(
                    t.pos,
                    format!("`{name}` is not a whole number, and a bound is one"),
                ));
                None
            }
        }
    }

    /// Resolves a named array dimension `[name]T` against either the local
    /// bindings of a function body (`body_dims`) or the parameters of the
    /// enclosing function signature (`bound_params`), refusing `mut` names and
    /// non-`Nat` types.
    fn resolve_array_dim(
        &self,
        name: &str,
        pos: Pos,
        scope: &Scope,
        errors: &mut Vec<Error>,
    ) -> Option<DynDim> {
        let locals = self.body_dims.take();
        if let Some(ref locals) = locals {
            let found = locals
                .iter()
                .rfind(|(n, _, _)| n == name)
                .map(|(_, ty, is_mut)| (ty.clone(), *is_mut));
            *self.body_dims.borrow_mut() = Some(locals.clone());
            return match found {
                None => {
                    errors.push(
                        Error::new(
                            pos,
                            format!(
                                "there is no name `{name}` defined before this, and an array size is one"
                            ),
                        )
                        .with_fix("write the size as a number, or bind an immutable `Nat` name first"),
                    );
                    None
                }
                Some((_, true)) => {
                    errors.push(
                        Error::new(
                            pos,
                            format!(
                                "`{name}` is a `mut`, which can change, so it cannot be an array size"
                            ),
                        )
                        .with_fix("bind its value to an immutable name with `=`, and use that name"),
                    );
                    None
                }
                Some((Ty::Int(int), false)) => {
                    if int.min() < 0 {
                        errors.push(Error::new(
                            pos,
                            format!("`{name}` may be negative, and an array size is a `Nat`"),
                        ));
                        None
                    } else if int.min() == int.max() {
                        Some(DynDim::Const(int.min() as u64))
                    } else {
                        Some(DynDim::Var(name.to_string()))
                    }
                }
                Some((Ty::Unknown, false)) => None,
                Some((_, false)) => {
                    errors.push(Error::new(
                        pos,
                        format!("`{name}` is not a `Nat`, and an array size is one"),
                    ));
                    None
                }
            };
        }
        *self.body_dims.borrow_mut() = locals;
        let params = self.bound_params.take();
        let found = params
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, t, is_mut)| (t.clone(), *is_mut));
        let resolved = found.map(|(p, is_mut)| {
            let ty = if !p.sizes.is_empty() {
                Ty::Array(vec![Ty::Unknown], 0)
            } else {
                self.resolve(&p, scope, errors)
            };
            (ty, is_mut)
        });
        *self.bound_params.borrow_mut() = params;
        match resolved {
            None => {
                errors.push(
                    Error::new(
                        pos,
                        format!(
                            "there is no name `{name}` defined before this, and an array size is one"
                        ),
                    )
                    .with_fix("write the size as a number, or pass an immutable `Nat` parameter first"),
                );
                None
            }
            Some((_, true)) => {
                errors.push(
                    Error::new(
                        pos,
                        format!(
                            "`{name}` is a `mut`, which can change, so it cannot be an array size"
                        ),
                    )
                    .with_fix("pass it as an immutable parameter instead"),
                );
                None
            }
            Some((Ty::Int(int), false)) => {
                if int.min() < 0 {
                    errors.push(Error::new(
                        pos,
                        format!("`{name}` may be negative, and an array size is a `Nat`"),
                    ));
                    None
                } else if int.min() == int.max() {
                    Some(DynDim::Const(int.min() as u64))
                } else {
                    Some(DynDim::Var(name.to_string()))
                }
            }
            Some((Ty::Unknown, false)) => None,
            Some((_, false)) => {
                errors.push(Error::new(
                    pos,
                    format!("`{name}` is not a `Nat`, and an array size is one"),
                ));
                None
            }
        }
    }

    /// The type a type written in the source stands for, among the type
    /// parameters of `scope`. Mistakes go in `errors`.
    fn resolve(&self, t: &Type, scope: &Scope, errors: &mut Vec<Error>) -> Ty {
        let base = self.resolve_inner(t, scope, errors);
        let Some(uexpr) = &t.unit else {
            return base;
        };
        if base.unknown() {
            return Ty::Unknown;
        }
        let Some(dim) = eval_type_unit(
            uexpr,
            &self.resolved_units,
            &self.unit_names,
            &self.resolution,
            errors,
        ) else {
            return Ty::Unknown;
        };
        match base {
            Ty::Int(_) | Ty::Float(_) => Ty::with_dim(base, dim),
            Ty::Unit(inner, existing) => Ty::with_dim(*inner, existing.mul(&dim)),
            other => {
                let got = self.describe(&other, scope);
                errors.push(Error::new(
                    uexpr.pos(),
                    format!("units apply only to numeric types, and this is {got}"),
                ));
                Ty::Unknown
            }
        }
    }

    fn resolve_inner(&self, t: &Type, scope: &Scope, errors: &mut Vec<Error>) -> Ty {
        let name = t.name.as_str();
        if t.unbuilt() || (name.contains('@') && self.refused_qualified.contains(&t.pos)) {
            return Ty::Unknown;
        }
        // A statement is a type a proof is a value of, and a proof is erased.
        if t.statement.is_some() {
            return Ty::Proof;
        }
        if let Some((first, end)) = &t.range {
            let (Some(min), Some(end)) = (
                self.bound_value(first, true, t, scope, errors),
                self.bound_value(end, false, t, scope, errors),
            ) else {
                return Ty::Unknown;
            };
            // A range that no number is in is of the least bound.
            return match Int::between(min, (end - 1).max(min - 1)) {
                Some(int) => Ty::Int(int),
                None => {
                    errors.push(Error::new(
                        t.pos,
                        format!(
                            "`{}` needs more than 64 bits, which is not built yet",
                            t.written()
                        ),
                    ));
                    Ty::Unknown
                }
            };
        }
        if !t.sizes.is_empty() {
            let element = match self.resolve(&t.args[0], scope, errors) {
                Ty::Unknown => return Ty::Unknown,
                Ty::Fn(_) | Ty::Nothing => {
                    errors.push(Error::unsupported(
                        t.pos,
                        "an array of functions or of `()`",
                    ));
                    return Ty::Unknown;
                }
                element => element,
            };
            let mut dims = Vec::with_capacity(t.sizes.len());
            let mut has_var = false;
            for size in &t.sizes {
                match size {
                    crate::parser::ArraySize::Const(n) => dims.push(DynDim::Const(*n)),
                    crate::parser::ArraySize::Var(dim_name) => {
                        let Some(dim) = self.resolve_array_dim(dim_name, t.pos, scope, errors)
                        else {
                            return Ty::Unknown;
                        };
                        if matches!(dim, DynDim::Var(_)) {
                            has_var = true;
                        }
                        dims.push(dim);
                    }
                }
            }
            if !has_var {
                let consts: Vec<u64> = dims
                    .into_iter()
                    .map(|d| match d {
                        DynDim::Const(n) => n,
                        DynDim::Var(_) => unreachable!(),
                    })
                    .collect();
                return match consts[..] {
                    [length] => Ty::Array(vec![element], length),
                    _ => Ty::Matrix(vec![element], consts),
                };
            }
            return Ty::DynArray(vec![element], dims);
        }
        if name.is_empty() {
            let items: Vec<Ty> = (t.args.iter())
                .map(|a| self.resolve(a, scope, errors))
                .collect();
            return if t.function {
                Ty::func(items)
            } else {
                Ty::tuple(items)
            };
        }
        let no_args = |what: &str, errors: &mut Vec<Error>| {
            if !t.args.is_empty() {
                errors.push(Error::new(
                    t.args[0].pos,
                    format!("{what} `{name}` takes no type arguments"),
                ));
            }
        };
        if let Some(p) = scope.names.iter().position(|n| n == name) {
            no_args("the type parameter", errors);
            return if t.args.is_empty() {
                Ty::Param(p)
            } else {
                Ty::Unknown
            };
        }
        if let Some((_, ty)) = scope.aliases.iter().find(|(n, _)| n == name) {
            no_args("the type", errors);
            return if t.args.is_empty() {
                ty.clone()
            } else {
                Ty::Unknown
            };
        }
        let named = self.type_at(t.pos, name);
        if let Some(Item::Struct(s)) = named {
            let args: Vec<Ty> = t
                .args
                .iter()
                .map(|a| self.resolve(a, scope, errors))
                .collect();
            let Some(args) = self.arguments_of(
                &self.file.structs[s].generics,
                args,
                written_name(name),
                t,
                errors,
            ) else {
                return Ty::Unknown;
            };
            // An alias is the type it names, with its arguments in place of its
            // type parameters.
            if let Some(named) = &self.file.structs[s].alias {
                if self.cyclic[s] {
                    return Ty::Unknown;
                }
                let inner = self.quietly(named, &self.scope(&self.file.structs[s].generics, &[]));
                return inner.subst(&args);
            }
            let mut args = args;
            let held = self.implicit[s];
            if held > 0 {
                let Some(&first) = scope.implicit_at.get(&t.pos) else {
                    errors.push(Error::unsupported(
                        t.pos,
                        &format!(
                            "`{}`, which holds a function, written anywhere but in a parameter's type, a field's type, or an `impl`",
                            written_name(name)
                        ),
                    ));
                    return Ty::Unknown;
                };
                args.extend((first..first + held).map(Ty::Param));
            }
            return if self.cyclic[s] {
                Ty::Unknown
            } else {
                Ty::structure(s, args)
            };
        }
        if let Some(Item::Enum(e)) = named {
            let args: Vec<Ty> = t
                .args
                .iter()
                .map(|a| self.resolve(a, scope, errors))
                .collect();
            let Some(args) = self.arguments_of(
                &self.file.enums[e].generics,
                args,
                written_name(name),
                t,
                errors,
            ) else {
                return Ty::Unknown;
            };
            return if self.cyclic_enums[e] {
                Ty::Unknown
            } else {
                Ty::enumeration(e, args)
            };
        }
        if name == "List" {
            if t.args.len() != 1 {
                errors.push(Error::new(
                    t.pos,
                    format!(
                        "`List` takes one type argument, and this gives {}",
                        t.args.len()
                    ),
                ));
                return Ty::Unknown;
            }
            return match self.resolve(&t.args[0], scope, errors) {
                Ty::Unknown => Ty::Unknown,
                Ty::Fn(_) | Ty::Nothing => {
                    errors.push(Error::unsupported(t.pos, "a list of functions or of `()`"));
                    Ty::Unknown
                }
                element => Ty::list(element),
            };
        }
        if name == "Slice" && !matches!(named, Some(Item::Struct(_))) {
            if t.args.len() != 1 {
                errors.push(Error::new(
                    t.pos,
                    format!(
                        "`Slice` takes one type argument, and this gives {}",
                        t.args.len()
                    ),
                ));
                return Ty::Unknown;
            }
            return match self.resolve(&t.args[0], scope, errors) {
                Ty::Unknown => Ty::Unknown,
                Ty::Fn(_) | Ty::Nothing => {
                    errors.push(Error::unsupported(t.pos, "a slice of functions or of `()`"));
                    Ty::Unknown
                }
                element => Ty::slice(element),
            };
        }
        if let Some(float) = Float::named(name) {
            no_args("the type", errors);
            return if t.args.is_empty() {
                Ty::Float(float)
            } else {
                Ty::Unknown
            };
        }
        if name == TEXT || Int::named(name).is_some() {
            no_args("the type", errors);
            if !of_prelude(t.pos)
                && !of_std(t.pos)
                && !(self.refused.iter()).any(|(from, to)| (*from..=*to).contains(&t.pos))
            {
                self.spell(name);
            }
            return match (t.args.is_empty(), Int::named(name)) {
                (false, _) => Ty::Unknown,
                (_, Some(int)) => Ty::Int(int),
                (_, None) => Ty::Text,
            };
        }
        // The name of a function, where a type is expected, is the type whose
        // one value it is.
        if t.args.is_empty()
            && let Some(f) = self.function(t.pos, name)
        {
            return Ty::Named(f);
        }
        errors.push(if self.trait_at(t.pos, name).is_some() {
            Error::new(
                t.pos,
                format!("`{}` is a trait, which is not a type", written_name(name)),
            )
        } else if !name.contains('@')
            && let Some((module, _)) = name.split_once('.')
        {
            Error::new(t.pos, format!("`{module}` is not an imported module"))
                .with_fix("to write a name after a module, import the module with `use`")
        } else if TYPES_NOT_BUILT.contains(&name) {
            Error::unsupported(t.pos, &format!("the type `{name}`"))
        } else {
            Error::new(
                t.pos,
                format!("there is no type named `{}`", written_name(name)),
            )
        });
        Ty::Unknown
    }

    /// The fields of a struct that hold data, by their places: those that are
    /// not a proof, which is erased and is in no value.
    fn data_fields(&self, s: usize) -> Vec<usize> {
        (0..self.file.structs[s].fields.len())
            .filter(|&i| !self.is_proof_ty(&self.fields[s][i]))
            .collect()
    }

    /// The types of the data fields of a struct, among the types it is given.
    fn data_types(&self, s: usize, args: &[Ty]) -> Vec<Ty> {
        (self.data_fields(s).into_iter())
            .map(|i| self.fields[s][i].subst(args))
            .collect()
    }

    /// The prelude's `bool`.
    fn bool_ty(&self) -> Ty {
        Ty::Enum(self.boolean, Vec::new())
    }

    /// Whether the type is the prelude's `Result`, whose failure must not be
    /// dropped.
    fn is_result(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Enum(e, _) => *e == self.result,
            _ => false,
        }
    }

    /// The types of a type's parameters, given the arguments written for
    /// it: the defaults of the parameters left out are the rest. A count
    /// the type does not take is reported, and gives `None`.
    fn arguments_of(
        &self,
        generics: &[Generic],
        mut args: Vec<Ty>,
        name: &str,
        t: &Type,
        errors: &mut Vec<Error>,
    ) -> Option<Vec<Ty>> {
        // The functions a struct holds are not written.
        let generics = &generics[..generics
            .iter()
            .take_while(|g| !g.name.contains('@'))
            .count()];
        let wanted = generics.len();
        let needed = generics.iter().filter(|g| g.default.is_none()).count();
        if args.len() < needed || args.len() > wanted {
            let takes = if needed == wanted {
                count(wanted, "type argument")
            } else {
                format!("{needed} to {}", count(wanted, "type argument"))
            };
            errors.push(Error::new(
                t.pos,
                format!("`{name}` takes {takes}, and this gives {}", args.len()),
            ));
            return None;
        }
        self.fill_defaults(generics, &mut args);
        Some(args)
    }

    /// Adds the type of each parameter of `generics` that `args` does not
    /// reach, from its default, with the parameters before it as `args` has
    /// them.
    fn fill_defaults(&self, generics: &[Generic], args: &mut Vec<Ty>) {
        if args.len() >= generics.len() {
            return;
        }
        let depth = self.default_depth.get();
        let scope = self.scope(generics, &[]);
        for g in &generics[args.len()..] {
            let ty = match &g.default {
                Some(d) if depth < 8 => {
                    self.default_depth.set(depth + 1);
                    let ty = self.quietly(d, &scope);
                    self.default_depth.set(depth);
                    let mut known = args.clone();
                    known.resize(generics.len(), Ty::Unknown);
                    ty.subst(&known)
                }
                _ => Ty::Unknown,
            };
            args.push(ty);
        }
    }

    /// Notes how the program wrote a whole number type, when it is one of the
    /// two that have two names and the program has not written either yet.
    fn spell(&self, name: &str) {
        let mut spelled = self.spelled.get();
        match name {
            "Int" | "i64" => spelled.int.get_or_insert(name == "Int"),
            "Byte" | "u8" => spelled.byte.get_or_insert(name == "Byte"),
            "Nat" | "u64" => spelled.nat.get_or_insert(name == "Nat"),
            "Pos" => spelled.pos.get_or_insert(true),
            _ => return,
        };
        self.spelled.set(spelled);
    }

    /// How a whole number type is written in an error: `Int` and `Byte` where
    /// the program wrote those names first, and the name of the type
    /// otherwise.
    fn spelling(&self, int: Int) -> String {
        let spelled = self.spelled.get();
        match int {
            Int::I64 if spelled.int == Some(true) => "Int".to_string(),
            Int::U8 if spelled.byte == Some(true) => "Byte".to_string(),
            Int::U64 if spelled.nat == Some(true) => "Nat".to_string(),
            Int::POS if spelled.pos == Some(true) => "Pos".to_string(),
            _ => int.name(),
        }
    }

    /// The type, with nothing reported.
    fn quietly(&self, t: &Type, scope: &Scope) -> Ty {
        self.resolve(t, scope, &mut Vec::new())
    }

    /// Whether the name written at `pos` is that of a type, other than a type
    /// parameter.
    fn is_type(&self, pos: Pos, name: &str) -> bool {
        matches!(
            self.type_at(pos, name),
            Some(Item::Struct(_) | Item::Enum(_))
        ) || name == TEXT
            || name == "Slice"
            || Int::named(name).is_some()
            || TYPES_NOT_BUILT.contains(&name)
    }

    /// The name of a struct or an enum.
    fn type_name(&self, ty: &Ty) -> &'a str {
        match ty {
            Ty::Struct(s, _) => &self.file.structs[*s].name,
            Ty::Enum(e, _) => &self.file.enums[*e].name,
            _ => unreachable!("a struct or an enum"),
        }
    }

    /// The place of the case named `name` of enum `e`, if it has one.
    fn case_of(&self, e: usize, name: &str) -> Option<usize> {
        self.file.enums[e].cases.iter().position(|c| c.name == name)
    }

    /// The enum and its fixed alias type arguments, if the expression names a
    /// case in full, as in `Pet.none`, where `names` are the names defined.
    fn qualified_case(
        &self,
        of: &Expr,
        names: &[(String, Ty)],
    ) -> Option<(usize, Option<Vec<Ty>>)> {
        let Expr::Name { name, pos } = of else {
            return None;
        };
        if names.iter().any(|(n, _)| n == name) {
            return None;
        }
        self.enum_with_args_at(*pos, name)
    }

    /// Merges fixed type arguments from a struct alias with an outer `want`.
    fn merge_struct_want(s: usize, alias_args: Option<Vec<Ty>>, want: &Want) -> Option<Want> {
        let args = alias_args?;
        let merged = match want {
            Want::Ty(Ty::Struct(t, outer)) if *t == s && outer.len() == args.len() => args
                .into_iter()
                .zip(outer)
                .map(|(a, o)| if a.unknown() { o.clone() } else { a })
                .collect(),
            _ => args,
        };
        Some(Want::Ty(Ty::Struct(s, merged)))
    }

    /// Merges fixed type arguments from an enum alias with an outer `want`.
    fn merge_enum_want(e: usize, alias_args: Option<Vec<Ty>>, want: &Want) -> Option<Want> {
        let args = alias_args?;
        let merged = match want {
            Want::Ty(Ty::Enum(f, outer)) if *f == e && outer.len() == args.len() => args
                .into_iter()
                .zip(outer)
                .map(|(a, o)| if a.unknown() { o.clone() } else { a })
                .collect(),
            _ => args,
        };
        Some(Want::Ty(Ty::Enum(e, merged)))
    }

    /// A function's signature among the type parameters of `scope`.
    fn signature(&self, f: &Function, scope: Scope) -> Signature {
        *self.bound_params.borrow_mut() = (f.params.iter())
            .map(|p| (p.name.clone(), p.ty.clone(), p.mutable))
            .collect();
        let signature = self.signature_read(f, scope);
        self.bound_params.borrow_mut().clear();
        signature
    }

    /// The parameters of trait `k` whose default is an earlier parameter, each
    /// with the one it defaults to, as `B = A` of `Eq` does.
    fn defaulted(&self, k: usize) -> Vec<(usize, usize)> {
        let generics = &self.file.traits[k].generics;
        (generics.iter().enumerate())
            .filter_map(|(i, g)| {
                if self.outs[k][i] {
                    return None;
                }
                let d = g.default.as_ref()?;
                let j = generics.iter().position(|other| other.name == d.name)?;
                (j < i).then_some((i, j))
            })
            .collect()
    }

    /// Runs `check` with errors saying `ty` as `written`, the way the place that
    /// needs it writes it, when the file has an alias.
    fn writing<R>(&self, ty: &Ty, written: Option<String>, check: impl FnOnce() -> R) -> R {
        let Some(written) = written.filter(|_| self.has_alias) else {
            return check();
        };
        let saved = self.written_here.replace(Some((ty.clone(), written)));
        let result = check();
        self.written_here.replace(saved);
        result
    }

    fn signature_read(&self, f: &Function, scope: Scope) -> Signature {
        Signature {
            written: (f.params.iter())
                .map(|p| self.has_alias.then(|| written_type(&p.ty)))
                .collect(),
            params: (f.params.iter())
                .map(|p| (p.name.clone(), self.quietly(&p.ty, &scope)))
                .collect(),
            defaults: f.params.iter().map(|p| p.default.is_some()).collect(),
            proofs: f.params.iter().map(|p| p.ty.statement.is_some()).collect(),
            mutable: f.params.iter().map(|p| p.mutable).collect(),
            named_from: Some(
                (f.params.iter())
                    .position(|p| p.by_name)
                    .unwrap_or(f.params.len()),
            ),
            param_defaults: (f.generics.iter())
                .map(|g| g.default.as_ref().map(|d| self.quietly(d, &scope)))
                .collect(),
            gives: match &f.result {
                Some(t) if t.function => match self.returned_function(f, &scope) {
                    Some(held) => held,
                    // A function that is a parameter gives the function it is given.
                    None if self.returned_parameter(f, &scope).is_some() => self.quietly(t, &scope),
                    None => Ty::Unknown,
                },
                Some(t) if self.implicit_result(t, &scope).is_some() => {
                    let u = self.implicit_result(t, &scope).expect("checked");
                    (self.returned_struct(f, t, u, &scope).map(|(t, _)| t)).unwrap_or(Ty::Unknown)
                }
                Some(t) => self.quietly(t, &scope),
                None if crate::parser::value_name(&f.name).is_some() => Ty::Unknown,
                None => Ty::Nothing,
            },
            gives_param: match &f.result {
                Some(t) if t.function && self.returned_function(f, &scope).is_none() => {
                    self.returned_parameter(f, &scope)
                }
                _ => None,
            },
            gives_held: match &f.result {
                Some(t) => match self.implicit_result(t, &scope) {
                    Some(u) => self
                        .returned_struct(f, t, u, &scope)
                        .map(|(_, from)| from)
                        .unwrap_or_default(),
                    None => Vec::new(),
                },
                None => Vec::new(),
            },
            effects: {
                let mut built: Vec<Effect> = Vec::new();
                for e in self.resolve_effects(&f.effects) {
                    if (e.declared().is_some() || BUILT.contains(&e.written(self.file)))
                        && !built.contains(&e)
                    {
                        built.push(e);
                    }
                }
                built
            },
            // Few parameters are functions that carry an effect, and a function
            // with none has no list to make.
            fn_effects: if f.params.iter().any(|p| !p.effects.is_empty()) {
                (f.params.iter())
                    .map(|p| self.resolve_effects(&p.effects))
                    .collect()
            } else {
                Vec::new()
            },
            scope,
        }
    }

    /// The function with a name that `f` gives, when its result is a function
    /// type: the one that each end of its body gives, which is the same in each
    /// block of an `if` or a `match` that ends it. Nothing when that is not one
    /// function, as which function it is would depend on what the program does.
    pub(crate) fn returned_function(&self, f: &Function, scope: &Scope) -> Option<Ty> {
        match self.ends_of(f, scope)?.as_slice() {
            [Holds::Func(t @ (Ty::Named(_) | Ty::Struct(..))), rest @ ..]
                if rest.iter().all(|h| *h == Holds::Func(t.clone())) =>
            {
                Some(t.clone())
            }
            _ => None,
        }
    }

    /// The parameter of a function type that `f` gives, when each end of its
    /// body is that parameter (directly, via a local binding, or through a call
    /// to another function that returns its function parameter).
    pub(crate) fn returned_parameter(&self, f: &Function, scope: &Scope) -> Option<usize> {
        match self.ends_of(f, scope)?.as_slice() {
            [Holds::Func(t), rest @ ..]
                if slot_param(t).is_some() && rest.iter().all(|h| *h == Holds::Func(t.clone())) =>
            {
                slot_param(t)
            }
            _ => None,
        }
    }

    /// What each end of the body of `f` gives, among what is known of the
    /// functions it holds.
    fn ends_of(&self, f: &Function, scope: &Scope) -> Option<Vec<Holds>> {
        self.ends(&f.body, &mut Vec::new(), Some((f, scope)), 0)
    }

    /// What each end of a block gives, when each is a function with a name, a
    /// struct built of them, or a name bound to one of those, in `known`.
    /// `own` is the function the block is the body of, when its parameters are
    /// read from their types, and not from `known`.
    fn ends(
        &self,
        body: &[Stmt],
        known: &mut Vec<(String, Holds)>,
        own: Option<(&Function, &Scope)>,
        depth: usize,
    ) -> Option<Vec<Holds>> {
        let before = known.len();
        let mut found = Vec::new();
        for (i, stmt) in body.iter().enumerate() {
            let last = i + 1 == body.len();
            match stmt {
                Stmt::Define { name, value, .. } if !last => {
                    if let Some(h) = self.holds(value, known, own, depth) {
                        known.push((name.clone(), h));
                    }
                }
                Stmt::Expr(Expr::Match(m)) if last => {
                    for arm in &m.arms {
                        found.extend(self.ends(&arm.body, known, own, depth)?);
                    }
                }
                Stmt::Expr(e) if last => found.push(self.holds(e, known, own, depth)?),
                _ => {}
            }
        }
        known.truncate(before);
        (!found.is_empty()).then_some(found)
    }

    /// The functions an expression holds, when it is a function with a name, a
    /// construction of a struct that holds functions from such, a name bound to
    /// one, a parameter of a struct type, or a call of a function that gives
    /// one of these.
    fn holds(
        &self,
        e: &Expr,
        known: &[(String, Holds)],
        own: Option<(&Function, &Scope)>,
        depth: usize,
    ) -> Option<Holds> {
        match e {
            Expr::Name { name, pos } => {
                if let Some((_, h)) = known.iter().rfind(|(n, _)| n == name) {
                    return Some(h.clone());
                }
                if let Some((f, scope)) = own
                    && let Some(at) = f.params.iter().position(|p| &p.name == name)
                {
                    let p = &f.params[at];
                    // A function that is a parameter is the function of the argument.
                    if p.ty.function {
                        return Some(Holds::Func(param_slot(at)));
                    }
                    return match self.quietly(&p.ty, scope) {
                        Ty::Struct(u, args) if self.implicit[u] > 0 => {
                            let at = args.len() - self.implicit[u];
                            Some(Holds::Struct(u, args[at..].to_vec()))
                        }
                        _ => None,
                    };
                }
                Some(Holds::Func(Ty::Named(self.function(*pos, name)?)))
            }
            // A lambda that reads names holds the values of those of them that are
            // parameters, whose types are written, which a function that gives it
            // is known by before its body is checked. A lambda that is bound holds
            // what is lent as it is, so only one that reads what is copied is given.
            Expr::Lambda(l) => {
                let s = self.env_of(l)?;
                let (f, scope) = own?;
                let def = &self.file.structs[s];
                let mut args: Vec<Ty> = (0..def.generics.len() - def.fields.len())
                    .map(Ty::Param)
                    .collect();
                for (i, field) in def.fields.iter().enumerate() {
                    let ty = match f.params.iter().find(|p| p.name == field.name) {
                        // What is lent is not given, as a value that is lent is not
                        // returned, unless the function takes it.
                        Some(p)
                            if p.take
                                || ownership::copies(self, scope, &self.quietly(&p.ty, scope)) =>
                        {
                            self.quietly(&p.ty, scope)
                        }
                        Some(_) => return None,
                        // The type the body gives a name it defines, once found.
                        None => self.env_types.get(&s)?.get(i)?.clone(),
                    };
                    if ty.holds_fn() || ty.unknown() {
                        return None;
                    }
                    args.push(ty);
                }
                Some(Holds::Func(Ty::Struct(s, args)))
            }
            Expr::Call(call) if call.qualifier.is_none() && call.through.is_none() => {
                if let Some(u) = self.struct_at(call.name_pos, &call.callee) {
                    return self.built_holds(call, u, known, own, depth);
                }
                let g = self.function(call.name_pos, &call.callee)?;
                if depth >= 4 {
                    return None;
                }
                let def = &self.file.functions[g];
                let mut inner = Vec::new();
                let places = params_of(
                    &def.params
                        .iter()
                        .map(|p| (p.name.clone(), Ty::Unknown))
                        .collect::<Vec<_>>(),
                    (def.params.iter())
                        .position(|p| p.by_name)
                        .unwrap_or(def.params.len()),
                    &call.args,
                )?;
                for (a, &p) in places.iter().enumerate() {
                    if let Some(h) = self.holds(&call.args[a].value, known, own, depth) {
                        inner.push((def.params[p].name.clone(), h));
                    }
                }
                match self
                    .ends(&def.body, &mut inner, None, depth + 1)?
                    .as_slice()
                {
                    [first, rest @ ..] if rest.iter().all(|h| h == first) => Some(first.clone()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The functions a construction of struct `u` holds: those of its fields
    /// of a function type, and then those of the structs its fields hold.
    fn built_holds(
        &self,
        call: &Call,
        u: usize,
        known: &[(String, Holds)],
        own: Option<(&Function, &Scope)>,
        depth: usize,
    ) -> Option<Holds> {
        let def = &self.file.structs[u];
        let places = params_of(
            &def.fields
                .iter()
                .map(|d| (d.name.clone(), Ty::Unknown))
                .collect::<Vec<_>>(),
            def.fields.len(),
            &call.args,
        )?;
        let value_of = |field: usize| {
            let a = places.iter().position(|&p| p == field)?;
            self.holds(&call.args[a].value, known, own, depth)
        };
        let mut tail = Vec::new();
        for g in def
            .generics
            .iter()
            .filter(|g| g.name.ends_with("@function"))
        {
            let field = def
                .fields
                .iter()
                .position(|d| d.name == g.name.trim_end_matches("@function"))?;
            match value_of(field)? {
                Holds::Func(t) => tail.push(t),
                Holds::Struct(..) => return None,
            }
        }
        for (field, d) in def.fields.iter().enumerate() {
            if d.function.is_some() {
                continue;
            }
            if !def.generics.iter().any(|g| g.name == d.ty.name)
                && matches!(self.type_at(d.ty.pos, &d.ty.name), Some(Item::Struct(v)) if self.implicit[v] > 0)
                && !d.ty.name.is_empty()
            {
                match value_of(field)? {
                    Holds::Struct(_, more) => tail.extend(more),
                    Holds::Func(_) => return None,
                }
            }
        }
        Some(Holds::Struct(u, tail))
    }

    /// The struct, among those that hold a function, that the type `t` written
    /// as a result names, when it is written with no more than its own type
    /// arguments.
    pub(crate) fn implicit_result(&self, t: &Type, scope: &Scope) -> Option<usize> {
        match self.type_at(t.pos, &t.name) {
            Some(Item::Struct(u))
                if !t.name.is_empty()
                    && !t.function
                    && !scope.names.contains(&t.name)
                    && self.implicit[u] > 0 =>
            {
                Some(u)
            }
            _ => None,
        }
    }

    /// The type of struct `u` that `f` gives, when its result is written as `t`
    /// naming `u`, which holds functions: the explicit type arguments of `t`
    /// followed by the functions that each end of the body holds, the same at
    /// each end.
    pub(crate) fn returned_struct(
        &self,
        f: &Function,
        t: &Type,
        u: usize,
        scope: &Scope,
    ) -> Option<(Ty, Vec<(usize, usize)>)> {
        let def = &self.file.structs[u];
        let explicit = def
            .generics
            .iter()
            .filter(|g| !g.name.contains('@'))
            .count();
        if t.args.len() != explicit {
            return None;
        }
        let mut full_args: Vec<Ty> = t.args.iter().map(|a| self.quietly(a, scope)).collect();
        match self.ends_of(f, scope)?.as_slice() {
            [Holds::Struct(v, tail), rest @ ..]
                if *v == u && rest.iter().all(|h| *h == Holds::Struct(u, tail.clone())) =>
            {
                // A function that a parameter is is the argument's at each call.
                let from: Vec<(usize, usize)> = (tail.iter().enumerate())
                    .filter_map(|(at, t)| slot_param(t).map(|i| (at, i)))
                    .collect();
                for t in tail {
                    if slot_param(t).is_some() {
                        full_args.push(Ty::Nothing);
                    } else {
                        full_args.push(t.clone());
                    }
                }
                Some((Ty::structure(u, full_args), from))
            }
            _ => None,
        }
    }

    /// The types of the parameters of function `f`, followed by the type it
    /// gives, as a function type holds them.
    fn function_items(&self, f: usize) -> Vec<Ty> {
        let sig = &self.signatures[f];
        let mut items: Vec<Ty> = sig.params.iter().map(|(_, t)| t.clone()).collect();
        items.push(sig.gives.clone());
        items
    }

    /// Whether a trait other than `Copy` and `Discard` bounds the type
    /// parameter `p` of `scope`.
    fn bounded(&self, scope: &Scope, p: usize) -> bool {
        scope.requires.iter().any(|r| {
            r.types.contains(&Ty::Param(p))
                && !matches!(self.file.traits[r.of].name.as_str(), "Copy" | "Discard")
        })
    }

    /// How a type is written, with the type parameters of `scope`.
    fn text(&self, ty: &Ty, scope: &Scope) -> String {
        if let Some((_, name)) = self.written_here.borrow().as_ref().filter(|(t, _)| t == ty) {
            return name.clone();
        }
        match ty {
            Ty::Text => TEXT.to_string(),
            Ty::Int(int) => self.spelling(*int).to_string(),
            Ty::Float(float) => float.written().to_string(),
            Ty::Unit(inner, dim) => {
                format!(
                    "{}<{}>",
                    self.text(inner, scope),
                    dim.format(&self.file.units)
                )
            }
            // A lambda that holds the values of what it reads is of the function
            // type it has, as no source writes the struct that holds them.
            Ty::Struct(s, args) if self.env_lambda(*s).is_some() => {
                let items = self.env_items(*s, args).expect("checked");
                let items: Vec<String> = items.iter().map(|t| self.text(t, scope)).collect();
                function_text(&items)
            }
            Ty::Struct(_, args) | Ty::Enum(_, args) => {
                let name = self.type_name(ty);
                if args.is_empty() {
                    name.to_string()
                } else {
                    let args: Vec<String> = args.iter().map(|t| self.text(t, scope)).collect();
                    format!("{name}[{}]", args.join(", "))
                }
            }
            Ty::Tuple(items) => {
                let items: Vec<String> = items.iter().map(|t| self.text(t, scope)).collect();
                format!("({})", items.join(", "))
            }
            Ty::List(items) => format!("List[{}]", self.text(&items[0], scope)),
            Ty::Slice(items) => format!("Slice[{}]", self.text(&items[0], scope)),
            Ty::Array(items, n) => format!("[{n}]{}", self.text(&items[0], scope)),
            Ty::Matrix(items, sizes) => {
                let sizes: Vec<String> = sizes.iter().map(u64::to_string).collect();
                format!("[{}]{}", sizes.join(", "), self.text(&items[0], scope))
            }
            Ty::DynArray(items, dims) => {
                let dims: Vec<String> = dims.iter().map(DynDim::written).collect();
                format!("[{}]{}", dims.join(", "), self.text(&items[0], scope))
            }
            Ty::Fn(items) => {
                let items: Vec<String> = items.iter().map(|t| self.text(t, scope)).collect();
                function_text(&items)
            }
            Ty::Param(p) => scope.names[*p].clone(),
            Ty::Named(f) => written_name(&self.file.functions[*f].name).to_string(),
            Ty::Nothing => "()".to_string(),
            Ty::Proof => "proof".to_string(),
            Ty::Unknown => "nothing".to_string(),
            Ty::Flex(_) => "number".to_string(),
        }
    }

    /// What a value of the type is, as an error describes it.
    fn describe(&self, ty: &Ty, scope: &Scope) -> String {
        match ty {
            Ty::Text => "text".to_string(),
            Ty::Nothing | Ty::Unknown => "nothing".to_string(),
            Ty::Proof => "a proof".to_string(),
            Ty::Struct(s, _) if self.env_lambda(*s).is_some() => {
                "a lambda that reads names of its function".to_string()
            }
            ty => format!("a `{}`", self.text(ty, scope)),
        }
    }

    /// What a value of `pattern` is, where the type parameters of `vars`
    /// that have a type in `sol` stand for it.
    fn describe_pattern(
        &self,
        pattern: &Ty,
        sol: &[Option<Ty>],
        vars: &Scope,
        scope: &Scope,
    ) -> String {
        fn text(defs: &Defs, t: &Ty, sol: &[Option<Ty>], vars: &Scope, scope: &Scope) -> String {
            match t {
                Ty::Param(i) => match &sol[*i] {
                    Some(t) => defs.text(t, scope),
                    None => vars.names[*i].clone(),
                },
                Ty::Tuple(items) => {
                    let items: Vec<String> = (items.iter())
                        .map(|a| text(defs, a, sol, vars, scope))
                        .collect();
                    format!("({})", items.join(", "))
                }
                Ty::Fn(items) => {
                    let items: Vec<String> = (items.iter())
                        .map(|a| text(defs, a, sol, vars, scope))
                        .collect();
                    function_text(&items)
                }
                Ty::Struct(_, args) | Ty::Enum(_, args) if !args.is_empty() => {
                    let args: Vec<String> = args
                        .iter()
                        .map(|a| text(defs, a, sol, vars, scope))
                        .collect();
                    format!("{}[{}]", defs.type_name(t), args.join(", "))
                }
                Ty::List(args) => format!("List[{}]", text(defs, &args[0], sol, vars, scope)),
                Ty::Slice(args) => format!("Slice[{}]", text(defs, &args[0], sol, vars, scope)),
                t => defs.text(t, scope),
            }
        }
        match pattern.solved(sol) {
            Ty::Text => "text".to_string(),
            Ty::Nothing => "nothing".to_string(),
            _ => format!("a `{}`", text(self, pattern, sol, vars, scope)),
        }
    }
}

/// A count of things, as a sentence gives it.
fn count(n: usize, thing: &str) -> String {
    if n == 1 {
        format!("1 {thing}")
    } else {
        format!("{n} {thing}s")
    }
}

/// A list of names, each in backticks, joined as a sentence joins them.
fn names(list: &[&str]) -> String {
    sentence(list.iter().map(|n| format!("`{n}`")).collect())
}

/// How a parameter is spoken of in an error: by its name, in backticks, or
/// by its place when it is written as a pattern and has no name of its own,
/// as the parser gives it one that holds an `@`.
fn param_words(name: &str, place: usize) -> String {
    const ORDINALS: [&str; 10] = [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth",
        "tenth",
    ];
    if !name.contains('@') {
        return format!("`{name}`");
    }
    match ORDINALS.get(place) {
        Some(ordinal) => format!("the {ordinal} parameter"),
        None => format!("parameter {}", place + 1),
    }
}

/// Parts of a sentence, joined as a sentence joins them.
fn sentence(quoted: Vec<String>) -> String {
    match quoted.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// A function type written from the text of its parameters and its result,
/// the result last: the result is left out when it is `()`.
fn function_text(items: &[String]) -> String {
    let (gives, params) = items.split_last().expect("a result");
    if gives == "()" {
        format!("fn({})", params.join(", "))
    } else {
        format!("fn({}) -> {gives}", params.join(", "))
    }
}

/// How a type is written in the source.
fn written_type(t: &Type) -> String {
    t.written()
}

/// A function's signature as it is written, with `effects` in place of
/// its list of effects.
fn written(f: &Function, effects: &[&str]) -> String {
    let generics: Vec<String> = (f.generics.iter())
        .map(|g| match &g.bound {
            Some(b) => format!("{}: {}", g.name, written_type(b)),
            None => g.name.clone(),
        })
        .collect();
    let params: Vec<String> = (f.params.iter())
        .map(|p| {
            let mutable = if p.mutable { "mut " } else { "" };
            let mut text = format!("{}: {mutable}{}", p.name, written_type(&p.ty));
            if !p.effects.is_empty() {
                let effects: Vec<&str> = p.effects.iter().map(|(e, _)| written_name(e)).collect();
                text.push_str(&format!(" <{}>", effects.join(", ")));
            }
            if let Some(value) = &p.default {
                text.push_str(&format!(" = {}", written_expr(value)));
            }
            text
        })
        .collect();
    let mut text = format!("fn {}", f.name);
    if !generics.is_empty() {
        text.push_str(&format!("[{}]", generics.join(", ")));
    }
    // The parameters given by name come after a `;`.
    let split = f
        .params
        .iter()
        .position(|p| p.by_name)
        .unwrap_or(params.len());
    let (by_position, by_name) = params.split_at(split);
    let mut list = by_position.join(", ");
    if !by_name.is_empty() {
        list.push_str("; ");
        list.push_str(&by_name.join(", "));
    }
    text.push_str(&format!("({list})"));
    // The result a function that changes its parameters is given when it is
    // lowered is not written, and what it gives besides them is.
    let result = match crate::parser::gives_back(f) {
        true => crate::parser::own_result(f),
        false => f.result.as_ref(),
    };
    if let Some(t) = result {
        text.push_str(&format!(" -> {}", written_type(t)));
    }
    if !effects.is_empty() {
        text.push_str(&format!(" <{}>", effects.join(", ")));
    }
    text
}

/// How a call is written in the source.
fn written_call(call: &Call) -> String {
    let args: Vec<String> = (call.args.iter())
        .filter(|a| !a.after)
        .map(|a| {
            if a.spread.is_some() {
                let take = if a.take.is_some() { "take " } else { "" };
                format!("..{take}{}", written_expr(&a.value))
            } else {
                match &a.name {
                    Some((name, _)) => format!("{name}: {}", written_expr(&a.value)),
                    None => written_expr(&a.value),
                }
            }
        })
        .collect();
    format!("{}({})", call.callee, args.join(", "))
}

/// How an expression is written in the source, with each text written with
/// an escape for every character that needs one.
fn written_expr(e: &Expr) -> String {
    written_with(&|_| None, e)
}

/// How `e` is written, where a name that `s` gives text for is written as it.
fn written_with(s: &dyn Fn(&str) -> Option<String>, e: &Expr) -> String {
    match e {
        Expr::Number { text, negative, .. } | Expr::Float { text, negative, .. } => {
            format!("{}{text}", if *negative { "-" } else { "" })
        }
        Expr::Text { text, .. } => {
            let mut out = String::from("\"");
            for c in String::from_utf8_lossy(text).chars() {
                match c {
                    '"' | '\\' | '{' | '}' => {
                        out.push('\\');
                        out.push(c);
                    }
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        Expr::Interp { parts, .. } => {
            let mut out = String::from("\"");
            for part in parts {
                match part {
                    Part::Text(text) => {
                        let quoted = written_with(
                            s,
                            &Expr::Text {
                                text: text.clone(),
                                pos: Pos::START,
                            },
                        );
                        out.push_str(&quoted[1..quoted.len() - 1]);
                    }
                    Part::Expr(e) => {
                        let Expr::Call(call) = e else {
                            unreachable!("the call of `Fmt.fmt`")
                        };
                        out.push_str(&format!("{{{}}}", written_with(s, &call.args[0].value)));
                    }
                }
            }
            out.push('"');
            out
        }
        Expr::Name { name, .. } => s(name).unwrap_or_else(|| name.clone()),
        // A read of a value at the top level is written as its name.
        Expr::Call(call) if let Some(name) = crate::parser::value_name(&call.callee) => {
            name.to_string()
        }
        Expr::Call(call) => {
            let args: Vec<String> = (call.args.iter())
                .filter(|a| !a.after)
                .map(|a| match &a.name {
                    Some((name, _)) => format!("{name}: {}", written_with(s, &a.value)),
                    None => written_with(s, &a.value),
                })
                .collect();
            let mut text = match &call.qualifier {
                Some((q, _)) => format!("{q}.{}({})", written_name(&call.callee), args.join(", ")),
                None => format!("{}({})", written_name(&call.callee), args.join(", ")),
            };
            for a in call.args.iter().filter(|a| a.after) {
                text.push_str(&format!(" {}", written_with(s, &a.value)));
            }
            text
        }
        Expr::Field { of, name, .. } => format!("{}.{name}", written_with(s, of)),
        Expr::Arith {
            op, left, right, ..
        } => {
            // An operand that groups looser than the operator, and a right
            // operand that groups as tightly, was in parentheses.
            let binds =
                |op: &ArithOp| matches!(op, ArithOp::Mul | ArithOp::Div | ArithOp::Rem) as u8;
            let side = |e: &Expr, right: bool| match e {
                Expr::Arith { op: inner, .. }
                    if binds(inner) < binds(op) || (right && binds(inner) == binds(op)) =>
                {
                    format!("({})", written_with(s, e))
                }
                _ => written_with(s, e),
            };
            format!(
                "{} {} {}",
                side(left, false),
                op.symbol(),
                side(right, true)
            )
        }
        Expr::Case { name, payload, .. } => match payload {
            Some(p) => format!(".{name}({})", written_with(s, p)),
            None => format!(".{name}"),
        },
        Expr::Match(m) => {
            // The side of `and` or `or` that runs only sometimes is what one
            // of the blocks gives.
            let side = |arm: usize| match m.arms[arm].body.as_slice() {
                [Stmt::Expr(e)] => written_with(s, e),
                _ => "...".to_string(),
            };
            match m.form {
                Form::Match => format!("match {} {{ ... }}", written_with(s, &m.of)),
                Form::If { .. } => format!("if {} {{ ... }}", written_with(s, &m.of)),
                Form::Not => format!("not ({})", written_with(s, &m.of)),
                Form::And => format!("({}) and ({})", written_with(s, &m.of), side(0)),
                Form::Or => format!("({}) or ({})", written_with(s, &m.of), side(1)),
                Form::Try => match &m.of {
                    Expr::Call(split) => format!("try {}", written_with(s, &split.args[0].value)),
                    of => format!("try {}", written_with(s, of)),
                },
                Form::Fallback => match &m.of {
                    Expr::Call(split) => {
                        format!(
                            "({}) ?? ({})",
                            written_with(s, &split.args[0].value),
                            side(1)
                        )
                    }
                    of => format!("({}) ?? ({})", written_with(s, of), side(1)),
                },
                Form::Is => format!("{} is ...", written_with(s, &m.of)),
            }
        }
        Expr::Tuple { items, .. } => {
            let items: Vec<String> = items.iter().map(written_expr).collect();
            format!("({})", items.join(", "))
        }
        Expr::List { items, .. } => {
            let items: Vec<String> = items.iter().map(|i| written_with(s, i)).collect();
            format!("[{}]", items.join(", "))
        }
        Expr::Index { of, index, pos } => {
            let at = match &**index {
                // `m[i, j]`, which reads a matrix, has its indices in its brackets.
                Expr::Tuple { items, pos: at } if at == pos => {
                    let items: Vec<String> = items.iter().map(|e| written_with(s, e)).collect();
                    items.join(", ")
                }
                index => written_with(s, index),
            };
            format!("{}[{at}]", written_with(s, of))
        }
        Expr::Slice { of, from, to, .. } => {
            let end = |e: &Option<Box<Expr>>| e.as_ref().map(|e| written_with(s, e));
            format!(
                "{}[{}..{}]",
                written_with(s, of),
                end(from).unwrap_or_default(),
                end(to).unwrap_or_default()
            )
        }
        Expr::Lambda(l) if l.params.is_empty() => "{ ... }".to_string(),
        Expr::Lambda(l) => {
            let params: Vec<&str> = l.params.iter().map(|(p, _)| p.as_str()).collect();
            format!("fn({}) {{ ... }}", params.join(", "))
        }
        Expr::Loop(l) => match (&l.range, &l.over) {
            (Some(r), _) => format!(
                "loop {} in {}..{} {{ ... }}",
                r.name,
                written_with(s, &r.from),
                written_with(s, &r.to)
            ),
            (None, Some(o)) if o.take.is_some() => {
                format!(
                    "loop {} in take {} {{ ... }}",
                    o.name,
                    written_with(s, &o.value)
                )
            }
            (None, Some(o)) => {
                format!("loop {} in {} {{ ... }}", o.name, written_with(s, &o.value))
            }
            (None, None) => match &l.decreases {
                Some(e) => format!("loop decreases {} {{ ... }}", written_with(s, e)),
                None => "loop { ... }".to_string(),
            },
        },
        Expr::For(f) => {
            let names: Vec<&str> = f.indices.iter().map(|(n, _)| n.as_str()).collect();
            format!("for {} {{ ... }}", names.join(", "))
        }
        Expr::Break { .. } => "break".to_string(),
        Expr::Unbuilt { .. } => "what is not built".to_string(),
        Expr::Hole { name, .. } => format!("hole({name})"),
        Expr::Return { value: None, .. } => "return".to_string(),
        Expr::Return { value: Some(v), .. } => format!("return {}", written_with(s, v)),
    }
}

/// A definition of the file, by its place among those of its kind.
// Equality is the derived one, with a count of its calls, so it agrees with `Hash`.
#[allow(clippy::derived_hash_with_manual_eq)]
#[derive(Clone, Copy, Debug, Eq, Hash)]
enum Item {
    Fn(usize),
    Struct(usize),
    Enum(usize),
    Trait(usize),
    Impl(usize),
}

impl PartialEq for Item {
    fn eq(&self, other: &Item) -> bool {
        crate::work::item();
        std::mem::discriminant(self) == std::mem::discriminant(other)
            && match (self, other) {
                (Item::Fn(a), Item::Fn(b))
                | (Item::Struct(a), Item::Struct(b))
                | (Item::Enum(a), Item::Enum(b))
                | (Item::Trait(a), Item::Trait(b))
                | (Item::Impl(a), Item::Impl(b)) => a == b,
                _ => false,
            }
    }
}

/// The kinds of definition that claim a name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Claim {
    Fn(usize),
    Struct(usize),
    Enum(usize),
    Trait(usize),
    /// A function of a trait: the trait, and its place there.
    TraitFn(usize, usize),
}

/// A file that has no error: the program it describes, and the warnings
/// `smith check` reports about it.
/// A `hole(name)` found while checking: its name and its report.
pub struct Hole {
    pub name: String,
    pub report: Error,
}

pub struct Checked {
    pub program: crate::scalar::Program,
    pub warnings: Vec<Error>,
    pub holes: Vec<Hole>,
    /// How many functions and implementations of the prelude the program
    /// reaches, which are the ones the checker checks.
    pub prelude_reached: (usize, usize),
    /// How many `impl`s of the prelude were read for the program.
    pub prelude_loaded: usize,
    /// The traits of numbers of the prelude that were read: those the program,
    /// or a module it imports, calls for.
    pub prelude_numeric: Vec<String>,
    /// The core term of the functions of the file that have one, when it was
    /// asked for.
    pub core: Vec<crate::core::Function>,
    /// The numbers of the properties (`smith_test_<k>`) that the checker
    /// proved for every value of their parameter types, and which are not run.
    pub proved: std::collections::BTreeSet<usize>,
    /// Extracted GPU compute kernels when requested via [`check_gpu_kernels`].
    pub gpu_kernels: Vec<crate::target::spirv::KernelSpec>,
    /// Extracted GPU graphics pipelines (`std.gpu.pipeline`) when requested via [`check_gpu_kernels`].
    pub gpu_graphics_pipelines: Vec<crate::target::spirv::GraphicsPipelineSpec>,
    /// Extracted WebAssembly Component specification when requested via [`check_component`].
    pub component: Option<crate::target::wasm_component::ComponentSpec>,
}

/// `check`, and the core term of the functions of the file that have one.
pub fn check_core(file: File, library: &Library) -> Result<Checked, Vec<Error>> {
    check_reading(file, library, &PRELUDE, None, true, false, false, true)
}

/// `check`, and extracts GPU compute kernel specifications for every `for`
/// comprehension and reduction inside `with device(gpu)` or `std.gpu.run`.
pub fn check_gpu_kernels(file: File, library: &Library) -> Result<Checked, Vec<Error>> {
    check_reading(file, library, &PRELUDE, None, false, true, false, true)
}

/// Checks and lowers a file for `--target wasm_component`, allowing unhandled
/// user-defined algebraic effects (mapped to WIT imports) and exporting public
/// entrypoints (and/or `main`) as WIT functions.
pub fn check_component(file: File, library: &Library) -> Result<Checked, Vec<Error>> {
    check_reading(file, library, &PRELUDE, None, false, false, true, true)
}

/// Checks the file, and lowers what `main` reaches to the scalar form. Every
/// error is reported, except one that a mistake already reported would
/// explain.
pub fn check(file: File, library: &Library) -> Result<Checked, Vec<Error>> {
    check_with(file, library, &PRELUDE, true)
}

/// Checks the file without building it, so programs with `hole(name)` are
/// accepted and their holes reported.
pub fn check_only(file: File, library: &Library) -> Result<Checked, Vec<Error>> {
    check_with(file, library, &PRELUDE, false)
}

/// `check`, with the text of the prelude given, which is divided now.
pub(crate) fn check_with_source(
    file: File,
    library: &Library,
    prelude: &str,
) -> Result<Checked, Vec<Error>> {
    let divided = crate::divide::divide(prelude);
    let impls: Vec<PreludeImpl> = (divided.impls.iter())
        .map(|im| PreludeImpl {
            source: im.source,
            name: im.name,
            types: &im.types,
        })
        .collect();
    let numeric: Vec<PreludeNumeric> = (divided.numeric.iter())
        .map(|n| PreludeNumeric {
            source: n.source,
            names: &n.names,
        })
        .collect();
    let prelude = Prelude {
        declarations: &divided.declarations,
        numeric: &numeric,
        impls: &impls,
        parsed: None,
    };
    check_with(file, library, &prelude, true)
}

/// `check`, with the prelude given.
fn check_with(
    file: File,
    library: &Library,
    prelude: &Prelude,
    build: bool,
) -> Result<Checked, Vec<Error>> {
    check_reading(file, library, prelude, None, false, false, false, build)
}

/// Which of the prelude's traits of numbers the module writes a name of: a
/// module of the standard library is looked up in a table made when the
/// compiler was built, and any other is read.
fn calls_for_numbers(prelude: &Prelude, (name, source): (&str, &str), wanted: &mut [bool]) {
    if let Some(short) = name.strip_prefix("std.") {
        if let Some(idx) = library_index(short) {
            let flags = STD_FLAGS[idx];
            for (i, slot) in wanted.iter_mut().enumerate().take(31) {
                if (flags & (1u32 << i)) != 0 {
                    *slot = true;
                }
            }
        }
        return;
    }
    for word in source.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        prelude.call_for(word, wanted);
    }
}

/// Returns the indices of component entrypoint functions in module 0:
/// - If any non-operation, non-generic function in module 0 is marked `pub`,
///   returns all such `pub` functions (plus `main` if present).
/// - Else if `main` exists in module 0, returns `[main]`.
/// - Else returns all non-operation, non-generic functions in module 0.
fn component_entrypoints(file: &File) -> Vec<usize> {
    let op_names: Set<&str> = file
        .effects
        .iter()
        .filter(|e| module_of(e.pos) == 0)
        .flat_map(|e| e.operations.iter().map(String::as_str))
        .collect();
    let export_names: Set<&str> = file.exports.iter().map(String::as_str).collect();
    let mut all_top: Vec<usize> = Vec::new();
    let mut pub_top: Vec<usize> = Vec::new();
    let mut main_idx: Option<usize> = None;
    for (i, f) in file.functions.iter().enumerate() {
        if module_of(f.pos) != 0 || !f.generics.is_empty() {
            continue;
        }
        let name = written_name(&f.name);
        if op_names.contains(name) {
            continue;
        }
        if name == "main" {
            main_idx = Some(i);
        }
        all_top.push(i);
        if export_names.contains(name) {
            pub_top.push(i);
        }
    }
    if !pub_top.is_empty() {
        if let Some(m) = main_idx
            && !pub_top.contains(&m)
        {
            pub_top.push(m);
        }
        pub_top
    } else if let Some(m) = main_idx {
        vec![m]
    } else {
        all_top
    }
}

/// `check_with`, in which `whole` names a module of the standard library that
/// is read whole, and everything in the library is reached.
#[allow(clippy::too_many_arguments)]
fn check_reading(
    mut file: File,
    library: &Library,
    prelude: &Prelude,
    whole: Option<&str>,
    want_core: bool,
    want_gpu: bool,
    want_component: bool,
    build: bool,
) -> Result<Checked, Vec<Error>> {
    let entry_path = library.project.as_ref().and_then(|p| p.entry).map_or_else(
        || "main.smith".to_string(),
        |e| format!("{}.smith", e.replace('.', "/")),
    );
    let use_cache = !crate::cache::is_disabled()
        && whole.is_none()
        && prelude.parsed.is_some()
        && !arith::is_recording_proofs();
    let use_entry_cache = use_cache
        && !want_core
        && !want_gpu
        && file.unbuilt.is_empty()
        && file.text.is_some()
        && !crate::values::active();
    let mut merkle = module_cache::MerkleGraph::new();
    let entry_key = if use_entry_cache {
        merkle.entry_key(
            file.text.as_deref().unwrap_or_default(),
            &file.uses,
            &entry_path,
            build,
            want_component,
            library,
        )
    } else {
        None
    };
    if let Some(key) = entry_key {
        if let Some(cached) = crate::cache::load_checked(&key) {
            return Ok(cached);
        }
        if let Some(errors) = crate::cache::load_errors(&key) {
            return Err(errors);
        }
    }

    // Whether a function of a module is given a struct of arguments, which the
    // file that is built asks for by writing `Function`.
    let file_asks = crate::function_args::asks(&file);
    let asks_function = file_asks;
    let asks_notes = crate::item_notes::asks(&file);
    let mut resolver = Resolver::new(library);
    resolver.whole = whole.is_some();
    if use_cache {
        resolver.merkle = Some(&mut merkle);
    }
    let defined: HashSet<String> = defined_names(&file).into_iter().map(String::from).collect();
    resolver.resolve(
        Reader::Entry,
        &file.uses,
        &defined,
        &file.written,
        &file.qualified,
        &scope::used_names(&file),
    );
    if let Some(module) = whole {
        resolver.module(module, Pos::START);
    }
    let whole = whole.is_some();
    // The traits of numbers are read when the file, or a module it imports,
    // writes the name of one or of one of its functions.
    let mut numeric = vec![false; prelude.numeric.len()];
    for module in &resolver.read {
        calls_for_numbers(prelude, (&module.name, &module.source), &mut numeric);
    }
    for name in file
        .idents
        .iter()
        .map(|(n, _)| n.as_str())
        .chain(file.qualified.iter().map(|q| q.name.0.as_str()))
    {
        if numeric.iter().all(|w| *w) {
            break;
        }
        prelude.call_for(name, &mut numeric);
    }
    let Resolver {
        read,
        labels,
        mut errors,
        warnings,
        refused,
        unimported,
        by_name,
        verified_spans,
        user_cache_records,
        read_std_indices,
        ..
    } = resolver;
    if by_name.values().any(Option::is_none) {
        return Err(localize(errors, &labels));
    }
    // What the file uses that is not built is reported with its other
    // errors, as the parser read past it.
    errors.append(&mut file.unbuilt);
    placement(&file, &mut errors);
    for module in &read {
        placement(&module.file, &mut errors);
    }
    // The names the file writes, which name what it takes from the modules.
    let mut written: Vec<String> = std::mem::take(&mut file.idents)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    written.extend((file.qualified.iter()).map(|q| format!("{}@{}", q.name.0, q.module)));
    // A module that the file imports may write `Function` for the functions of
    // the file, as the file may for those of a module.
    let asks_function = asks_function
        || read.iter().any(|m| match m.name.strip_prefix("std.") {
            Some(name) => {
                library_index(name).is_some_and(|idx| (STD_FLAGS[idx] & STD_FLAG_FUNCTION) != 0)
            }
            None => crate::function_args::asks(&m.file),
        });
    let file_asks_notes = asks_notes;
    let asks_notes = asks_notes
        || read.iter().any(|m| match m.name.strip_prefix("std.") {
            Some(name) => matches!(name, "describe" | "mcp" | "cli"),
            None => crate::item_notes::asks(&m.file),
        });
    if asks_function && !file_asks {
        let text = file.text.clone().unwrap_or_else(|| "".into());
        crate::function_args::add(&mut file, &text, 0);
        // The structs just made have comments to note as the others have.
        if asks_notes {
            crate::item_notes::add(&mut file, &text, 0);
        }
    } else if asks_notes && !file_asks_notes {
        let text = file.text.clone().unwrap_or_else(|| "".into());
        crate::item_notes::add(&mut file, &text, 0);
    }
    file.floats |= read.iter().any(|m| m.file.floats);
    let (mut file, items, mut lazy) = splice(
        file,
        read,
        &mut errors,
        asks_function,
        asks_notes,
        &entry_path,
    );
    lazy.written = written;
    file.modules = module_names(&labels, library);
    let skip_std_proofs: Set<usize> = if whole {
        Set::default()
    } else {
        labels
            .iter()
            .filter(|(number, label)| {
                *number < FIRST_PROJECT && library.is_embedded(&format!("std.{label}"))
            })
            .map(|(number, _)| *number)
            .collect()
    };
    let mut newly_verified: Map<usize, Vec<(Pos, Pos)>> = Map::default();
    let checked = check_file(
        file,
        items,
        lazy,
        (errors, warnings, &refused),
        (prelude, &numeric),
        (whole, want_core, want_gpu, want_component, build),
        skip_std_proofs,
        verified_spans,
        &mut newly_verified,
    );
    let result = if unimported.is_empty() {
        checked
            .map(|mut checked| {
                checked.warnings = localize(checked.warnings, &labels);
                for hole in &mut checked.holes {
                    hole.report = localize(vec![hole.report.clone()], &labels)
                        .into_iter()
                        .next()
                        .expect("one report");
                }
                checked
            })
            .map_err(|errors| {
                let errors = errors.into_iter().filter(|e| !refused.contains(&e.pos));
                localize(errors.collect(), &labels)
            })
    } else {
        let mut errors: Vec<Error> = (checked.err().into_iter().flatten())
            .filter(|e| !refused.contains(&e.pos))
            .chain(unimported)
            .collect();
        errors.sort_by_key(|e| e.pos);
        Err(localize(errors, &labels))
    };

    if use_cache {
        let mut wrote_disk = false;
        let clean_ok = matches!(&result, Ok(checked) if checked.holes.is_empty());
        for rec in &user_cache_records {
            let offset = rec.number * STEP;
            let mut merged = rec.prior_unshifted_spans.clone();
            if clean_ok && let Some(spans) = newly_verified.get(&rec.number) {
                for &(s, e) in spans {
                    let unshifted = (
                        Pos {
                            line: s.line.saturating_sub(offset),
                            col: s.col,
                        },
                        Pos {
                            line: e.line.saturating_sub(offset),
                            col: e.col,
                        },
                    );
                    if !merged.contains(&unshifted) {
                        merged.push(unshifted);
                    }
                }
            }
            if !rec.from_cache || merged.len() > rec.prior_unshifted_spans.len() {
                wrote_disk |= crate::cache::store_user_module(&rec.key, &rec.encoded_file, &merged);
            }
        }
        match &result {
            Ok(checked) => {
                if let Some(key) = entry_key {
                    crate::cache::store_checked(&key, checked);
                }
            }
            Err(errors) => {
                if let Some(key) = entry_key {
                    crate::cache::store_errors(&key, errors);
                }
            }
        }
        wrote_disk |= flush_dirty_std_modules(&read_std_indices);
        wrote_disk |= flush_prelude_disk();
        if wrote_disk {
            crate::cache::trim_if_needed();
        }
    }

    result
}

/// The errors in the part `part` of `parts` of the modules of the standard
/// library, each read whole and checked whole: every function, type, trait, and
/// `impl` in it, whether or not a program reaches it, as no program is held to
/// reach what it does not. The parts, numbered from 0, hold every module once.
pub fn check_standard_library_part(part: usize, parts: usize) -> Vec<Error> {
    check_library_part(&Library::standard(), part, parts)
}

/// The errors in every module of the library, each read whole and checked
/// whole.
pub fn check_library(library: &Library) -> Vec<Error> {
    check_library_part(library, 0, 1)
}

/// The errors in the modules of the library whose place is `part` modulo
/// `parts`, each read whole and checked whole.
fn check_library_part(library: &Library, part: usize, parts: usize) -> Vec<Error> {
    let mut found = Vec::new();
    for name in library.module_names().into_iter().skip(part).step_by(parts) {
        let tokens = crate::lexer::lex(b"fn main() {}\n").expect("the file lexes");
        let file = crate::parser::parse(&tokens).expect("the file parses");
        if let Err(errors) = check_reading(
            file,
            library,
            &PRELUDE,
            Some(&format!("std.{name}")),
            false,
            false,
            false,
            true,
        ) {
            found.extend(errors);
        }
    }
    found
}

/// The names of the modules of the standard library where what a program that
/// reads the module in pieces takes the compiler to hold is not what the module
/// read whole holds, which is so when `may_be_wrapper` lets a wrapper by.
pub fn modules_whose_held_names_differ() -> Vec<String> {
    let library = Library::standard();
    let held = |name: &str, whole: bool| {
        let mut resolver = Resolver::new(&library);
        resolver.whole = whole;
        let slot = resolver.module(name, Pos::START);
        let mut held: Vec<String> = slot
            .map(|slot| resolver.read[slot].held.iter().cloned().collect())
            .unwrap_or_default();
        held.sort();
        held
    };
    (library.module_names().into_iter())
        .map(|name| format!("std.{name}"))
        .filter(|name| held(name, false) != held(name, true))
        .collect()
}

/// The errors, or else the warnings, found in reading a module and the
/// modules it imports: what its syntax and its `use` lines say, and where its
/// `impl`s are. Nothing is built, so what no `main` reaches is not checked.
pub fn check_module(name: &str, library: &Library) -> Result<Vec<Error>, Vec<Error>> {
    let mut resolver = Resolver::new(library);
    resolver.whole = true;
    resolver.checking_module = true;
    resolver.module(name, Pos::START);
    let Resolver {
        read,
        labels,
        mut errors,
        warnings,
        ..
    } = resolver;
    for module in &read {
        placement(&module.file, &mut errors);
    }
    if errors.is_empty() {
        Ok(localize(warnings, &labels))
    } else {
        Err(localize(errors, &labels))
    }
}

/// Checks the file, with the items of the modules it imports among its own.
#[allow(clippy::too_many_arguments)]
fn check_file(
    file: File,
    items: Items,
    mut lazy: Lazy,
    (mut errors, import_warnings, refused_qualified): (Vec<Error>, Vec<Error>, &[Pos]),
    (prelude, numeric): (&Prelude, &[bool]),
    (whole, want_core, want_gpu, want_component, build): (bool, bool, bool, bool, bool),
    skip_std_proofs: Set<usize>,
    verified_spans: Map<usize, Vec<(Pos, Pos)>>,
    newly_verified: &mut Map<usize, Vec<(Pos, Pos)>>,
) -> Result<Checked, Vec<Error>> {
    let mut loaded: Vec<usize> = Vec::new();
    let mut file = split_needs(with_prelude(file, prelude, &loaded, numeric));
    let trait_names: Vec<String> = file.traits.iter().map(|t| t.name.clone()).collect();
    let base_impls: Vec<Arc<Impl>> = std::mem::take(&mut file.impls);
    let (base_functions, base_structs, base_enums) =
        (file.functions.len(), file.structs.len(), file.enums.len());
    // What the file itself names of the modules is read first, and then what
    // that names.
    if !lazy.modules.is_empty() {
        let impls = base_impls.clone();
        let written = std::mem::take(&mut lazy.written);
        lazy.load(
            &[],
            &written,
            |out| names_in_items(&file, &impls, out),
            &trait_names,
            &mut errors,
        );
    }
    // The `impl`s of the prelude and the items of the modules that what the
    // program reaches calls for, which reach more, until no more are called
    // for.
    loop {
        file.functions.truncate(base_functions);
        file.structs.truncate(base_structs);
        file.enums.truncate(base_enums);
        file.impls = (loaded.iter().map(|&i| prelude.impl_at(i)))
            .chain(base_impls.iter().cloned())
            .collect();
        lazy.append(&mut file);
        let names = Names::of(&file);
        let comp_entries = if want_component {
            component_entrypoints(&file)
        } else {
            Vec::new()
        };
        let Some(start_at) = names
            .functions
            .get_prelude(START)
            .or_else(|| names.functions.get_in(0, "main"))
            .or_else(|| comp_entries.first().copied())
        else {
            break;
        };
        let mut roots = roots_of(&file, start_at, whole);
        for &e in &comp_entries {
            if !roots.contains(&Item::Fn(e)) {
                roots.push(Item::Fn(e));
            }
        }
        let mut found = reach(&file, (&names, &lazy.resolution), &roots, true);
        let random_helpers = random_array_helpers_needed(&file, &found.items);
        if let Some((home, _, ref helpers)) = random_helpers {
            let before_roots = roots.len();
            roots.extend(
                (file.functions.iter().enumerate())
                    .filter(|(_, f)| {
                        module_of(f.pos) == home && helpers.contains(&written_name(&f.name))
                    })
                    .map(|(i, _)| Item::Fn(i)),
            );
            if roots.len() > before_roots {
                found = reach(&file, (&names, &lazy.resolution), &roots, true);
            }
        }
        let wanted = prelude.wanted(&file, &found.items, &loaded);
        let from_modules = lazy.wanted(&file, &names, &found);
        // An operation the target answers through a function of the library
        // calls for it when the program reaches the operation, though no line
        // writes its name.
        let throughs: Vec<(&str, Pos)> = (found.items.iter())
            .filter_map(|item| match item {
                Item::Fn(f) => {
                    let f = &file.functions[*f];
                    provided_by(f).and_then(|p| p.through).map(|t| (t, f.pos))
                }
                _ => None,
            })
            .collect();
        // The `Random` a type is given draws with functions of `std.random`
        // that no line of the program names.
        let mut throughs = throughs;
        if let Some(random) = (file.traits.iter()).find(|t| t.name == "Random" && of_std(t.pos)) {
            for name in RANDOM_DRAWS {
                throughs.push((name, random.pos));
            }
        }
        if let Some((_, pos, ref helpers)) = random_helpers {
            for &name in helpers {
                throughs.push((name, pos));
            }
        }
        let before = lazy.reads;
        loaded.extend(wanted.iter().copied());
        loaded.sort_unstable();
        lazy.load(
            &from_modules,
            &[],
            |out| {
                for &(through, pos) in &throughs {
                    out(through, pos, Ask::Any);
                }
            },
            &trait_names,
            &mut errors,
        );
        if wanted.is_empty() && from_modules.is_empty() && lazy.reads == before {
            break;
        }
    }
    if lazy.failed() {
        return Err(errors);
    }

    // The first definition of a name holds it, and a later one is a
    // mistake. Types and functions have names of their own, and the
    // functions of different traits may share one.
    let mut defined: Vec<(Pos, &str, Claim)> = Vec::new();
    defined.extend(
        (file.functions.iter().enumerate()).map(|(i, f)| (f.pos, f.name.as_str(), Claim::Fn(i))),
    );
    defined.extend(
        (file.structs.iter().enumerate()).map(|(i, s)| (s.pos, s.name.as_str(), Claim::Struct(i))),
    );
    defined.extend(
        (file.enums.iter().enumerate()).map(|(i, e)| (e.pos, e.name.as_str(), Claim::Enum(i))),
    );
    for (k, t) in file.traits.iter().enumerate() {
        defined.push((t.pos, t.name.as_str(), Claim::Trait(k)));
        for (i, f) in t.functions.iter().enumerate() {
            defined.push((f.pos, f.name.as_str(), Claim::TraitFn(k, i)));
        }
    }
    defined.sort_by_key(|(pos, _, _)| *pos);
    let resolution = std::mem::take(&mut lazy.resolution);
    let mut function_names: ScopeTable<usize> = ScopeTable::default();
    let mut types: ScopeTable<Item> = ScopeTable::default();
    let mut trait_fns: Map<&str, Vec<(usize, usize)>> = Map::default();
    for (pos, name, claim) in defined {
        let is_type = matches!(claim, Claim::Struct(_) | Claim::Enum(_) | Claim::Trait(_));
        let prelude = |what: &str| {
            Error::unsupported(
                pos,
                &format!("defining `{what}`, which the prelude defines,"),
            )
        };
        let prelude_name = match claim {
            Claim::Fn(_) | Claim::TraitFn(..) => false,
            Claim::Struct(_) | Claim::Enum(_) => PRELUDE_TYPES.contains(&name),
            Claim::Trait(_) => {
                name == TEXT || TRAITS_NOT_BUILT.contains(&name) || PRELUDE_TRAITS.contains(&name)
            }
        };
        if prelude_name && !of_prelude(pos) {
            errors.push(prelude(name));
        } else if let Some(first) = if is_type {
            types.get_own(pos, name)
        } else {
            None
        } {
            let what = match first {
                Item::Struct(_) => "a struct",
                Item::Enum(_) => "an enum",
                _ => "a trait",
            };
            errors.push(Error::new(
                pos,
                format!("there is already {what} named `{name}`"),
            ));
        } else if !is_type
            && match claim {
                // A function of a trait is no rival of a function in another
                // module that does not list it.
                Claim::TraitFn(k, _) => function_names.get_own(pos, name).is_some_and(|f| {
                    !of_prelude(file.traits[k].pos)
                        && trait_fn_visible(&file, &resolution, file.functions[f].pos, name, k)
                }),
                _ => function_names.get_own(pos, name).is_some(),
            }
        {
            errors.push(Error::new(
                pos,
                format!("there is already a function named `{name}`"),
            ));
        } else {
            match claim {
                Claim::Fn(i) => {
                    // A function of the prelude's trait that no call needs a
                    // trait for is not a name the program may not use.
                    // A trait whose function the module cannot write bare is no
                    // rival of it.
                    let taken = trait_fns.get(name).and_then(|list| {
                        list.iter().find(|&&(k, _)| {
                            !of_prelude(file.traits[k].pos)
                                && trait_fn_visible(&file, &resolution, pos, name, k)
                        })
                    });
                    if let Some(&(k, _)) = taken {
                        errors.push(Error::new(
                            pos,
                            format!(
                                "there is already a function named `{name}`, in the trait `{}`",
                                file.traits[k].name
                            ),
                        ));
                    } else {
                        function_names.insert(pos, name, i);
                    }
                }
                Claim::Struct(i) => {
                    types.insert(pos, name, Item::Struct(i));
                }
                Claim::Enum(i) => {
                    types.insert(pos, name, Item::Enum(i));
                }
                Claim::Trait(k) => {
                    types.insert(pos, name, Item::Trait(k));
                }
                Claim::TraitFn(k, i) => {
                    let list = trait_fns.entry(name).or_default();
                    // A second function of one trait with the name is
                    // reported with the trait.
                    if !list.iter().any(|(t, _)| *t == k) {
                        list.push((k, i));
                    }
                }
            }
        }
    }
    let comp_entries = if want_component {
        component_entrypoints(&file)
    } else {
        Vec::new()
    };
    let Some(main) = function_names
        .get_in(0, "main")
        .or_else(|| comp_entries.first().copied())
    else {
        errors.push(Error::new(
            Pos::START,
            "there is no function named `main`, where the program starts",
        ));
        return Err(errors);
    };

    // Where the program starts: at `main`, or at the function that ends the
    // program with the status `main`'s result gives.
    let mut effect_names: ScopeTable<usize> = ScopeTable::default();
    for (i, e) in file.effects.iter().enumerate() {
        effect_names.insert(e.pos, &e.name, i);
    }
    let mut unit_names: ScopeTable<usize> = ScopeTable::default();
    for (i, u) in file.units.iter().enumerate() {
        unit_names.insert(u.pos, &u.name, i);
    }
    check_groups(&file, &resolution, &effect_names, &mut errors);
    declarations(
        &file,
        &resolution,
        &effect_names,
        main,
        want_component,
        &mut errors,
    );
    let start_at = function_names.get_prelude(START).unwrap_or(main);
    let names = Names {
        functions: function_names,
        types,
        effects: effect_names,
        units: unit_names,
        trait_fns,
    };
    let mut roots = roots_of(&file, start_at, whole);
    for &e in &comp_entries {
        if !roots.contains(&Item::Fn(e)) {
            roots.push(Item::Fn(e));
        }
    }
    let mut found = reach(&file, (&names, &resolution), &roots, true);
    // What the `Random` a type is given draws with is called by no line, so
    // it is checked when the program reaches the trait.
    if let Some(random) = random_reached(&file, &found.items) {
        let home = module_of(file.traits[random].pos);
        roots.extend(
            (file.functions.iter().enumerate())
                .filter(|(_, f)| {
                    module_of(f.pos) == home && RANDOM_DRAWS.contains(&f.name.as_str())
                })
                .map(|(i, _)| Item::Fn(i)),
        );
        found = reach(&file, (&names, &resolution), &roots, true);
    }
    // Random array fills and `split_n` indexing lower to helpers of
    // `std.random` that no line of the program calls directly.
    if let Some((home, _, helpers)) = random_array_helpers_needed(&file, &found.items) {
        roots.extend(
            (file.functions.iter().enumerate())
                .filter(|(_, f)| {
                    module_of(f.pos) == home && helpers.contains(&written_name(&f.name))
                })
                .map(|(i, _)| Item::Fn(i)),
        );
        found = reach(&file, (&names, &resolution), &roots, true);
    }
    let Reached {
        items: mut reached,
        unbuilt,
        ..
    } = found;
    let reached_types: Vec<Def> = (reached.iter())
        .filter_map(|r| match r {
            Item::Struct(s) => Some(Def::Struct(*s)),
            Item::Enum(e) => Some(Def::Enum(*e)),
            _ => None,
        })
        .collect();

    let has_code_fns = code::has_code_functions(&file);
    let mut resolution = resolution;
    if has_code_fns && !whole {
        drop(names);
        let mut hit_limit = true;
        let mut last_pos = Pos::START;
        let mut body_cache = BodySpliceCache::default();
        let mut pos_counter = 0usize;
        let mut splice_origins: Vec<(usize, usize, Pos)> = Vec::new();
        let remap_errors = |errs: &mut [Error], origins: &[(usize, usize, Pos)]| {
            for e in errs {
                e.pos = code::resolve_splice_origin(e.pos, origins);
            }
        };
        for _ in 0..16 {
            let (splices, back_res) = {
                let n = rebuild_names(&file);
                let mut pass_errors = errors.clone();
                let defs = build_defs(
                    &file,
                    whole,
                    skip_std_proofs.clone(),
                    verified_spans.clone(),
                    resolution,
                    n.functions,
                    n.trait_fns,
                    n.types,
                    n.effects,
                    n.units,
                    &items,
                    &reached_types,
                    refused_qualified,
                    &mut pass_errors,
                );
                let mut checker = run_checker_with(
                    &defs,
                    pass_errors,
                    main,
                    start_at,
                    &reached,
                    &unbuilt,
                    Some(&mut body_cache),
                    false,
                );
                if !checker.errors.is_empty() {
                    if checker.errors.iter().any(|e| !of_prelude(e.pos)) {
                        checker.errors.retain(|e| !of_prelude(e.pos));
                    }
                    remap_errors(&mut checker.errors, &splice_origins);
                    return Err(checker.errors);
                }
                let splices = if checker.code_calls.is_empty() {
                    Vec::new()
                } else {
                    match code::evaluate_calls(
                        &defs,
                        &checker,
                        &mut pos_counter,
                        &mut splice_origins,
                    ) {
                        Ok(splices) => splices,
                        Err(mut errs) => {
                            remap_errors(&mut errs, &splice_origins);
                            return Err(errs);
                        }
                    }
                };
                drop(checker);
                (splices, defs.resolution)
            };
            resolution = back_res;
            if splices.is_empty() {
                hit_limit = false;
                break;
            }
            if let Some(first) = splices.first() {
                last_pos = code::resolve_splice_origin(first.call_pos, &splice_origins);
            }
            for splice in &splices {
                if let Template::Free(f) = splice.owner
                    && file.functions[f].result.is_none()
                    && crate::parser::value_name(&file.functions[f].name).is_some()
                {
                    body_cache.entries.clear();
                    break;
                }
                body_cache.invalidate(splice.owner);
            }
            code::apply_splices(&mut file, splices, &mut reached);
        }
        if hit_limit {
            return Err(vec![Error::new(
                last_pos,
                "compile-time code splicing exceeded the maximum nesting depth of 16",
            )]);
        }
        let n = rebuild_names(&file);
        let defs = build_defs(
            &file,
            whole,
            skip_std_proofs,
            verified_spans,
            resolution,
            n.functions,
            n.trait_fns,
            n.types,
            n.effects,
            n.units,
            &items,
            &reached_types,
            refused_qualified,
            &mut errors,
        );
        return match finish_check_file(
            &file,
            &defs,
            errors,
            import_warnings,
            main,
            start_at,
            &comp_entries,
            &reached,
            &unbuilt,
            &loaded,
            prelude,
            numeric,
            (whole, want_core, want_gpu, want_component, build),
            Some(&mut body_cache),
            newly_verified,
        ) {
            Ok(mut checked) => {
                remap_errors(&mut checked.warnings, &splice_origins);
                for hole in &mut checked.holes {
                    hole.report.pos = code::resolve_splice_origin(hole.report.pos, &splice_origins);
                }
                Ok(checked)
            }
            Err(mut errs) => {
                remap_errors(&mut errs, &splice_origins);
                Err(errs)
            }
        };
    }

    let defs = build_defs(
        &file,
        whole,
        skip_std_proofs,
        verified_spans,
        resolution,
        names.functions,
        names.trait_fns,
        names.types,
        names.effects,
        names.units,
        &items,
        &reached_types,
        refused_qualified,
        &mut errors,
    );
    finish_check_file(
        &file,
        &defs,
        errors,
        import_warnings,
        main,
        start_at,
        &comp_entries,
        &reached,
        &unbuilt,
        &loaded,
        prelude,
        numeric,
        (whole, want_core, want_gpu, want_component, build),
        None,
        newly_verified,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish_check_file(
    file: &File,
    defs: &Defs<'_>,
    errors: Vec<Error>,
    import_warnings: Vec<Error>,
    main: usize,
    start_at: usize,
    comp_entries: &[usize],
    reached: &[Item],
    unbuilt: &Set<usize>,
    loaded: &[usize],
    prelude: &Prelude<'_>,
    numeric: &[bool],
    (whole, want_core, want_gpu, want_component, build): (bool, bool, bool, bool, bool),
    body_cache: Option<&mut BodySpliceCache>,
    newly_verified: &mut Map<usize, Vec<(Pos, Pos)>>,
) -> Result<Checked, Vec<Error>> {
    let mut checker = run_checker_with(
        defs, errors, main, start_at, reached, unbuilt, body_cache, true,
    );
    if whole {
        // What a function of the library lists and does not need is as much a
        // mistake there as in a program, and is read as one.
        let as_value: Set<Pos> = (checker.fn_values.values())
            .map(|&i| file.functions[i].pos)
            .collect();
        let unused = unused_effect_warnings(&checker.unused_effects, &as_value, of_std);
        checker.errors.extend(unused);
        return Err(checker.errors);
    }
    if !checker.errors.is_empty() {
        // What the function that starts the program says is wrong follows from
        // what `main` says, which is at a place the reader can see.
        if checker.errors.iter().any(|e| !of_prelude(e.pos)) {
            checker.errors.retain(|e| !of_prelude(e.pos));
        }
        return Err(checker.errors);
    }
    let start = Instance {
        template: Template::Free(start_at),
        args: Vec::new(),
    };
    let proved = proved_properties(defs, reached, &mut checker);
    let kernel_calls = std::mem::take(&mut checker.kernel_calls);
    let unused_effects = std::mem::take(&mut checker.unused_effects);
    let holes = std::mem::take(&mut checker.holes);
    let as_value: Set<Pos> = (checker.fn_values.values())
        .map(|&i| file.functions[i].pos)
        .collect();
    let typed = Typed {
        defs,
        types: checker.types,
        drops: checker.drops,
        widened: checker.widened,
        wrapped: checker.wrapped,
        dyn_coerced: checker.dyn_coerced,
        value_calls: checker.value_calls,
        call_trait_calls: checker.call_trait_calls,
        alias_constructs: checker.alias_constructs,
        device_calls: checker.device_calls,
        fn_values: checker.fn_values,
        top_value_names: checker.top_value_names,
        named: checker.named,
        named_calls: checker.named_calls,
        proof_names: checker.proof_names,
        field_receivers: checker.field_receivers,
        type_args: checker.type_args,
        array_slices: checker.array_slices,
        core_vars: RefCell::new(Vec::new()),
        extended: checker
            .extended
            .iter()
            .map(|(f, s)| (*f, s.names.len()))
            .collect(),
        lambda_base: checker.lambda_base,
        proved_tests: proved.clone(),
        comptime_known: checker.comptime_known,
        comptime_alloc: checker.comptime_alloc,
    };
    let mut errors = Vec::new();
    let mut copy_seen = Set::default();
    let mut copy_visited = Map::default();
    if want_component {
        for &e in comp_entries {
            let inst = Instance {
                template: Template::Free(e),
                args: Vec::new(),
            };
            typed.copies(
                &inst,
                Pos::START,
                &mut copy_visited,
                &mut copy_seen,
                &mut errors,
            );
        }
    } else {
        typed.copies(
            &start,
            Pos::START,
            &mut copy_visited,
            &mut copy_seen,
            &mut errors,
        );
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut errors = typed.prove_by_kernel(&kernel_calls);
    errors.extend(typed.prove_proofs());
    if !errors.is_empty() {
        return Err(errors);
    }
    if holes.is_empty() {
        for &item in reached {
            match item {
                Item::Fn(f) => {
                    let func = &file.functions[f];
                    let m = module_of(func.pos);
                    if m >= FIRST_PROJECT {
                        newly_verified
                            .entry(m)
                            .or_default()
                            .push((func.pos, func.end));
                    }
                }
                Item::Impl(i) if !unbuilt.contains(&i) => {
                    for func in &file.impls[i].functions {
                        let m = module_of(func.pos);
                        if m >= FIRST_PROJECT {
                            newly_verified
                                .entry(m)
                                .or_default()
                                .push((func.pos, func.end));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if !holes.is_empty() && build {
        return Err(holes
            .into_iter()
            .map(|h| Error {
                module: h.report.module,
                ..Error::new(
                    h.report.pos,
                    format!("cannot build a program with `hole({})`", h.name),
                )
            })
            .collect());
    }
    let (gpu_kernels, gpu_graphics_pipelines) = if want_gpu && holes.is_empty() {
        to_scalar::lower_gpu_kernels(&typed, start.clone())?
    } else {
        (Vec::new(), Vec::new())
    };
    let (program, component, loop_warnings) = if holes.is_empty() {
        if want_component {
            let (prog, spec, loop_warnings) = to_scalar::lower_component(&typed, comp_entries)?;
            (prog, Some(spec), loop_warnings)
        } else {
            let (prog, loop_warnings) = to_scalar::lower(&typed, start)?;
            (prog, None, loop_warnings)
        }
    } else {
        (
            crate::scalar::Program {
                data: Vec::new(),
                functions: Vec::new(),
                main: 0,
            },
            None,
            Vec::new(),
        )
    };
    let core = if want_core {
        typed.core_terms()
    } else {
        Vec::new()
    };
    let prelude_reached = reached.iter().fold((0, 0), |(f, i), item| match *item {
        Item::Fn(k) if of_prelude(file.functions[k].pos) => (f + 1, i),
        Item::Impl(k) if of_prelude(file.impls[k].pos) => (f, i + 1),
        _ => (f, i),
    });
    Ok(Checked {
        program,
        holes,
        prelude_reached,
        prelude_loaded: loaded.len(),
        core,
        proved,
        gpu_kernels,
        gpu_graphics_pipelines,
        component,
        prelude_numeric: (prelude.numeric.iter().zip(numeric))
            .filter(|(_, wanted)| **wanted)
            .map(|(n, _)| n.names[0].to_string())
            .collect(),
        warnings: {
            // An `impl` that is not built is dead code, as a function nothing calls is.
            let built: Vec<Item> = (reached.iter().copied())
                .filter(|item| !matches!(item, Item::Impl(i) if unbuilt.contains(i)))
                .collect();
            let mut all = warnings(file, &built);
            all.extend(unused_effect_warnings(&unused_effects, &as_value, |at| {
                !of_std(at)
            }));
            all.extend(import_warnings);
            all.extend(loop_warnings.into_iter().filter(|w| !of_std(w.pos)));
            all
        },
    })
}

fn rebuild_names(file: &File) -> Names<'_> {
    let mut functions: ScopeTable<usize> = ScopeTable::default();
    let mut types: ScopeTable<Item> = ScopeTable::default();
    let mut trait_fns: Map<&str, Vec<(usize, usize)>> = Map::default();
    let mut effects: ScopeTable<usize> = ScopeTable::default();
    let mut units: ScopeTable<usize> = ScopeTable::default();
    for (i, f) in file.functions.iter().enumerate() {
        functions.insert(f.pos, &f.name, i);
    }
    for (i, s) in file.structs.iter().enumerate() {
        types.insert(s.pos, &s.name, Item::Struct(i));
    }
    for (i, e) in file.enums.iter().enumerate() {
        types.insert(e.pos, &e.name, Item::Enum(i));
    }
    for (k, t) in file.traits.iter().enumerate() {
        types.insert(t.pos, &t.name, Item::Trait(k));
        for (i, f) in t.functions.iter().enumerate() {
            let list = trait_fns.entry(f.name.as_str()).or_default();
            if !list.iter().any(|(tr, _)| *tr == k) {
                list.push((k, i));
            }
        }
    }
    for (i, e) in file.effects.iter().enumerate() {
        effects.insert(e.pos, &e.name, i);
    }
    for (i, u) in file.units.iter().enumerate() {
        units.insert(u.pos, &u.name, i);
    }
    Names {
        functions,
        types,
        effects,
        units,
        trait_fns,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_defs<'a>(
    file: &'a File,
    whole: bool,
    skip_std_proofs: Set<usize>,
    verified_spans: Map<usize, Vec<(Pos, Pos)>>,
    resolution: Resolution,
    function_names: ScopeTable<'a, usize>,
    trait_fns: Map<&'a str, Vec<(usize, usize)>>,
    types: ScopeTable<'a, Item>,
    effect_names: ScopeTable<'a, usize>,
    unit_names: ScopeTable<'a, usize>,
    items: &Items,
    reached_types: &[Def],
    refused_qualified: &'a [Pos],
    errors: &mut Vec<Error>,
) -> Defs<'a> {
    let resolved_units = resolve_all_units(file, &unit_names, &resolution, errors);
    let mut defs = Defs {
        file,
        whole,
        skip_std_proofs,
        verified_spans,
        resolution,
        function_names,
        types,
        effect_names,
        unit_names,
        resolved_units,
        trait_fns,
        cyclic: vec![false; file.structs.len()],
        cyclic_enums: vec![false; file.enums.len()],
        boxed: vec![false; file.structs.len()],
        boxed_enums: vec![false; file.enums.len()],
        implicit: vec![0; file.structs.len()],
        constructions: Vec::new(),
        field_items: Vec::new(),
        env_lambdas: Vec::new(),
        env_at: Map::default(),
        env_owner: Vec::new(),
        env_types: Map::default(),
        env_calls: Map::default(),
        env_unsettled: Set::default(),
        call_env_items: RefCell::new(Map::default()),
        struct_scopes: Vec::new(),
        fields: Vec::new(),
        enum_scopes: Vec::new(),
        cases: Vec::new(),
        signatures: Vec::new(),
        top_value_bounds: Map::default(),
        trait_sigs: Vec::new(),
        outs: (file.traits.iter())
            .map(|t| t.generics.iter().map(|g| g.out.is_some()).collect())
            .collect(),
        impls: Vec::new(),
        impls_of: vec![Vec::new(); file.traits.len()],
        impl_index: Vec::new(),
        cache_ready: false,
        find_cache: RefCell::new(Map::default()),
        ownership_cache: RefCell::new(Map::default()),
        comptime_immutable_cache: RefCell::new(Map::default()),
        fmt: prelude_item(file, Kind::Trait, "Fmt"),
        repr: prelude_item(file, Kind::Trait, "Repr"),
        eq: prelude_item(file, Kind::Trait, "Eq"),
        exit: prelude_item(file, Kind::Trait, "Exit"),
        iterate: prelude_item(file, Kind::Trait, "Iterate"),
        ord: prelude_item(file, Kind::Trait, "Ord"),
        operators: ["Add", "Sub", "Mul", "Div", "Rem"].map(|n| prelude_item(file, Kind::Trait, n)),
        hash: prelude_item(file, Kind::Trait, "Hash"),
        index: prelude_item(file, Kind::Trait, "Index"),
        call: prelude_item(file, Kind::Trait, "Call"),
        convert: prelude_item(file, Kind::Trait, "Convert"),
        bits: try_prelude_trait(file, "Bits").unwrap_or(usize::MAX),
        wrapping: try_prelude_trait(file, "Wrapping").unwrap_or(usize::MAX),
        bounded: prelude_item(file, Kind::Trait, "Bounded"),
        function: prelude_item(file, Kind::Trait, "Function"),
        serialize: library_item(file, items, "std.serialize", Kind::Trait, "Serialize"),
        writer: library_item(file, items, "std.serialize", Kind::Trait, "Writer"),
        deserialize: library_item(file, items, "std.deserialize", Kind::Trait, "Deserialize"),
        reader: library_item(file, items, "std.deserialize", Kind::Trait, "Reader"),
        describe: library_item(file, items, "std.describe", Kind::Trait, "Describe"),
        describer: library_item(file, items, "std.describe", Kind::Trait, "Describer"),
        from_text: library_item(file, items, "std.text", Kind::Trait, "FromText"),
        from_request: library_item(file, items, "std.http", Kind::Trait, "FromRequest"),
        random: library_item(file, items, "std.random", Kind::Trait, "Random"),
        key: library_item(file, items, "std.random", Kind::Struct, "Key"),
        split_keys: library_item(file, items, "std.random", Kind::Struct, "SplitKeys"),
        map: library_item(file, items, "std.map", Kind::Struct, "Map"),
        set: library_item(file, items, "std.set", Kind::Struct, "Set"),
        secret: library_item(file, items, "std.secret", Kind::Struct, "Secret"),
        read_error: library_item(file, items, "std.deserialize", Kind::Struct, "ReadError"),
        problem: library_item(file, items, "std.deserialize", Kind::Enum, "Problem"),
        frame: library_item(file, items, "std.task", Kind::Struct, "Frame"),
        task: library_item(file, items, "std.task", Kind::Struct, "Task"),
        gpu_buffer: library_item(file, items, "std.gpu", Kind::Struct, "Buffer"),
        gpu_half_buffer: library_item(file, items, "std.gpu", Kind::Struct, "HalfBuffer"),
        gpu_mesh: library_item(file, items, "std.gpu", Kind::Struct, "Mesh"),
        handles: [
            ("Listener", "stop"),
            ("Connection", "close"),
            ("Socket", "unbind"),
        ]
        .into_iter()
        .filter_map(|(name, end)| {
            library_item(file, items, "std.net", Kind::Struct, name).map(|s| (s, end))
        })
        .collect(),
        files: [("ReadFile", "close_read"), ("WriteFile", "close_write")]
            .into_iter()
            .filter_map(|(name, end)| {
                library_item(file, items, "std.fs", Kind::Struct, name).map(|s| (s, end))
            })
            .collect(),
        poll: library_item(file, items, "std.task", Kind::Enum, "Poll"),
        wait: library_item(file, items, "std.task", Kind::Enum, "Wait"),
        boolean: prelude_item(file, Kind::Enum, "bool"),
        order: prelude_item(file, Kind::Enum, "Order"),
        option: prelude_item(file, Kind::Enum, "Option"),
        flow: prelude_item(file, Kind::Enum, "Flow"),
        code: prelude_item(file, Kind::Enum, "Code"),
        result: prelude_item(file, Kind::Enum, "Result"),
        range: prelude_item(file, Kind::Struct, "Range"),
        withouts: Vec::new(),
        vector_structs: HashMap::new(),
        default_depth: Cell::new(0),
        has_alias: file.structs.iter().any(|s| s.alias.is_some()),
        code_type_names: code::code_type_names(file),
        written_here: RefCell::new(None),
        spelled: Cell::new(Spelled::default()),
        refused: (file.functions.iter())
            .filter(|f| {
                (f.params.iter().map(|p| &p.ty))
                    .chain(&f.result)
                    .any(writes_unbuilt)
            })
            .map(|f| (f.pos, f.end))
            .collect(),
        refused_qualified,
        bound_params: RefCell::new(Vec::new()),
        body_dims: RefCell::new(None),
    };
    alias_cycles(&mut defs, errors);
    cycles(&mut defs, reached_types, errors);
    defs.implicit = (0..file.structs.len())
        .map(|s| defs.implicit_arity(s, &mut Vec::new()))
        .collect();
    defs.struct_scopes = file
        .structs
        .iter()
        .map(|s| {
            let mut scope = defs.scope(&s.generics, &[]);
            defs.add_implicit(&mut scope, s.fields.iter().map(|f| &f.ty), None);
            scope
        })
        .collect();
    defs.fields = (file.structs.iter().enumerate())
        .map(|(i, s)| {
            let resolved: Vec<Ty> = (s.fields.iter().enumerate())
                .map(|(fi, f)| {
                    *defs.bound_params.borrow_mut() = s.fields[..fi]
                        .iter()
                        .map(|prev| (prev.name.clone(), prev.ty.clone(), false))
                        .collect();
                    let ty = defs.quietly(&f.ty, &defs.struct_scopes[i]);
                    defs.bound_params.borrow_mut().clear();
                    ty
                })
                .collect();
            resolved
        })
        .collect();
    defs.constructions = (0..file.structs.len())
        .map(|s| {
            (file.structs[s]
                .fields
                .iter()
                .any(|f| f.ty.statement.is_some()))
            .then(|| construction_as_call(&defs, s))
        })
        .collect();
    defs.field_items = (file.structs.iter().enumerate())
        .map(|(i, s)| {
            (s.fields.iter())
                .map(|f| {
                    let written = f.function.as_ref()?;
                    match defs.quietly(written, &defs.struct_scopes[i]) {
                        Ty::Fn(items) => Some(items),
                        _ => None,
                    }
                })
                .collect()
        })
        .collect();
    (defs.env_lambdas, defs.env_owner) = env_lambdas(&defs);
    defs.env_at = (defs.env_lambdas.iter().enumerate())
        .filter_map(|(s, l)| Some((l.as_ref()?.0.pos, s)))
        .collect();
    defs.enum_scopes = file
        .enums
        .iter()
        .map(|e| defs.scope(&e.generics, &[]))
        .collect();
    defs.cases = (file.enums.iter().enumerate())
        .map(|(i, e)| {
            (e.cases.iter())
                .map(|c| c.ty.as_ref().map(|t| defs.quietly(t, &defs.enum_scopes[i])))
                .collect()
        })
        .collect();
    defs.signatures = (file.functions.iter())
        .map(|f| defs.signature_of(f))
        .collect();
    defs.trait_sigs = (file.traits.iter())
        .map(|t| {
            (t.functions.iter())
                .map(|f| {
                    let generics: Vec<Generic> =
                        t.generics.iter().chain(&f.generics).cloned().collect();
                    let mut sig = defs.signature(f, defs.scope(&generics, &[]));
                    sig.param_defaults = Vec::new();
                    if matches!(t.name.as_str(), "Eq" | "Ord") {
                        for (_, ty) in &mut sig.params {
                            if *ty == Ty::Param(1) {
                                *ty = Ty::Param(0);
                            }
                        }
                    }
                    sig
                })
                .collect()
        })
        .collect();
    for (i, im) in file.impls.iter().enumerate() {
        let info = impl_info(&defs, im);
        if let Some(info) = &info {
            defs.impls_of[info.of].push(i);
        }
        defs.impls.push(info);
    }
    defs.withouts = withouts(&defs, errors);
    defs.vector_structs = derives(&defs, errors);
    for k in 0..file.traits.len() {
        for (at, &j) in defs.impls_of[k].iter().enumerate() {
            let covered = defs.impls_of[k][..at].iter().copied().find(|&i| {
                let a = defs.impls[i].as_ref().expect("listed");
                let b = defs.impls[j].as_ref().expect("listed");
                let no_bounds = |info: &ImplInfo| {
                    info.scope.requires.is_empty()
                        && !info.scope.copy.contains(&true)
                        && !info.scope.discard.contains(&true)
                };
                let mut stack = Vec::new();
                let equivalent = defs.impl_stands_for(i, j, &mut stack)
                    && defs.impl_stands_for(j, i, &mut stack);
                let unbounded_overlap = no_bounds(a)
                    && no_bounds(b)
                    && overlaps(&defs.outs[k], a, b)
                    && !defs.more_specific(i, j, &mut stack)
                    && !defs.more_specific(j, i, &mut stack);
                a.chosen && (equivalent || unbounded_overlap)
            });
            if let (Some(earlier), Some(info)) = (covered, &mut defs.impls[j]) {
                info.chosen = false;
                info.covered_by = Some(earlier);
            }
        }
    }
    defs.impl_index = (0..file.traits.len())
        .map(|k| {
            let first_in = defs.outs[k].iter().position(|out| !*out);
            let mut idx = ImplIndex {
                first_in,
                by_head: Map::default(),
                wildcard: Vec::new(),
            };
            for &i in &defs.impls_of[k] {
                let Some(info) = &defs.impls[i] else {
                    continue;
                };
                if !info.chosen {
                    continue;
                }
                match first_in
                    .and_then(|pos| info.args.get(pos))
                    .and_then(impl_head)
                {
                    Some(head) => idx.by_head.entry(head).or_default().push(i),
                    None => idx.wildcard.push(i),
                }
            }
            idx
        })
        .collect();
    defs.cache_ready = true;
    settle_top_values(&mut defs);
    settle_top_value_bounds(&mut defs);
    settle_env_types(&mut defs);
    defs
}

/// Per-body check results cached across `Code[T]` splice rounds and reused in
/// the final check pass for bodies whose AST was not modified by splicing.
struct CachedBody {
    types: HashMap<usize, Ty>,
    drops: ownership::Drops,
    widened: HashMap<usize, Int>,
    wrapped: HashMap<usize, (Ty, usize)>,
    dyn_coerced: HashMap<usize, Ty>,
    value_calls: Set<usize>,
    call_trait_calls: Map<usize, Ty>,
    alias_constructs: HashSet<usize>,
    device_calls: Set<usize>,
    resolved_calls: Map<usize, ResolvedCall>,
    fn_values: Map<usize, usize>,
    top_value_names: Map<usize, usize>,
    named: Set<usize>,
    named_calls: Map<usize, usize>,
    proof_names: Set<usize>,
    field_receivers: Map<usize, Ty>,
    type_args: Map<usize, Vec<Ty>>,
    array_slices: Map<usize, (u64, u64)>,
    comptime_known: Set<usize>,
    comptime_alloc: Map<usize, ComptimeSite>,
    code_calls: Vec<code::CodeCallSite>,
    extended: Map<usize, Scope>,
    lambda_base: Map<usize, usize>,
    cross: Vec<(usize, usize, Error)>,
    parts_passed: Map<Pos, (usize, usize, Vec<usize>)>,
    kernel_calls: Vec<proof::KernelCall>,
    unused_effects: Vec<(Pos, String, String, Pos, String, bool)>,
    holes: Vec<Hole>,
}

impl CachedBody {
    fn take_from(checker: &mut Checker<'_>) -> Self {
        Self {
            types: std::mem::take(&mut checker.types),
            drops: std::mem::take(&mut checker.drops),
            widened: std::mem::take(&mut checker.widened),
            wrapped: std::mem::take(&mut checker.wrapped),
            dyn_coerced: std::mem::take(&mut checker.dyn_coerced),
            value_calls: std::mem::take(&mut checker.value_calls),
            call_trait_calls: std::mem::take(&mut checker.call_trait_calls),
            alias_constructs: std::mem::take(&mut checker.alias_constructs),
            device_calls: std::mem::take(&mut checker.device_calls),
            resolved_calls: std::mem::take(&mut checker.resolved_calls),
            fn_values: std::mem::take(&mut checker.fn_values),
            top_value_names: std::mem::take(&mut checker.top_value_names),
            named: std::mem::take(&mut checker.named),
            named_calls: std::mem::take(&mut checker.named_calls),
            proof_names: std::mem::take(&mut checker.proof_names),
            field_receivers: std::mem::take(&mut checker.field_receivers),
            type_args: std::mem::take(&mut checker.type_args),
            array_slices: std::mem::take(&mut checker.array_slices),
            comptime_known: std::mem::take(&mut checker.comptime_known),
            comptime_alloc: std::mem::take(&mut checker.comptime_alloc),
            code_calls: std::mem::take(&mut checker.code_calls),
            extended: std::mem::take(&mut checker.extended),
            lambda_base: std::mem::take(&mut checker.lambda_base),
            cross: std::mem::take(&mut checker.cross),
            parts_passed: std::mem::take(&mut checker.parts_passed),
            kernel_calls: std::mem::take(&mut checker.kernel_calls),
            unused_effects: std::mem::take(&mut checker.unused_effects),
            holes: std::mem::take(&mut checker.holes),
        }
    }

    /// Merges the fields read by `code::evaluate_calls` into `checker` during
    /// an intermediate splice round.
    fn merge_splice_info_into(&self, checker: &mut Checker<'_>) {
        checker
            .types
            .extend(self.types.iter().map(|(k, v)| (*k, v.clone())));
        checker
            .call_trait_calls
            .extend(self.call_trait_calls.iter().map(|(k, v)| (*k, v.clone())));
        checker.value_calls.extend(self.value_calls.iter().copied());
    }

    /// Moves all cached per-body outputs into `checker` with no cloning.
    fn move_all_into(self, checker: &mut Checker<'_>) {
        checker.types.extend(self.types);
        checker.drops.at.extend(self.drops.at);
        checker.drops.temps.extend(self.drops.temps);
        checker.drops.held.extend(self.drops.held);
        checker
            .drops
            .consumed_matches
            .extend(self.drops.consumed_matches);
        checker.widened.extend(self.widened);
        checker.wrapped.extend(self.wrapped);
        checker.dyn_coerced.extend(self.dyn_coerced);
        checker.value_calls.extend(self.value_calls);
        checker.call_trait_calls.extend(self.call_trait_calls);
        checker.alias_constructs.extend(self.alias_constructs);
        checker.device_calls.extend(self.device_calls);
        checker.resolved_calls.extend(self.resolved_calls);
        checker.fn_values.extend(self.fn_values);
        checker.top_value_names.extend(self.top_value_names);
        checker.named.extend(self.named);
        checker.named_calls.extend(self.named_calls);
        checker.proof_names.extend(self.proof_names);
        checker.field_receivers.extend(self.field_receivers);
        checker.type_args.extend(self.type_args);
        checker.array_slices.extend(self.array_slices);
        checker.comptime_known.extend(self.comptime_known);
        checker.comptime_alloc.extend(self.comptime_alloc);
        checker.code_calls.extend(self.code_calls);
        checker.extended.extend(self.extended);
        checker.lambda_base.extend(self.lambda_base);
        checker.cross.extend(self.cross);
        checker.parts_passed.extend(self.parts_passed);
        checker.kernel_calls.extend(self.kernel_calls);
        checker.unused_effects.extend(self.unused_effects);
        checker.holes.extend(self.holes);
    }
}

#[derive(Default)]
struct BodySpliceCache {
    entries: Map<Template, CachedBody>,
}

impl BodySpliceCache {
    fn invalidate(&mut self, owner: Template) {
        match owner {
            Template::Free(f) => {
                self.entries.remove(&Template::Free(f));
            }
            Template::Impl(i, _) => {
                // `Arc::make_mut` on `file.impls[i]` may clone the entire impl,
                // changing AST node addresses for all methods in `impls[i]`.
                self.entries
                    .retain(|k, _| !matches!(k, Template::Impl(idx, _) if *idx == i));
            }
            Template::Given(_, _) => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_checker_with<'a>(
    defs: &'a Defs<'a>,
    errors: Vec<Error>,
    main: usize,
    start_at: usize,
    reached: &[Item],
    unbuilt: &Set<usize>,
    body_cache: Option<&mut BodySpliceCache>,
    run_final_checks: bool,
) -> Checker<'a> {
    let mut checker = Checker::new(defs, errors);
    checker.main(main);
    for &item in reached {
        match item {
            Item::Fn(f) => checker.signature(f),
            Item::Struct(s) => checker.structure(s),
            Item::Enum(e) => checker.enumeration(e),
            Item::Trait(k) => checker.declared_trait(k),
            Item::Impl(i) => checker.implementation(i),
        }
    }
    if let Some(cache) = body_cache {
        let mut base = CachedBody::take_from(&mut checker);
        checker.base_types = std::mem::take(&mut base.types);
        let mut active_templates = Vec::new();
        for &item in reached {
            match item {
                Item::Fn(f) if defs.is_operation(f) => {}
                Item::Fn(f) => {
                    let t = Template::Free(f);
                    active_templates.push(t);
                    if let std::collections::hash_map::Entry::Vacant(slot) = cache.entries.entry(t)
                        && check_property_params(defs, f, &mut checker.errors)
                    {
                        checker.body(t);
                        slot.insert(CachedBody::take_from(&mut checker));
                    }
                }
                Item::Impl(i) if !unbuilt.contains(&i) => {
                    if let Some(info) = &defs.impls[i] {
                        for (fi, at) in info.fns.iter().enumerate() {
                            if at.is_some() {
                                let t = Template::Impl(i, fi);
                                active_templates.push(t);
                                if let std::collections::hash_map::Entry::Vacant(slot) =
                                    cache.entries.entry(t)
                                {
                                    checker.body(t);
                                    slot.insert(CachedBody::take_from(&mut checker));
                                }
                            }
                        }
                    }
                }
                Item::Impl(_) | Item::Struct(_) | Item::Enum(_) | Item::Trait(_) => {}
            }
        }
        base.types = std::mem::take(&mut checker.base_types);
        base.move_all_into(&mut checker);
        if run_final_checks {
            for &t in &active_templates {
                if let Some(cached) = cache.entries.remove(&t) {
                    cached.move_all_into(&mut checker);
                }
            }
        } else if checker.errors.is_empty() {
            for &t in &active_templates {
                if let Some(cached) = cache.entries.get(&t) {
                    checker.code_calls.extend(cached.code_calls.iter().cloned());
                }
            }
            if !checker.code_calls.is_empty() {
                for &t in &active_templates {
                    if let Some(cached) = cache.entries.get(&t) {
                        cached.merge_splice_info_into(&mut checker);
                    }
                }
            }
        }
    } else {
        for &item in reached {
            match item {
                Item::Fn(f) if defs.is_operation(f) => {}
                Item::Fn(f) => {
                    if check_property_params(defs, f, &mut checker.errors) {
                        checker.body(Template::Free(f));
                    }
                }
                Item::Impl(i) if !unbuilt.contains(&i) => {
                    if let Some(info) = &defs.impls[i] {
                        for (fi, at) in info.fns.iter().enumerate() {
                            if at.is_some() {
                                checker.body(Template::Impl(i, fi));
                            }
                        }
                    }
                }
                Item::Impl(_) | Item::Struct(_) | Item::Enum(_) | Item::Trait(_) => {}
            }
        }
    }
    if run_final_checks {
        checker.recursion(start_at, &mut Set::default(), &mut Set::default());
        for (k, f) in defs.file.functions.iter().enumerate() {
            if (is_proof(f) || defs.is_proof_fn_def(k)) && !of_prelude(f.pos) {
                checker.recursion(k, &mut Set::default(), &mut Set::default());
            }
        }
        checker.check_gpu_scopes(reached, unbuilt, start_at);
    }
    checker
}

/// The warnings for the effects functions list and nothing in them needs, at
/// the places `wanted` says, leaving out the functions used as values, which
/// may list an effect for the type they are given.
fn unused_effect_warnings(
    unused: &[(Pos, String, String, Pos, String, bool)],
    as_value: &Set<Pos>,
    wanted: impl Fn(Pos) -> bool,
) -> Vec<Error> {
    (unused.iter())
        .filter(|(pos, _, _, at, _, _)| wanted(*at) && !of_prelude(*at) && !as_value.contains(pos))
        .map(|(_, name, effect, at, fix, group)| {
            let message = if *group {
                format!(
                    "`{name}` lists `{}`, and nothing in it needs any of its effects",
                    written_name(effect)
                )
            } else {
                format!(
                    "`{name}` lists the `{}` effect, and nothing in it needs it",
                    written_name(effect)
                )
            };
            Error::new(*at, message).with_fix(format!("write `{fix}`"))
        })
        .collect()
}

/// Where reaching starts: at the function the program starts at, and, in a
/// check of the library, at everything in it.
fn roots_of(file: &File, start_at: usize, whole: bool) -> Vec<Item> {
    let mut roots = vec![Item::Fn(start_at)];
    // A proof function is called by no code, so nothing reaches it, and a
    // value at the top level is checked whether or not a function reads it.
    roots.extend(
        (file.functions.iter().enumerate())
            .filter(|(_, f)| {
                is_proof(f)
                    || f.result.as_ref().is_some_and(Type::is_syntactic_proof)
                    || crate::parser::value_name(&f.name).is_some()
            })
            .map(|(i, _)| Item::Fn(i)),
    );
    if whole {
        let in_std = |pos: Pos| of_std(pos);
        roots.extend(
            (file.functions.iter().enumerate())
                .filter(|(_, f)| in_std(f.pos))
                .map(|(i, _)| Item::Fn(i)),
        );
        roots.extend(
            (file.structs.iter().enumerate())
                .filter(|(_, s)| in_std(s.pos))
                .map(|(i, _)| Item::Struct(i)),
        );
        roots.extend(
            (file.enums.iter().enumerate())
                .filter(|(_, e)| in_std(e.pos))
                .map(|(i, _)| Item::Enum(i)),
        );
        roots.extend(
            (file.traits.iter().enumerate())
                .filter(|(_, t)| in_std(t.pos))
                .map(|(i, _)| Item::Trait(i)),
        );
        roots.extend(
            (file.impls.iter().enumerate())
                .filter(|(_, im)| in_std(im.pos))
                .map(|(i, _)| Item::Impl(i)),
        );
    }
    let mut seen: Set<Item> = Set::default();
    roots.retain(|r| seen.insert(*r));
    roots
}

/// What a name stands for in a file: the item that first defines it.
struct Names<'a> {
    functions: ScopeTable<'a, usize>,
    types: ScopeTable<'a, Item>,
    effects: ScopeTable<'a, usize>,
    units: ScopeTable<'a, usize>,
    trait_fns: Map<&'a str, Vec<(usize, usize)>>,
}

/// The standard library module that exports the functions of a numeric prelude
/// trait.
fn prelude_trait_module(name: &str) -> Option<&'static str> {
    match name {
        "Wrapping" => Some("std.int"),
        "Bits" => Some("std.bits"),
        "Float" => Some("std.float"),
        _ => None,
    }
}

/// Whether the module that wrote `name` at `pos` can call the function of
/// trait `k` without writing the trait before it: a trait the module defines,
/// a function the module lists from the trait's module, or a numeric function
/// of `std.int`, `std.bits`, or `std.float` that the compiler holds in a
/// prelude trait.
fn trait_fn_visible(file: &File, resolution: &Resolution, pos: Pos, name: &str, k: usize) -> bool {
    let t = &file.traits[k];
    let here = module_of(pos);
    if of_prelude(t.pos) {
        let Some(module) = prelude_trait_module(&t.name) else {
            return false;
        };
        return resolution
            .modules
            .get(&here)
            .is_some_and(|m| m.name == module)
            || resolution
                .import_of(here, name)
                .is_some_and(|(home, orig)| {
                    orig == name
                        && resolution
                            .modules
                            .get(&home)
                            .is_some_and(|m| m.name == module)
                });
    }
    let at = module_of(t.pos);
    if at == here {
        return true;
    }
    if here == 0 {
        return resolution
            .modules
            .get(&at)
            .is_some_and(|m| m.entry_imported.iter().any(|n| n == name));
    }
    resolution.modules.get(&here).is_some_and(|m| {
        m.imports
            .iter()
            .any(|(w, _, home)| *home == at && w == name)
    })
}

impl<'a> Names<'a> {
    /// The struct, enum, or trait that the module that wrote `name` at `pos`
    /// calls it.
    fn type_item(&self, resolution: &Resolution, pos: Pos, name: &str) -> Option<Item> {
        self.types.get_at(resolution, pos, name)
    }

    /// The function that the module that wrote `name` at `pos` calls it.
    fn function_at(&self, resolution: &Resolution, pos: Pos, name: &str) -> Option<usize> {
        self.functions.get_at(resolution, pos, name)
    }

    /// The functions of traits that the module that wrote `name` at `pos` can
    /// call without writing the trait before them.
    fn trait_fns_at<'n>(
        &'n self,
        file: &'n File,
        resolution: &'n Resolution,
        pos: Pos,
        name: &'n str,
    ) -> impl Iterator<Item = (usize, usize)> + 'n {
        let qualified = resolution.qualified(name);
        let key = qualified.map_or(name, |(_, member)| member);
        self.trait_fns
            .get(key)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |&(k, _)| match qualified {
                Some((home, _)) => {
                    let t = &file.traits[k];
                    if of_prelude(t.pos) {
                        prelude_trait_module(&t.name).is_some_and(|module| {
                            resolution
                                .modules
                                .get(&home)
                                .is_some_and(|m| m.name == module)
                        })
                    } else {
                        module_of(t.pos) == home
                    }
                }
                None => trait_fn_visible(file, resolution, pos, name, k),
            })
    }

    /// The names of the items of the file, with no mistake reported.
    fn of(file: &'a File) -> Names<'a> {
        let mut names = Names {
            functions: ScopeTable::default(),
            types: ScopeTable::default(),
            effects: ScopeTable::default(),
            units: ScopeTable::default(),
            trait_fns: Map::default(),
        };
        for (i, f) in file.functions.iter().enumerate() {
            names.functions.insert(f.pos, &f.name, i);
        }
        for (i, e) in file.effects.iter().enumerate() {
            names.effects.insert(e.pos, &e.name, i);
        }
        for (i, u) in file.units.iter().enumerate() {
            names.units.insert(u.pos, &u.name, i);
        }
        for (i, s) in file.structs.iter().enumerate() {
            names.types.insert(s.pos, &s.name, Item::Struct(i));
        }
        for (i, e) in file.enums.iter().enumerate() {
            names.types.insert(e.pos, &e.name, Item::Enum(i));
        }
        for (k, t) in file.traits.iter().enumerate() {
            names.types.insert(t.pos, &t.name, Item::Trait(k));
            for (i, f) in t.functions.iter().enumerate() {
                let list = names.trait_fns.entry(f.name.as_str()).or_default();
                if !list.iter().any(|(t, _)| *t == k) {
                    list.push((k, i));
                }
            }
        }
        names
    }
}

/// The structs and enums a written type names, following type aliases so an
/// `impl` written with an alias is reached when the underlying type is.
fn nominal_types(
    file: &File,
    names: &Names,
    resolution: &Resolution,
    ty: &Type,
    seen: &mut Set<usize>,
    out: &mut impl FnMut(Item),
) {
    for (name, pos) in type_names(ty) {
        match names.type_item(resolution, pos, name) {
            Some(Item::Struct(s)) => {
                if let Some(alias) = &file.structs[s].alias {
                    if seen.insert(s) {
                        nominal_types(file, names, resolution, alias, seen, out);
                    }
                } else {
                    out(Item::Struct(s));
                }
            }
            Some(Item::Enum(e)) => out(Item::Enum(e)),
            _ => {}
        }
    }
}

/// What the function the program starts at reaches, each item in the order
/// it is first reached. A contract is not run, so what only a `requires` or an
/// `ensures` names is reached only when `contracts` says to look in them, as
/// choosing the prelude's `impl`s does: `by <= 30` there needs `Ord`.
///
/// An `impl` of a trait that is reached, for a type that is not, is in the
/// items but is not walked, and is in the set the call gives beside them: its
/// head is checked, and nothing it holds is, until its type is reached.
fn reach(
    file: &File,
    (names, resolution): (&Names, &Resolution),
    roots: &[Item],
    contracts: bool,
) -> Reached {
    let fmt = prelude_item(file, Kind::Trait, "Fmt");
    let mut reached: Vec<Item> = roots.to_vec();
    let mut queue: Vec<Item> = roots.to_vec();
    let mut unbuilt: Set<usize> = Set::default();
    // The structs and enums each `impl` is for.
    let mut for_types: Vec<Vec<Item>> = Vec::with_capacity(file.impls.len());
    let mut seen: Set<Item> = roots.iter().copied().collect();
    for (k, t) in file.traits.iter().enumerate() {
        if !t.requires.is_empty() && seen.insert(Item::Trait(k)) {
            reached.push(Item::Trait(k));
            queue.push(Item::Trait(k));
        }
    }
    // The `impl`s that name a type in their arguments, and those of a trait,
    // each in order, so that an item finds its own without a walk of all.
    // A struct is told from an enum by the `bool`.
    let mut for_type: Map<(bool, usize), Vec<usize>> = Map::default();
    let mut of_trait: Map<usize, Vec<usize>> = Map::default();
    for (i, im) in file.impls.iter().enumerate() {
        if let Some(Item::Trait(k)) = names.type_item(resolution, im.pos, &im.name) {
            of_trait.entry(k).or_default().push(i);
        }
        let mut named: Vec<(bool, usize)> = Vec::new();
        for t in &im.args {
            nominal_types(
                file,
                names,
                resolution,
                t,
                &mut Set::default(),
                &mut |item| match item {
                    Item::Struct(s) => named.push((false, s)),
                    Item::Enum(e) => named.push((true, e)),
                    _ => {}
                },
            );
        }
        named.sort_unstable();
        named.dedup();
        for item in named {
            for_type.entry(item).or_default().push(i);
        }
        // The types the `impl` is chosen by, which are those of the arguments
        // the trait does not write `out` for: an `out` type is the answer of
        // a call that chooses the `impl`, so it is reached with it. For
        // `Try[C, R, out T]`, `??` chooses an `impl` by `C` alone because `R`
        // is discarded, so `R` is reached with the `impl`.
        let trait_item = names.type_item(resolution, im.pos, &im.name);
        let is_try = names.types.get_prelude("Try") == trait_item;
        let outs = match trait_item {
            Some(Item::Trait(k)) => Some(&file.traits[k].generics),
            _ => None,
        };
        let by = im.args.iter().enumerate().filter(|(j, _)| {
            !(is_try && *j == 1)
                && !outs.is_some_and(|g| g.get(*j).is_some_and(|g| g.out.is_some()))
        });
        let mut types = Vec::new();
        for (_, t) in by {
            nominal_types(
                file,
                names,
                resolution,
                t,
                &mut Set::default(),
                &mut |item| {
                    types.push(item);
                },
            );
        }
        for_types.push(types);
    }
    let mut i = 0;
    while i < queue.len() {
        let mut found: Vec<Item> = Vec::new();
        let built = |name: &str, found: &mut Vec<Item>| {
            found.extend(names.types.get_prelude(name));
        };
        let type_name = |name: &str, pos: Pos, found: &mut Vec<Item>| {
            found.extend(names.type_item(resolution, pos, name));
        };
        // A case written in full names its enum, and a function may be
        // passed as a value by its name.
        // A name of a parameter is the parameter in the function, so it is no
        // function of the module that has one of that name.
        let called = |values: Vec<&Expr>,
                      params: &[crate::parser::Param],
                      found: &mut Vec<Item>| {
            let all = exprs(values.iter().copied());
            for &e in &all {
                if let Expr::Field { of, .. } = e
                    && let Expr::Name { name, pos } = &**of
                {
                    type_name(name, *pos, found);
                }
                if let Expr::Name { name, pos } = e {
                    if matches!(name.as_str(), "true" | "false") {
                        built("bool", found);
                    } else if let Some(f) = names.function_at(resolution, *pos, name)
                        && !params.iter().any(|p| p.name == *name)
                    {
                        found.push(Item::Fn(f));
                    }
                }
                // A `loop` over a value runs the `each` of its `Iterate`.
                if matches!(e, Expr::Loop(l) if l.over.as_ref().is_some_and(|o| o.take.is_none())) {
                    built("Iterate", found);
                }
                // Indexing a value runs the `at` of its `Index`.
                if matches!(e, Expr::Index { .. })
                    && let Some(Item::Trait(k)) = names.types.get_prelude("Index")
                    && of_trait.contains_key(&k)
                {
                    found.push(Item::Trait(k));
                }
                // Calling a value runs the `call` of its `Call`.
                if matches!(e, Expr::Call(_))
                    && let Some(Item::Trait(k)) = names.types.get_prelude("Call")
                    && of_trait.contains_key(&k)
                {
                    found.push(Item::Trait(k));
                }
                // Arithmetic operators may dispatch to their prelude traits.
                if let Expr::Arith { op, .. } = e {
                    let trait_name = match op {
                        ArithOp::Add => Some("Add"),
                        ArithOp::Sub => Some("Sub"),
                        ArithOp::Mul => Some("Mul"),
                        ArithOp::Div => Some("Div"),
                        ArithOp::Rem => Some("Rem"),
                        ArithOp::Pow => None,
                    };
                    if let Some(name) = trait_name
                        && let Some(Item::Trait(k)) = names.types.get_prelude(name)
                        && of_trait.contains_key(&k)
                    {
                        found.push(Item::Trait(k));
                    }
                }
                if let Expr::Match(m) = e {
                    if matches!(m.form, Form::Fallback)
                        && let Expr::Call(split) = &m.of
                        && let Some(arg) = split.args.first()
                        && let Expr::Case { name, pos, .. } = &arg.value
                    {
                        match name.as_str() {
                            "some" | "none" => type_name("Option", *pos, found),
                            "ok" | "err" => type_name("Result", *pos, found),
                            "go" | "stop" => type_name("Flow", *pos, found),
                            _ => {}
                        }
                    }
                    for arm in &m.arms {
                        pattern_types_in(&arm.pattern, &mut |name, pos| {
                            type_name(name, pos, found);
                        });
                    }
                }
            }
            let calls = all.iter().filter_map(|e| match e {
                Expr::Call(call) => Some(call),
                _ => None,
            });
            for call in calls {
                // The types a call writes after its trait are named.
                for t in call.type_args.iter().filter_map(traits::expr_type) {
                    type_names_in(&t, &mut |name, pos| type_name(name, pos, found));
                }
                if let Some((q, pos)) = &call.qualifier {
                    type_name(q, *pos, found);
                    continue;
                }
                let name = call.callee.as_str();
                if let Some(f) = names.function_at(resolution, call.name_pos, name)
                    && !params.iter().any(|p| p.name == name)
                {
                    found.push(Item::Fn(f));
                    type_name(name, call.name_pos, found);
                    continue;
                }
                type_name(name, call.name_pos, found);
                // A handler of an effect is given values of the types its
                // operations write, which no name in the program may say.
                if let Some(idx) =
                    resolve_effect_index(resolution, &names.effects, call.name_pos, name)
                {
                    let effect = &file.effects[idx];
                    let home = module_of(effect.pos);
                    for f in file.functions.iter().filter(|f| {
                        crate::parser::is_operation(f)
                            && module_of(f.pos) == home
                            && effect.operations.contains(&f.name)
                    }) {
                        types_named(f, &mut |name, pos| type_name(name, pos, found));
                    }
                }
                for (k, _) in names.trait_fns_at(file, resolution, call.name_pos, name) {
                    found.push(Item::Trait(k));
                }
            }
        };
        fn collect_type_stmts<'a>(t: &'a Type, out: &mut Vec<&'a Expr>) {
            if let Some(s) = t.statement.as_deref() {
                out.push(s);
            }
            for a in &t.args {
                collect_type_stmts(a, out);
            }
        }
        let function = |f: &Function, found: &mut Vec<Item>| {
            types_named(f, &mut |name, pos| type_name(name, pos, found));
            let defaults = f.params.iter().filter_map(|p| p.default.as_ref());
            let mut ty_stmts = Vec::new();
            if contracts {
                for p in &f.params {
                    collect_type_stmts(&p.ty, &mut ty_stmts);
                }
                if let Some(res) = &f.result {
                    collect_type_stmts(res, &mut ty_stmts);
                }
            }
            let contract_exprs = (f.requires.iter().chain(&f.ensures))
                .chain(&f.decreases)
                .filter(|_| contracts)
                .chain(ty_stmts);
            called(
                values(&f.body)
                    .chain(defaults)
                    .chain(contract_exprs)
                    .collect(),
                &f.params,
                found,
            );
        };
        match queue[i] {
            Item::Fn(f) => {
                function(&file.functions[f], &mut found);
                if let Some(through) = provided_by(&file.functions[f]).and_then(|p| p.through)
                    && let Some(g) = names.function_at(resolution, file.functions[f].pos, through)
                {
                    found.push(Item::Fn(g));
                }
                // The struct of its arguments is reached with a function
                // that has one, which `Function` is given to.
                let pos = file.functions[f].pos;
                if let Some((_, made, _)) = (file.args.iter()).find(|(at, ..)| *at == pos) {
                    found.extend(names.type_item(resolution, pos, made));
                }
            }
            Item::Struct(si) => {
                let s = &file.structs[si];
                for ty in s.fields.iter().map(|f| &f.ty).chain(&s.alias) {
                    type_names_in(ty, &mut |name, pos| type_name(name, pos, &mut found));
                }
                bounds_named(&s.generics, &mut |name, pos| {
                    type_name(name, pos, &mut found)
                });
                let defaults = s.fields.iter().filter_map(|f| f.default.as_ref());
                // What a proof field says is a contract, which is reached
                // only where contracts are looked in.
                let mut statements = Vec::new();
                if contracts {
                    for f in &s.fields {
                        collect_type_stmts(&f.ty, &mut statements);
                    }
                    if let Some(alias) = &s.alias {
                        collect_type_stmts(alias, &mut statements);
                    }
                }
                called(defaults.chain(statements).collect(), &[], &mut found);
                found.extend(
                    for_type
                        .get(&(false, si))
                        .into_iter()
                        .flatten()
                        .map(|&i| Item::Impl(i)),
                );
            }
            Item::Enum(ei) => {
                let e = &file.enums[ei];
                for t in e.cases.iter().filter_map(|c| c.ty.as_ref()) {
                    type_names_in(t, &mut |name, pos| type_name(name, pos, &mut found));
                }
                bounds_named(&e.generics, &mut |name, pos| {
                    type_name(name, pos, &mut found)
                });
                found.extend(
                    for_type
                        .get(&(true, ei))
                        .into_iter()
                        .flatten()
                        .map(|&i| Item::Impl(i)),
                );
            }
            Item::Trait(k) => {
                let t = &file.traits[k];
                // The `Fmt` a type is given runs its `Repr`.
                if k == fmt {
                    built("Repr", &mut found);
                }
                for f in &t.functions {
                    function(f, &mut found);
                }
                bounds_named(&t.generics, &mut |name, pos| {
                    type_name(name, pos, &mut found)
                });
                for &i in of_trait.get(&k).into_iter().flatten() {
                    found.push(Item::Impl(i));
                }
            }
            Item::Impl(i) => {
                let im = &file.impls[i];
                type_name(&im.name, im.pos, &mut found);
                for t in &im.args {
                    type_names_in(t, &mut |name, pos| type_name(name, pos, &mut found));
                }
                bounds_named(&im.generics, &mut |name, pos| {
                    type_name(name, pos, &mut found)
                });
                needs_named(&im.requires, &mut |name, pos| {
                    type_name(name, pos, &mut found)
                });
                for f in &im.functions {
                    function(f, &mut found);
                }
            }
        }
        for item in found {
            let held = match item {
                Item::Impl(k) => for_types[k].iter().all(|t| seen.contains(t)),
                _ => true,
            };
            if seen.insert(item) {
                reached.push(item);
                match item {
                    Item::Impl(k) if !held => {
                        unbuilt.insert(k);
                    }
                    _ => queue.push(item),
                }
            } else if let Item::Impl(k) = item
                && held
                && unbuilt.remove(&k)
            {
                queue.push(item);
            }
        }
        i += 1;
    }
    Reached {
        items: reached,
        unbuilt,
    }
}

/// What the program reaches.
struct Reached {
    /// The items, in the order each is first reached.
    items: Vec<Item>,
    /// The `impl`s whose heads are checked and nothing more.
    unbuilt: Set<usize>,
}

/// The modules of a library, each with its name and its source, and the files
/// of a project, which give the modules the standard library does not hold.
/// The standard library is the files of `std/`.
pub struct Library<'a> {
    /// Whether this library includes the built-in embedded `std/` modules
    /// (looked up directly in the static integer table in O(1) with zero allocation).
    include_std: bool,
    /// Custom or overriding modules by short name (without `"std."`), holding
    /// `(source, is_embedded)`. Empty (zero heap allocation) for `standard()`
    /// and `in_project()`.
    overrides: Map<&'a str, (&'a str, bool)>,
    /// Insertion order of `overrides` keys for deterministic enumeration.
    override_order: Vec<&'a str>,
    project: Option<Project<'a>>,
}

/// The files a project's modules are in.
struct Project<'a> {
    /// The source of the module with a name written as in a `use`, as
    /// `db.transaction`, when a file holds it.
    files: &'a dyn crate::Source,
    /// The module the file that is built is, when its path gives it a name.
    /// Nothing imports from it.
    entry: Option<&'a str>,
}

impl<'a> Library<'a> {
    /// The library of the modules, given as a name and a source each.
    pub fn new(modules: &[(&'a str, &'a str)]) -> Library<'a> {
        Self::from_slice(modules, false)
    }

    /// Like `new`, but marks each module as an embedded standard library module.
    pub fn embedded(modules: &[(&'a str, &'a str)]) -> Library<'a> {
        Self::from_slice(modules, true)
    }

    fn from_slice(modules: &[(&'a str, &'a str)], embedded: bool) -> Library<'a> {
        let mut overrides = Map::default();
        let mut override_order = Vec::with_capacity(modules.len());
        for &(name, source) in modules {
            if !overrides.contains_key(name) {
                overrides.insert(name, (source, embedded));
                override_order.push(name);
            }
        }
        Library {
            include_std: false,
            overrides,
            override_order,
            project: None,
        }
    }

    /// The standard library, which the executable holds.
    pub fn standard() -> Library<'static> {
        Library {
            include_std: true,
            overrides: Map::default(),
            override_order: Vec::new(),
            project: None,
        }
    }

    /// The standard library, and the modules of a project, which `files` gives
    /// by their names. `entry` is the module the built file is.
    pub fn in_project(files: &'a dyn crate::Source, entry: Option<&'a str>) -> Library<'a> {
        Library {
            project: Some(Project { files, entry }),
            ..Library::standard()
        }
    }

    /// `in_project`, with `std.net` and `std.http` as `smith --watch` builds
    /// them, which keeps the socket a run listens on, answers the first request
    /// of every accepted connection whole, and closes kept connections when told
    /// to stop, as `watched_net` and `watched_http` say.
    pub fn in_project_watched(files: &'a dyn crate::Source, entry: Option<&'a str>) -> Library<'a> {
        Library::in_project(files, entry)
            .with_module("net", watched_net())
            .with_module("http", watched_http())
    }

    /// `in_project`, with `std.random` as `smith test` builds it, which
    /// records the choices a property draws, as `tested_random` says.
    pub fn in_project_tested(files: &'a dyn crate::Source, entry: Option<&'a str>) -> Library<'a> {
        Library::in_project(files, entry).with_module("random", tested_random())
    }

    /// The library with the module of the name given the text.
    pub(crate) fn with_module(mut self, name: &str, text: &'static str) -> Library<'a> {
        if let Some(slot) = self.overrides.get_mut(name) {
            *slot = (text, false);
        } else if self.include_std
            && let Some(idx) = library_index(name)
        {
            let static_name = library_name(idx);
            self.overrides.insert(static_name, (text, false));
            self.override_order.push(static_name);
        }
        self
    }

    /// Replaces the module of the name with `text`, or adds it when the
    /// library does not have one of that name.
    pub fn replace_module(&mut self, name: &'a str, text: &'a str) {
        if let Some(slot) = self.overrides.get_mut(name) {
            *slot = (text, false);
            return;
        }
        self.overrides.insert(name, (text, false));
        self.override_order.push(name);
    }

    /// All module short names in this library, in deterministic order. Only
    /// called when enumerating the whole library or reporting diagnostics.
    fn module_names(&self) -> Vec<&'a str> {
        if !self.include_std {
            return self.override_order.clone();
        }
        let mut names: Vec<&'a str> = library_names().collect();
        for &name in &self.override_order {
            if library_index(name).is_none() {
                names.push(name);
            }
        }
        names
    }

    /// Whether `module` is an embedded standard library module built into the
    /// compiler, rather than a custom or replaced module.
    fn is_embedded(&self, module: &str) -> bool {
        let Some(short) = module.strip_prefix("std.") else {
            return false;
        };
        if let Some(&(_, embedded)) = self.overrides.get(short) {
            return embedded;
        }
        self.include_std && library_index(short).is_some()
    }

    /// Whether this library uses the unmodified built-in `std/` with zero overrides.
    pub(crate) fn has_no_std_overrides(&self) -> bool {
        self.include_std && self.overrides.is_empty()
    }

    /// The index into `STD_MODULES` when `module` is an unmodified
    /// built-in standard library module (same source as `library_source`),
    /// so its parsed items may be shared in the per-process cache.
    pub(crate) fn builtin_std_index(&self, module: &str) -> Option<usize> {
        let short = module.strip_prefix("std.")?;
        if let Some(&(source, embedded)) = self.overrides.get(short) {
            if !embedded {
                return None;
            }
            let idx = library_index(short)?;
            let builtin = library_source_at(idx);
            return (std::ptr::eq(source.as_ptr(), builtin.as_ptr())
                && source.len() == builtin.len())
            .then_some(idx);
        }
        self.include_std.then(|| library_index(short)).flatten()
    }

    /// The source of the module with a name written as in a `use`.
    pub(crate) fn source(&self, module: &str) -> Option<std::borrow::Cow<'a, str>> {
        match module.split_once('.') {
            Some(("std", short)) => {
                if let Some(&(s, _)) = self.overrides.get(short) {
                    return Some(s.into());
                }
                self.include_std
                    .then(|| library_source(short).map(Into::into))
                    .flatten()
            }
            _ if module == "std" => None,
            _ => self.project.as_ref()?.files.source(module).map(Into::into),
        }
    }

    /// Whether `module` is a module itself (a standard library module, a
    /// project file, or the project entry file).
    pub(crate) fn has_module(&self, module: &str) -> bool {
        if let Some(project) = &self.project
            && project.entry == Some(module)
        {
            return true;
        }
        self.source(module).is_some()
    }

    /// Whether `use <prefix> (<names>)` is a grouped module import (importing
    /// submodules `<prefix>.<name>`) rather than a name-list import from a
    /// module `<prefix>`.
    ///
    /// `std` is always a module group. Any other prefix is a module group when
    /// `<prefix>` itself is not a module and at least one `<prefix>.<name>` is
    /// a module.
    pub(crate) fn is_module_group(&self, prefix: &str, names: &[&str]) -> bool {
        if prefix == "std" {
            return true;
        }
        if self.has_module(prefix) {
            return false;
        }
        names
            .iter()
            .any(|name| self.has_module(&format!("{prefix}.{name}")))
    }
}

/// `std.net` as `smith --watch` builds it into the programs it runs, and into no
/// other. The handler of `net` there asks `smith --watch` for the socket it
/// listens on, and gives `.closed` from `accept` when `smith --watch` closes the
/// control socket, and from every `read` of a kept or outgoing connection once
/// it is closed, which a read that waits is woken for. A freshly accepted
/// connection starts with `kept: false` so its first request is read and
/// answered whole even when the control socket closes right after `accept`. It
/// is the module with lines added to `Connection` and the functions that listen,
/// accept, connect, and read, and the functions of `net_watched.smith` after it,
/// so that the module every other program is built with is not changed by it.
fn watched_net() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let mut text = library_text("net").to_string();
        let stop = "if told_to_stop() { return .err(.closed(address_text(l.host, l.port))) }";
        // A read of a kept or outgoing connection once the run is told to stop
        // gives `.closed`, before it looks for bytes, and so does a read that
        // waited when the telling came. A freshly accepted connection (`kept:
        // false`) finishes reading its first request before `std.http` marks it
        // kept.
        let read_closed = "return .err(.closed(address_text(c.host, c.port)))";
        let read_stop = format!("if c.kept and told_to_stop() {{ {read_closed} }}");
        // What each place is, and what it is made.
        let additions = [
            (
                "pub struct Connection {\n  handle: Descriptor\n  opened: bool\n  pub host: str\n  pub port: 0..65536\n}\n".to_string(),
                "pub struct Connection {\n  handle: Descriptor\n  opened: bool\n  kept: bool\n  pub host: str\n  pub port: 0..65536\n}\n".to_string(),
            ),
            (
                "  Connection(handle: handle, opened: false, host: \"\", port: 0)\n".to_string(),
                "  Connection(handle: handle, opened: false, kept: true, host: \"\", port: 0)\n".to_string(),
            ),
            (
                "fn system_listen_on(host: str, wanted: Port) -> Result[Listener, NetError] <Alloc> {\n  port = number_of(wanted)\n".to_string(),
                "fn system_listen_on(host: str, wanted: Port) -> Result[Listener, NetError] <Alloc> {\n  port = number_of(wanted)\n  if watched() { return watched_listen_on(host, port) }\n".to_string(),
            ),
            (
                "      if not on_windows() { wait_to_read(l.handle) }\n".to_string(),
                format!("      if not on_windows() {{ wait_to_read(l.handle) }}\n      {stop}\n"),
            ),
            (
                "      if got >= 0 { return .ok(Connection(handle: got, opened: true, host: l.host, port: l.port)) }\n".to_string(),
                "      if got >= 0 { return .ok(Connection(handle: got, opened: true, kept: false, host: l.host, port: l.port)) }\n".to_string(),
            ),
            (
                "  loop attempt in 0..64 {\n    fd = __system(3, l.handle, 0, 0, 0, 0, 0)\n".to_string(),
                format!("  loop attempt in 0..64 {{\n    {stop}\n    fd = __system(3, l.handle, 0, 0, 0, 0, 0)\n"),
            ),
            (
                "    if fd >= 0 { return .ok(Connection(handle: fd, opened: true, host: l.host, port: l.port)) }\n".to_string(),
                "    if fd >= 0 { return .ok(Connection(handle: fd, opened: true, kept: false, host: l.host, port: l.port)) }\n".to_string(),
            ),
            (
                "  .ok(Connection(handle: fd, opened: true, host: host, port: port))\n".to_string(),
                "  .ok(Connection(handle: fd, opened: true, kept: true, host: host, port: port))\n".to_string(),
            ),
            (
                "fn system_read(c: Connection, most: 1..18446744073709551616) -> Result[Got, NetError] <Alloc, Tasks> {\n  if not c.opened { return .err(not_opened(address_text(c.host, c.port), \"read\", c.handle)) }\n".to_string(),
                format!("fn system_read(c: Connection, most: 1..18446744073709551616) -> Result[Got, NetError] <Alloc, Tasks> {{\n  if not c.opened {{ return .err(not_opened(address_text(c.host, c.port), \"read\", c.handle)) }}\n  {read_stop}\n"),
            ),
            (
                "      if got == would_block() {\n        wait_to_read(c.handle)\n".to_string(),
                format!("      if got == would_block() {{\n        if c.kept {{ if not wait_to_read_or_stop(c.handle) {{ {read_closed} }} }} else {{ wait_to_read(c.handle) }}\n"),
            ),
        ];
        for (at, made) in additions {
            assert_eq!(
                text.matches(at.as_str()).count(),
                1,
                "std.net has changed under smith --watch: {at}"
            );
            text = text.replace(at.as_str(), &made);
        }
        text.push('\n');
        text.push_str(include_str!("net_watched.smith"));
        text
    })
}

/// `std.http` as `smith --watch` builds it into the programs it runs, and into
/// no other. After answering the first request on an accepted connection, it
/// marks the connection kept via `kept_connection` so that subsequent reads on
/// the kept connection give `.closed` once `smith --watch` tells the run to
/// stop.
fn watched_http() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let mut text = library_text("http").to_string();
        let additions = [
            (
                "use std.net (Connection, Listener, Net, NetError, accept, close, listen_on, read, stop, write)\n",
                "use std.net (Connection, Listener, Net, NetError, accept, close, kept_connection, listen_on, read, stop, write)\n",
            ),
            (
                "fn serve_connection[T](c: Connection, body: fn() -> T <Http, Sse>) <Net, Alloc, Diverge>\n  requires Discard[T]\n{\n  loop {\n    if not serve_round(c, body) { break }\n  }\n}\n",
                "fn serve_connection[T](c: take Connection, body: fn() -> T <Http, Sse>) <Net, Alloc, Diverge>\n  requires Discard[T]\n{\n  if not serve_round(c, body) {\n    close(take c)\n    return\n  }\n  kept = kept_connection(take c)\n  loop {\n    if not serve_round(kept, body) { break }\n  }\n  close(take kept)\n}\n",
            ),
            (
                "        _ = spawn {\n          serve_connection(c, body)\n          close(take c)\n        }\n",
                "        _ = spawn {\n          serve_connection(take c, body)\n        }\n",
            ),
            (
                "      .ok(c) {\n        serve_connection(c, body)\n        close(take c)\n      }\n",
                "      .ok(c) {\n        serve_connection(take c, body)\n      }\n",
            ),
        ];
        for (at, made) in additions {
            assert_eq!(
                text.matches(at).count(),
                1,
                "std.http has changed under smith --watch: {at}"
            );
            text = text.replace(at, made);
        }
        text
    })
}

/// `std.random` as `smith test` builds it into the program of the tests, and
/// into no other. A `Key` there also holds its place in the tree of splits,
/// 0 for a key that is made and `2p + 1` and `2p + 2` for the two that
/// `split` gives of the key at `p`, and the address of the table of the run of
/// a property, which is 0 for a key that is not given to one. `bits` of a key
/// with a table asks `__choice` for the choice of its place, which reads the
/// one the table holds or records the one Threefry draws. The functions of
/// `random_tested.smith` follow the module: what the program of the tests
/// runs a property with, and shrinks a failure by.
fn tested_random() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let mut text = library_text("random").to_string();
        let changes = [
            (
                "pub struct Key {\n  a: u64\n  b: u64\n}",
                "pub struct Key {\n  a: u64\n  b: u64\n  place: u64\n  record: u64\n}",
            ),
            (
                "fn key_of(words: Words) -> Key { Key(a: words.first, b: words.second) }",
                "fn key_of(words: Words) -> Key { Key(a: words.first, b: words.second, place: 0, record: 0) }",
            ),
            (
                "pub fn bits(key: take Key) -> u64 {\n  threefry(Words(first: 0, second: 0), Words(first: key.a, second: key.b)).first\n}",
                "pub fn bits(key: take Key) -> u64 {\n  drawn = threefry(Words(first: 0, second: 0), Words(first: key.a, second: key.b)).first\n  if key.record == 0 { drawn } else { __choice(key.record, key.place, drawn) }\n}",
            ),
            (
                "  (key_of(threefry(Words(first: 1, second: 0), at)), key_of(threefry(Words(first: 2, second: 0), at)))",
                "  below = wrapping_mul(key.place, 2)\n  (child(threefry(Words(first: 1, second: 0), at), wrapping_add(below, 1), key.record), child(threefry(Words(first: 2, second: 0), at), wrapping_add(below, 2), key.record))",
            ),
            ("use std.list (freeze, push)\n", "use std.list (copy, freeze, push)\n"),
            (
                "use std.int (wrapping_add, wrapping_shift_left, wrapping_sub)",
                "use std.int (wrapping_add, wrapping_mul, wrapping_shift_left, wrapping_sub)",
            ),
        ];
        for (at, made) in changes {
            assert_eq!(
                text.matches(at).count(),
                1,
                "std.random has changed under smith test: {at}"
            );
            text = text.replace(at, made);
        }
        text.push('\n');
        text.push_str(include_str!("random_tested.smith"));
        text
    })
}

/// The source of a module of the standard library, which errors in it show a
/// line of.
pub fn library_text(module: &str) -> &'static str {
    library_source(module).unwrap_or("")
}

/// How far apart the lines of two modules are, so that a place in a module is
/// told from one in the file or the prelude, and from one in another module,
/// by its line alone. The prelude is at line 0, the file below the first step,
/// and the module numbered `n` is at `n * STEP` and the lines after it.
pub(crate) const STEP: usize = 1 << 32;

/// The number of the first module of a project. Those of the standard library
/// are numbered below it, so that a place says which kind of module it is in.
const FIRST_PROJECT: usize = 1 << 16;

/// The module that holds the prelude, whose items are written as they are.
const PRELUDE_MODULE: &str = "std.prelude";

/// What kind of item of a module a lookup is for.
#[derive(Clone, Copy)]
enum Kind {
    Trait,
    Struct,
    Enum,
}

/// The name each item of each module of the standard library that the program
/// reads has in the file, by the module and the name the module gives it. The
/// file writes an item as the program lists it, as another name when the
/// program lists it with `as`, and with its module after it when the program
/// lists it not at all, so what the file calls an item says nothing of what
/// the item is.
#[derive(Clone, Default)]
struct Items(Vec<std::rc::Rc<Naming>>);

/// The place, among the file's traits, structs, or enums, of the item that the
/// library defines with the name `name` in the module `module`, written as
/// `std.serialize`, or `None` when the program does not read the module.
/// Every lookup of an item of the library goes through this function, so that
/// what the compiler leans on is in the calls of it, and a name that `std/`
/// no longer defines stops the compiler at once, saying which.
fn library_item(file: &File, items: &Items, module: &str, kind: Kind, name: &str) -> Option<usize> {
    // The module the item is in, or `None` for the prelude.
    let number = if module == PRELUDE_MODULE {
        None
    } else {
        let naming = items.0.iter().find(|n| n.name == module)?;
        if name.starts_with("__") {
            not_defined(module, kind, name)
        }
        Some(naming.number)
    };
    let home = |pos: Pos| match number {
        None => of_prelude(pos),
        Some(number) => module_of(pos) == number,
    };
    let at = match kind {
        Kind::Trait => (file.traits.iter()).position(|t| t.name == name && home(t.pos)),
        Kind::Struct => (file.structs.iter()).position(|s| s.name == name && home(s.pos)),
        Kind::Enum => (file.enums.iter()).position(|e| e.name == name && home(e.pos)),
    };
    Some(at.unwrap_or_else(|| not_defined(module, kind, name)))
}

/// An item of the prelude, which every program has.
/// A trait of the prelude that is read only for a program that calls for it,
/// or `None` when it is not read.
fn try_prelude_trait(file: &File, name: &str) -> Option<usize> {
    (file.traits.iter()).position(|t| t.name == name && of_prelude(t.pos))
}

fn prelude_item(file: &File, kind: Kind, name: &str) -> usize {
    library_item(file, &Items::default(), PRELUDE_MODULE, kind, name).expect("the prelude is read")
}

fn not_defined(module: &str, kind: Kind, name: &str) -> ! {
    let kind = match kind {
        Kind::Trait => "trait",
        Kind::Struct => "struct",
        Kind::Enum => "enum",
    };
    panic!(
        "internal error: the compiler needs the {kind} `{name}` of the module `{module}`, and the module does not define it"
    )
}

/// The module of the standard library, written as after `std.`, that a name
/// the prelude does not hold is imported from: the module that exports it or
/// the one that holds an effect the compiler builds.
fn std_home(name: &str) -> Option<&'static str> {
    if PRELUDE_LISTED.contains(&name)
        || for_arrays::is_reduction_name(name)
        || for_arrays::is_array_helper_name(name)
        || name == "map"
    {
        return None;
    }
    library_export_home(name)
}

/// The prelude trait that declares a function with this name, if any.
fn prelude_trait_for_fn(name: &str) -> Option<&'static str> {
    match name {
        "eq" => Some("Eq"),
        "compare" => Some("Ord"),
        "add" => Some("Add"),
        "sub" => Some("Sub"),
        "mul" => Some("Mul"),
        "div" => Some("Div"),
        "rem" => Some("Rem"),
        "pow" => Some("Pow"),
        "neg" => Some("Neg"),
        "at" => Some("Index"),
        "call" => Some("Call"),
        "hash" => Some("Hash"),
        "convert" => Some("Convert"),
        "fmt" => Some("Fmt"),
        "repr" => Some("Repr"),
        "exit" => Some("Exit"),
        "split" => Some("Try"),
        _ => None,
    }
}

/// Whether a definition is in a module of the library or of the project.
fn of_library(pos: Pos) -> bool {
    pos.line >= STEP
}

/// Whether a definition is in a module of the standard library, which the
/// compiler builds functions for.
fn of_std(pos: Pos) -> bool {
    (STEP..FIRST_PROJECT * STEP).contains(&pos.line)
}

/// The number of the module a place is in: 0 for the file and the prelude.
fn module_of(pos: Pos) -> usize {
    pos.line / STEP
}

/// A name as its module wrote it, without the module that renaming adds.
fn written_name(name: &str) -> &str {
    name.split('@').next().unwrap_or(name)
}

/// The name of each module the places of a file say, by its number, as the map
/// of an executable writes it: `std.console`, `db.transaction`, and for the
/// file that is built, which is number 0, the module its path gives it, or
/// `main` when it has none.
fn module_names(labels: &[(usize, String)], library: &Library) -> Vec<(usize, String)> {
    let entry = library.project.as_ref().and_then(|p| p.entry);
    let mut names = vec![(0, entry.unwrap_or("main").to_string())];
    for (number, label) in labels {
        let name = if *number < FIRST_PROJECT {
            format!("std.{label}")
        } else {
            label.trim_end_matches(".smith").replace('/', ".")
        };
        names.push((*number, name));
    }
    names
}

/// The errors with a place in a module, given as that module and the place
/// in its file. `labels` are the modules read, each by its number.
fn localize(errors: Vec<Error>, labels: &[(usize, String)]) -> Vec<Error> {
    const SYNTHETIC_COL: usize = 1 << 24;
    errors
        .into_iter()
        .map(|mut e| {
            if of_library(e.pos)
                && let Some((_, label)) = labels.iter().find(|(n, _)| *n == module_of(e.pos))
            {
                e.module = Some(label.clone());
                e.pos.line %= STEP;
            }
            if e.pos.col >= SYNTHETIC_COL {
                e.pos.col = 1;
            }
            e
        })
        .collect()
}

/// The items of a module of the standard library, which are read when the
/// program reaches them: where each is in the source, and which are read.
struct Pieces {
    list: Vec<Piece>,
    /// The places in `list` of the items that are neither a `use` nor an
    /// `impl`, in the order of their names.
    named: Vec<u32>,
    /// The places of the `impl`s, in the order of their traits' names.
    impls: Vec<u32>,
    /// Which are read.
    loaded: Vec<bool>,
}

impl Pieces {
    fn new(source: &str, list: Vec<Piece>) -> Pieces {
        let name = |i: &u32| &source[list[*i as usize].name.0..list[*i as usize].name.1];
        let mut named: Vec<u32> = Vec::with_capacity(list.len());
        let mut impls: Vec<u32> = Vec::new();
        for (i, p) in list.iter().enumerate() {
            match p.kind {
                PieceKind::Use | PieceKind::Without | PieceKind::Derive => {}
                PieceKind::Impl => impls.push(i as u32),
                _ => named.push(i as u32),
            }
        }
        named.sort_by(|a, b| name(a).cmp(name(b)));
        impls.sort_by(|a, b| name(a).cmp(name(b)));
        let loaded = vec![false; list.len()];
        Pieces {
            list,
            named,
            impls,
            loaded,
        }
    }

    /// The items with the name, among `of`, which is `named` or `impls`.
    fn find<'p>(&'p self, source: &str, of: &'p [u32], name: &str) -> &'p [u32] {
        let at = |i: &u32| {
            let p = &self.list[*i as usize];
            &source[p.name.0..p.name.1]
        };
        let from = of.partition_point(|i| at(i) < name);
        let to = from + of[from..].partition_point(|i| at(i) == name);
        &of[from..to]
    }

    /// The items with the name, among `of`, that are of one of the kinds.
    fn find_kind<'p>(
        &'p self,
        source: &str,
        of: &'p [u32],
        name: &str,
        kinds: &'p [PieceKind],
    ) -> impl Iterator<Item = usize> + 'p {
        (self.find(source, of, name).iter())
            .map(|&i| i as usize)
            .filter(|&i| kinds.contains(&self.list[i].kind))
    }
}

/// What a name that is looked up may be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// A struct or an enum, where the name is written as a type.
    Type,
    /// A function, or a struct or an enum, where a call or a value names it.
    Any,
}

impl Ask {
    /// The kinds of item the name may be.
    fn kinds(self) -> &'static [PieceKind] {
        self.kinds_not(0)
    }

    /// Which kinds of item are asked for, as bits.
    fn bits(self) -> u8 {
        match self {
            Ask::Type => 2,
            Ask::Any => 3,
        }
    }

    /// The kinds of item the name may be that the asks in `done` did not ask for.
    fn kinds_not(self, done: u8) -> &'static [PieceKind] {
        match self.bits() & !done {
            1 => &[PieceKind::Fn],
            2 => &[PieceKind::Struct, PieceKind::Enum],
            3 => &[PieceKind::Fn, PieceKind::Struct, PieceKind::Enum],
            _ => &[],
        }
    }
}

/// A module that a `use` names, read.
struct Module<'a> {
    /// The source, which the places of `pieces` are in.
    source: std::borrow::Cow<'a, str>,
    /// The items that are read when they are reached, when the module is
    /// divided into them.
    pieces: Option<Pieces>,
    /// The names the module defines that are read with it, which are all of
    /// them unless it is divided.
    defined: HashSet<String>,
    /// The names the compiler builds, which the module's source only wraps.
    held: HashSet<String>,
    /// The name as a `use` writes it, such as `std.list` or `db.transaction`.
    name: String,
    /// What an error in it says the module is: the name of a module of the
    /// standard library, and the path of the file of a module of a project.
    label: String,
    file: File,
    /// The names a `use` may list: those its source writes with `pub`, the
    /// functions of the traits it writes with `pub`, and the operations of the
    /// effects it writes with `pub`.
    exports: Vec<String>,
    /// The names the module lists from others, each with the module it takes
    /// it from, by its place among those read.
    imports: Vec<Import>,
    /// The modules the module imports itself, each by the name it is written
    /// as, with the module by its place among those read.
    aliases: Vec<(String, usize)>,
    /// The names the file that is built lists from it, as they are.
    entry_imported: Vec<String>,
    /// The names the file that is built lists from it with `as`, each with
    /// the name it is given.
    entry_aliased: Vec<(String, String)>,
    /// The number the module's places are at, as `STEP` says.
    number: usize,
    /// Whether `values::module_alone` stripped whole-number-generic items from
    /// this standard-library module while checking a program (not whole-library).
    stripped_std: bool,
    /// Per-process cache for this module when it is an unmodified built-in
    /// embedded `std/` module.
    cached: Option<&'static CachedStdModule>,
}

impl Module<'_> {
    fn skip_unused_imports(&self) -> bool {
        self.pieces.is_some() || self.stripped_std
    }
}

impl Module<'_> {
    /// Whether the module defines the name.
    fn defines(&self, name: &str) -> bool {
        self.defined.contains(name)
            || self
                .pieces
                .as_ref()
                .is_some_and(|p| !p.find(&self.source, &p.named, name).is_empty())
    }

    /// Whether the module exports the name.
    fn exports(&self, name: &str) -> bool {
        self.exports.iter().any(|e| e == name)
            || self.pieces.as_ref().is_some_and(|p| {
                p.find(&self.source, &p.named, name)
                    .iter()
                    .any(|&i| p.list[i as usize].public)
            })
    }
}

/// A name a module lists from another.
struct Import {
    /// The name in the module that lists it, which `as` may have given.
    written: String,
    /// The name in the module it is from.
    name: String,
    /// The module it is from, by its place among those read.
    from: usize,
}

/// The tokens with each place moved to the module's lines.
fn shifted(tokens: &[crate::lexer::Token], base: usize) -> Vec<crate::lexer::Token> {
    use crate::lexer::{Piece, Tok};
    tokens
        .iter()
        .map(|t| {
            let tok = match &t.tok {
                Tok::Interp(pieces) => Tok::Interp(
                    pieces
                        .iter()
                        .map(|p| match p {
                            Piece::Expr(inner) => Piece::Expr(shifted(inner, base)),
                            text => text.clone(),
                        })
                        .collect(),
                ),
                other => other.clone(),
            };
            let mut pos = t.pos;
            pos.line += base;
            crate::lexer::Token {
                tok,
                pos,
                note: t.note.clone(),
            }
        })
        .collect()
}

/// The names a file defines: its functions, types, and traits, and the
/// functions of its traits.
fn defined_names(file: &File) -> HashSet<&str> {
    (file
        .functions
        .iter()
        .map(|f| crate::parser::value_name(&f.name).unwrap_or(&f.name)))
    .chain(file.structs.iter().map(|s| s.name.as_str()))
    .chain(file.enums.iter().map(|e| e.name.as_str()))
    .chain(file.effects.iter().map(|e| e.name.as_str()))
    .chain(file.units.iter().map(|u| u.name.as_str()))
    .chain(file.traits.iter().flat_map(|t| {
        std::iter::once(t.name.as_str()).chain(t.functions.iter().map(|f| f.name.as_str()))
    }))
    .collect()
}

/// Bookkeeping for a user `.smith` module read during resolution so its parsed
/// AST and verified proof spans can be persisted to the on-disk cache.
struct UserModuleCacheRecord {
    key: [u8; 32],
    number: usize,
    encoded_file: Vec<u8>,
    prior_unshifted_spans: Vec<(Pos, Pos)>,
    from_cache: bool,
}

/// Whether a standalone module of this name may import `pub` items from the
/// project's entry module (such as `main.smith`): test files (`*_test.smith`)
/// and `project.smith`.
fn may_import_entry(module: &str) -> bool {
    module == "project"
        || module
            .rsplit('.')
            .next()
            .and_then(|s| s.strip_suffix("_test"))
            .is_some_and(|stem| !stem.is_empty())
}

/// The modules a file imports, read once each, and what each file lists from
/// them.
struct Resolver<'l, 'a, 'm> {
    library: &'l Library<'a>,
    /// Whether every module is read whole, as a check of the library does.
    whole: bool,
    /// Whether `Resolver` is checking a standalone module (such as an unreached
    /// test file or `project.smith`) rather than building the entry file.
    checking_module: bool,
    read: Vec<Module<'a>>,
    /// Every module a read was tried for, by number, with its label.
    labels: Vec<(usize, String)>,
    /// The place among `read` of each module read, by name. `None` is one
    /// whose file is wrong, which is said once.
    by_name: HashMap<String, Option<usize>>,
    /// The modules whose own `use` lines are being read, the last the newest.
    open: Vec<String>,
    errors: Vec<Error>,
    warnings: Vec<Error>,
    /// Where a name written with a module is refused, which the checker
    /// would refuse again as a call of a name that is not there.
    refused: Vec<Pos>,
    /// The errors for names of the standard library that a file uses and does
    /// not import, which `refused` must not remove.
    unimported: Vec<Error>,
    next_std: usize,
    next_project: usize,
    /// The module of the standard library that exports each name, the first of
    /// them where two do, which is worked out when an error first needs it.
    homes: std::cell::OnceCell<HashMap<std::borrow::Cow<'a, str>, &'a str>>,
    /// Merkle key graph for on-disk user module caching, when enabled.
    merkle: Option<&'m mut module_cache::MerkleGraph>,
    /// Shifted verified spans loaded from cache-hit user modules.
    verified_spans: Map<usize, Vec<(Pos, Pos)>>,
    /// User modules eligible to be written or updated in the on-disk cache.
    user_cache_records: Vec<UserModuleCacheRecord>,
    /// Indices of built-in `std/` modules read during this check, so flushing
    /// dirty on-disk module caches only inspects imported modules.
    read_std_indices: Vec<usize>,
}

/// Whose `use` lines are being read.
#[derive(Clone, Copy)]
enum Reader {
    /// The file that is built.
    Entry,
    /// A module, by its place among those read.
    Module(usize),
}

impl<'l, 'a, 'm> Resolver<'l, 'a, 'm> {
    fn new(library: &'l Library<'a>) -> Self {
        Resolver {
            library,
            whole: false,
            checking_module: false,
            read: Vec::new(),
            labels: Vec::new(),
            by_name: HashMap::new(),
            open: Vec::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            refused: Vec::new(),
            unimported: Vec::new(),
            next_std: STD_MODULE_COUNT + 1,
            next_project: FIRST_PROJECT,
            homes: std::cell::OnceCell::new(),
            merkle: None,
            verified_spans: Map::default(),
            user_cache_records: Vec::new(),
            read_std_indices: Vec::new(),
        }
    }

    /// The module of the standard library that exports each name. A module's
    /// source is not lexed or parsed for it: an item that a module exports is
    /// written with `pub` at the start of a line, as `fn`, `struct`, `enum`,
    /// `trait`, or `effect`, and the operations of an effect that are exported
    /// are its indented `pub fn` lines, so the names are read off those lines.
    fn home_of(&self, name: &str) -> Option<&'a str> {
        if self.library.include_std && self.library.overrides.is_empty() {
            static BUILTIN_HOMES: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
            let homes = BUILTIN_HOMES.get_or_init(|| {
                let mut homes = HashMap::with_capacity(1200);
                for module in library_names() {
                    let Some(source) = library_source(module) else {
                        continue;
                    };
                    scan_export_homes(source, module, &mut homes, |n| n);
                }
                homes
            });
            return homes.get(name).copied();
        }
        self.homes().get(name).copied()
    }

    fn homes(&self) -> &HashMap<std::borrow::Cow<'a, str>, &'a str> {
        self.homes.get_or_init(|| {
            let mut homes = HashMap::with_capacity(1200);
            let mut key = String::with_capacity(32);
            for module in self.library.module_names() {
                key.clear();
                key.push_str("std.");
                key.push_str(module);
                let Some(source) = self.library.source(&key) else {
                    continue;
                };
                match source {
                    std::borrow::Cow::Borrowed(s) => {
                        scan_export_homes(s, module, &mut homes, std::borrow::Cow::Borrowed)
                    }
                    std::borrow::Cow::Owned(s) => scan_export_homes(&s, module, &mut homes, |n| {
                        std::borrow::Cow::Owned(n.to_string())
                    }),
                }
            }
            homes
        })
    }

    /// Reads the module with the name, or says what is wrong in it. A module
    /// of the standard library is divided into its items, and an item is read
    /// when the program reaches it.
    fn read(&mut self, name: &str) -> Option<usize> {
        let source = self.library.source(name)?;
        let standard = name.starts_with("std.");
        let builtin_std = self.library.builtin_std_index(name);
        let (label, number) = if let Some(std_idx) = builtin_std {
            self.read_std_indices.push(std_idx);
            (name[4..].to_string(), std_idx + 1)
        } else if standard {
            self.next_std += 1;
            (name[4..].to_string(), self.next_std - 1)
        } else {
            self.next_project += 1;
            (
                format!("{}.smith", name.replace('.', "/")),
                self.next_project - 1,
            )
        };
        self.labels.push((number, label.clone()));
        // A module that has items with whole number parameters, or uses those of
        // another, has its copies of them among its tokens, whole.
        let mut items = crate::values::exported_items(name);
        let mut made = crate::values::module_tokens(name, number * STEP);
        // A module read by itself, as the whole library is checked, has its items
        // with whole number parameters left out.
        if made.is_none()
            && let Some((tokens, errors, names)) =
                crate::values::module_alone(&source, number * STEP)
        {
            items = names;
            made = Some((tokens, errors));
        }
        let stripped_std = standard && (!self.whole || self.checking_module) && made.is_some();
        if standard && (!self.whole || self.checking_module) && made.is_none() {
            if let Some(std_idx) = builtin_std {
                if let Some(cached) = cached_std_module(std_idx) {
                    return self.read_divided(
                        name,
                        source,
                        cached.pieces.clone(),
                        label,
                        number,
                        Some(cached),
                    );
                }
            } else if let Some(list) = outline(&source) {
                return self.read_divided(name, source, list, label, number, None);
            }
        }
        let user_cache_key = if !standard && made.is_none() {
            self.merkle
                .as_deref_mut()
                .and_then(|m| m.module_key(name, self.library))
        } else {
            None
        };
        let mut file = if let Some(key) = user_cache_key
            && let Some(cached) = crate::cache::load_user_module(&key, number * STEP)
        {
            let offset = number * STEP;
            let prior_unshifted_spans: Vec<(Pos, Pos)> = cached
                .verified_spans
                .iter()
                .map(|&(s, e)| {
                    (
                        Pos {
                            line: s.line.saturating_sub(offset),
                            col: s.col,
                        },
                        Pos {
                            line: e.line.saturating_sub(offset),
                            col: e.col,
                        },
                    )
                })
                .collect();
            if !cached.verified_spans.is_empty() {
                self.verified_spans.insert(number, cached.verified_spans);
            }
            if cached.file.unbuilt.is_empty() {
                self.user_cache_records.push(UserModuleCacheRecord {
                    key,
                    number,
                    encoded_file: cached.encoded_file,
                    prior_unshifted_spans,
                    from_cache: true,
                });
            }
            cached.file
        } else {
            if !standard {
                crate::cache::record_user_module_parse();
            }
            let tokens = match made {
                Some((tokens, errors)) => {
                    self.errors
                        .extend(errors.into_iter().map(|e| e.in_module(&label)));
                    tokens
                }
                None => match crate::lexer::lex(source.as_bytes()) {
                    Ok(tokens) => shifted(&tokens, number * STEP),
                    Err(errors) => {
                        self.errors
                            .extend(errors.into_iter().map(|e| e.in_module(&label)));
                        self.by_name.insert(name.to_string(), None);
                        return None;
                    }
                },
            };
            let file = match crate::parser::parse_library_with_groups(&tokens, &|p, n| {
                self.library.is_module_group(p, n)
            }) {
                Ok(file) => file,
                Err(errors) => {
                    self.errors.extend(errors);
                    self.by_name.insert(name.to_string(), None);
                    return None;
                }
            };
            if let Some(key) = user_cache_key
                && file.unbuilt.is_empty()
            {
                let encoded_file =
                    crate::cache::ast_codec::encode_file_normalized(&file, number * STEP);
                self.user_cache_records.push(UserModuleCacheRecord {
                    key,
                    number,
                    encoded_file,
                    prior_unshifted_spans: Vec::new(),
                    from_cache: false,
                });
            }
            file
        };
        self.errors.append(&mut file.unbuilt);
        let defined: HashSet<String> = defined_names(&file).into_iter().map(String::from).collect();
        let held = held_by_the_compiler(&file)
            .into_iter()
            .map(String::from)
            .collect();
        let mut exports = file.exports.clone();
        exports.extend(
            (file.traits.iter())
                .filter(|t| file.exports.contains(&t.name))
                .flat_map(|t| t.functions.iter().map(|f| f.name.clone())),
        );
        exports.extend(items);
        let module = Module {
            source,
            pieces: None,
            defined,
            held,
            name: name.to_string(),
            label,
            file,
            exports,
            imports: Vec::new(),
            aliases: Vec::new(),
            entry_imported: Vec::new(),
            entry_aliased: Vec::new(),
            number,
            stripped_std,
            cached: None,
        };
        self.open_module(module)
    }

    /// Reads a module of the standard library that is divided into items: its
    /// `use` lines, its traits, and what the compiler leans on, and the places
    /// of the rest.
    fn read_divided(
        &mut self,
        name: &str,
        source: std::borrow::Cow<'a, str>,
        list: Vec<Piece>,
        label: String,
        number: usize,
        cached: Option<&'static CachedStdModule>,
    ) -> Option<usize> {
        let mut file = File::default();
        let mut held: HashSet<String> = HashSet::new();
        for (at, p) in list.iter().enumerate() {
            let text = &source[p.text.0..p.text.1];
            let word = &source[p.name.0..p.name.1];
            let read_now = match p.kind {
                PieceKind::Use
                | PieceKind::Trait
                | PieceKind::Effect
                | PieceKind::Unit
                | PieceKind::Without
                | PieceKind::Derive => true,
                PieceKind::Struct | PieceKind::Enum => LEANED_ON.contains(&(name, word)),
                PieceKind::Fn | PieceKind::Impl => false,
            };
            // A function whose whole body calls what the compiler builds is
            // read to tell whether it is one.
            let wrapper = p.kind == PieceKind::Fn && may_be_wrapper(text);
            if p.kind != PieceKind::Use
                && p.kind != PieceKind::Impl
                && PRELUDE_TYPES.contains(&word)
                && matches!(p.kind, PieceKind::Struct | PieceKind::Enum)
            {
                held.insert(word.to_string());
            }
            if !read_now && !wrapper {
                continue;
            }
            let mut found = if let Some(cached) = cached
                && let Some(piece) = cached.item(at)
            {
                piece.to_file()
            } else {
                let tokens = match crate::lexer::lex(text.as_bytes()) {
                    Ok(tokens) => shifted(&tokens, number * STEP + p.line),
                    Err(errors) => {
                        self.errors.extend(errors.into_iter().map(|mut e| {
                            e.pos.line += p.line;
                            e.in_module(&label)
                        }));
                        self.by_name.insert(name.to_string(), None);
                        return None;
                    }
                };
                match crate::parser::parse_library(&tokens) {
                    Ok(found) => found,
                    Err(errors) => {
                        self.errors.extend(errors);
                        self.by_name.insert(name.to_string(), None);
                        return None;
                    }
                }
            };
            if wrapper {
                held.extend(
                    found
                        .functions
                        .iter()
                        .filter(|f| is_wrapper(f) && !of_no_trait(f))
                        .map(|f| f.name.clone()),
                );
            }
            if read_now {
                file.uses.append(&mut found.uses);
                file.traits.append(&mut found.traits);
                file.effects.append(&mut found.effects);
                file.units.append(&mut found.units);
                file.withouts.append(&mut found.withouts);
                file.derives.append(&mut found.derives);
                if p.kind == PieceKind::Effect {
                    file.functions.append(&mut found.functions);
                }
                file.structs.append(&mut found.structs);
                file.enums.append(&mut found.enums);
                file.exports.append(&mut found.exports);
                self.errors.append(&mut found.unbuilt);
            }
        }
        held.extend(held_by_the_compiler(&file).into_iter().map(String::from));
        let defined: HashSet<String> = defined_names(&file).into_iter().map(String::from).collect();
        let mut exports = file.exports.clone();
        exports.extend(
            (file.traits.iter())
                .filter(|t| file.exports.contains(&t.name))
                .flat_map(|t| t.functions.iter().map(|f| f.name.clone())),
        );
        let pieces = Pieces::new(&source, list);
        let module = Module {
            source,
            pieces: Some(pieces),
            defined,
            held,
            name: name.to_string(),
            label,
            file,
            exports,
            imports: Vec::new(),
            aliases: Vec::new(),
            entry_imported: Vec::new(),
            entry_aliased: Vec::new(),
            number,
            stripped_std: false,
            cached,
        };
        self.open_module(module)
    }

    /// Adds the module read, and reads the modules its own `use` lines name,
    /// while it is open, so that a module that reaches itself again is told.
    fn open_module(&mut self, module: Module<'a>) -> Option<usize> {
        let name = module.name.clone();
        let skip_unused = module.skip_unused_imports();
        let slot = self.read.len();
        self.read.push(module);
        self.by_name.insert(name.clone(), Some(slot));
        self.open.push(name);
        let uses = self.read[slot].file.uses.clone();
        if skip_unused {
            // Nothing in a module of the standard library is wrong, and
            // what it writes is not looked for.
            let written: HashSet<String> = uses
                .iter()
                .flat_map(|u| &u.names)
                .map(|n| n.alias.as_ref().map_or(n.name.clone(), |(a, _)| a.clone()))
                .collect();
            self.resolve(
                Reader::Module(slot),
                &uses,
                &HashSet::new(),
                &written,
                &[],
                &[],
            );
        } else {
            let defined = self.read[slot].defined.clone();
            let written = self.read[slot].file.written.clone();
            let qualified = self.read[slot].file.qualified.clone();
            let used = scope::used_names(&self.read[slot].file);
            self.resolve(
                Reader::Module(slot),
                &uses,
                &defined,
                &written,
                &qualified,
                &used,
            );
        }
        self.open.pop();
        Some(slot)
    }

    /// The place among `read` of the module a `use` names, or an error at the
    /// module's name.
    fn module(&mut self, module: &str, at: Pos) -> Option<usize> {
        if let Some(project) = &self.library.project
            && project.entry == Some(module)
            && !(self.checking_module
                && self
                    .open
                    .last()
                    .is_some_and(|caller| may_import_entry(caller)))
        {
            self.errors.push(
                Error::new(
                    at,
                    format!("`{module}` is the file being built, and nothing imports from it"),
                )
                .with_fix("move what the other module needs into a module of its own"),
            );
            return None;
        }
        match self.by_name.get(module) {
            Some(Some(_)) if self.open.iter().any(|m| m == module) => {
                let from = self.open.iter().position(|m| m == module).unwrap_or(0);
                let ring: Vec<String> =
                    self.open[from..].iter().map(|m| format!("`{m}`")).collect();
                self.errors.push(
                    Error::new(
                        at,
                        format!(
                            "{} import each other in a ring, so no order builds them",
                            ring.join(", ")
                        ),
                    )
                    .with_fix("move what they all need into a module that imports none of them"),
                );
                None
            }
            Some(slot) => *slot,
            None => {
                let found = self.read(module);
                if found.is_none() && !self.by_name.contains_key(module) {
                    let standard = module.split('.').next() == Some("std");
                    let mut error = Error::new(at, format!("there is no module `{module}`"));
                    error = if standard {
                        let known: Vec<String> = self
                            .library
                            .module_names()
                            .into_iter()
                            .map(|m| format!("`std.{m}`"))
                            .collect();
                        error.with_fix(format!("import from one of {}", known.join(", ")))
                    } else {
                        error.with_fix(format!(
                            "write the module in the file `{}.smith`",
                            module.replace('.', "/")
                        ))
                    };
                    self.errors.push(error);
                }
                found
            }
        }
    }

    /// Checks the `use` lines of a file: each names a module and lists names it
    /// exports, once each, none of which the file defines or the prelude holds,
    /// and no name comes from two modules. A name is the one `as` gives it
    /// when it has one, and a module imported itself is a name too, which
    /// is its last segment unless `as` gives another. Each module named is
    /// read, once, and its own `use` lines are checked in turn. A name that is
    /// listed and never written in the file is a warning, as is a module
    /// imported and never written before a name.
    fn resolve(
        &mut self,
        reader: Reader,
        uses: &[Use],
        defined: &HashSet<String>,
        written: &HashSet<String>,
        qualified: &[Qualified],
        used: &[(String, Pos)],
    ) {
        let mut qualified_modules: Vec<String> = Vec::new();
        let mut listed_modules: Vec<String> = Vec::new();
        let mut listed_names: Vec<&str> = Vec::new();
        let mut taken: Vec<(String, String)> = Vec::new();
        // The modules imported themselves: the name each is written as, the
        // module, and its place among those read.
        let mut named: Vec<(String, String, usize)> = Vec::new();
        // Qualifiers whose unused-import warning is deferred until all `use`
        // lines are resolved, so `use qual (...)` counts as a use of `qual`.
        let mut pending_qualifier_warnings: Vec<(String, String, Pos, String)> = Vec::new();
        let mut used_as_qualifier_source: HashSet<String> = HashSet::new();
        for u in uses {
            let parts: Vec<&str> = u.module.iter().map(|(n, _)| n.as_str()).collect();
            let raw_module = parts.join(".");
            let at = u.module[0].1;
            if u.listed && u.names.is_empty() {
                self.errors.push(
                    Error::new(at, format!("`use` of `{raw_module}` lists no names"))
                        .with_fix("list the names to import, or remove `()`"),
                );
                continue;
            }
            let qualifier_imports = if !u.listed {
                let (called, pos) = u.called();
                Some(vec![(raw_module.clone(), at, called, pos, None)])
            } else {
                let item_names: Vec<&str> = u.names.iter().map(|n| n.name.as_str()).collect();
                let imported_qual = (u.module.len() == 1)
                    .then(|| {
                        named
                            .iter()
                            .find(|(n, ..)| n == &raw_module)
                            .map(|(_, target, slot)| (target.clone(), *slot))
                    })
                    .flatten();
                if let Some((target, _)) = &imported_qual
                    && target != &raw_module
                {
                    let has_local_mod = self.library.has_module(&raw_module);
                    let has_local_group = self.library.is_module_group(&raw_module, &item_names);
                    if has_local_mod || has_local_group {
                        let other = if has_local_mod {
                            format!("the project module `{raw_module}`")
                        } else if raw_module == "std" {
                            "`std`".to_string()
                        } else {
                            format!("the folder `{raw_module}`")
                        };
                        self.errors.push(
                            Error::new(
                                at,
                                format!(
                                    "`{raw_module}` is ambiguous: it names both the imported module `{target}` and {other}"
                                ),
                            )
                            .with_fix(format!(
                                "write `use {target} (...)`, or give `{target}` another name with `as`"
                            )),
                        );
                        continue;
                    }
                    None
                } else if self.library.is_module_group(&raw_module, &item_names) {
                    if let Some((alias, alias_pos)) = &u.alias {
                        self.errors.push(
                            Error::new(
                                *alias_pos,
                                format!(
                                    "`{raw_module}` is a module prefix, not a module, so it cannot be given `as {alias}`"
                                ),
                            )
                            .with_fix(format!(
                                "remove `as {alias}`, or write `as` on each module inside `(...)`"
                            )),
                        );
                        continue;
                    }
                    Some(
                        u.names
                            .iter()
                            .map(|item| {
                                let sub = format!("{raw_module}.{}", item.name);
                                let called = item
                                    .alias
                                    .as_ref()
                                    .map_or(item.name.as_str(), |(a, _)| a.as_str());
                                let pos = item.alias.as_ref().map_or(item.pos, |(_, p)| *p);
                                (sub, item.pos, called, pos, Some(item.name.as_str()))
                            })
                            .collect(),
                    )
                } else {
                    None
                }
            };
            if let Some(imports) = qualifier_imports {
                let mut in_group: Vec<String> = Vec::new();
                for (sub, mod_pos, called, pos, grouped_name) in imports {
                    let Some(slot) = self.module(&sub, mod_pos) else {
                        continue;
                    };
                    if in_group.contains(&sub) {
                        let short = grouped_name.unwrap_or(&sub);
                        self.errors.push(
                            Error::new(mod_pos, format!("`{sub}` is listed twice"))
                                .with_fix(format!("list `{short}` once")),
                        );
                        continue;
                    }
                    in_group.push(sub.clone());
                    if qualified_modules.contains(&sub) {
                        self.errors.push(
                            Error::new(
                                mod_pos,
                                format!("`{sub}` is already imported by an earlier `use`"),
                            )
                            .with_fix(format!("delete the second import of `{sub}`")),
                        );
                        continue;
                    }
                    qualified_modules.push(sub.clone());
                    let error = if let Some((_, other, _)) =
                        named.iter().find(|(n, ..)| n == called)
                    {
                        Some(
                            Error::new(
                                pos,
                                format!(
                                    "`{sub}` and `{other}` are both `{called}`: a name means one thing"
                                ),
                            )
                            .with_fix(format!("write `as` after `{sub}` to give it another name")),
                        )
                    } else {
                        self.clash(called, pos, defined, &taken, "a module")
                    };
                    match error {
                        Some(error) => self.errors.push(error),
                        None => {
                            named.push((called.to_string(), sub.clone(), slot));
                            if let Reader::Module(of) = reader {
                                self.read[of].aliases.push((called.to_string(), slot));
                            }
                            // What a divided module writes is not looked for, so
                            // a module it imports is not found to be unused.
                            let divided = matches!(
                                reader,
                                Reader::Module(of) if self.read[of].skip_unused_imports()
                            );
                            if !divided && !qualified.iter().any(|q| q.written.0 == called) {
                                let fix = match grouped_name {
                                    Some(short) => format!("delete `{short}` from the `use`"),
                                    None => "delete the `use`".to_string(),
                                };
                                pending_qualifier_warnings.push((
                                    called.to_string(),
                                    sub.clone(),
                                    pos,
                                    fix,
                                ));
                            }
                        }
                    }
                }
                continue;
            }
            let (module, slot) = if u.module.len() == 1
                && let Some((_, target, slot)) = named.iter().find(|(n, ..)| n == &raw_module)
                && target != &raw_module
            {
                used_as_qualifier_source.insert(raw_module);
                (target.clone(), *slot)
            } else {
                let Some(slot) = self.module(&raw_module, at) else {
                    continue;
                };
                (raw_module, slot)
            };
            if let Some((called, pos)) = &u.alias {
                if qualified_modules.contains(&module) {
                    self.errors.push(
                        Error::new(
                            at,
                            format!("`{module}` is already imported by an earlier `use`"),
                        )
                        .with_fix(format!("remove `as {called}` from this `use`")),
                    );
                } else {
                    qualified_modules.push(module.clone());
                    let error = if let Some((_, other, _)) =
                        named.iter().find(|(n, ..)| n == called)
                    {
                        Some(
                            Error::new(
                                *pos,
                                format!(
                                    "`{module}` and `{other}` are both `{called}`: a name means one thing"
                                ),
                            )
                            .with_fix(format!("write another name after `as` for `{module}`")),
                        )
                    } else {
                        self.clash(called, *pos, defined, &taken, "a module")
                    };
                    match error {
                        Some(error) => self.errors.push(error),
                        None => {
                            named.push((called.clone(), module.clone(), slot));
                            if let Reader::Module(of) = reader {
                                self.read[of].aliases.push((called.clone(), slot));
                            }
                            let divided = matches!(
                                reader,
                                Reader::Module(of) if self.read[of].skip_unused_imports()
                            );
                            if !divided && !qualified.iter().any(|q| q.written.0 == *called) {
                                pending_qualifier_warnings.push((
                                    called.clone(),
                                    module.clone(),
                                    *pos,
                                    format!("remove `as {called}` from the `use`"),
                                ));
                            }
                        }
                    }
                }
            }
            if listed_modules.contains(&module) {
                self.errors.push(
                    Error::new(
                        at,
                        format!("`{module}` is already listed by an earlier `use`"),
                    )
                    .with_fix(format!(
                        "list every name from `{module}` in its first `use`"
                    )),
                );
                continue;
            }
            listed_modules.push(module.clone());
            let mut listed: Vec<&str> = Vec::new();
            for item in &u.names {
                let (name, pos) = (item.name.as_str(), item.pos);
                let written_as = item.alias.as_ref().map_or(name, |(a, _)| a.as_str());
                listed_names.push(written_as);
                let at_name = item.alias.as_ref().map_or(pos, |(_, at)| *at);
                let error = if listed.contains(&name) {
                    Some(
                        Error::new(pos, format!("`{name}` is listed twice from `{module}`"))
                            .with_fix(format!("list `{name}` once")),
                    )
                } else if item.alias.is_none() && defined.contains(name) {
                    Some(
                        Error::new(
                            pos,
                            format!(
                                "`{name}` is imported, and this file defines it: a name means one thing"
                            ),
                        )
                        .with_fix(format!(
                            "rename the definition, or delete `{name}` from the `use`"
                        )),
                    )
                } else if item.alias.is_none()
                    && PRELUDE_LISTED.contains(&name)
                    && !self.read[slot].exports(name)
                {
                    Some(
                        Error::new(
                            pos,
                            format!("`{name}` is in the prelude, so it needs no `use`"),
                        )
                        .with_fix(format!("delete `{name}` from the `use`")),
                    )
                } else if !self.read[slot].exports(name) {
                    Some(self.missing(&module, slot, name, pos))
                } else if item.alias.is_some() && self.fixed(slot, name) {
                    Some(Error::unsupported(
                        at_name,
                        "`as` on a name the compiler builds",
                    ))
                } else if item.alias.is_some() && self.of_trait(slot, name) {
                    Some(Error::unsupported(at_name, "`as` on a function of a trait"))
                } else if item.alias.is_some()
                    && let Some(error) = self.clash(written_as, at_name, defined, &taken, "a name")
                {
                    Some(error)
                } else if let Some((_, from)) = taken.iter().find(|(n, _)| n == written_as) {
                    Some(
                        Error::new(
                            at_name,
                            format!("`{written_as}` is listed from `{from}` and from `{module}`: a name means one thing"),
                        )
                        .with_fix(format!("delete `{name}` from one of them, or give it another name with `as`")),
                    )
                } else if let Some((_, other, _)) = named.iter().find(|(n, ..)| n == written_as) {
                    Some(Error::new(
                        at_name,
                        format!(
                            "`{written_as}` is the name of the module `{other}`: a name means one thing"
                        ),
                    ))
                } else {
                    None
                };
                listed.push(name);
                match error {
                    Some(error) => self.errors.push(error),
                    None => {
                        match reader {
                            Reader::Entry => match &item.alias {
                                Some((alias, _)) => self.read[slot]
                                    .entry_aliased
                                    .push((name.to_string(), alias.clone())),
                                None => self.read[slot].entry_imported.push(name.to_string()),
                            },
                            Reader::Module(of) => self.read[of].imports.push(Import {
                                written: written_as.to_string(),
                                name: name.to_string(),
                                from: slot,
                            }),
                        }
                        taken.push((written_as.to_string(), module.clone()));
                        if !written.contains(written_as) {
                            self.warnings.push(
                                Error::new(
                                    at_name,
                                    format!(
                                        "`{written_as}` is imported from `{module}` and never used"
                                    ),
                                )
                                .with_fix(format!("delete `{name}` from the `use`")),
                            );
                        }
                    }
                }
            }
        }
        for (called, sub, pos, fix) in pending_qualifier_warnings {
            if !used_as_qualifier_source.contains(&called) {
                self.warnings.push(
                    Error::new(pos, format!("`{sub}` is imported and never used")).with_fix(fix),
                );
            }
        }
        self.unimported(reader, &listed_names, defined, &named, used);
        for q in qualified {
            let Some((_, module, slot)) = named.iter().find(|(n, ..)| *n == q.written.0) else {
                continue;
            };
            let (name, pos) = (q.name.0.as_str(), q.name.1);
            if !self.read[*slot].exports(name) {
                let error = self.missing(module, *slot, name, pos);
                self.errors.push(error);
                self.refused.push(q.written.1);
            }
        }
    }

    /// An error at the first use of each name of the standard library that
    /// the file writes, and neither defines nor lists nor is a module's own
    /// export. The fix names the module to import it from. Every use of the
    /// name is refused, as the checker would say of the others that there is
    /// no such name.
    fn unimported(
        &mut self,
        reader: Reader,
        listed: &[&str],
        defined: &HashSet<String>,
        named: &[(String, String, usize)],
        used: &[(String, Pos)],
    ) {
        let own: Vec<&str> = match reader {
            Reader::Entry => Vec::new(),
            Reader::Module(of) => self.read[of].exports.iter().map(String::as_str).collect(),
        };
        let mut first: Vec<&str> = Vec::new();
        let mut errors = Vec::new();
        for (name, pos) in used {
            if defined.contains(name.as_str())
                || own.contains(&name.as_str())
                || listed.contains(&name.as_str())
                || named.iter().any(|(n, ..)| n == name)
            {
                continue;
            }
            let Some(module) = std_home(name) else {
                continue;
            };
            self.refused.push(*pos);
            if first.contains(&name.as_str()) {
                continue;
            }
            first.push(name);
            let fix = match prelude_trait_for_fn(name) {
                Some(tr) => format!("add `use std.{module} ({name})` or write `{tr}.{name}`"),
                None => format!("add `use std.{module} ({name})`"),
            };
            errors.push(
                Error::new(
                    *pos,
                    format!("`{name}` is in `std.{module}`, and this file does not import it"),
                )
                .with_fix(fix),
            );
        }
        self.unimported.extend(errors);
    }

    /// The error for a name that a file gives to a module or to another
    /// name, when the file already has the name: it defines it, the prelude
    /// holds it, or an earlier `use` took it.
    fn clash(
        &self,
        name: &str,
        pos: Pos,
        defined: &HashSet<String>,
        taken: &[(String, String)],
        what: &str,
    ) -> Option<Error> {
        if defined.contains(name) {
            Some(
                Error::new(
                    pos,
                    format!("`{name}` is given to {what}, and this file defines it: a name means one thing"),
                )
                .with_fix("write `as` to give it another name"),
            )
        } else if PRELUDE_LISTED.contains(&name) {
            Some(
                Error::new(pos, format!("`{name}` is given to {what}, and the prelude holds it: a name means one thing"))
                    .with_fix("write `as` to give it another name"),
            )
        } else {
            taken.iter().find(|(n, _)| n == name).map(|(_, from)| {
                Error::new(
                    pos,
                    format!("`{name}` is given to {what}, and is already listed from `{from}`: a name means one thing"),
                )
                .with_fix("write `as` to give it another name")
            })
        }
    }

    /// Whether a name of a module is one the compiler builds, and writes as
    /// it is: an effect, a function of a trait of the library, and a name the
    /// module only wraps.
    fn fixed(&self, slot: usize, name: &str) -> bool {
        let module = &self.read[slot];
        module.name.starts_with("std.") && module.held.contains(name)
    }

    /// Whether a name of a module is a function of one of its traits.
    fn of_trait(&self, slot: usize, name: &str) -> bool {
        (self.read[slot].file.traits.iter()).any(|t| t.functions.iter().any(|f| f.name == name))
    }

    /// The error for a name that a module does not export: one it keeps
    /// private, or one it does not have.
    fn missing(&self, module: &str, slot: usize, name: &str, pos: Pos) -> Error {
        let read = &self.read[slot];
        if read.defines(name) {
            return Error::new(pos, format!("`{name}` is private to `{module}`"))
                .with_fix(format!("write `pub` before `{name}` in `{}`", read.label));
        }
        let mut error = Error::new(pos, format!("`{module}` has no name `{name}`"));
        if let Some(home) = self.home_of(name) {
            error = error.with_fix(format!("write `use std.{home} ({name})`"));
        }
        error
    }
}

/// Scans the exported item names of one standard library module source into
/// `homes`, preserving the first module that exports each name.
fn scan_export_homes<'b, 'a, K>(
    source: &'b str,
    module: &'a str,
    homes: &mut HashMap<K, &'a str>,
    make: impl Fn(&'b str) -> K,
) where
    K: Eq + std::hash::Hash + std::borrow::Borrow<str>,
{
    let mut in_effect = false;
    for line in source.lines() {
        let operation = in_effect.then(|| line.trim_start().strip_prefix("pub fn "));
        in_effect &= line != "}";
        let Some(rest) = operation.flatten().or_else(|| {
            let rest = [
                "pub fn ",
                "pub struct ",
                "pub enum ",
                "pub trait ",
                "pub effect ",
                "pub unit ",
            ]
            .into_iter()
            .find_map(|start| line.strip_prefix(start))?;
            in_effect = line.starts_with("pub effect ");
            Some(rest)
        }) else {
            continue;
        };
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let name = &rest[..end];
        if !homes.contains_key(name) {
            homes.insert(make(name), module);
        }
    }
}

/// Whether the text of a function may be one whose whole body is one call of a
/// function the compiler builds, which is told without lexing it: the last line
/// of its body begins with the name of such a function. `is_wrapper` decides,
/// for what this lets by.
fn may_be_wrapper(text: &str) -> bool {
    let Some(body) = text.trim_end().strip_suffix('}') else {
        return false;
    };
    let call = body.trim_end().rsplit(['{', '\n']).next().unwrap_or("");
    call.trim_start().starts_with("__")
}

/// Whether a function's whole body is one call of a function the compiler
/// builds, with the function's own parameters in order. A function that
/// changes its first parameter, as `push` does, passes it `mut`, and is
/// lowered to assigning what the call gives back and giving the parameter.
fn is_wrapper(f: &Arc<Function>) -> bool {
    let wraps = |c: &Call| {
        c.qualifier.is_none()
            && c.callee.starts_with("__")
            && c.callee != "__utf8"
            && c.callee != "__with_capacity"
            && c.callee != "__gpu_available"
            && c.args.len() == f.params.len()
            && c.args.iter().zip(&f.params).all(|(a, p)| {
                a.name.is_none()
                    && !a.after
                    && a.mutable.is_some() == p.mutable
                    && matches!(&a.value, Expr::Name { name, .. } if *name == p.name)
            })
    };
    match &f.body[..] {
        [Stmt::Expr(Expr::Call(c))] => wraps(c),
        [
            Stmt::Define {
                name,
                value: Expr::Call(c),
                ..
            },
            Stmt::Expr(Expr::Name { name: given, .. }),
        ] => {
            name == given
                && f.params
                    .first()
                    .is_some_and(|p| p.mutable && p.name == *name)
                && wraps(c)
        }
        _ => false,
    }
}

/// Whether a function is named as one that the compiler lowers at the call,
/// and no trait of the prelude's numbers has it.
fn of_no_trait(f: &Function) -> bool {
    to_scalar::numbers_and_operators::number_named(&f.name).is_some()
        && !PRELUDE_NUMERIC
            .iter()
            .any(|n| n.names.contains(&f.name.as_str()))
}

/// Whether the compiler holds the item of a module already, and builds it
/// itself: a function whose body is one call of a function the compiler
/// builds with its parameters, in order, and a type or a trait the prelude defines. The module's source
/// names these, and the compiler supplies them as it did before the bodies
/// of a module were compiled. A `saturating_` function is the module's own,
/// as no trait of the prelude has it, and is lowered at the call as the
/// functions of `Wrapping` are.
fn held_by_the_compiler(module: &File) -> HashSet<&str> {
    (module
        .functions
        .iter()
        .filter(|f| is_wrapper(f) && !of_no_trait(f))
        .map(|f| f.name.as_str()))
    .chain(
        (module.structs.iter().map(|s| s.name.as_str()))
            .chain(module.enums.iter().map(|e| e.name.as_str()))
            .filter(|n| PRELUDE_TYPES.contains(n)),
    )
    .chain(
        (module.traits.iter().map(|t| t.name.as_str()))
            .filter(|n| PRELUDE_TRAITS.contains(n) || TRAITS_NOT_BUILT.contains(n)),
    )
    .collect()
}

/// The file with the items of the modules it imports among its own, keeping
/// every item under the name as defined and recording each module's imports in
/// `Resolution` so scope lookups resolve names without rewriting tokens. Items
/// are checked and compiled only when the program reaches them, as the file's
/// are, and an item of a module of the standard library is not read until then.
fn splice<'a>(
    mut file: File,
    mut modules: Vec<Module<'a>>,
    errors: &mut Vec<Error>,
    asks_function: bool,
    asks_notes: bool,
    entry_path: &str,
) -> (File, Items, Lazy<'a>) {
    let mut resolution = Resolution::default();
    resolution.sources.insert(0, (entry_path.to_string(), None));
    for m in &modules {
        if !m.name.starts_with("std.") {
            resolution
                .sources
                .insert(m.number, (m.label.clone(), Some(m.source.to_string())));
        }
    }
    let module_aliases: Vec<Vec<(String, String)>> = modules
        .iter()
        .map(|m| {
            m.aliases
                .iter()
                .map(|(alias, from)| (alias.clone(), modules[*from].name.clone()))
                .collect()
        })
        .collect();
    let namings: Vec<std::rc::Rc<Naming>> = (0..modules.len())
        .map(|i| {
            let imports: Vec<(String, String, usize)> = modules[i]
                .imports
                .iter()
                .map(|import| {
                    (
                        import.written.clone(),
                        import.name.clone(),
                        modules[import.from].number,
                    )
                })
                .collect();
            let number = modules[i].number;
            for name in &modules[i].entry_imported {
                resolution
                    .entry_imports
                    .insert(name.clone(), (number, name.clone()));
            }
            for (orig, alias) in &modules[i].entry_aliased {
                resolution
                    .entry_imports
                    .insert(alias.clone(), (number, orig.clone()));
            }
            let mut imports_map = Map::default();
            for (written, orig, home) in &imports {
                imports_map
                    .entry(written.clone())
                    .or_insert_with(|| (*home, orig.clone()));
            }
            let naming = std::rc::Rc::new(Naming {
                name: modules[i].name.clone(),
                number,
                standard: modules[i].name.starts_with("std."),
                entry_imported: std::mem::take(&mut modules[i].entry_imported),
                aliased: modules[i].entry_aliased.clone(),
                imports,
                imports_map,
            });
            resolution.modules.insert(number, naming.clone());
            naming
        })
        .collect();
    let mut rest: Vec<LazyModule<'a>> = Vec::new();
    for (i, aliases) in module_aliases.into_iter().enumerate() {
        let standard = modules[i].name.starts_with("std.");
        let whole = modules[i].pieces.is_none();
        if whole {
            let mut found = std::mem::take(&mut modules[i].file);
            if asks_function {
                crate::function_args::add(&mut found, &modules[i].source, modules[i].number);
            }
            if asks_notes {
                crate::item_notes::add(&mut found, &modules[i].source, modules[i].number);
            }
            let held = if standard {
                modules[i].held.clone()
            } else {
                HashSet::new()
            };
            add_items(&mut file, found, &held);
            continue;
        }
        let module = &mut modules[i];
        let mut lazy = LazyModule {
            naming: namings[i].clone(),
            number: module.number,
            source: std::mem::take(&mut module.source),
            pieces: module.pieces.take().unwrap_or_else(|| unreachable!()),
            held: std::mem::take(&mut module.held).into_iter().collect(),
            aliases,
            parsed: Vec::new(),
            asks_function,
            failed: false,
            cached: module.cached,
        };
        lazy.parsed = (0..lazy.pieces.list.len()).map(|_| None).collect();
        // The traits, and what the compiler leans on, are read at once.
        for at in 0..lazy.pieces.list.len() {
            let piece = lazy.pieces.list[at];
            let text = &lazy.source[piece.name.0..piece.name.1];
            let now = match piece.kind {
                PieceKind::Trait
                | PieceKind::Effect
                | PieceKind::Unit
                | PieceKind::Without
                | PieceKind::Derive => true,
                PieceKind::Struct | PieceKind::Enum => {
                    LEANED_ON.contains(&(lazy.naming.name.as_str(), text))
                }
                _ => false,
            };
            if now
                && !lazy.held.contains(text)
                && let Some(found) = lazy.read(at, errors)
            {
                add_items(&mut file, found, &HashSet::new());
            }
        }
        rest.push(lazy);
    }
    if resolution.module_named("std.random").is_some() {
        expand_properties(&mut file);
    }
    let items = Items(
        (namings.iter())
            .filter(|naming| naming.standard)
            .cloned()
            .collect(),
    );
    let done = (0..rest.len()).map(|_| Map::default()).collect();
    let index = (rest.iter().enumerate())
        .map(|(m, module)| (module.number, m))
        .collect();
    (
        file,
        items,
        Lazy {
            resolution,
            index,
            modules: rest,
            done,
            written: Vec::new(),
            reads: 0,
            failed: false,
        },
    )
}

/// Rewrites each `smith_test_<k>` wrapper for a typed-parameter property so it
/// takes `smith_key: take Key@std.random`, splits the key for each parameter,
/// and draws each argument with `random@std.random`.
fn expand_properties(file: &mut File) {
    let mut targets: Map<(usize, String), Vec<(bool, String)>> = Map::default();
    for f in &file.functions {
        if f.name.starts_with("test_") && !f.params.is_empty() && !of_prelude(f.pos) {
            targets.insert(
                (module_of(f.pos), f.name.clone()),
                f.params
                    .iter()
                    .map(|p| (p.by_name, p.name.clone()))
                    .collect(),
            );
        }
    }
    if targets.is_empty() {
        return;
    }
    const MADE: usize = 1 << 24;
    let mut made = 0usize;
    let mut place = |at: Pos| {
        made += 1;
        Pos {
            line: at.line,
            col: MADE + made,
        }
    };
    for f in &mut file.functions {
        if !f.name.starts_with("smith_test_") || !f.params.is_empty() {
            continue;
        }
        let Some(f) = Arc::get_mut(f) else {
            continue;
        };
        let Some(Stmt::Expr(Expr::Match(m))) = f.body.last_mut() else {
            continue;
        };
        let Expr::Call(c) = &mut m.of else {
            continue;
        };
        if !c.args.is_empty() || c.qualifier.is_some() || c.through.is_some() {
            continue;
        }
        let Some(params) = targets.get(&(module_of(f.pos), c.callee.clone())) else {
            continue;
        };
        let at = f.pos;
        let p = place(at);
        f.params.push(Param {
            name: "smith_key".to_string(),
            pos: p,
            ty: Type {
                name: "Key@std.random".to_string(),
                pos: p,
                args: Vec::new(),
                function: false,
                range: None,
                statement: None,
                sizes: Vec::new(),
                param_names: Vec::new(),
                unit: None,
            },
            default: None,
            take: true,
            mutable: false,
            takes: Vec::new(),
            muts: Vec::new(),
            effects: Vec::new(),
            by_name: false,
        });
        let n = params.len();
        let mut prefix = Vec::with_capacity(n.saturating_sub(1));
        for i in 0..n.saturating_sub(1) {
            let from = if i == 0 {
                "smith_key".to_string()
            } else {
                format!("smith_rest_{i}")
            };
            let own = format!("smith_key_{i}");
            let next = if i + 2 == n {
                format!("smith_key_{}", n - 1)
            } else {
                format!("smith_rest_{}", i + 1)
            };
            let tp = place(at);
            let p1 = place(at);
            let p2 = place(at);
            let cp = place(at);
            let ap = place(at);
            prefix.push(Stmt::Destructure {
                pattern: Pattern::Tuple {
                    pos: tp,
                    items: vec![
                        Pattern::Bind {
                            name: own,
                            pos: p1,
                            var: None,
                        },
                        Pattern::Bind {
                            name: next,
                            pos: p2,
                            var: None,
                        },
                    ],
                },
                ty: None,
                value: Expr::Call(Call {
                    through: None,
                    qualifier: None,
                    type_args: Vec::new(),
                    callee: "split@std.random".to_string(),
                    pos: cp,
                    name_pos: cp,
                    args: vec![Arg {
                        name: None,
                        value: Expr::Name {
                            name: from,
                            pos: ap,
                        },
                        after: false,
                        mutable: None,
                        given_back: false,
                        keeps: false,
                        take: Some(ap),
                        written: true,
                        piped: None,
                        spread: None,
                    }],
                    end: cp,
                }),
            });
        }
        for (i, (by_name, param_name)) in params.iter().enumerate() {
            let key_name = if n == 1 {
                "smith_key".to_string()
            } else {
                format!("smith_key_{i}")
            };
            let cp = place(at);
            let ap = place(at);
            c.args.push(Arg {
                name: by_name.then(|| (param_name.clone(), cp)),
                value: Expr::Call(Call {
                    through: None,
                    qualifier: Some(("Random@std.random".to_string(), cp)),
                    type_args: Vec::new(),
                    callee: "random".to_string(),
                    pos: cp,
                    name_pos: cp,
                    args: vec![Arg {
                        name: None,
                        value: Expr::Name {
                            name: key_name,
                            pos: ap,
                        },
                        after: false,
                        mutable: None,
                        given_back: false,
                        keeps: false,
                        take: Some(ap),
                        written: true,
                        piped: None,
                        spread: None,
                    }],
                    end: cp,
                }),
                after: false,
                mutable: None,
                given_back: false,
                keeps: false,
                take: None,
                written: true,
                piped: None,
                spread: None,
            });
        }
        if !prefix.is_empty() {
            let rest = std::mem::take(&mut f.body);
            prefix.extend(rest);
            f.body = prefix;
        }
    }
}

/// Checks that every typed parameter of a property has `Random`, reporting an
/// error at the parameter that names the parameter and its type when one does
/// not. Returns `false` when any parameter failed so the generated wrapper body
/// is skipped without a duplicate error.
fn check_property_params(defs: &Defs, f: usize, errors: &mut Vec<Error>) -> bool {
    let wrapper = &defs.file.functions[f];
    if !wrapper.name.starts_with("smith_test_")
        || wrapper.params.len() != 1
        || wrapper.params[0].ty.name != "Key@std.random"
    {
        return true;
    }
    let Some(Stmt::Expr(Expr::Match(m))) = wrapper.body.last() else {
        return true;
    };
    let Expr::Call(c) = &m.of else {
        return true;
    };
    let Some(target_idx) = defs
        .function_names
        .get_in(module_of(wrapper.pos), &c.callee)
    else {
        return true;
    };
    let Some(random) = defs.random else {
        return true;
    };
    let target = &defs.file.functions[target_idx];
    let sig = &defs.signatures[target_idx];
    let scope = Scope::default();
    let mut ok = true;
    for (p, (_, ty)) in target.params.iter().zip(&sig.params) {
        if *ty == Ty::Unknown {
            ok = false;
            continue;
        }
        match defs.meets_types(random, std::slice::from_ref(ty), &scope, &mut Vec::new()) {
            Found::No => {
                ok = false;
                let because = defs.because(random, ty, &scope);
                errors.push(Error::new(
                    p.pos,
                    format!(
                        "parameter `{}` of `{}` has type `{}`, which has no implementation of `Random`{because}",
                        p.name,
                        target.name,
                        defs.text(ty, &scope),
                    ),
                ));
            }
            Found::Two(a, b) => {
                ok = false;
                errors.push(defs.ambiguous(p.pos, a, b));
            }
            Found::Yes(..) | Found::Unknown => {}
        }
    }
    ok
}

/// Tries to prove each reached typed-parameter property (`smith_test_<k>`)
/// for every value of its parameter types, returning the set of proved test
/// numbers `<k>`.
fn proved_properties<'a>(
    defs: &'a Defs<'a>,
    reached: &[Item],
    checker: &mut Checker<'a>,
) -> std::collections::BTreeSet<usize> {
    let mut proved = std::collections::BTreeSet::new();
    for &item in reached {
        let Item::Fn(f) = item else { continue };
        let wrapper = &defs.file.functions[f];
        let Some(k) = wrapper
            .name
            .strip_prefix("smith_test_")
            .and_then(|s| s.parse::<usize>().ok())
        else {
            continue;
        };
        if wrapper.params.len() != 1 || wrapper.params[0].ty.name != "Key@std.random" {
            continue;
        }
        let Some(Stmt::Expr(Expr::Match(m))) = wrapper.body.last() else {
            continue;
        };
        let Expr::Call(c) = &m.of else {
            continue;
        };
        let Some(target_idx) = defs
            .function_names
            .get_in(module_of(wrapper.pos), &c.callee)
        else {
            continue;
        };
        if checker.prove_property(target_idx) {
            proved.insert(k);
        }
    }
    proved
}

/// The items of `found` among the file's, but for the names the compiler
/// builds, which are in `held`.
fn add_items(file: &mut File, found: File, held: &HashSet<String>) {
    let keep = |n: &str| !held.contains(n);
    file.functions
        .extend(found.functions.into_iter().filter(|f| keep(&f.name)));
    file.structs
        .extend(found.structs.into_iter().filter(|s| keep(&s.name)));
    file.enums
        .extend(found.enums.into_iter().filter(|e| keep(&e.name)));
    file.traits
        .extend(found.traits.into_iter().filter(|t| keep(&t.name)));
    file.effects.extend(found.effects);
    file.units.extend(found.units);
    file.impls.extend(found.impls);
    file.withouts.extend(found.withouts);
    file.derives.extend(found.derives);
    file.args.extend(found.args);
    file.abouts.extend(found.abouts);
}

/// The modules of the standard library whose items are read as the program
/// reaches them.
struct Lazy<'a> {
    /// How each module wrote its names, and what each calls what.
    resolution: Resolution,
    modules: Vec<LazyModule<'a>>,
    /// For each lazy module, the original names looked up and the asks whose
    /// items are all read.
    done: Vec<Map<String, u8>>,
    /// The place among `modules` of each, by the module's number.
    index: Map<usize, usize>,
    /// The names the file that is built writes.
    written: Vec<String>,
    /// How many items `load` has read.
    reads: usize,
    /// Whether any module failed to lex or parse while being read.
    failed: bool,
}

impl Lazy<'_> {
    fn failed(&self) -> bool {
        self.failed || self.modules.iter().any(|m| m.failed)
    }
}

/// A module of the standard library whose items are read when they are
/// reached.
struct LazyModule<'a> {
    /// What the module imports.
    naming: std::rc::Rc<Naming>,
    number: usize,
    source: std::borrow::Cow<'a, str>,
    pieces: Pieces,
    /// The names the compiler builds, which are never read.
    held: Set<String>,
    /// Whole-module import aliases from this module's `use` lines: `(alias, module_name)`.
    aliases: Vec<(String, String)>,
    /// The items read since, by their place among the module's.
    parsed: Vec<Option<File>>,
    /// Whether the file that is built writes `Function`, which a function of
    /// the module read is made a struct of arguments for.
    asks_function: bool,
    /// Whether any item of this module failed to lex or parse.
    failed: bool,
    /// Per-process cache for this module when it is an unmodified built-in
    /// embedded `std/` module.
    cached: Option<&'static CachedStdModule>,
}

impl LazyModule<'_> {
    /// Reads the item at the place among the module's.
    fn read(&mut self, at: usize, errors: &mut Vec<Error>) -> Option<File> {
        self.pieces.loaded[at] = true;
        if let Some(cached) = self.cached {
            debug_assert_eq!(self.number, cached.number);
            debug_assert_eq!(self.aliases, cached.aliases);
            if let Some(piece) = cached.item(at) {
                let mut found = piece.to_file();
                if self.asks_function {
                    crate::function_args::add(&mut found, &self.source, self.number);
                }
                return Some(found);
            }
        }
        let piece = self.pieces.list[at];
        let text = &self.source[piece.text.0..piece.text.1];
        let tokens = match crate::lexer::lex(text.as_bytes()) {
            Ok(tokens) => shifted(&tokens, self.number * STEP + piece.line),
            Err(found) => {
                errors.extend(found.into_iter().map(|mut e| {
                    e.pos.line += self.number * STEP + piece.line;
                    e
                }));
                self.failed = true;
                return None;
            }
        };
        match crate::parser::parse_library_with(&tokens, &self.aliases) {
            Ok(mut found) => {
                if self.asks_function {
                    crate::function_args::add(&mut found, &self.source, self.number);
                }
                Some(found)
            }
            Err(found) => {
                errors.extend(found);
                self.failed = true;
                None
            }
        }
    }

    /// Whether this module defines a struct or enum with `name`.
    fn is_own_type(&self, name: &str) -> bool {
        self.pieces
            .find_kind(&self.source, &self.pieces.named, name, Ask::Type.kinds())
            .next()
            .is_some()
    }

    /// The places of the `impl`s of `(trait_mod, trait_name)` that are not read
    /// and are for types that are all `reached`, except those the trait writes
    /// `out` for.
    fn impls_of(
        &self,
        trait_mod: usize,
        trait_name: &str,
        outs: &[bool],
        reached: &Set<(usize, &str)>,
        loaded_type: &dyn Fn(usize, &str) -> bool,
        lazy_type: &dyn Fn(usize, &str) -> bool,
    ) -> Vec<usize> {
        let mut names: Vec<&str> = Vec::new();
        if trait_mod == self.number || trait_mod == 0 {
            names.push(trait_name);
        }
        for (written, orig, home) in &self.naming.imports {
            if *home == trait_mod && orig == trait_name && !names.contains(&written.as_str()) {
                names.push(written.as_str());
            }
        }
        let mut out = Vec::new();
        for name in names {
            for &i in self.pieces.find(&self.source, &self.pieces.impls, name) {
                let i = i as usize;
                if self.pieces.loaded[i] {
                    continue;
                }
                let text = &self.source[self.pieces.list[i].text.0..self.pieces.list[i].text.1];
                let first = text.lines().next().unwrap_or("");
                let all = impl_arguments_all(first, name, |j, arg| {
                    outs.get(j).copied().unwrap_or(false)
                        || arg
                            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                            .filter(|w| !w.is_empty())
                            .all(|word| self.type_is_reached(word, reached, loaded_type, lazy_type))
                });
                if all {
                    out.push(i);
                }
            }
        }
        out
    }

    /// Whether a word in the head of an `impl` of the module is no struct or
    /// enum, or one that is reached.
    fn type_is_reached(
        &self,
        word: &str,
        reached: &Set<(usize, &str)>,
        loaded_type: &dyn Fn(usize, &str) -> bool,
        lazy_type: &dyn Fn(usize, &str) -> bool,
    ) -> bool {
        if let Some((home, orig)) = self.naming.imports_map.get(word) {
            return !(loaded_type(*home, orig) || lazy_type(*home, orig))
                || reached.contains(&(*home, orig.as_str()));
        }
        if self.is_own_type(word) || loaded_type(self.number, word) {
            return reached.contains(&(self.number, word));
        }
        !loaded_type(0, word) || reached.contains(&(0, word))
    }
}

/// Every name the items of a file look up, as `reach` does, but for those of
/// the prelude, which name nothing of a module, and those of the file that is
/// built, whose names the parser has.
fn names_in_items(file: &File, impls: &[Arc<Impl>], out: &mut dyn FnMut(&str, Pos, Ask)) {
    for f in file.functions.iter().filter(|f| of_library(f.pos)) {
        names_in_function(f, out);
    }
    for s in file.structs.iter().filter(|s| of_library(s.pos)) {
        for ty in s.fields.iter().map(|f| &f.ty).chain(&s.alias) {
            type_names_in(ty, &mut |n, pos| out(n, pos, Ask::Type));
        }
        bounds_named(&s.generics, &mut |n, pos| out(n, pos, Ask::Type));
        let defaults = s.fields.iter().filter_map(|f| f.default.as_ref());
        names_in_expressions(defaults.collect(), out);
    }
    for e in file.enums.iter().filter(|e| of_library(e.pos)) {
        for t in e.cases.iter().filter_map(|c| c.ty.as_ref()) {
            type_names_in(t, &mut |n, pos| out(n, pos, Ask::Type));
        }
        bounds_named(&e.generics, &mut |n, pos| out(n, pos, Ask::Type));
    }
    for t in file.traits.iter().filter(|t| of_library(t.pos)) {
        for f in &t.functions {
            names_in_function(f, out);
        }
        bounds_named(&t.generics, &mut |n, pos| out(n, pos, Ask::Type));
    }
    for im in impls.iter().filter(|im| of_library(im.pos)) {
        out(&im.name, im.pos, Ask::Type);
        for t in &im.args {
            type_names_in(t, &mut |n, pos| out(n, pos, Ask::Any));
        }
        bounds_named(&im.generics, &mut |n, pos| out(n, pos, Ask::Type));
        needs_named(&im.requires, &mut |n, pos| out(n, pos, Ask::Type));
        for f in &im.functions {
            names_in_function(f, out);
        }
    }
}

/// Every name a function looks up, as `reach` does.
fn names_in_function(f: &Function, out: &mut dyn FnMut(&str, Pos, Ask)) {
    types_named(f, &mut |n, pos| out(n, pos, Ask::Type));
    let defaults = f.params.iter().filter_map(|p| p.default.as_ref());
    let statement = f.result.as_ref().and_then(|t| t.statement.as_deref());
    let contracts = (f.requires.iter().chain(&f.ensures))
        .chain(&f.decreases)
        .chain(statement);
    // A name of a parameter is the parameter in the function, so it calls for
    // no function of the module that has one of that name.
    let params: Vec<&str> = f.params.iter().map(|p| p.name.as_str()).collect();
    names_in_expressions(
        values(&f.body).chain(defaults).chain(contracts).collect(),
        &mut |name, pos, ask| {
            if !params.contains(&name) {
                out(name, pos, ask)
            }
        },
    );
    needs_named(&f.needs, &mut |n, pos| out(n, pos, Ask::Type));
}

/// Every name expressions look up, as `reach` does.
fn names_in_expressions(values: Vec<&Expr>, out: &mut dyn FnMut(&str, Pos, Ask)) {
    for e in exprs(values.iter().copied()) {
        match e {
            Expr::Field { of, .. } => {
                if let Expr::Name { name, pos } = &**of {
                    out(name, *pos, Ask::Any);
                }
            }
            Expr::Name { name, pos } => out(name, *pos, Ask::Any),
            Expr::Call(call) => match &call.qualifier {
                Some((q, pos)) => out(q, *pos, Ask::Any),
                None => out(&call.callee, call.name_pos, Ask::Any),
            },
            Expr::Loop(l) if l.over.as_ref().is_some_and(|o| o.take.is_none()) => {
                out("Iterate", Pos::START, Ask::Any)
            }
            Expr::Index { .. } => out("Index", Pos::START, Ask::Any),
            Expr::Arith { op, .. } => {
                let trait_name = match op {
                    ArithOp::Add => Some("Add"),
                    ArithOp::Sub => Some("Sub"),
                    ArithOp::Mul => Some("Mul"),
                    ArithOp::Div => Some("Div"),
                    ArithOp::Rem => Some("Rem"),
                    ArithOp::Pow => None,
                };
                if let Some(name) = trait_name {
                    out(name, Pos::START, Ask::Any);
                }
            }
            Expr::Match(m) => {
                for arm in &m.arms {
                    pattern_types_in(&arm.pattern, &mut |name, pos| out(name, pos, Ask::Type));
                }
            }
            _ => {}
        }
    }
}

/// Whether `ok` holds of each argument of the trait in the first line of an
/// `impl`, as written, with its place among them.
fn impl_arguments_all(line: &str, name: &str, mut ok: impl FnMut(usize, &str) -> bool) -> bool {
    let Some(at) = line.find(name) else {
        return true;
    };
    let rest = &line[at + name.len()..];
    let Some(rest) = rest.strip_prefix('[') else {
        return true;
    };
    let mut depth = 0;
    let mut from = 0;
    let mut place = 0;
    for (i, c) in rest.char_indices() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' if depth == 0 => return ok(place, &rest[from..i]),
            ']' | ')' => depth -= 1,
            ',' if depth == 0 => {
                if !ok(place, &rest[from..i]) {
                    return false;
                }
                place += 1;
                from = i + 1;
            }
            _ => {}
        }
    }
    true
}

impl<'a> Lazy<'a> {
    /// The places, among the items of the modules, of those that the program
    /// reaches and that are not read: those written by a name looked up, and
    /// the `impl`s of the traits reached for the types reached.
    fn wanted(&self, file: &File, names: &Names, reached: &Reached) -> Vec<(usize, usize)> {
        if self.modules.is_empty() {
            return Vec::new();
        }
        let mut traits: Vec<(usize, &str, Vec<bool>)> = Vec::new();
        let mut types: Set<(usize, &str)> = Set::default();
        for item in &reached.items {
            match *item {
                Item::Trait(k) => {
                    let t = &file.traits[k];
                    let m = if of_prelude(t.pos) {
                        0
                    } else {
                        module_of(t.pos)
                    };
                    let outs = t.generics.iter().map(|g| g.out.is_some()).collect();
                    traits.push((m, t.name.as_str(), outs));
                }
                Item::Struct(s) => {
                    let s = &file.structs[s];
                    let m = if of_prelude(s.pos) {
                        0
                    } else {
                        module_of(s.pos)
                    };
                    types.insert((m, s.name.as_str()));
                }
                Item::Enum(e) => {
                    let e = &file.enums[e];
                    let m = if of_prelude(e.pos) {
                        0
                    } else {
                        module_of(e.pos)
                    };
                    types.insert((m, e.name.as_str()));
                }
                Item::Fn(_) | Item::Impl(_) => {}
            }
        }
        if !types.is_empty() {
            for op_trait in ["Index", "Call", "Add", "Sub", "Mul", "Div", "Rem"] {
                if !traits.iter().any(|(m, n, _)| *m == 0 && *n == op_trait) {
                    let outs = match names.types.get_prelude(op_trait) {
                        Some(Item::Trait(k)) => file.traits[k]
                            .generics
                            .iter()
                            .map(|g| g.out.is_some())
                            .collect(),
                        _ => Vec::new(),
                    };
                    traits.push((0, op_trait, outs));
                }
            }
        }
        for t in &file.traits {
            if !t.requires.is_empty() {
                let m = if of_prelude(t.pos) {
                    0
                } else {
                    module_of(t.pos)
                };
                if !traits
                    .iter()
                    .any(|(tm, tn, _)| *tm == m && *tn == t.name.as_str())
                {
                    let outs = t.generics.iter().map(|g| g.out.is_some()).collect();
                    traits.push((m, t.name.as_str(), outs));
                }
            }
        }
        let loaded_type = |m: usize, n: &str| {
            let item = if m == 0 {
                names
                    .types
                    .get_prelude(n)
                    .or_else(|| names.types.get_in(0, n))
            } else {
                names.types.get_in(m, n)
            };
            matches!(item, Some(Item::Struct(_) | Item::Enum(_)))
        };
        let lazy_type = |m: usize, n: &str| {
            self.index
                .get(&m)
                .is_some_and(|&idx| self.modules[idx].is_own_type(n))
        };
        let mut out: Vec<(usize, usize)> = Vec::new();
        for (m, module) in self.modules.iter().enumerate() {
            for (trait_mod, trait_name, outs) in &traits {
                out.extend(
                    module
                        .impls_of(
                            *trait_mod,
                            trait_name,
                            outs,
                            &types,
                            &loaded_type,
                            &lazy_type,
                        )
                        .into_iter()
                        .map(|i| (m, i)),
                );
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Resolves `(pos, name)` to `(target_module_number, original_name)` for
    /// lazy loading.
    fn resolve_target<'n>(
        resolution: &'n Resolution,
        pos: Pos,
        name: &'n str,
    ) -> Option<(usize, &'n str)> {
        if let Some((home, member)) = resolution.qualified(name) {
            return Some((home, member));
        }
        let here = module_of(pos);
        if here == 0 {
            return resolution.import_of(0, name);
        }
        if let Some((home, orig)) = resolution.import_of(here, name) {
            return Some((home, orig));
        }
        Some((here, name))
    }

    /// Finds the items, not read, that a name written at `pos` calls for, once
    /// for each kind of ask.
    #[inline]
    fn note(&mut self, name: &str, pos: Pos, ask: Ask, work: &mut Vec<(usize, usize)>) {
        let Some((target, orig)) = Lazy::resolve_target(&self.resolution, pos, name) else {
            return;
        };
        let Some(&m) = self.index.get(&target) else {
            return;
        };
        if self.modules[m].held.contains(orig) {
            return;
        }
        let done = self.done[m].get(orig).copied().unwrap_or(0);
        let kinds = ask.kinds_not(done);
        if kinds.is_empty() {
            return;
        }
        let module = &self.modules[m];
        for i in module
            .pieces
            .find_kind(&module.source, &module.pieces.named, orig, kinds)
        {
            if !module.pieces.loaded[i] {
                work.push((m, i));
            }
        }
        match self.done[m].get_mut(orig) {
            Some(bits) => *bits |= ask.bits(),
            None => {
                self.done[m].insert(orig.to_string(), ask.bits());
            }
        }
    }

    /// Reads the items, which are not read yet, that the file names or that
    /// are `wanted`, and the items that the names in what is read call for,
    /// until there are no more. `file` is named by `names`, which is given
    /// every name it looks up.
    fn load(
        &mut self,
        wanted: &[(usize, usize)],
        written: &[String],
        names: impl FnOnce(&mut dyn FnMut(&str, Pos, Ask)),
        traits: &[String],
        errors: &mut Vec<Error>,
    ) {
        let mut work: Vec<(usize, usize)> = wanted.to_vec();
        for name in written {
            self.note(name, Pos::START, Ask::Any, &mut work);
        }
        names(&mut |name, pos, want| self.note(name, pos, want, &mut work));
        while let Some((m, i)) = work.pop() {
            if self.modules[m].pieces.loaded[i] {
                continue;
            }
            let module = &mut self.modules[m];
            let Some(mut found) = module.read(i, errors) else {
                continue;
            };
            self.reads += 1;
            traits::split_functions_needs(&mut found.functions, traits);
            names_in_items(&found, &found.impls, &mut |name, pos, want| {
                self.note(name, pos, want, &mut work)
            });
            self.modules[m].parsed[i] = Some(found);
        }
    }

    /// Puts the items read among the file's, in the order of the modules and
    /// of their source.
    fn append(&self, file: &mut File) {
        for module in &self.modules {
            for found in module.parsed.iter().flatten() {
                file.functions.extend(found.functions.iter().cloned());
                file.structs.extend(found.structs.iter().cloned());
                file.enums.extend(found.enums.iter().cloned());
                file.impls.extend(found.impls.iter().cloned());
                file.args.extend(found.args.iter().cloned());
                // A float written in an item read calls for the `impl`s of
                // floats, as one the file writes does.
                file.floats |= found.floats;
            }
        }
    }
}

/// An error for each `impl` that is neither in the module of its trait nor in
/// the module of one of the types it is for, which is a module that defines
/// one of them.
fn placement(file: &File, errors: &mut Vec<Error>) {
    let defined = defined_names(file);
    for im in &file.impls {
        let types = im.args.iter().flat_map(type_names);
        if !defined.contains(im.name.as_str())
            && !types.into_iter().any(|(n, _)| defined.contains(n))
        {
            errors.push(
                Error::new(
                    im.pos,
                    format!(
                        "this `impl` of `{}` is in a module that defines neither the trait nor a type it is for",
                        im.name
                    ),
                )
                .with_fix("move it to the module of the trait or of the type"),
            );
        }
    }
}

/// A warning for each definition `main` does not reach, at its name, and
/// for each binding whose name is never read, at the name.
fn warnings(file: &File, reached: &[Item]) -> Vec<Error> {
    let mut out = Vec::new();
    let reached: Set<Item> = reached.iter().copied().collect();
    let mut dead = |item: Item, pos: Pos, what: &dyn Fn() -> String| {
        if !reached.contains(&item) && !of_prelude(pos) && !of_library(pos) {
            let what = what();
            out.push(
                Error::new(
                    pos,
                    format!("{what} is dead code: `main` does not reach it"),
                )
                .with_fix("delete it, or use it from code that `main` reaches"),
            );
        }
    };
    for (i, f) in
        (file.functions.iter().enumerate()).filter(|(_, f)| !crate::parser::is_operation(f))
    {
        if !f.name.starts_with("lambda@") {
            dead(Item::Fn(i), f.pos, &|| format!("the function `{}`", f.name));
        }
    }
    // The struct of the arguments of a function is made for `Function`, and is
    // not written, so it is nothing for the program to delete.
    for (i, s) in (file.structs.iter().enumerate())
        .filter(|(_, s)| !s.name.contains('.') && !s.name.starts_with("env@"))
    {
        dead(Item::Struct(i), s.pos, &|| {
            format!(
                "the {} `{}`",
                if s.alias.is_some() { "alias" } else { "struct" },
                s.name
            )
        });
    }
    for (i, e) in file.enums.iter().enumerate() {
        dead(Item::Enum(i), e.pos, &|| format!("the enum `{}`", e.name));
    }
    for (i, t) in file.traits.iter().enumerate() {
        dead(Item::Trait(i), t.pos, &|| format!("the trait `{}`", t.name));
    }
    for (i, im) in file.impls.iter().enumerate() {
        let what = || {
            let args: Vec<String> = im.args.iter().map(written_type).collect();
            format!("the implementation `{}[{}]`", im.name, args.join(", "))
        };
        dead(Item::Impl(i), im.pos, &what);
    }
    let bodies =
        (file.functions.iter().map(|f| &**f)).chain(file.impls.iter().flat_map(|im| &im.functions));
    for f in bodies.filter(|f| !of_library(f.pos)) {
        unused_bindings(file, f, &mut out);
    }
    out
}

/// A warning for each binding of the function whose name its body never
/// reads. A name is defined once in a function, so any read of it is a
/// read of that binding.
fn unused_bindings(file: &File, f: &Function, out: &mut Vec<Error>) {
    let proof_given = |value: &Expr| matches!(value, Expr::Call(c) if file.functions.iter().any(|g| g.name == c.callee && is_proof(g)));
    // What `arith` is asked to prove in the body: a sum, an index, or a call of
    // a function that owes something. A proof a call gave is read by it, as it
    // is a fact `arith` may use, though no line writes its name. It is looked
    // for only where a proof is given.
    let gives_proof = statements(&f.body)
        .into_iter()
        .any(|s| matches!(s, Stmt::Define { value, .. } if proof_given(value)));
    let asks_arith = gives_proof
        && exprs(values(&f.body)).into_iter().any(|e| match e {
            Expr::Arith { .. } | Expr::Index { .. } | Expr::Slice { .. } => true,
            Expr::Call(c) => file
                .functions
                .iter()
                .any(|g| g.name == c.callee && !g.requires.is_empty() && !is_proof(g)),
            _ => false,
        });
    let read: Vec<&str> = (exprs(values(&f.body)).into_iter())
        .filter_map(|e| match e {
            Expr::Name { name, .. } => Some(name.as_str()),
            // `sale.discount(x)` reads `sale`, which holds the function.
            Expr::Call(Call {
                qualifier: Some((q, _)),
                ..
            }) => Some(q.as_str()),
            _ => None,
        })
        .collect();
    for stmt in statements(&f.body) {
        let defined = match stmt {
            Stmt::Define { value, .. } if asks_arith && proof_given(value) => Vec::new(),
            Stmt::Define { name, pos, .. } => vec![(name.as_str(), *pos)],
            Stmt::Destructure { pattern, .. } => pattern_names(pattern),
            Stmt::Assign { .. } | Stmt::Expr(_) => Vec::new(),
        };
        for (name, pos) in defined {
            // `_` defines no name, so there is none to read.
            if name != "_" && !read.contains(&name) {
                out.push(
                    Error::new(
                        pos,
                        format!("`{name}` is defined in `{}` and never read", f.name),
                    )
                    .with_fix(format!("delete the binding, or read `{name}`")),
                );
            }
        }
    }
}

/// Every name in a type, with where it is: its own, and those of the
/// types in its brackets.
fn type_names(t: &Type) -> Vec<(&str, Pos)> {
    fn names<'a>(t: &'a Type, out: &mut Vec<(&'a str, Pos)>) {
        if !t.name.is_empty() {
            out.push((t.name.as_str(), t.pos));
        }
        for a in &t.args {
            names(a, out);
        }
    }
    let mut out = Vec::new();
    names(t, &mut out);
    out
}

/// Gives `out` every name in a type, with where it is.
fn type_names_in(t: &Type, out: &mut impl FnMut(&str, Pos)) {
    if !t.name.is_empty() {
        out(t.name.as_str(), t.pos);
    }
    for a in &t.args {
        type_names_in(a, out);
    }
}

/// The error for assigning to `name`, or to a field of it, where `name`,
/// the name at `at` among those of the body, is not a `mut`.
fn not_a_var(body: &Body, name: &str, pos: Pos, at: usize) -> Error {
    let error = Error::new(
        pos,
        format!("`{name}` is not a `mut`, so it cannot be assigned to"),
    );
    if at < body.params {
        error.with_fix(format!(
            "declare a `mut` that starts as the parameter, as in `mut new_{name} = {name}`"
        ))
    } else {
        error.with_fix(format!(
            "declare it with `mut`: write `mut {name}` where it is defined"
        ))
    }
}

/// Every direct expression of a statement, in evaluation order.
fn stmt_exprs(stmt: &Stmt) -> impl Iterator<Item = &Expr> {
    let (at, value) = match stmt {
        Stmt::Define { value, .. } | Stmt::Destructure { value, .. } | Stmt::Expr(value) => {
            (None, value)
        }
        Stmt::Assign { at, value, .. } => (at.as_deref(), value),
    };
    let (arr, idx) = match at {
        Some((arr, idx)) => (Some(arr), Some(idx)),
        None => (None, None),
    };
    [arr, idx, Some(value)].into_iter().flatten()
}

/// Every direct expression of each statement of a body, in order.
fn values(body: &[Stmt]) -> impl Iterator<Item = &Expr> {
    body.iter().flat_map(stmt_exprs)
}

pub(crate) fn walk<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    out.push(expr);
    match expr {
        Expr::Call(call) => {
            if let Some(inner) = &call.through {
                walk(inner, out);
            }
            for arg in &call.args {
                walk(&arg.value, out);
            }
        }
        Expr::Field { of, .. } => walk(of, out),
        Expr::Arith { left, right, .. } => {
            walk(left, out);
            walk(right, out);
        }
        Expr::Case { payload, .. } => {
            if let Some(p) = payload {
                walk(p, out);
            }
        }
        Expr::Match(m) => {
            walk(&m.of, out);
            for arm in &m.arms {
                for value in values(&arm.body) {
                    walk(value, out);
                }
            }
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for item in items {
                walk(item, out);
            }
        }
        Expr::Index { of, index, .. } => {
            walk(of, out);
            walk(index, out);
        }
        Expr::Slice { of, from, to, .. } => {
            walk(of, out);
            for end in [from, to].into_iter().flatten() {
                walk(end, out);
            }
        }
        Expr::Lambda(l) => {
            for value in values(&l.body) {
                walk(value, out);
            }
        }
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                walk(&r.from, out);
                walk(&r.to, out);
            }
            if let Some(o) = &l.over {
                walk(&o.value, out);
            }
            if let Some(e) = &l.decreases {
                walk(e, out);
            }
            for e in &l.invariants {
                walk(e, out);
            }
            for value in values(&l.body) {
                walk(value, out);
            }
        }
        Expr::For(f) => {
            for value in values(&f.round.body) {
                walk(value, out);
            }
        }
        Expr::Interp { parts, .. } => {
            for part in parts {
                if let Part::Expr(e) = part {
                    walk(e, out);
                }
            }
        }
        Expr::Return { value, .. } => {
            if let Some(v) = value {
                walk(v, out);
            }
        }
        Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Unbuilt { .. }
        | Expr::Hole { .. }
        | Expr::Name { .. }
        | Expr::Break { .. } => {}
    }
}

/// Every statement of a body, and those of the blocks of each `match` and
/// each lambda in them, each before those inside it.
pub(crate) fn statements(body: &[Stmt]) -> Vec<&Stmt> {
    fn collect<'a>(body: &'a [Stmt], out: &mut Vec<&'a Stmt>) {
        for stmt in body {
            out.push(stmt);
            let mut found = Vec::new();
            for value in stmt_exprs(stmt) {
                blocks(value, &mut found);
            }
            for block in found {
                collect(block, out);
            }
        }
    }
    let mut out = Vec::with_capacity(16);
    collect(body, &mut out);
    out
}

/// The blocks of each `match` and each lambda in the expression that is
/// not inside another's block.
pub(super) fn blocks<'a>(e: &'a Expr, out: &mut Vec<&'a [Stmt]>) {
    match e {
        Expr::Call(call) => {
            if let Some(inner) = &call.through {
                blocks(inner, out);
            }
            for arg in &call.args {
                blocks(&arg.value, out);
            }
        }
        Expr::Field { of, .. } => blocks(of, out),
        Expr::Arith { left, right, .. } => {
            blocks(left, out);
            blocks(right, out);
        }
        Expr::Case {
            payload: Some(p), ..
        } => blocks(p, out),
        Expr::Match(m) => {
            blocks(&m.of, out);
            out.extend(m.arms.iter().map(|arm| arm.body.as_slice()));
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for item in items {
                blocks(item, out);
            }
        }
        Expr::Index { of, index, .. } => {
            blocks(of, out);
            blocks(index, out);
        }
        Expr::Slice { of, from, to, .. } => {
            blocks(of, out);
            for end in [from, to].into_iter().flatten() {
                blocks(end, out);
            }
        }
        Expr::Lambda(l) => out.push(&l.body),
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                blocks(&r.from, out);
                blocks(&r.to, out);
            }
            if let Some(o) = &l.over {
                blocks(&o.value, out);
            }
            if let Some(e) = &l.decreases {
                blocks(e, out);
            }
            for e in &l.invariants {
                blocks(e, out);
            }
            out.push(&l.body);
        }
        Expr::For(f) => out.push(&f.round.body),
        Expr::Interp { parts, .. } => {
            for part in parts {
                if let Part::Expr(e) = part {
                    blocks(e, out);
                }
            }
        }
        Expr::Return { value: Some(v), .. } => blocks(v, out),
        Expr::Case { .. }
        | Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Unbuilt { .. }
        | Expr::Hole { .. }
        | Expr::Name { .. }
        | Expr::Break { .. }
        | Expr::Return { value: None, .. } => {}
    }
}

/// Every expression in the expressions, in order, each before the
/// expressions inside it, and then from left to right.
fn exprs<'a>(exprs: impl IntoIterator<Item = &'a Expr>) -> Vec<&'a Expr> {
    let mut inside = Vec::with_capacity(32);
    for e in exprs {
        walk(e, &mut inside);
    }
    inside
}

/// Every call in the expressions, in order, each outermost first and then
/// from left to right. A construction is written as a call, so it is among
/// them.
fn calls<'a>(values: impl IntoIterator<Item = &'a Expr>) -> Vec<&'a Call> {
    (exprs(values).into_iter())
        .filter_map(|e| match e {
            Expr::Call(call) => Some(call),
            _ => None,
        })
        .collect()
}

/// The error for a call in a default that leaves out that default, directly
/// or through the defaults it leaves out in turn.
fn default_cycle(pos: Pos) -> Error {
    Error::new(
        pos,
        "this call leaves out the default it is written in, directly or through others, \
         so filling it in would never end",
    )
}

/// Gives `out` every name a function uses as a type, with where it is: in its
/// signature, in its bindings, and in what its body calls, which may be a
/// struct.
fn types_named(f: &Function, out: &mut impl FnMut(&str, Pos)) {
    let mut types: Vec<&Type> = f.params.iter().map(|p| &p.ty).collect();
    types.extend(&f.result);
    for stmt in statements(&f.body) {
        if let Stmt::Define { ty: Some(t), .. } | Stmt::Destructure { ty: Some(t), .. } = stmt {
            types.push(t);
        }
    }
    for t in types {
        type_names_in(t, out);
    }
    bounds_named(&f.generics, out);
    needs_named(&f.needs, out);
}

/// A function with a body: one written on its own, the function of an
/// implementation that implements the trait's function at a place, or the
/// one function of an implementation a type is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Template {
    Free(usize),
    Impl(usize, usize),
    /// The implementation of a trait a type is given automatically, by the
    /// trait's place, and the place of the function of the trait it is. Its
    /// copy's one type is the type.
    Given(usize, usize),
}

/// A copy of a function, for a choice of its type parameters.
// Equality is the derived one, with a count of its calls, so it agrees with `Hash`.
#[allow(clippy::derived_hash_with_manual_eq)]
#[derive(Clone, Debug, Eq, Hash)]
struct Instance {
    template: Template,
    args: Vec<Ty>,
}

impl PartialEq for Instance {
    fn eq(&self, other: &Instance) -> bool {
        crate::work::instance();
        self.template == other.template && self.args == other.args
    }
}

/// A function with a body, as its body sees it: its signature is the
/// trait's, for the function of an implementation.
struct View<'a> {
    f: &'a Function,
    scope: &'a Scope,
    params: Vec<(String, Ty)>,
    gives: Ty,
    /// How its result type is written, if it has one.
    result: Option<Written<'a>>,
    /// The effects it lists.
    effects: &'a [(String, Pos)],
}

/// What a checked call does, once every type in it is known.
enum Callee {
    /// `__eprint`, which the prelude calls to write a line to standard error.
    Eprint,
    /// `__end`, which the prelude calls to end the program with a status.
    End,
    Construct(usize, Vec<Ty>),
    /// A case of an enum written in full, by its place among the enum's
    /// cases.
    Case(usize),
    /// A copy of a function to run, and what it gives.
    Run(Instance, Ty),
    /// A call of a callable value desugared to `Call.call(f, arg)`, and what it gives.
    CallTrait(Instance, Ty),
    /// The function a name holds, which a parameter or a lambda's parameter
    /// was given.
    Value,
    /// A lambda that a field or a call gives, which holds the values of the
    /// names it read: the struct that holds them, with its type arguments.
    Env(usize, Vec<Ty>),
    /// A function the compiler builds, which only the prelude calls.
    Intrinsic,
    /// `__system`, `__reserve`, or `__sized`, which the library's `std.net` and
    /// `std.time` call to ask the kernel and to make the list it fills.
    Kernel,
    /// `__frame`, `__poll`, `__result`, or `__wait`, which the library's
    /// scheduler is written with.
    Frames(frames::Kind),
    /// `push`, which gives a list with one more element.
    Push,
    /// `freeze`, which gives the memory of a list as a slice.
    Freeze,
    /// `__with_capacity`, which allocates an empty list with room for `cap` elements.
    WithCapacity,
    /// `utf8`, which gives a text of the bytes, or where they stop being valid.
    Utf8,
    /// `boundary`, a fact that is proven and never computed, which calls
    /// nothing.
    Boundary,
    /// `narrow` or one of its three relatives, which take a whole number to
    /// a type that does not hold all of its values.
    Narrow(Narrowing),
    /// `float`, which gives the float of the value of a whole number.
    Float,
    /// `sum(a)` or `mean(a)` on a float array.
    Reduction,
    /// `map(f, v)` on a fixed-size array or matrix.
    Map,
    /// `zeros()` producing an all-zero fixed-size numeric array.
    Zeros,
    /// `concat(a, b)` joining two fixed-size arrays along axis 0.
    Concat,
    /// `stack(...)` stacking fixed-size arrays along a new leading axis.
    Stack,
    /// `reshape(...)` / `reshape[...](...)` reinterpreting a fixed-size array's shape.
    Reshape,
    /// The name of an effect, called with a lambda for each operation and the
    /// body to run with them in force: the effect, by its place among the
    /// file's.
    Handle(usize),
    /// `alloc`, called with the body to run, which gives the body a fresh
    /// arena that is freed whole when it ends.
    Arena,
    GpuCpu,
    /// `device(gpu)`, called with the body to run on a GPU device.
    Device,
    /// A call whose target is unsettled because a `hole(name)` left a type
    /// unknown.
    Unknown,
}

/// For each argument of a call, the place of its parameter, or none when an
/// argument is for no parameter: a name that is not one, or more arguments by
/// position than there are parameters. `by_position` is how many of the
/// parameters are given by position, which come before the `;`. Such a call is reported where its
/// arguments are checked, so a call that was not reported gives some.
fn params_of(params: &[(String, Ty)], by_position: usize, args: &[Arg]) -> Option<Vec<usize>> {
    let mut next = 0;
    (args.iter())
        .map(|arg| match &arg.name {
            Some((name, _)) => params.iter().position(|(p, _)| p == name),
            // A lambda after the call is for the last parameter given by position.
            None if arg.after => by_position.checked_sub(1),
            None => {
                next += 1;
                (next <= params.len()).then(|| next - 1)
            }
        })
        .collect()
}

impl<'a> Defs<'a> {
    /// The defaults a call leaves out, each with the place of its parameter
    /// or field, in the order of the parameters or fields. A call that
    /// names nothing there is leaves out nothing.
    fn left_out(&self, call: &Call) -> Vec<(usize, &'a Expr)> {
        if call.base().is_some() {
            return Vec::new();
        }
        let file = self.file;
        let position = |f: &Function| {
            (f.params.iter())
                .position(|p| p.by_name)
                .unwrap_or(f.params.len())
        };
        let params = |f: &'a Function| -> Vec<(&'a str, Option<&'a Expr>)> {
            (f.params.iter())
                .map(|p| (p.name.as_str(), p.default.as_ref()))
                .collect()
        };
        let name = call.callee.as_str();
        // The parameters, and how many are given by position when they are a
        // function's, which the fields of a struct are not.
        let (slots, by_position) = match &call.qualifier {
            Some((q, at)) => {
                let Some(k) = self.trait_at(*at, q) else {
                    return Vec::new();
                };
                match traits::trait_function(&file.traits[k], name) {
                    Some(fi) => {
                        let f = &file.traits[k].functions[fi];
                        (params(f), Some(position(f)))
                    }
                    None => return Vec::new(),
                }
            }
            None => {
                if let Some(s) = self.struct_at(call.name_pos, name) {
                    let fields = (file.structs[s].fields.iter())
                        .map(|f| (f.name.as_str(), f.default.as_ref()))
                        .collect();
                    (fields, None)
                } else if is_stream_call(call) {
                    return Vec::new();
                } else if let Some(f) = self.function(call.name_pos, name) {
                    (
                        params(&file.functions[f]),
                        Some(position(&file.functions[f])),
                    )
                } else if let Some((k, fi)) = self.only_trait_fn(call.name_pos, name) {
                    let f = &file.traits[k].functions[fi];
                    (params(f), Some(position(f)))
                } else {
                    return Vec::new();
                }
            }
        };
        let mut given = vec![false; slots.len()];
        let mut next = 0;
        for arg in &call.args {
            match &arg.name {
                None if arg.after && by_position.is_some() => {
                    // A lambda after the call is for the last parameter given by position.
                    let at = by_position.and_then(|k| k.checked_sub(1));
                    if let Some(g) = at.and_then(|i| given.get_mut(i)) {
                        *g = true;
                    }
                }
                Some((n, _)) => {
                    if let Some(i) = slots.iter().position(|(s, _)| s == n) {
                        given[i] = true;
                    }
                }
                None if by_position.is_some() => {
                    if let Some(g) = given.get_mut(next) {
                        *g = true;
                    }
                    next += 1;
                }
                None => {}
            }
        }
        (slots.into_iter().zip(given).enumerate())
            .filter_map(|(i, ((_, default), given))| default.filter(|_| !given).map(|d| (i, d)))
            .collect()
    }

    /// The calls in the defaults a call leaves out, which run where the
    /// call is written, each followed by the calls in the defaults it
    /// leaves out in turn. A default already in `stack` is not filled in
    /// again, and the place of the call that leaves it out goes in
    /// `cycles`.
    fn defaults_called(
        &self,
        call: &Call,
        stack: &mut Vec<&'a Expr>,
        out: &mut Vec<&'a Call>,
        cycles: &mut Vec<Pos>,
    ) {
        for (_, default) in self.left_out(call) {
            if stack.iter().any(|d| std::ptr::eq(*d, default)) {
                cycles.push(call.pos);
                continue;
            }
            stack.push(default);
            for inner in calls([default]) {
                out.push(inner);
                self.defaults_called(inner, stack, out, cycles);
            }
            stack.pop();
        }
    }

    /// The parameters of a function with a body, among its type
    /// parameters, which those of a copy of it replace.
    /// How many of the parameters of a function with a body are given by
    /// position.
    fn by_position(&self, t: Template) -> usize {
        match t {
            Template::Given(k, fi) => self.trait_sigs[k][fi].by_position(),
            Template::Free(f) => self.signatures[f].by_position(),
            Template::Impl(i, fi) => {
                let info = self.impls[i]
                    .as_ref()
                    .expect("an implementation that is known");
                self.trait_sigs[info.of][fi].by_position()
            }
        }
    }

    fn params(&self, t: Template) -> Vec<(String, Ty)> {
        match t {
            Template::Given(k, fi) => self.trait_sigs[k][fi].params.clone(),
            t => self.view(t).params,
        }
    }

    fn view(&self, t: Template) -> View<'_> {
        let file = self.file;
        match t {
            Template::Given(..) => unreachable!("a given implementation has no body"),
            Template::Free(f) => {
                let sig = &self.signatures[f];
                let def = &file.functions[f];
                View {
                    f: def,
                    scope: &sig.scope,
                    params: sig.params.clone(),
                    gives: sig.gives.clone(),
                    result: match &def.result {
                        Some(t) => Some(Written::Source(t)),
                        None if crate::parser::value_name(&def.name).is_some()
                            && !sig.gives.unknown() =>
                        {
                            Some(Written::Rendered)
                        }
                        None => None,
                    },
                    effects: &def.effects,
                }
            }
            Template::Impl(i, fi) => {
                let info = self.impls[i]
                    .as_ref()
                    .expect("an implementation that is known");
                let sig = &self.trait_sigs[info.of][fi];
                let scope = &info.fn_scopes[fi];
                // The function's own type parameters stand for themselves.
                let mut env = info.args.clone();
                let n = info.scope.names.len();
                env.extend((n..scope.names.len()).map(Ty::Param));
                let gives = sig.gives.subst(&env);
                let f = &file.impls[i].functions[info.fns[fi].expect("implemented")];
                View {
                    f,
                    scope,
                    // The names the implementation wrote, so that a renamed
                    // parameter is reported once, where it is renamed.
                    params: (f.params.iter().enumerate())
                        .map(|(j, p)| {
                            let ty = sig
                                .params
                                .get(j)
                                .map_or(Ty::Unknown, |(_, t)| t.subst(&env));
                            (p.name.clone(), ty)
                        })
                        .collect(),
                    result: (gives != Ty::Nothing).then_some(Written::Rendered),
                    gives,
                    effects: &file.traits[info.of].functions[fi].effects,
                }
            }
        }
    }
}

/// The address of a node of the syntax tree, by which its type is recorded.
/// Whether a call is of a function the compiler builds, whose name starts
/// with two underscores and which only the prelude calls.
/// Whether a call is of a function the compiler builds for the library's
/// modules that reach the kernel: `__system`, which asks it for a call,
/// `__reserve`, which makes a list that has room and no elements, `__sized`,
/// which says how many of the elements the kernel filled, `__address_of`, which
/// gives the address of a list's bytes as a number, `__consume`, which
/// takes a value that cannot be dropped and has nothing to give, and
/// `__choice`, which reads or records the choice of a place in the table of a
/// run of a property, as `std.random` is built for `smith test`.
fn is_kernel(call: &Call) -> bool {
    call.qualifier.is_none()
        && matches!(
            call.callee.as_str(),
            "__system"
                | "__reserve"
                | "__sized"
                | "__consume"
                | "__address_of"
                | "__choice"
                | "__gpu_available"
        )
        && of_std(call.pos)
}

fn is_intrinsic(call: &Call) -> bool {
    call.qualifier.is_none()
        && call.callee.starts_with("__")
        && frames::kind(call).is_none()
        && !lists_and_text::is_library_call(call)
        && (of_prelude(call.pos) || of_std(call.pos))
}

/// Whether a call is of `__eprint` or `__end`, which the prelude calls for
/// `main` and the library calls for a server that cannot listen.
fn is_ending_call(call: &Call, name: &str) -> bool {
    call.qualifier.is_none() && call.callee == name && (of_prelude(call.pos) || of_std(call.pos))
}

/// Whether a call is of `__eprint` or `__end`.
fn is_stream_call(call: &Call) -> bool {
    is_ending_call(call, "__eprint") || is_ending_call(call, "__end")
}

fn addr<T>(node: &T) -> usize {
    node as *const T as usize
}

/// The definitions, with the type of each expression checked, among the
/// type parameters of the definition it is written in.
struct Typed<'a> {
    defs: &'a Defs<'a>,
    types: HashMap<usize, Ty>,
    /// Where the values that may hold a child task are dropped.
    drops: ownership::Drops,
    /// The expressions that give a range where a wider one is needed, by
    /// their addresses, with the wider range each is taken as.
    widened: HashMap<usize, Int>,
    /// The expressions implicitly wrapped into a unique matching case of an
    /// expected enum, by their addresses, with the enum type and case index.
    wrapped: HashMap<usize, (Ty, usize)>,
    /// Static arrays/matrices coerced to a matching `Ty::DynArray` target, by
    /// their addresses.
    dyn_coerced: HashMap<usize, Ty>,
    /// The calls of a name that holds a function, by their addresses.
    value_calls: Set<usize>,
    /// The calls of a callable value that desugar to `Call.call`, by their
    /// addresses, with the receiver's type in the defining function's scope.
    call_trait_calls: Map<usize, Ty>,
    /// Calls that construct a struct through a scope type alias (such as `Args(...)`).
    alias_constructs: HashSet<usize>,
    /// Confirmed `with device(gpu)` calls, by their addresses.
    device_calls: Set<usize>,
    /// The names of functions passed as values, by their addresses, with
    /// the function each names.
    fn_values: Map<usize, usize>,
    /// The names of imported top-level values, by their expression addresses,
    /// with the function index of the top-level value each reads.
    top_value_names: Map<usize, usize>,
    /// Which of those were given for a type parameter that a trait bounds,
    /// and so are the type whose one value the function is.
    named: Set<usize>,
    /// The calls of a name that holds a function by its type, by their
    /// addresses, with the function each calls.
    named_calls: Map<usize, usize>,
    /// The proofs written as arguments and the defaults of proof parameters,
    /// by their addresses, which have no value.
    proof_names: Set<usize>,
    /// For a call of a field that holds a function, the type of the name the
    /// field is read from, which says the function once the type parameters
    /// are known.
    field_receivers: Map<usize, Ty>,
    /// The types a call of a trait's function writes in brackets after the
    /// trait, by the address of the call.
    type_args: Map<usize, Vec<Ty>>,
    pub(super) array_slices: Map<usize, (u64, u64)>,
    /// The `mut`s in scope while a core term is made, with their types.
    core_vars: RefCell<Vec<(String, core::Type)>>,
    /// For each function with a handler of an operation that has type
    /// parameters of its own, by the address of the function, how many type
    /// parameters its lambdas are written among: its own, and then those.
    extended: Map<usize, usize>,
    /// Where the type parameters of the operations that a lambda of such a
    /// handler is checked against begin, by the address of the lambda.
    lambda_base: Map<usize, usize>,
    /// The numbers of the properties (`smith_test_<k>`) that the checker
    /// proved, so lowering skips spawning and reporting them.
    proved_tests: std::collections::BTreeSet<usize>,
    /// Expressions whose inputs are all known at compile time and whose result
    /// is immutable (by expression address).
    comptime_known: Set<usize>,
    /// Expressions (`Expr::Interp` or `<Alloc>`-only `Expr::Call`) evaluated
    /// at compile time to discharge `<Alloc>` (by `addr(expr)` for `Interp`,
    /// `addr(call)` for `Call`).
    comptime_alloc: Map<usize, ComptimeSite>,
}

impl<'a> Typed<'a> {
    /// The type of a checked expression, with the type parameters of the
    /// definition it is written in replaced by `env`.
    fn type_of(&self, e: &Expr, env: &[Ty]) -> Ty {
        self.types[&addr(e)].subst(env)
    }

    /// The function that `left + right`, `left - right`, `left * right`,
    /// `left / right`, or `left % right` runs when the two sides are not both
    /// whole numbers, or both floats, in
    /// the copy of the definition with the type parameters `env`, and the type
    /// it gives. Nothing when the operation is one instruction.
    fn operator_checked(
        &self,
        expr: &Expr,
        op: ArithOp,
        sides: (&Expr, &Expr),
        env: &[Ty],
    ) -> Result<Option<(Instance, Ty)>, (usize, usize)> {
        let defs = self.defs;
        let gives = self.type_of(expr, env);
        if matches!(
            gives,
            Ty::Int(_)
                | Ty::Float(_)
                | Ty::Unit(..)
                | Ty::Flex(_)
                | Ty::Array(..)
                | Ty::Matrix(..)
                | Ty::DynArray(..)
                | Ty::Unknown
        ) || defs.vector_float(&gives).is_some()
        {
            return Ok(None);
        }
        let (k, name) = match op {
            ArithOp::Add => (defs.operators[0], "add"),
            ArithOp::Sub => (defs.operators[1], "sub"),
            ArithOp::Mul => (defs.operators[2], "mul"),
            ArithOp::Div => (defs.operators[3], "div"),
            ArithOp::Rem => (defs.operators[4], "rem"),
            ArithOp::Pow => return Ok(None),
        };
        let Some(fi) = traits::trait_function(&defs.file.traits[k], name) else {
            return Ok(None);
        };
        let types = vec![
            self.type_of(sides.0, env),
            self.type_of(sides.1, env),
            gives.clone(),
        ];
        let Some((instance, all)) = defs.try_chosen_checked(k, fi, types, Vec::new())? else {
            return Ok(None);
        };
        Ok(Some((instance, defs.trait_sigs[k][fi].gives.subst(&all))))
    }

    fn operator(
        &self,
        expr: &Expr,
        op: ArithOp,
        sides: (&Expr, &Expr),
        env: &[Ty],
    ) -> Option<(Instance, Ty)> {
        self.operator_checked(expr, op, sides, env)
            .expect("checked")
    }

    /// The `at` of `Index` that `of[index]` runs where `of` is of a type that
    /// is not built in, in the copy of the definition with the type
    /// parameters `env`, and the type it gives.
    fn indexer_checked(
        &self,
        expr: &Expr,
        env: &[Ty],
    ) -> Result<Option<(Instance, Ty)>, (usize, usize)> {
        let Expr::Index { of, index, .. } = expr else {
            return Ok(None);
        };
        let defs = self.defs;
        let container = self.type_of(of, env);
        if matches!(
            container,
            Ty::List(_)
                | Ty::Slice(_)
                | Ty::Array(..)
                | Ty::Matrix(..)
                | Ty::DynArray(..)
                | Ty::Text
                | Ty::Unknown
        ) || defs.is_secret_array(&container)
            || defs.is_secret_slice(&container)
            || defs.is_split_keys(&container)
        {
            return Ok(None);
        }
        let k = defs.index;
        let Some(fi) = traits::trait_function(&defs.file.traits[k], "at") else {
            return Ok(None);
        };
        let types = vec![container, self.type_of(index, env), self.type_of(expr, env)];
        let Some((instance, all)) = defs.try_chosen_checked(k, fi, types, Vec::new())? else {
            return Ok(None);
        };
        Ok(Some((instance, defs.trait_sigs[k][fi].gives.subst(&all))))
    }

    fn indexer(&self, expr: &Expr, env: &[Ty]) -> Option<(Instance, Ty)> {
        self.indexer_checked(expr, env).expect("checked")
    }

    /// What a checked call does, with the type parameters of the definition
    /// it is written in replaced by `env`.
    fn callee(&self, call: &Call, env: &[Ty]) -> Callee {
        self.callee_in(call, env, None)
    }

    fn callee_in(
        &self,
        call: &Call,
        env: &[Ty],
        ambiguous: Option<&mut Vec<(Pos, usize, usize)>>,
    ) -> Callee {
        let defs = self.defs;
        let given = |i: usize| {
            let arg = &call.args[i].value;
            if let Some((to, _)) = self.wrapped.get(&addr(arg)) {
                return to.subst(env);
            }
            match self.widened.get(&addr(arg)) {
                Some(wide) => match self.type_of(arg, env) {
                    Ty::Unit(_, dim) => Ty::Unit(Box::new(Ty::Int(*wide)), dim),
                    _ => Ty::Int(*wide),
                },
                None if self.named.contains(&addr(arg)) => Ty::Named(self.fn_values[&addr(arg)]),
                None => self.type_of(arg, env),
            }
        };
        let solve = |params: &[(String, Ty)], by_position: usize, vars: usize| {
            let mut sol = vec![None; vars];
            let places = params_of(params, by_position, &call.args).expect("checked");
            for (i, p) in places.into_iter().enumerate() {
                let mut g = given(i);
                if matches!(params[p].1, Ty::Fn(_)) {
                    match &g {
                        Ty::Struct(e, held) => {
                            if let Some(items) = defs.env_items(*e, held) {
                                g = Ty::func(items);
                            }
                        }
                        Ty::Named(fn_idx) => {
                            g = Ty::func(defs.function_items(*fn_idx));
                        }
                        _ => {}
                    }
                }
                unify(&params[p].1, &as_read(&g, &params[p].1), &mut sol);
            }
            sol.into_iter()
                .map(|t| t.unwrap_or(Ty::Unknown))
                .collect::<Vec<Ty>>()
        };
        // A type that nothing settled is its default, if it has one.
        let defaulted = |mut sol: Vec<Ty>, defaults: Vec<Option<Ty>>| {
            for (i, d) in defaults.iter().enumerate() {
                if let (Ty::Unknown, Some(d)) = (&sol[i], d) {
                    sol[i] = d.subst(&sol);
                }
            }
            sol
        };
        if self
            .types
            .get(&addr(call))
            .is_some_and(|t| defs.is_proof_ty(t))
        {
            return Callee::Unknown;
        }
        if self.value_calls.contains(&addr(call)) {
            return Callee::Value;
        }
        if let Some(receiver_ty) = self.call_trait_calls.get(&addr(call)) {
            let receiver = receiver_ty.subst(env);
            let arg_ty = match call.args.len() {
                0 => Ty::Nothing,
                1 => given(0),
                n => Ty::Tuple((0..n).map(given).collect()),
            };
            let res_ty = self
                .types
                .get(&addr(call))
                .map_or(Ty::Unknown, |t| t.subst(env));
            let k = defs.call;
            let Some(fi) = traits::trait_function(&defs.file.traits[k], "call") else {
                return Callee::Unknown;
            };
            let (instance, all) =
                match defs.try_chosen_checked(k, fi, vec![receiver, arg_ty, res_ty], Vec::new()) {
                    Ok(Some(chosen)) => chosen,
                    Ok(None) => return Callee::Unknown,
                    Err((a, b)) => {
                        if let Some(amb) = ambiguous {
                            amb.push((call.pos, a, b));
                            return Callee::Unknown;
                        }
                        unreachable!("checked");
                    }
                };
            return Callee::CallTrait(instance, defs.trait_sigs[k][fi].gives.subst(&all));
        }
        if numbers_and_operators::bits_function(defs, call).is_some()
            && matches!(given(0), Ty::Int(_))
        {
            return Callee::Intrinsic;
        }
        let run = |f: usize| {
            let sig = &defs.signatures[f];
            let mut args = solve(&sig.params, sig.by_position(), sig.scope.names.len());
            if let Some(written) = self.type_args.get(&addr(call)) {
                for (t, w) in args.iter_mut().zip(written) {
                    if *t == Ty::Unknown {
                        *t = w.subst(env);
                    }
                }
            }
            let args = self.result_types(call, sig, env, args);
            let args = defaulted(args, sig.param_defaults.clone());
            // What only a requirement names is what its implementation says.
            let args = if sig.scope.requires.is_empty() {
                args
            } else {
                let mut some: Vec<Option<Ty>> = args
                    .into_iter()
                    .map(|t| (t != Ty::Unknown).then_some(t))
                    .collect();
                let preserve = traits::mut_type_params(&defs.file.functions[f], sig);
                defs.widen_bounds(&sig.scope.requires, &mut some, &Scope::default(), &preserve);
                defs.complete_outs(&sig.scope.requires, &mut some, &Scope::default());
                some.into_iter().map(|t| t.unwrap_or(Ty::Unknown)).collect()
            };
            let gives = if sig.gives_param.is_some() || !sig.gives_held.is_empty() {
                self.types
                    .get(&addr(call))
                    .map(|t| t.subst(env))
                    .filter(|t| !t.unknown())
                    .unwrap_or_else(|| sig.gives.subst(&args))
            } else {
                sig.gives.subst(&args)
            };
            let template = Template::Free(f);
            Callee::Run(Instance { template, args }, gives)
        };
        if let Some(receiver) = self.field_receivers.get(&addr(call))
            && let Ty::Struct(s, args) = receiver.subst(env)
            && let Some(i) = defs.file.structs[s]
                .fields
                .iter()
                .position(|f| f.name == call.callee)
        {
            match defs.fields[s][i].subst(&args) {
                Ty::Named(g) => return run(g),
                Ty::Struct(e, held) if defs.env_lambda(e).is_some() => {
                    return Callee::Env(e, held);
                }
                _ => {}
            }
        }
        if let Some(inner) = call.through.as_deref() {
            match inner {
                Expr::Field { of, .. } if self.type_of(of, env).unknown() => {
                    return Callee::Unknown;
                }
                Expr::Field { .. } => {}
                _ => {
                    if let Some(&g) = self.fn_values.get(&addr(inner)) {
                        return run(g);
                    }
                    match self.type_of(inner, env) {
                        Ty::Unknown => return Callee::Unknown,
                        Ty::Named(g) => return run(g),
                        Ty::Struct(e, held) if defs.env_lambda(e).is_some() => {
                            return Callee::Env(e, held);
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(&f) = self.named_calls.get(&addr(call))
            && (call.qualifier.is_some() || call.through.is_some())
        {
            return run(f);
        }
        let (k, fi) = match &call.qualifier {
            None => {
                let name = call.callee.as_str();
                if defs.struct_at(call.name_pos, name).is_some()
                    || self.alias_constructs.contains(&addr(call))
                {
                    return match self.types[&addr(call)].subst(env) {
                        Ty::Struct(s, args) => Callee::Construct(s, args),
                        _ => Callee::Unknown,
                    };
                }
                if name == "__eprint" {
                    return Callee::Eprint;
                }
                if name == "__end" {
                    return Callee::End;
                }
                if is_kernel(call) {
                    return Callee::Kernel;
                }
                if let Some(kind) = frames::kind(call) {
                    return Callee::Frames(kind);
                }
                if is_intrinsic(call) {
                    return Callee::Intrinsic;
                }
                if is_push(defs, call) {
                    return Callee::Push;
                }
                if is_freeze(defs, call) {
                    return Callee::Freeze;
                }
                if is_with_capacity(call) {
                    return Callee::WithCapacity;
                }
                if is_utf8(call) {
                    return Callee::Utf8;
                }
                if lists_and_text::is_boundary(defs, call) {
                    return Callee::Boundary;
                }
                if let Some(narrowing) = narrowing(defs, call) {
                    return Callee::Narrow(narrowing);
                }
                if is_float_call(defs, call) {
                    return Callee::Float;
                }
                if for_arrays::is_reduction_call(defs, call) {
                    return Callee::Reduction;
                }
                if for_arrays::is_map_call(defs, call) {
                    return Callee::Map;
                }
                if for_arrays::is_zeros_call(defs, call) {
                    return Callee::Zeros;
                }
                if for_arrays::is_concat_call(defs, call) {
                    return Callee::Concat;
                }
                if for_arrays::is_stack_call(defs, call) {
                    return Callee::Stack;
                }
                if for_arrays::is_reshape_call(defs, call) {
                    return Callee::Reshape;
                }
                let by_type = self.named_calls.get(&addr(call)).copied();
                if let Some(f) = by_type.or_else(|| defs.function(call.name_pos, name)) {
                    return run(f);
                }
                if let Some(effect) = defs.effect_def_at(call.name_pos, name) {
                    return Callee::Handle(effect);
                }
                if is_arena_call(defs, call) {
                    return Callee::Arena;
                }
                if is_gpu_cpu_call(defs, call) {
                    return Callee::GpuCpu;
                }
                if self.device_calls.contains(&addr(call)) {
                    return Callee::Device;
                }
                let Some(found) = defs.trait_fns_at(call.name_pos, name).next() else {
                    return Callee::Unknown;
                };
                found
            }
            Some((q, at)) => {
                if let Some(e) = defs.enum_at(*at, q) {
                    return Callee::Case(defs.case_of(e, &call.callee).expect("checked"));
                }
                let k = defs.trait_at(*at, q).expect("checked");
                let at = traits::trait_function(&defs.file.traits[k], &call.callee);
                (k, at.expect("checked"))
            }
        };
        let sig = &defs.trait_sigs[k][fi];
        let mut types = solve(&sig.params, sig.by_position(), sig.scope.names.len());
        for (i, j) in defs.defaulted(k) {
            if types[i] == Ty::Unknown {
                types[i] = types[j].clone();
            }
        }
        // The types the call writes after its trait are those of the trait.
        if let Some(written) = self.type_args.get(&addr(call)) {
            for (t, w) in types.iter_mut().zip(written) {
                if *t == Ty::Unknown {
                    *t = w.subst(env);
                }
            }
        }
        let mut types = self.result_types(call, sig, env, types);
        if !sig.scope.requires.is_empty() {
            let mut some: Vec<Option<Ty>> = types
                .into_iter()
                .map(|t| (t != Ty::Unknown).then_some(t))
                .collect();
            let preserve = traits::mut_type_params(&defs.file.traits[k].functions[fi], sig);
            defs.widen_bounds(&sig.scope.requires, &mut some, &Scope::default(), &preserve);
            defs.complete_outs(&sig.scope.requires, &mut some, &Scope::default());
            types = some.into_iter().map(|t| t.unwrap_or(Ty::Unknown)).collect();
        }
        // The function's own type parameters follow the trait's.
        let own = types.split_off(defs.file.traits[k].generics.len());
        let (instance, mut all) = match defs.try_chosen_checked(k, fi, types, own.clone()) {
            Ok(Some(chosen)) => chosen,
            Ok(None) => return Callee::Unknown,
            Err((a, b)) => {
                if let Some(amb) = ambiguous {
                    amb.push((call.pos, a, b));
                    return Callee::Unknown;
                }
                unreachable!("checked");
            }
        };
        all.extend(own);
        Callee::Run(instance, sig.gives.subst(&all))
    }

    /// The types that stand for the type parameters of the defaults a call
    /// leaves out: those of the function, of the trait, or of the struct
    /// they are written in.
    fn env_of(&self, callee: &Callee) -> Vec<Ty> {
        match callee {
            Callee::Run(instance, _) | Callee::CallTrait(instance, _) => match instance.template {
                Template::Free(_) | Template::Given(..) => instance.args.clone(),
                Template::Impl(i, _) => {
                    let info = self.defs.impls[i].as_ref().expect("known");
                    info.args.iter().map(|t| t.subst(&instance.args)).collect()
                }
            },
            Callee::Construct(_, args) => args.clone(),
            Callee::Eprint
            | Callee::End
            | Callee::Case(_)
            | Callee::Value
            | Callee::Env(..)
            | Callee::Intrinsic
            | Callee::Kernel
            | Callee::Frames(_)
            | Callee::Push
            | Callee::Freeze
            | Callee::WithCapacity
            | Callee::Utf8
            | Callee::Boundary
            | Callee::Handle(_)
            | Callee::Arena
            | Callee::GpuCpu
            | Callee::Device
            | Callee::Unknown
            | Callee::Float
            | Callee::Reduction
            | Callee::Map
            | Callee::Zeros
            | Callee::Concat
            | Callee::Stack
            | Callee::Reshape
            | Callee::Narrow(_) => Vec::new(),
        }
    }

    /// The calls in the defaults a call leaves out, which run where the
    /// call is written, each with the types that stand for the type
    /// parameters of the definition the default is in, and each followed
    /// by the calls in the defaults it leaves out in turn. A default
    /// already in `stack` is not filled in again, and the place of the call
    /// that leaves it out goes in `cycles`.
    fn filled(
        &self,
        call: &'a Call,
        env: &[Ty],
        stack: &mut Vec<&'a Expr>,
        out: &mut Vec<(&'a Call, Vec<Ty>)>,
        cycles: &mut Vec<Pos>,
    ) {
        let left_out = self.defs.left_out(call);
        if left_out.is_empty()
            || self.value_calls.contains(&addr(call))
            || self.call_trait_calls.contains_key(&addr(call))
        {
            return;
        }
        let inner_env = self.env_of(&self.callee(call, env));
        for (_, default) in left_out {
            if stack.iter().any(|d| std::ptr::eq(*d, default)) {
                cycles.push(call.pos);
                continue;
            }
            stack.push(default);
            for inner in calls([default]) {
                out.push((inner, inner_env.clone()));
                self.filled(inner, &inner_env, stack, out, cycles);
            }
            stack.pop();
        }
    }

    /// The calls in a copy's body that run a function, outermost first and
    /// then from left to right, each with where it is and the copy it runs.
    /// The calls in a default a call leaves out follow that call. Each call
    /// that leaves out the default it is written in is in the second list.
    /// A given implementation has no body, so its calls are at `at`, where
    /// it is run.
    fn calls_of(
        &self,
        instance: &Instance,
        at: Pos,
        ambiguous: &mut Vec<(Pos, usize, usize)>,
    ) -> (Vec<(Pos, Instance)>, Vec<Pos>) {
        if let Template::Given(k, fi) = instance.template {
            let calls = self.defs.given_calls(k, fi, &instance.args);
            return (calls.into_iter().map(|c| (at, c)).collect(), Vec::new());
        }
        let view = self.defs.view(instance.template);
        let mut out = Vec::new();
        let mut cycles = Vec::new();
        // The lambdas of a handler of an operation with type parameters of its
        // own are written among more parameters than the function has, which
        // are here the parameters themselves, so that what a lambda calls is
        // told by what it is written for and not by what it is run for.
        let mut args = instance.args.clone();
        if let Some(&total) = self.extended.get(&addr(view.f)) {
            while args.len() < total {
                args.push(Ty::Param(args.len()));
            }
        }
        let instance = &Instance {
            template: instance.template,
            args,
        };
        for e in exprs(values(&view.f.body)) {
            if let Some(&f) = self.fn_values.get(&addr(e)) {
                let template = Template::Free(f);
                let args = Vec::new();
                out.push((e.pos(), Instance { template, args }));
            }
            if let Some(&f) = self.top_value_names.get(&addr(e)) {
                let template = Template::Free(f);
                let args = Vec::new();
                out.push((e.pos(), Instance { template, args }));
            }
            if let Expr::Loop(l) = e
                && let Some(o) = &l.over
                && o.take.is_none()
                && let Some(callee) = self.each_of(o, &instance.args)
            {
                out.push((l.pos, callee));
            }
            if let Expr::Arith {
                op,
                left,
                right,
                op_pos,
            } = e
            {
                match self.operator_checked(e, *op, (left, right), &instance.args) {
                    Ok(Some((callee, _))) => out.push((*op_pos, callee)),
                    Ok(None) => {}
                    Err((a, b)) => ambiguous.push((*op_pos, a, b)),
                }
            }
            if let Expr::Index { pos, .. } = e {
                match self.indexer_checked(e, &instance.args) {
                    Ok(Some((callee, _))) => out.push((*pos, callee)),
                    Ok(None) => {}
                    Err((a, b)) => ambiguous.push((*pos, a, b)),
                }
            }
            let Expr::Call(call) = e else {
                continue;
            };
            let mut all = vec![(call, instance.args.clone())];
            self.filled(call, &instance.args, &mut Vec::new(), &mut all, &mut cycles);
            for (call, env) in all {
                if let Callee::Run(callee, _) | Callee::CallTrait(callee, _) =
                    self.callee_in(call, &env, Some(ambiguous))
                {
                    out.push((call.pos, callee));
                }
            }
        }
        (out, cycles)
    }

    /// Reports each call that would need a copy of a function without end:
    /// one already being walked, or one of a function being walked for
    /// larger types, which would grow forever. `path` is the copies being
    /// walked from `main`, by their templates, `done` those already walked,
    /// and `at` where the copy is run.
    ///
    /// A given implementation runs only those of its parts, which are
    /// smaller, and of its own type, for another trait, so a copy that would
    /// grow forever passes through a function written in the source, where
    /// it is reported.
    fn copies(
        &self,
        instance: &Instance,
        at: Pos,
        path: &mut Map<Template, Vec<Instance>>,
        done: &mut Set<Instance>,
        errors: &mut Vec<Error>,
    ) {
        path.entry(instance.template)
            .or_default()
            .push(instance.clone());
        let mut ambiguous = Vec::new();
        let (calls, cycles) = self.calls_of(instance, at, &mut ambiguous);
        errors.extend(cycles.into_iter().map(default_cycle));
        errors.extend(
            ambiguous
                .into_iter()
                .map(|(pos, a, b)| self.defs.ambiguous(pos, a, b)),
        );
        for (pos, callee) in calls {
            // A proof is never built, so no copy of the function that gives one
            // is made, and what it calls is for the kernel to check.
            if let Template::Free(f) = callee.template
                && is_proof(&self.defs.file.functions[f])
            {
                continue;
            }
            let size = |i: &Instance| i.args.iter().map(Ty::size).sum::<usize>();
            let grows = |p: &Instance| {
                !matches!(callee.template, Template::Given(..)) && size(&callee) > size(p)
            };
            // A call of the copy from itself, or from a copy of a circle of
            // functions to another that is being walked, needs no other copy,
            // and `recursion` says whether it may be one.
            let itself = callee == *instance;
            let walking = (path.get(&callee.template).into_iter().flatten()).any(|p| *p == callee);
            let endless = (path.get(&callee.template).into_iter().flatten()).any(grows);
            if endless {
                errors.push(Error::unsupported(
                    pos,
                    "a function that calls itself, directly or through others,",
                ));
            } else if !itself && !walking && !done.contains(&callee) {
                self.copies(&callee, pos, path, done, errors);
            }
        }
        if let Some(walking) = path.get_mut(&instance.template) {
            walking.pop();
        }
        done.insert(instance.clone());
    }
}

/// How the result type of a function is said when it is wrong: as it is written
/// in the source, or as the type of the trait's function it implements.
enum Written<'a> {
    Source(&'a Type),
    Rendered,
}

impl Written<'_> {
    fn text(&self, view: &View, defs: &Defs) -> String {
        match self {
            Written::Source(t) => written_type(t),
            Written::Rendered => defs.text(&view.gives, view.scope),
        }
    }
}

/// What kind of definition a list of type parameters belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Function,
    Struct,
    Enum,
    Trait,
    Impl,
}

impl<'a> Checker<'a> {
    /// A checker that has looked at nothing, over the definitions `defs`.
    fn new(defs: &'a Defs<'a>, errors: Vec<Error>) -> Self {
        Checker {
            defs,
            errors,
            probed: Map::default(),
            probed_values: Map::default(),
            seen: Map::default(),
            gave: Map::default(),
            lambda_gave: Ty::Unknown,
            last_args: Vec::new(),
            free_args: false,
            lambda_from: HashMap::new(),
            literal_from: HashMap::new(),
            from_calls: None,
            using: None,
            probing: false,
            types: HashMap::new(),
            base_types: HashMap::new(),
            drops: ownership::Drops::default(),
            widened: HashMap::new(),
            wrapped: HashMap::new(),
            dyn_coerced: HashMap::new(),
            negated: Set::default(),
            infer_on: false,
            solve: None,
            solved: infer::Solved::default(),
            rounds: Vec::new(),
            inferred: HashMap::new(),
            patterned: HashSet::new(),
            assigning: None,
            comparing: false,
            discovering: false,
            found: HashMap::new(),
            settled: false,
            value_calls: Set::default(),
            call_trait_calls: Map::default(),
            alias_constructs: HashSet::new(),
            device_calls: Set::default(),
            resolved_calls: Map::default(),
            fn_values: Map::default(),
            top_value_names: Map::default(),
            named: Set::default(),
            named_calls: Map::default(),
            proof_names: Set::default(),
            field_receivers: Map::default(),
            type_args: Map::default(),
            array_slices: Map::default(),
            comptime_known: Set::default(),
            comptime_alloc: Map::default(),
            code_calls: Vec::new(),
            in_splice_call: false,
            in_fallback_split: false,
            fallback_lhs_want: None,
            tuple_candidates: None,
            frame_gives: Map::default(),
            seeded: None,
            extended: Map::default(),
            handler_slots: Map::default(),
            lambda_base: Map::default(),
            no_impl: false,
            refusals: 0,
            zero_divisors: Vec::new(),
            deciding: None,
            cross: Vec::new(),
            parts_passed: Map::default(),
            walking: Vec::new(),
            walked_calls: Vec::new(),
            kernel_calls: Vec::new(),
            invariant: false,
            fors: 0,
            for_indices: Vec::new(),
            in_gpu: 0,
            ensuring: false,
            unused_effects: Vec::new(),
            holes: Vec::new(),
            circles: Vec::new(),
        }
    }

    /// Returns the checked type of an expression by AST address, falling back
    /// to `base_types` (contract and default expression types populated before
    /// per-body splice caching).
    #[inline]
    pub(super) fn expr_type(&self, key: usize) -> Option<&Ty> {
        self.types.get(&key).or_else(|| self.base_types.get(&key))
    }
}

struct Checker<'a> {
    defs: &'a Defs<'a>,
    errors: Vec<Error>,
    /// The types of the names each lambda that reads names read, as the body
    /// that was checked last gave them, by the struct that holds them.
    probed: Map<usize, Vec<Ty>>,
    /// Inferred types of untyped top-level values collected while probing.
    probed_values: Map<usize, Ty>,
    /// The types of the arguments of each call of a lambda that leaves types
    /// out, in the look that was made last, by the struct that holds it, with
    /// where each call is and how it is written.
    seen: Map<usize, Vec<(Pos, String, Vec<Ty>)>>,
    /// What each such lambda gave, in the look that was made last.
    gave: Map<usize, Ty>,
    /// What the lambda checked last gave.
    lambda_gave: Ty,
    /// The types of the arguments of the call that `value_call` checked last.
    last_args: Vec<Ty>,
    /// Whether the call being checked is of a lambda whose parameters are the
    /// types of what its calls pass.
    free_args: bool,
    /// The parameters of lambdas in scope whose types are those of the calls of
    /// them, by their place among the names, with the call that gave the first.
    lambda_from: HashMap<usize, Vec<(Pos, String)>>,
    /// The names bound to a whole number that keep its own range, by their
    /// place among the names, with the name, where it is bound, and the number
    /// as it is written.
    literal_from: HashMap<usize, (String, Pos, String)>,
    /// The calls that gave the parameters of the lambda about to be checked.
    from_calls: Option<Vec<(Pos, String)>>,
    /// The function whose arguments are being checked.
    using: Option<String>,
    /// Whether this look is made to find the types of the lambdas that leave
    /// some out, and its errors are thrown away.
    probing: bool,
    /// The type of each expression checked, by its address.
    types: HashMap<usize, Ty>,
    /// Expression types checked before per-body splice caching (contracts and
    /// defaults), kept readable while checking bodies without duplicating them
    /// in every `CachedBody`.
    base_types: HashMap<usize, Ty>,
    /// Where the values that may hold a child task are dropped.
    drops: ownership::Drops,
    /// The expressions that give a range where a wider one is needed, by
    /// their addresses, with the wider range each is taken as.
    widened: HashMap<usize, Int>,
    /// The expressions implicitly wrapped into a unique matching case of an
    /// expected enum, by their addresses, with the enum type and case index.
    wrapped: HashMap<usize, (Ty, usize)>,
    /// Static arrays/matrices coerced to a matching `Ty::DynArray` target, by
    /// their addresses.
    dyn_coerced: HashMap<usize, Ty>,
    /// The `==` calls that a `!=` negates, by their addresses, which the
    /// `!=` reports and not the call.
    negated: Set<usize>,
    /// Whether the body being checked has a `mut` with no type written,
    /// whose range its values give it.
    infer_on: bool,
    /// What is learned while the ranges of those `mut`s are solved.
    solve: Option<infer::Solve>,
    /// What the solving found, which the look that is kept reads.
    solved: infer::Solved,
    /// How many rounds each `loop` around what is being checked has at most,
    /// from the outermost, where that is known when the program is built.
    rounds: Vec<Option<u128>>,
    /// The `mut`s of the body whose range is solved, by their place among the
    /// names, with the place of the statement that defines each.
    inferred: HashMap<usize, Pos>,
    /// The names that a pattern gives a value in the body, which are not
    /// solved.
    patterned: HashSet<String>,
    /// The `mut` that is being given a value, and whether the value reads it.
    assigning: Option<(Pos, bool)>,
    /// Whether the arguments being fitted are those of a comparison, whose
    /// two sides are taken as the smallest range that holds both.
    comparing: bool,
    /// Whether a block is being looked at once to find what it gives, in which
    /// the blocks inside it are looked at once and not twice.
    discovering: bool,
    /// What a block that was looked at to find what it gives gave, by the
    /// address of its lambda, so that the block is not looked at twice again
    /// where it is checked for good.
    found: HashMap<usize, Ty>,
    /// Whether the type a part of a case is fitted to was settled by the type
    /// that was asked for, which a range that is narrower is taken to.
    settled: bool,
    /// Whether the `Try.split` call currently being checked is from `??`.
    in_fallback_split: bool,
    /// Optional expected type for the left-hand side of `??` when it is an
    /// enum case literal such as `.some(3)`, `.none`, `.ok(3)`, or `.err("x")`.
    fallback_lhs_want: Option<Ty>,
    /// Candidate tuple element types from matching trait `impl`s (such as
    /// `Convert[(Vec2, f32, f32), Vec4]`), consumed by `tuple_expr`.
    tuple_candidates: Option<Vec<Vec<Ty>>>,
    /// What the lambda of each call of `__frame` gives, by the address of the
    /// call, which `__result` reads a frame at.
    frame_gives: Map<usize, Ty>,
    /// What the type parameters of the signature of the call being checked
    /// are taken to be before any argument says, which is the type parameters
    /// themselves for those a handler's lambdas are checked against.
    seeded: Option<Vec<Option<Ty>>>,
    /// For each function with a handler of an operation that has type
    /// parameters of its own, by its address, the type parameters its lambdas
    /// are written among: its own, and then those of each such handler, which
    /// each have places of their own.
    extended: Map<usize, Scope>,
    /// Where the type parameters of the operations a handler's lambdas are
    /// checked against begin, by the address of the call of the handler.
    handler_slots: Map<usize, usize>,
    /// The same for each lambda of the handler, by its address.
    lambda_base: Map<usize, usize>,
    /// The calls of a name that holds a function, by their addresses.
    value_calls: Set<usize>,
    /// Calls `value(args...)` desugared to `Call.call`, by call address, with
    /// the receiver's type in the defining function's scope.
    call_trait_calls: Map<usize, Ty>,
    alias_constructs: HashSet<usize>,
    /// Confirmed `with device(gpu)` calls, by their addresses.
    device_calls: Set<usize>,
    /// Resolved call targets (free functions, trait impls, `Call` impls) and
    /// their type arguments in the caller's scope, by call address.
    resolved_calls: Map<usize, ResolvedCall>,
    /// The names of functions passed as values, by their addresses, with
    /// the function each names.
    fn_values: Map<usize, usize>,
    /// The names of imported top-level values, by their expression addresses,
    /// with the function index of the top-level value each reads.
    top_value_names: Map<usize, usize>,
    /// Which of those were given for a type parameter that a trait bounds.
    named: Set<usize>,
    /// The calls of a name that holds a function by its type, with the function.
    named_calls: Map<usize, usize>,
    /// The proofs written as arguments and the defaults of proof parameters,
    /// by their addresses, which have no value.
    proof_names: Set<usize>,
    /// For a call of a field that holds a function, the type of the name the
    /// field is read from, which says the function once the type parameters
    /// are known.
    field_receivers: Map<usize, Ty>,
    /// The types a call writes in brackets after its trait.
    type_args: Map<usize, Vec<Ty>>,
    /// Resolved compile-time `(start, end)` bounds for fixed-size array slices.
    array_slices: Map<usize, (u64, u64)>,
    /// Expressions whose inputs are all known at compile time (final pass).
    comptime_known: Set<usize>,
    /// Expressions (`Interp` or `<Alloc>`-only `Call`) evaluated at compile time.
    comptime_alloc: Map<usize, ComptimeSite>,
    /// Calls to functions over code to evaluate and splice at compile time.
    code_calls: Vec<code::CodeCallSite>,
    /// Whether the checker is currently checking arguments of a splice call to a function over code.
    in_splice_call: bool,
    /// Whether the call of a trait's function being checked has types no
    /// implementation is for, which is already reported.
    no_impl: bool,
    /// How many lambdas after a call have been reported as given to a
    /// function that cannot take them, so that a call that had one is not
    /// reported again for what it gives.
    refusals: usize,
    /// Where a division was refused for a divisor that may be zero, which is
    /// the one thing said of it.
    zero_divisors: Vec<Pos>,
    /// While a number literal is checked against the type the uses of its
    /// name decided, the place of the use that decided it.
    deciding: Option<Pos>,
    /// The calls of a function that has a `decreases` from another that has,
    /// where the measure of the call was not proven smaller, with the
    /// functions the call is from and to. They are the mistake of the program
    /// only when the two are in a circle of calls, which `recursion` finds.
    cross: Vec<(usize, usize, Error)>,
    /// Each call of a function from a function of the file, by its place:
    /// the function it is from, the one it calls, and the places at which it
    /// passes a part of the caller's parameter at the same place.
    parts_passed: Map<Pos, (usize, usize, Vec<usize>)>,
    /// The functions `recursion` is walking, and the places of the calls that
    /// lead from each to the next.
    walking: Vec<usize>,
    walked_calls: Vec<Pos>,
    /// The circles of functions already reported, each in order.
    circles: Vec<Vec<usize>>,
    /// The calls whose `requires` the kernel works out when the program is
    /// checked whole.
    kernel_calls: Vec<proof::KernelCall>,
    /// Whether an `invariant` is being checked, which is never computed, so
    /// that a fact such as `boundary` may be written in it.
    invariant: bool,
    /// How many `for`s the expression being checked is in, whose blocks may
    /// need no effect but `alloc`.
    fors: usize,
    /// Index names of each enclosing `for` comprehension, innermost last,
    /// used to validate `split_n` key indexing (`keys[i]`).
    for_indices: Vec<Vec<String>>,
    /// How many `with device(gpu)` scopes the expression being checked is in,
    /// whose bodies may carry no effects.
    in_gpu: usize,
    /// Whether an `ensures` is being checked, where `old` may be written.
    ensuring: bool,
    /// The effects a function lists that nothing in its body needs: the place
    /// of the function, its name, the effect, where it is listed, and the
    /// signature without the effects nothing in it needs.
    unused_effects: Vec<(Pos, String, String, Pos, String, bool)>,
    /// Each `hole(name)` checked in the program, with its report.
    holes: Vec<Hole>,
}

/// What is expected of an expression's value.
#[derive(Clone, Debug)]
enum Want {
    /// It is a statement, and its value is not used.
    Unused,
    /// Its value is used, and nothing says what type it must be.
    Any,
    /// Its value must be of this type, which may be partly known.
    Ty(Ty),
    /// A proof of a statement, which `call_contracts` checks.
    Proof,
}

/// How a block ends.
enum End<'e> {
    Empty,
    /// With a binding or an assignment, at this place.
    Binding(Pos),
    /// With an expression, which gives this type.
    Value(Ty, &'e Expr),
}

/// What checking one body needs to keep.
struct Body<'a> {
    /// The function whose body this is, or `None` for a default.
    f: Option<&'a Function>,
    /// For a default, the names of the parameters of the function it is
    /// in, which it may not use.
    default: Option<Vec<&'a str>>,
    scope: &'a Scope,
    /// The effects it lists that have a name, each once.
    listed: Vec<Effect>,
    /// The effects a lambda being checked may carry beside those listed: those
    /// of the function type of the parameter it is written for.
    extra: Vec<Effect>,
    /// Whether it lists an effect with no such name, which may be one it
    /// needs misspelt, so that a missing effect is then not reported.
    unknown_effect: bool,
    /// The effects already reported missing, each reported once.
    missing: Vec<Effect>,
    /// The places in the errors of the fixes that write the effects the
    /// function lacks, which say the whole list once the body is checked.
    missing_at: Vec<usize>,
    /// The listed effects something in the body needed.
    used: Vec<Effect>,
    /// The names defined so far, and what each gives.
    names: Vec<(String, Ty)>,
    /// How many of the names are parameters, which come first.
    params: usize,
    /// The names defined with `mut`.
    vars: Vec<String>,
    /// What looking at the uses of the whole numbers bound to names has
    /// found, or is finding.
    numbers: Numbers,
    /// The names of numbers with no type written that the uses decided, with
    /// the type and the place of the use that decided it.
    decided: HashMap<String, (Int, Option<Pos>)>,
    /// What `arith` knows where the body is being checked.
    facts: proof::Facts,
    /// The places of the expressions the body can end with, which each have
    /// to meet what the function `ensures`.
    tails: Vec<usize>,
    /// The type of the result of the function.
    gives: Ty,
    /// Whether the body is a contract, which states what is so of whole
    /// numbers and never computes, so that nothing in it can overflow.
    contract: bool,
    /// How many `loop`s the code being checked is inside, in the function or
    /// lambda it is written in.
    loops: usize,
    /// How many `loop`s the lambdas around the code being checked are inside,
    /// which a `break` cannot reach.
    outer_loops: usize,
    /// The type a `return` in the code being checked gives: the result of
    /// the function or the lambda it is written in, which a lambda whose
    /// result is not yet known leaves unknown.
    returns: Ty,
    /// The type of the first `return` in a lambda whose result is not yet
    /// known, which is then the result.
    returned: Option<Ty>,
    /// How many lambdas the code being checked is inside.
    lambdas: usize,
    /// How many of those are stored in a field or returned, which carry no
    /// effect, as the type that holds one states none.
    kept: usize,
    /// The proofs in scope, each by its name, with the statement it proves in
    /// terms of the names around it: a parameter that is a proof, a name a
    /// `check` bound, and a name a call of a proof function was given.
    proofs: Vec<(String, Held)>,
    /// What each call of a proof function proved, by the address of the call,
    /// for the name the call is bound to or the parameter it is passed for.
    call_proofs: HashMap<usize, Held>,
    /// Compound statements in scope, each by its place in `names` and name
    /// (boolean statements, tuples of proofs, proof enums, `Never`, and proof
    /// functions).
    props: Vec<(usize, String, statements::Prop)>,
    /// The `Prop` of each proof expression checked in this body, by address.
    expr_props: HashMap<usize, statements::Prop>,
    /// The names that are a part of a parameter, each by its place among the
    /// names, with the place of the parameter among those of the function.
    parts: Vec<(usize, usize)>,
    /// Whether the body holds a `hole`, which exempts it from unused-effect warnings.
    has_hole: bool,
    /// Whether proof verification (`arith` / kernel) inside this body is
    /// skipped because it belongs to an embedded `std/` module on a user build.
    skip_proofs: bool,
    /// Indices into `names` for immutable bindings whose initializers are
    /// known at compile time.
    comptime_names: Vec<usize>,
    /// Immutable local bindings whose value is a compile-time constant integer,
    /// keyed by their index in `names`.
    const_ints: Vec<(usize, i128)>,
    /// Expression addresses in this body known to be compile-time-evaluable.
    comptime_known: Set<usize>,
    /// Nesting depth inside `code { ... }` expressions.
    in_code: usize,
    /// Whether the enclosing function is a function over code.
    is_code_fn: bool,
    /// The template of the enclosing function, if any.
    owner: Option<Template>,
}

impl<'a> Checker<'a> {
    /// Records an expression `hole(name)` with its type, the effects the
    /// enclosing function declares, and its `ensures` goal when in tail position.
    fn record_expr_hole(&mut self, body: &Body<'a>, expr: &Expr, pos: Pos, name: &str, ty: &Ty) {
        let ty_text = if ty.unknown() {
            "unknown".to_string()
        } else {
            self.defs.text(ty, body.scope)
        };
        let effects = match body.f {
            Some(f) if !f.effects.is_empty() => {
                let list: Vec<&str> = f.effects.iter().map(|(e, _)| written_name(e)).collect();
                format!("with effects `<{}>`", list.join(", "))
            }
            _ => "with no effects".to_string(),
        };
        let mut report = Error::new(pos, format!("hole `{name}` needs `{ty_text}` {effects}"));
        if body.tails.contains(&addr(expr))
            && let Some(f) = body.f
            && !f.ensures.is_empty()
        {
            let goals: Vec<String> = f
                .ensures
                .iter()
                .map(|e| proof::written_contract(&|_| None, e))
                .collect();
            report = report.with_goal(format!("`{}`", goals.join(" and ")));
        }
        self.holes.push(Hole {
            name: name.to_string(),
            report,
        });
    }

    /// Records a proof `hole(name)` with the statement it owes.
    pub(super) fn record_proof_hole(&mut self, pos: Pos, name: &str, statement: String) {
        let report = Error::new(pos, format!("hole `{name}` needs a proof of `{statement}`"));
        self.holes.push(Hole {
            name: name.to_string(),
            report,
        });
    }
}

impl<'a> Body<'a> {
    /// Leaves only the first `n` names defined, and forgets that a name
    /// left out is a part of a parameter or a proof in scope.
    fn truncate_names(&mut self, n: usize) {
        self.names.truncate(n);
        self.parts.retain(|&(at, _)| at < n);
        self.props.retain(|(at, _, _)| *at < n);
        self.comptime_names.retain(|&at| at < n);
        self.const_ints.retain(|&(at, _)| at < n);
    }

    /// Returns the compile-time constant integer bound to `name` in the current
    /// lexical scope, if any (and not shadowed by a runtime or `mut` binding).
    pub(super) fn lookup_const_int(&self, name: &str) -> Option<i128> {
        let active = self.names.iter().rposition(|(n, _)| n == name)?;
        self.const_ints
            .iter()
            .rev()
            .find(|&&(at, _)| at == active)
            .map(|&(_, v)| v)
    }

    /// Records a compound statement `prop` for the most recently bound `name`.
    pub(super) fn push_prop(&mut self, name: String, prop: statements::Prop) {
        let at = self
            .names
            .iter()
            .rposition(|(n, _)| n == &name)
            .unwrap_or(self.names.len());
        self.props.push((at, name, prop));
    }

    /// Looks up the compound statement of `name` in the current lexical scope,
    /// returning `None` if `name` is not in scope or was shadowed by a non-proof.
    pub(super) fn lookup_prop(&self, name: &str) -> Option<statements::Prop> {
        let active = self.names.iter().rposition(|(n, _)| n == name)?;
        self.props
            .iter()
            .rev()
            .find(|(at, n, _)| *at == active && n == name)
            .map(|(_, _, p)| p.clone())
    }

    /// Defines the names a pattern binds, each with its type and whether it
    /// is a `mut`.
    fn define(&mut self, binds: Vec<(String, Ty, bool)>) {
        for (name, ty, var) in binds {
            if var {
                self.vars.push(name.clone());
            }
            self.names.push((name, ty));
        }
    }

    /// The function whose body this is.
    fn owner(&self) -> &'a Function {
        self.f.expect("a function's body")
    }

    /// Where the body is, as an error names it after a place.
    fn in_owner(&self) -> String {
        self.f
            .map_or(String::new(), |f| format!(" in `{}`", f.name))
    }
}

impl<'a> Checker<'a> {
    /// What only `main` must be: with no parameter, or with one, a list of
    /// the words the program was started with.
    fn main(&mut self, index: usize) {
        let f = &self.defs.file.functions[index];
        if written_name(&f.name) != "main" {
            return;
        }
        if let Some(g) = f.generics.first() {
            self.errors
                .push(Error::unsupported(g.pos, "a type parameter of `main`"));
        }
        let signature = &self.defs.signatures[index];
        let words = Ty::list(Ty::Text);
        for (i, p) in f.params.iter().enumerate() {
            let right = i == 0 && signature.params[i].1 == words && p.default.is_none();
            if !right && signature.params[i].1 != Ty::Unknown {
                self.errors.push(
                    Error::new(
                        p.pos,
                        "`main` takes no parameter, or one, the words the program was started with, as a `List[str]`",
                    )
                    .with_fix("write `fn main(args: List[str])`, or take the parameter away"),
                );
            }
        }
        if let Some(t) = &f.result {
            let gives = &signature.gives;
            let exit = self.defs.exit;
            if *gives != Ty::Unknown
                && let Found::No = self
                    .defs
                    .meets(exit, gives, &signature.scope, &mut Vec::new())
            {
                self.errors.push(
                    Error::new(
                        t.pos,
                        format!(
                            "`main` returns {}, which does not implement `Exit`, the trait that gives the status the program ends with",
                            self.defs.describe(gives, &signature.scope)
                        ),
                    )
                    .with_fix("return `()`, or a `Result` of it, or write `impl Exit` for the type"),
                );
            }
        }
    }

    /// Checks that a type written in the source is one there is, among the
    /// type parameters of `scope`, and holds no function type, and gives
    /// the type, which is unknown if it holds a mistake.
    fn ty(&mut self, t: &Type, scope: &Scope) -> Ty {
        let ty = self.defs.resolve(t, scope, &mut self.errors);
        if self.no_function(t) { ty } else { Ty::Unknown }
    }

    /// Resolves a type written inside a function body, making the immutable
    /// local bindings of `body` visible as array dimensions.
    fn ty_in_body(&mut self, body: &Body<'a>, t: &Type) -> Ty {
        let locals: Vec<(String, Ty, bool)> = body
            .names
            .iter()
            .map(|(n, ty)| (n.clone(), ty.clone(), body.vars.contains(n)))
            .collect();
        let prev = self.defs.body_dims.replace(Some(locals));
        let ty = self.ty(t, body.scope);
        self.defs.body_dims.replace(prev);
        ty
    }

    /// Reports the first function type in a type, which only a parameter's
    /// type (or the inner type of `Code[...]`) may be.
    fn no_function(&mut self, t: &Type) -> bool {
        if t.args.len() == 1 && self.defs.is_code_type_name(&t.name) {
            self.passed(&t.args[0]);
            return true;
        }
        if t.function && !t.is_proof_fn() {
            self.errors.push(Error::unsupported(
                t.pos,
                "a function type other than a parameter's type",
            ));
            return false;
        }
        t.args.iter().all(|a| self.no_function(a))
    }

    /// Checks the type of a parameter, which may be a function type whose
    /// own parameters' types may be function types in turn.
    fn param_ty(&mut self, t: &Type, scope: &Scope) {
        self.defs.resolve(t, scope, &mut self.errors);
        self.passed(t);
    }

    fn passed(&mut self, t: &Type) {
        if t.args.len() == 1 && self.defs.is_code_type_name(&t.name) {
            self.passed(&t.args[0]);
            return;
        }
        match t.args.split_last() {
            Some((gives, params)) if t.function => {
                for p in params {
                    self.passed(p);
                }
                self.no_function(gives);
            }
            _ => {
                self.no_function(t);
            }
        }
    }

    /// Checks a list of type parameters: each named once, with a name no
    /// type has, `out` only in a trait, and each bound a trait.
    fn generics(&mut self, generics: &[Generic], owner: &str, kind: Owner) {
        self.generics_in(generics, &[], owner, kind);
    }

    /// Checks a list of type parameters with `outer` type parameters also in
    /// scope (for a trait function's own type parameters).
    fn generics_in(&mut self, generics: &[Generic], outer: &[Generic], owner: &str, kind: Owner) {
        let defs = self.defs;
        let bound_scope = Scope {
            names: outer
                .iter()
                .chain(generics)
                .map(|g| g.name.clone())
                .collect(),
            requires: Vec::new(),
            invalid: vec![false; outer.len() + generics.len()],
            copy: vec![false; outer.len() + generics.len()],
            discard: vec![false; outer.len() + generics.len()],
            implicit_at: Map::default(),
            aliases: Vec::new(),
        };
        for (i, g) in generics.iter().enumerate() {
            let name = g.name.as_str();
            if generics[..i].iter().any(|h| h.name == g.name) {
                self.errors.push(Error::new(
                    g.pos,
                    format!("`{name}` is already a type parameter of {owner}"),
                ));
            } else if !of_prelude(g.pos)
                && !of_library(g.pos)
                && (name == TEXT || defs.type_at(g.pos, name).is_some())
            {
                self.errors.push(Error::new(
                    g.pos,
                    format!("`{name}` is already the name of a type"),
                ));
            }
            match &g.default {
                Some(d) => {
                    let scope = defs.scope(generics, &[]);
                    for (n, at) in type_names(d) {
                        if let Some(later) = generics[i..].iter().find(|h| h.name == n) {
                            self.errors.push(Error::new(
                                at,
                                format!(
                                    "the default of `{name}` names `{}`, which does not come before it",
                                    later.name
                                ),
                            ));
                        }
                    }
                    self.ty(d, &scope);
                }
                None => {
                    if let Some(with) = generics[..i].iter().find(|h| h.default.is_some()) {
                        self.errors.push(Error::new(
                            g.pos,
                            format!(
                                "`{name}` has no default, and comes after `{}`, which has one",
                                with.name
                            ),
                        ));
                    }
                }
            }
            if let Some(at) = g.out
                && kind != Owner::Trait
            {
                self.errors
                    .push(Error::new(at, "only the types of a trait can be `out`"));
            }
            match (&g.bound, kind) {
                (Some(b), Owner::Struct) => self.errors.push(Error::unsupported(
                    b.pos,
                    "a bound on a type parameter of a struct",
                )),
                (Some(b), Owner::Enum) => self.errors.push(Error::unsupported(
                    b.pos,
                    "a bound on a type parameter of an enum",
                )),
                (Some(b), Owner::Trait) => self
                    .errors
                    .push(Error::unsupported(b.pos, "a bound on a type of a trait")),
                (bound, _) => {
                    defs.bound(outer.len() + i, bound, &bound_scope, &mut self.errors);
                }
            }
        }
    }

    /// Wraps `value`, of type `given`, into a unique matching case of enum `e`
    /// with type arguments `args`, if `e` allows `Convert` and has one.
    fn try_wrap_enum(
        &mut self,
        body: &mut Body<'a>,
        value: &Expr,
        given: &Ty,
        e: usize,
        args: &[Ty],
    ) -> bool {
        let defs = self.defs;
        if defs.withouts.contains(&(defs.convert(), Def::Enum(e))) {
            return false;
        }
        let target = Ty::Enum(e, args.to_vec());
        if target.unknown() || given.unknown() || *given == target {
            return false;
        }
        // 1. Exact payload match (same rule as `Convert` for enums).
        let mut exact = None;
        let mut exact_count = 0usize;
        for (k, held) in defs.cases[e].iter().enumerate() {
            if let Some(h) = held
                && h.subst(args) == *given
            {
                exact = Some(k);
                exact_count += 1;
            }
        }
        if exact_count == 1 {
            let k = exact.expect("count is 1");
            self.wrapped.insert(addr(value), (target, k));
            return true;
        }
        if exact_count > 1 {
            return false;
        }
        // 2. Integer range or undecided literal (`Ty::Int` / `Ty::Flex`) matching
        //    a unique integer case.
        match given {
            Ty::Int(g) => {
                let mut int_cases: Vec<(usize, Int)> = Vec::new();
                for (k, held) in defs.cases[e].iter().enumerate() {
                    if let Some(h) = held
                        && let Ty::Int(n) = h.subst(args)
                    {
                        int_cases.push((k, n));
                    }
                }
                let holding: Vec<(usize, Int)> = int_cases
                    .iter()
                    .copied()
                    .filter(|(_, n)| n.holds(*g))
                    .collect();
                if holding.len() == 1 {
                    let (k, n) = holding[0];
                    self.note_need(body, value, n);
                    if *g != n {
                        self.widened.insert(addr(value), n);
                    }
                    self.wrapped.insert(addr(value), (target, k));
                    return true;
                }
                if holding.len() > 1 {
                    return false;
                }
                if int_cases.len() == 1 {
                    let (k, n) = int_cases[0];
                    self.note_need(body, value, n);
                    self.widened.insert(addr(value), n);
                    self.enters(body, value, (*g, n));
                    self.wrapped.insert(addr(value), (target, k));
                    return true;
                }
                false
            }
            Ty::Flex(_) => {
                let mut int_cases: Vec<(usize, Int)> = Vec::new();
                for (k, held) in defs.cases[e].iter().enumerate() {
                    if let Some(h) = held
                        && let Ty::Int(n) = h.subst(args)
                    {
                        int_cases.push((k, n));
                    }
                }
                if int_cases.len() == 1 {
                    let (k, n) = int_cases[0];
                    use_at(value.pos());
                    flex_pair(given, &Ty::Int(n));
                    self.wrapped.insert(addr(value), (target, k));
                    return true;
                }
                false
            }
            // 3. Function values (`Ty::Named` / lambda env `Ty::Struct`) matching
            //    a unique `Ty::Fn` case.
            Ty::Named(g) => {
                let items = defs.function_items(*g);
                let mut found = None;
                let mut count = 0usize;
                for (k, held) in defs.cases[e].iter().enumerate() {
                    if let Some(h) = held
                        && let Ty::Fn(case_items) = h.subst(args)
                        && case_items == items
                    {
                        found = Some(k);
                        count += 1;
                    }
                }
                if count == 1 {
                    self.wrapped
                        .insert(addr(value), (target, found.expect("1")));
                    return true;
                }
                false
            }
            Ty::Struct(s, held_args) if defs.env_lambda(*s).is_some() => {
                if let Some(items) = defs.env_items(*s, held_args) {
                    let mut found = None;
                    let mut count = 0usize;
                    for (k, held) in defs.cases[e].iter().enumerate() {
                        if let Some(h) = held
                            && let Ty::Fn(case_items) = h.subst(args)
                            && case_items == items
                        {
                            found = Some(k);
                            count += 1;
                        }
                    }
                    if count == 1 {
                        self.wrapped
                            .insert(addr(value), (target, found.expect("1")));
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }

    /// Reports a value that gives `given` where `needed` is needed.
    fn expect(&mut self, body: &mut Body<'a>, value: &Expr, given: &Ty, needed: &Ty) {
        let defs = self.defs;
        if let Ty::Int(n) = needed {
            self.note_need(body, value, *n);
        }
        self.note_element(body, value, needed);
        match (given, needed) {
            (_, Ty::Unknown) | (Ty::Unknown, _) => {}
            (g, n)
                if {
                    use_at(value.pos());
                    flex_pair(g, n)
                } => {}
            (given, Ty::Enum(e, args))
                if *given != *needed && self.try_wrap_enum(body, value, given, *e, args) => {}
            (Ty::Nothing, needed) if needed != given => {
                let needed = defs.describe(needed, body.scope);
                self.errors.push(self.nothing_where(value, &needed));
            }
            // A range is taken where a wider one is needed, with nothing written.
            (Ty::Int(g), Ty::Int(n)) if n.holds(*g) => {
                if g != n {
                    self.widened.insert(addr(value), *n);
                }
            }
            // A range is taken where a narrower one is needed only where it
            // is shown to fit.
            (Ty::Int(g), Ty::Int(n)) => {
                self.widened.insert(addr(value), *n);
                self.enters(body, value, (*g, *n));
            }
            // A unit-typed range widens or narrows like a plain range when the
            // two dimensions match.
            (Ty::Unit(gi, gd), Ty::Unit(ni, nd))
                if gd == nd
                    && let (Ty::Int(g), Ty::Int(n)) = (gi.as_ref(), ni.as_ref()) =>
            {
                if n.holds(*g) {
                    if g != n {
                        self.widened.insert(addr(value), *n);
                    }
                } else {
                    self.widened.insert(addr(value), *n);
                    self.enters(body, value, (*g, *n));
                }
            }
            // A name that holds a function with a name is a function of that
            // function's type.
            (Ty::Named(g), Ty::Fn(items)) if defs.function_items(*g) == *items => {}
            // A lambda that holds the values of the names it read is a function of
            // its own types.
            (Ty::Struct(e, held), Ty::Fn(items))
                if defs.env_items(*e, held).as_ref() == Some(items) => {}
            (Ty::Fn(_), Ty::Named(n)) if self.fn_values.contains_key(&addr(value)) => {
                self.named.insert(addr(value));
                if self.fn_values[&addr(value)] != *n {
                    self.errors.push(Error::new(value.pos(), WHICH_FUNCTION));
                }
            }
            (given, needed) if given.differs_in_function(needed) => {
                self.errors.push(Error::new(value.pos(), WHICH_FUNCTION));
            }
            (given, Ty::DynArray(ne, nd))
                if let Some((ge, gd)) = for_arrays::any_array_shape(given)
                    && ge == &ne[0]
                    && self.dyn_shapes_equal(body, &gd, nd) =>
            {
                if !matches!(given, Ty::DynArray(..)) {
                    self.dyn_coerced
                        .insert(addr(value), Ty::DynArray(vec![ge.clone()], nd.clone()));
                }
            }
            (given, needed) if given != needed => {
                let message = self.mismatch(
                    body,
                    value,
                    defs.describe(given, body.scope),
                    defs.describe(needed, body.scope),
                );
                self.errors.push(Error::new(value.pos(), message));
            }
            _ => {}
        }
    }

    /// Reports a value that gives `given` where a value of `pattern` is
    /// needed, whose type parameters, those of `vars`, stand for the types
    /// in `sol`, and fills in `sol`.
    fn fit(
        &mut self,
        body: &mut Body<'a>,
        value: &Expr,
        given: &Ty,
        pattern: &Ty,
        sol: &mut [Option<Ty>],
        vars: &Scope,
    ) {
        let defs = self.defs;
        self.note_element(body, value, pattern);
        match (given, pattern) {
            (_, Ty::Unknown) | (Ty::Unknown, _) => {}
            (Ty::Nothing, pattern) if !matches!(pattern, Ty::Nothing | Ty::Param(_)) => {
                if !self.comparing
                    && let Ty::Enum(e, args) = pattern.partial(sol)
                    && self.try_wrap_enum(body, value, given, e, &args)
                {
                    return;
                }
                let needed = defs.describe_pattern(pattern, sol, vars, body.scope);
                self.errors.push(self.nothing_where(value, &needed));
            }
            // A range is taken where a wider one is needed, with nothing written.
            (Ty::Int(g), Ty::Int(n)) if n.holds(*g) => {
                if g != n {
                    self.widened.insert(addr(value), *n);
                }
            }
            (Ty::Int(g), Ty::Int(n)) => {
                self.widened.insert(addr(value), *n);
                self.enters(body, value, (*g, *n));
            }
            // A range is taken where a type that is a range is already settled,
            // as the item of an `Option[Byte]` that is asked for, as it is taken
            // where that range is written.
            (Ty::Int(g), Ty::Param(p)) if self.settled && matches!(&sol[*p], Some(Ty::Int(_))) => {
                let Some(Ty::Int(n)) = sol[*p].clone() else {
                    unreachable!("checked")
                };
                if n.holds(*g) {
                    if *g != n {
                        self.widened.insert(addr(value), n);
                    }
                } else {
                    self.widened.insert(addr(value), n);
                    self.enters(body, value, (*g, n));
                }
            }
            // The other side of a comparison is a range too.
            (Ty::Int(g), Ty::Param(p))
                if self.comparing
                    && matches!(&sol[*p], Some(Ty::Int(x)) if x != g && x.hull(*g).is_some()) =>
            {
                let Some(Ty::Int(x)) = &sol[*p] else {
                    unreachable!("checked")
                };
                sol[*p] = x.hull(*g).map(Ty::Int);
            }
            // Two ranges that no type of 64 bits holds are compared as they are.
            (Ty::Int(g), Ty::Param(p))
                if self.comparing
                    && matches!(&sol[*p], Some(Ty::Int(x)) if x != g && x.hull(*g).is_none()) => {}
            // The name of a function, given for a type parameter that a trait
            // bounds, is the type whose one value that function is.
            (Ty::Fn(_), Ty::Param(p))
                if self.fn_values.contains_key(&addr(value))
                    && (defs.bounded(vars, *p)
                        || vars.names[*p].contains('@')
                        || defs.file.functions[self.fn_values[&addr(value)]]
                            .name
                            .starts_with("lambda@")) =>
            {
                let f = self.fn_values[&addr(value)];
                let named = Ty::Named(f);
                self.named.insert(addr(value));
                if let Some(field) = vars.names[*p].strip_suffix("@function") {
                    self.stored_effects(value, f, &format!("the type of the field `{field}`"));
                }
                let asks_function = vars
                    .requires
                    .iter()
                    .any(|r| r.of == defs.function && r.types.contains(pattern));
                if asks_function
                    && defs.file.functions[f]
                        .params
                        .iter()
                        .any(|q| q.name.starts_with("pattern@"))
                {
                    let message = format!(
                        "`{}` has a pattern for a parameter, so it has no `Function`",
                        defs.file.functions[f].name
                    );
                    self.errors.push(Error::new(value.pos(), message));
                } else if !unify(pattern, &named, sol) {
                    let message = if matches!(pattern, Ty::Param(q) if matches!(sol[*q], Some(Ty::Named(_))))
                    {
                        WHICH_FUNCTION.to_string()
                    } else {
                        let needed = defs.describe_pattern(pattern, sol, vars, body.scope);
                        self.mismatch(body, value, defs.describe(&named, body.scope), needed)
                    };
                    self.errors.push(Error::new(value.pos(), message));
                }
            }
            // The name of the function a type names is a value of that type.
            (Ty::Fn(_), Ty::Named(n)) if self.fn_values.contains_key(&addr(value)) => {
                let f = self.fn_values[&addr(value)];
                self.named.insert(addr(value));
                if f != *n {
                    let message = self.mismatch(
                        body,
                        value,
                        defs.describe(&Ty::Named(f), body.scope),
                        defs.describe(pattern, body.scope),
                    );
                    self.errors.push(Error::new(value.pos(), message));
                }
            }
            // A name that holds a function with a name is a function of that
            // function's type.
            // A parameter of a function type held by a field is the function of
            // the argument at each call, which the result settles there.
            (Ty::Fn(_), Ty::Param(p))
                if !self.fn_values.contains_key(&addr(value))
                    && matches!(value, Expr::Name { .. })
                    && vars.names[*p].ends_with("@function") =>
            {
                if sol[*p].is_none() {
                    sol[*p] = Some(Ty::Unknown);
                }
            }
            (Ty::Named(g), Ty::Param(p))
                if !self.fn_values.contains_key(&addr(value))
                    && vars.names[*p].ends_with("@function") =>
            {
                let field = vars.names[*p].trim_end_matches("@function").to_string();
                self.stored_effects(value, *g, &format!("the type of the field `{field}`"));
                if !unify(pattern, given, sol) {
                    self.errors.push(Error::new(value.pos(), WHICH_FUNCTION));
                }
            }
            (Ty::Named(g), Ty::Fn(_)) if !self.fn_values.contains_key(&addr(value)) => {
                let items = Ty::func(defs.function_items(*g));
                if !unify(pattern, &items, sol) {
                    let needed = defs.describe_pattern(pattern, sol, vars, body.scope);
                    let message =
                        self.mismatch(body, value, defs.describe(&items, body.scope), needed);
                    self.errors.push(Error::new(value.pos(), message));
                }
            }
            (Ty::Struct(e, held), Ty::Fn(_)) if defs.env_lambda(*e).is_some() => {
                let items = Ty::func(defs.env_items(*e, held).expect("checked"));
                if !unify(pattern, &items, sol) {
                    let needed = defs.describe_pattern(pattern, sol, vars, body.scope);
                    let message =
                        self.mismatch(body, value, defs.describe(given, body.scope), needed);
                    self.errors.push(Error::new(value.pos(), message));
                }
            }
            (given, pattern) if given.differs_in_function(&pattern.subst(&sol_types(sol))) => {
                self.errors.push(Error::new(value.pos(), WHICH_FUNCTION));
            }
            (given, Ty::DynArray(ne, nd))
                if let Some((ge, gd)) = for_arrays::any_array_shape(given)
                    && self.dyn_shapes_equal(body, &gd, nd) =>
            {
                let before = sol.to_vec();
                if !unify(&ne[0], ge, sol) {
                    let needed = defs.describe_pattern(pattern, &before, vars, body.scope);
                    let message =
                        self.mismatch(body, value, defs.describe(given, body.scope), needed);
                    self.errors.push(Error::new(value.pos(), message));
                } else if !matches!(given, Ty::DynArray(..)) {
                    self.dyn_coerced
                        .insert(addr(value), Ty::DynArray(vec![ge.clone()], nd.clone()));
                }
            }
            (given, pattern) => {
                use_at(value.pos());
                // What is needed is said as it is before the types are matched,
                // and only when they do not match.
                let before = sol.to_vec();
                let read = as_read(given, pattern);
                if !unify(pattern, &read, sol) {
                    if !self.comparing
                        && let Ty::Enum(e, args) = pattern.partial(&before)
                        && self.try_wrap_enum(body, value, given, e, &args)
                    {
                        sol.clone_from_slice(&before);
                        return;
                    }
                    let needed = defs.describe_pattern(pattern, &before, vars, body.scope);
                    let message = match given {
                        Ty::Text if read != *given => format!(
                            "this gives text, which is a `List[u8]`, where {needed} is needed"
                        ),
                        _ => self.mismatch(body, value, defs.describe(given, body.scope), needed),
                    };
                    self.errors.push(Error::new(value.pos(), message));
                }
            }
        }
    }

    /// What is wrong with `value`, which gives `given` where `needed` is
    /// needed. A name bound to a number whose type a use decided says which.
    fn mismatch(&self, body: &Body, value: &Expr, given: String, needed: String) -> String {
        if let Expr::Name { name, .. } = value
            && let Some((int, Some(at))) = body.decided.get(name)
        {
            return format!(
                "`{name}` is `{}`, as the use at {}:{} needs, where {needed} is needed",
                int.name(),
                at.line,
                at.col
            );
        }
        if let Expr::Name { name, .. } = value
            && let Some(said) = self.element_inferred(body, name, &given, &needed, value.pos())
        {
            return said;
        }
        format!("this gives {given}, where {needed} is needed")
    }

    fn nothing_where(&self, value: &Expr, needed: &str) -> Error {
        let what = match value {
            Expr::Call(call) => format!("`{}` returns nothing", call.callee),
            _ => "this gives nothing".to_string(),
        };
        Error::new(value.pos(), format!("{what}, where {needed} is needed"))
    }

    /// Checks the body of a function. A whole number bound to a name with no
    /// type written takes the type its uses need, so the body is first looked
    /// at with each such number undecided, to find what its uses ask of it,
    /// and then checked, with each decided and the mistakes reported.
    fn body(&mut self, template: Template) {
        if let Template::Free(f) = template
            && (is_proof(&self.defs.file.functions[f]) || self.defs.is_proof_fn_def(f))
        {
            self.proof_function(f);
            return;
        }
        let errors = self.errors.len();
        let stmts = &self.defs.view(template).f.body;
        self.infer_on = infer::has_inferred(stmts);
        self.patterned = infer::patterned(stmts);
        self.solved = infer::Solved::default();
        self.solve = None;
        if self.infer_on {
            self.solve_ranges(template);
        }
        self.look_twice(template);
        self.infer_on = false;
        if self.errors.len() == errors && !crate::values::grew() {
            let view = self.defs.view(template);
            let scope = self.extended.get(&addr(view.f)).unwrap_or(view.scope);
            let unmarked = ownership::check(
                self.defs,
                &self.types,
                &self.wrapped,
                &self.call_trait_calls,
                &self.device_calls,
                &self.top_value_names,
                (view.f, scope, &view.params),
                &mut self.errors,
                &mut self.drops,
            );
            for (call, at) in unmarked {
                self.unmarked_take(&call, &at);
            }
        }
    }

    /// Looks at the body twice: first at how the numbers bound to names are
    /// used, which decides their types, and then with them decided.
    fn look_twice(&mut self, template: Template) {
        USES.with(|u| *u.borrow_mut() = Uses::default());
        let (errors, refusals, no_impl) = (self.errors.len(), self.refusals, self.no_impl);
        let widened = std::mem::take(&mut self.widened);
        let wrapped = std::mem::take(&mut self.wrapped);
        let dyn_coerced = std::mem::take(&mut self.dyn_coerced);
        let places = self.run_body(template, Numbers::Finding(Vec::new()));
        self.errors.truncate(errors);
        self.refusals = refusals;
        self.no_impl = no_impl;
        self.widened = widened;
        self.wrapped = wrapped;
        self.dyn_coerced = dyn_coerced;
        let uses = USES.with(|u| std::mem::take(&mut *u.borrow_mut()));
        // The numbers that must be of one type are decided together.
        let mut root: Vec<usize> = (0..places.len()).collect();
        fn find(root: &mut [usize], k: usize) -> usize {
            if root[k] != k {
                let r = find(root, root[k]);
                root[k] = r;
            }
            root[k]
        }
        for (j, k) in &uses.same {
            let (j, k) = (find(&mut root, *j), find(&mut root, *k));
            root[j.max(k)] = j.min(k);
        }
        let mut decided = HashMap::new();
        for (k, pos) in places.iter().enumerate() {
            let r = find(&mut root, k);
            let first = (uses.wants.iter())
                .filter(|(w, ..)| find(&mut root, *w) == r)
                .min_by_key(|(.., at)| *at);
            let decision = match first {
                Some((_, int, at)) => (*int, Some(*at)),
                None => (Int::I64, None),
            };
            decided.insert(*pos, decision);
        }
        self.run_body(template, Numbers::Decided(decided));
    }

    /// Finds the range of each `mut` with no type written: the body is looked
    /// at again, with what it says of each so far, until no range grows. A
    /// `mut` that still grows after as many looks as there are `mut`s is
    /// changed by itself, and is refused.
    fn solve_ranges(&mut self, template: Template) {
        let (errors, refusals, no_impl) = (self.errors.len(), self.refusals, self.no_impl);
        let widened = self.widened.clone();
        let wrapped = self.wrapped.clone();
        let dyn_coerced = self.dyn_coerced.clone();
        let mut before: HashMap<Pos, Int> = HashMap::new();
        let mut before_elems: HashMap<Pos, Ty> = HashMap::new();
        let mut put: HashMap<Pos, Vec<(Pos, String)>> = HashMap::new();
        let mut looks = 0;
        let mut refused = HashSet::new();
        let last = loop {
            self.solve = Some(infer::Solve {
                before: before.clone(),
                before_elems: before_elems.clone(),
                ..infer::Solve::default()
            });
            self.look_twice(template);
            self.errors.truncate(errors);
            self.refusals = refusals;
            self.no_impl = no_impl;
            let mut solve = self.solve.take().expect("solving");
            let defs = self.defs;
            self.templates(&mut solve, &defs.view(template).f.body);
            looks += 1;
            let grown: Vec<Pos> = solve
                .totals
                .iter()
                .filter(|(p, t)| before.get(*p) != Some(*t))
                .map(|(p, _)| *p)
                .collect();
            for (def, found) in &solve.put {
                let held = put.entry(*def).or_default();
                for one in found {
                    if !held.iter().any(|(p, _)| *p == one.0) {
                        held.push(one.clone());
                    }
                }
            }
            let merged = solve.merged_elems();
            let settled = merged == before_elems;
            // Where no value that a `mut` is given widened it, what was read
            // as its range in this look is what it has, and no look is needed
            // to find it.
            let unchanged = looks == 1
                && solve.stuck.is_empty()
                && solve.empties.is_empty()
                && solve
                    .totals
                    .iter()
                    .all(|(p, t)| solve.first.get(p) == Some(t));
            let grown = if unchanged { Vec::new() } else { grown };
            if (grown.is_empty() && settled)
                || unchanged
                || looks > solve.totals.len() + solve.empties.len() + 1
            {
                let mut stuck: Vec<Pos> = solve.stuck.iter().copied().collect();
                stuck.extend(grown);
                stuck.sort();
                stuck.dedup();
                // A `mut` first given a value that has a type, and that is given
                // itself, has the range of that value, as it had before it was
                // solved from every value. One first given a number written out
                // has nothing to go on, and is refused.
                let mut solve = solve;
                for def in stuck {
                    if solve.written.contains(&def) {
                        let error = self.not_finite(def, &solve);
                        self.errors.push(error);
                        refused.insert(def);
                    } else if let Some((_, _, first)) =
                        solve.given.get(&def).and_then(|g| g.first())
                    {
                        let first = *first;
                        solve.totals.insert(def, first);
                    }
                }
                break solve;
            }
            before = solve.totals;
            before_elems = merged;
        };
        self.widened = widened;
        self.wrapped = wrapped;
        self.dyn_coerced = dyn_coerced;
        self.solved.elems = last.merged_elems();
        self.solved.ranges = last.totals;
        self.solved.given = last.given;
        self.solved.templated = last
            .adds
            .keys()
            .filter(|d| !last.unbounded.contains_key(*d))
            .copied()
            .collect();
        self.solved.refused = refused;
        self.solved.put = put;
    }

    /// One look at the body of a function, which gives the places of the
    /// literals of the numbers it bound to names with no type written.
    fn run_body(&mut self, template: Template, numbers: Numbers) -> Vec<Pos> {
        let defs = self.defs;
        let view = defs.view(template);
        let f = view.f;
        let errors_before = self.errors.len();
        let listed = defs.resolve_effects(view.effects);
        let mut unknown_effect = false;
        for (effect, pos) in view.effects {
            let effect = effect.as_str();
            unknown_effect |= !BUILT.contains(&effect)
                && defs.effect_at(*pos, effect).is_none()
                && !LIBRARY_EFFECTS.contains(&effect)
                && !BUILT_IN_EFFECTS.contains(&effect);
        }
        self.inferred.clear();
        self.seen.clear();
        self.gave.clear();
        self.lambda_from.clear();
        self.literal_from.clear();
        let mut body = Body {
            f: Some(f),
            default: None,
            scope: view.scope,
            listed,
            extra: Vec::new(),
            unknown_effect,
            missing: Vec::new(),
            missing_at: Vec::new(),
            used: Vec::new(),
            names: view.params.clone(),
            params: view.params.len(),
            // A parameter marked `mut` is changed for the caller, so it is
            // assigned to as a `mut` is.
            vars: (f.params.iter().filter(|p| p.mutable))
                .map(|p| p.name.clone())
                .collect(),
            numbers,
            decided: HashMap::new(),
            facts: proof::Facts::default(),
            tails: Vec::new(),
            gives: view.gives.clone(),
            contract: false,
            loops: 0,
            outer_loops: 0,
            returns: view.gives.clone(),
            returned: None,
            lambdas: 0,
            kept: 0,
            proofs: Vec::new(),
            call_proofs: HashMap::new(),
            props: Vec::new(),
            expr_props: HashMap::new(),
            parts: Vec::new(),
            has_hole: false,
            skip_proofs: self.defs.skip_proofs(f.pos),
            comptime_names: Vec::new(),
            const_ints: Vec::new(),
            comptime_known: Set::default(),
            in_code: 0,
            is_code_fn: match template {
                Template::Free(i) => code::is_code_fn(self.defs, &self.defs.signatures[i]),
                Template::Impl(_, _) | Template::Given(_, _) => false,
            },
            owner: Some(template),
        };
        body.facts.solving = self.solve.is_some();
        body.facts.reads_bytes = !body.skip_proofs && self.needs_boundaries(f);
        if let Template::Free(_) = template {
            self.hold_changed(&mut body, f);
            for requirement in &f.requires {
                self.assume(&mut body, requirement, true);
            }
            self.hold_params(&mut body, f);
            self.measure_parts(&mut body, f);
            if !f.ensures.is_empty() && !body.skip_proofs {
                proof::tails(&f.body, &mut body.tails);
            }
        } else if let Template::Impl(i, place) = template
            && f.requires.is_empty()
            && f.ensures.is_empty()
        {
            // What the trait's function requires holds in the body of the one
            // that implements it.
            let info = self.defs.impls[i].as_ref().expect("known");
            if let Some(fi) = info.fns.iter().position(|p| *p == Some(place)) {
                body.facts.sibling = Some(info.of);
                for requirement in &self.defs.file.traits[info.of].functions[fi].requires {
                    self.assume(&mut body, requirement, true);
                }
                body.facts.sibling = None;
            }
        } else if let Some(contract) = f.requires.first().or(f.ensures.first()) {
            self.errors.push(Error::unsupported(
                contract.pos(),
                "a contract of an implementation",
            ));
        }
        let is_untyped_top_value = matches!(template, Template::Free(_))
            && f.result.is_none()
            && crate::parser::value_name(&f.name).is_some();
        let want = match view.result {
            Some(_) => Want::Ty(view.gives.clone()),
            None if is_untyped_top_value => Want::Any,
            None => Want::Unused,
        };
        match (self.block(&mut body, &f.body, &want), &view.result) {
            (end, _) if is_untyped_top_value && self.probing => {
                if let (Template::Free(idx), End::Value(gives, _)) = (template, end)
                    && !gives.unknown()
                    && !has_flex(&gives)
                {
                    self.probed_values.insert(idx, gives);
                }
            }
            (end, None) if is_untyped_top_value => {
                let name = crate::parser::value_name(&f.name).expect("top value");
                if self.errors.len() == errors_before
                    && !matches!(end, End::Value(ref g, _) if !g.unknown())
                {
                    self.errors.push(
                        Error::new(
                            f.pos,
                            format!("the type of `{name}` is not known from its value"),
                        )
                        .with_fix(format!("write its type after the name: `{name}: T = ...`")),
                    );
                }
            }
            _ if proof::ends_in_exit(&f.body) => {}
            (End::Empty | End::Binding(_), Some(_)) if view.gives == Ty::Nothing => {}
            (End::Empty, Some(t)) => {
                let t = t.text(&view, self.defs);
                self.errors.push(Error::new(
                    f.end,
                    format!(
                        "`{}` returns `{t}`, and its body is empty, which gives nothing",
                        f.name
                    ),
                ))
            }
            (End::Binding(pos), Some(t)) => {
                let t = t.text(&view, self.defs);
                self.ends_with_nothing(f, pos, &t)
            }
            (End::Value(gives, value), Some(result)) => {
                let written =
                    matches!(result, Written::Source(_)).then(|| result.text(&view, self.defs));
                let defs = self.defs;
                defs.writing(&view.gives, written, || {
                    self.expect(&mut body, value, &gives, &view.gives)
                })
            }
            (
                End::Value(
                    gives
                    @ (Ty::Text | Ty::Struct(..) | Ty::Enum(..) | Ty::Tuple(_) | Ty::Param(_)),
                    value,
                ),
                None,
            ) => self.errors.push(Error::new(
                value.pos(),
                format!(
                    "`{}` returns nothing, and its body ends with {}",
                    f.name,
                    defs.describe(&gives, view.scope)
                ),
            )),
            _ => {}
        }
        if !body.missing_at.is_empty() && !f.name.starts_with("lambda@") {
            let effects = defs.fix_effects(f, &body.listed, &body.missing);
            let effects: Vec<&str> = effects.iter().map(|e| e.as_str()).collect();
            let fix = format!("write `{}`", written(f, &effects));
            for &at in &body.missing_at {
                self.errors[at].fix = Some(fix.clone());
            }
        }
        if !view.effects.is_empty()
            && matches!(template, Template::Free(_))
            && !body.unknown_effect
            && !body.has_hole
            && self.errors.len() == errors_before
        {
            let is_used = |eff: &Effect| {
                body.used.iter().any(|u| {
                    u.matches(eff, defs.file)
                        || (eff.declared().is_none()
                            && u.written(defs.file) == eff.written(defs.file))
                })
            };
            // A group is used when anything in it is.
            let entries = view.effects;
            let entry_used = |e: &str, pos: Pos| match defs.effect_at(pos, e) {
                Some(i) if defs.file.effects[i].group.is_some() => {
                    defs.group_holds(i).iter().any(is_used)
                }
                Some(i) => is_used(&Effect::Declared(i)),
                None => is_used(&Effect::Named(e.to_string())),
            };
            let unused: Vec<&(String, Pos)> = entries
                .iter()
                .filter(|(e, pos)| !entry_used(e, *pos))
                .collect();
            if !unused.is_empty() {
                let kept: Vec<String> = (entries.iter())
                    .filter(|(e, pos)| entry_used(e, *pos))
                    .map(|(e, pos)| defs.effect_source_name(e, *pos))
                    .collect();
                let kept_refs: Vec<&str> = kept.iter().map(|e| e.as_str()).collect();
                let fix = written(f, &kept_refs);
                for (effect, at) in unused {
                    // A function of the library lists `Tasks` to be built for the
                    // scheduler it runs under, though it asks nothing of it.
                    if written_name(effect) == "Tasks" && of_std(f.pos) {
                        continue;
                    }
                    let known = (self.unused_effects.iter())
                        .any(|(_, _, e, p, _, _)| e == effect && p == at);
                    if !known {
                        let is_group = defs
                            .effect_at(*at, effect)
                            .is_some_and(|i| defs.file.effects[i].group.is_some());
                        self.unused_effects.push((
                            f.pos,
                            f.name.clone(),
                            effect.clone(),
                            *at,
                            fix.clone(),
                            is_group,
                        ));
                    }
                }
            }
        }
        match body.numbers {
            Numbers::Finding(places) => places,
            _ => Vec::new(),
        }
    }

    /// The error for defining `name` at `pos` where it is already defined.
    fn defined_twice(&self, body: &Body, name: &str, pos: Pos) -> Error {
        match body.f {
            Some(f) => Error::new(pos, format!("`{name}` is already defined in `{}`", f.name)),
            None => Error::new(pos, format!("`{name}` is already defined here")),
        }
    }

    /// Checks the statements of a block in order, the last against `last`,
    /// and gives how it ends.
    fn block<'e>(&mut self, body: &mut Body<'a>, stmts: &'e [Stmt], last: &Want) -> End<'e> {
        let mut end = End::Empty;
        let first_return = stmts
            .iter()
            .position(|s| matches!(s, Stmt::Expr(Expr::Return { .. })));
        for (i, stmt) in stmts.iter().enumerate() {
            let is_last = i + 1 == stmts.len();
            if first_return.is_some_and(|r| r + 1 == i) {
                let at = match stmt {
                    Stmt::Define { pos, .. } | Stmt::Assign { pos, .. } => *pos,
                    Stmt::Destructure { pattern, .. } => pattern.pos(),
                    Stmt::Expr(value) => value.pos(),
                };
                self.errors.push(Error::new(
                    at,
                    "this line never runs, as the `return` before it leaves the function or lambda",
                ));
            }
            end = match stmt {
                Stmt::Define {
                    name,
                    pos,
                    value: Expr::Lambda(l),
                    ..
                } if self.defs.env_of(l).is_some() => self.bind_env(body, name, *pos, l),
                Stmt::Define {
                    name, pos, value, ..
                } if matches!(value, Expr::Lambda(_)) || lambda_choice(value).is_some() => {
                    let message = match (value, lambda_choice(value)) {
                        (_, Some(at)) => Error::new(at, WHICH_FUNCTION),
                        (Expr::Lambda(l), _) if leaves_a_type_out(l) => Error::new(
                            value.pos(),
                            "a lambda bound to a name writes the type of each parameter and of its result, as `fn(v: f32) -> f32 { ... }`, since no function type decides them",
                        ),
                        _ => Error::new(
                            value.pos(),
                            "a lambda cannot be bound to a name, as it is only passed to a call",
                        ),
                    };
                    self.errors.push(message);
                    if !body.names.iter().any(|(n, _)| n == name) {
                        body.names.push((name.clone(), Ty::Unknown));
                    }
                    End::Binding(*pos)
                }
                Stmt::Assign { pos, value, .. } if matches!(value, Expr::Lambda(_)) => {
                    self.errors.push(match value {
                        Expr::Lambda(l) if leaves_a_type_out(l) => Error::new(
                            value.pos(),
                            "a lambda bound to a name writes the type of each parameter and of its result, as `fn(v: f32) -> f32 { ... }`, since no function type decides them",
                        )
,
                        _ => Error::new(
                            value.pos(),
                            "a lambda cannot be bound to a name, as it is only passed to a call",
                        ),
                    });
                    End::Binding(*pos)
                }
                Stmt::Destructure { pattern, value, .. } if matches!(value, Expr::Lambda(_)) => {
                    self.errors.push(Error::new(
                        value.pos(),
                        "a lambda cannot be bound to a name, as it is only passed to a call",
                    ));
                    let mut binds = Vec::new();
                    self.pattern(
                        body,
                        pattern,
                        &Ty::Unknown,
                        &mut binds,
                        Some(&mut Vec::new()),
                    );
                    body.define(binds);
                    End::Binding(pattern.pos())
                }
                Stmt::Expr(value @ Expr::Lambda(l)) if self.defs.env_of(l).is_some() => {
                    let held = self.held_lambda(body, l, "returned", true);
                    self.types.insert(addr(value), held.clone());
                    End::Value(held, value)
                }
                Stmt::Expr(value @ Expr::Lambda(l)) => {
                    let message = if is_last && matches!(last, Want::Ty(_)) {
                        "a lambda cannot be returned, as it is only passed to a call"
                    } else if l.params.is_empty() {
                        "a block that stands alone is not an expression"
                    } else {
                        "a lambda that stands alone is not an expression, as it is only passed to \
                         a call"
                    };
                    self.errors.push(Error::new(l.pos, message));
                    End::Value(Ty::Unknown, value)
                }
                Stmt::Define {
                    name,
                    pos,
                    ty,
                    var,
                    value,
                } if name == "_" && !*var => {
                    // `_ = e` runs `e` and throws its value away, and defines
                    // no name.
                    let gives = match ty {
                        Some(t) => {
                            let needed = self.ty(t, body.scope);
                            let gives = self.expr(body, value, &Want::Ty(needed.clone()));
                            self.expect(body, value, &gives, &needed);
                            needed
                        }
                        None => self.expr(body, value, &Want::Any),
                    };
                    self.not_stored(value, gives);
                    End::Binding(*pos)
                }
                Stmt::Define {
                    name,
                    pos,
                    ty,
                    var,
                    value,
                } => {
                    let defined = body.names.iter().position(|(n, _)| n == name);
                    match (defined, ty, var) {
                        (None, _, _) if self.defs.imported_top_value(*pos, name).is_some() => {
                            self.expr(body, value, &Want::Any);
                            let message = if ty.is_none() && !*var {
                                format!(
                                    "`{name}` is a value at the top level, which is fixed, so it cannot be assigned to"
                                )
                            } else {
                                format!("`{name}` is already defined, at the top level of the file")
                            };
                            self.errors.push(Error::new(*pos, message));
                        }
                        (Some(at), None, false) => {
                            let needed = body.names[at].1.clone();
                            if body.vars.contains(name)
                                && self.solve.is_some()
                                && self.inferred.contains_key(&at)
                            {
                                self.infer_assign(body, at, (name, *pos), value);
                            } else if body.vars.contains(name)
                                && self
                                    .inferred
                                    .get(&at)
                                    .is_some_and(|d| self.solved.templated.contains(d))
                                && self.adds_to(name, value)
                            {
                                // The count of passes shows that it fits, as
                                // [`Checker::templates`] says.
                                self.expr(body, value, &Want::Any);
                                self.assign(body, at, value);
                            } else if body.vars.contains(name) {
                                let gives = self.expr(body, value, &Want::Ty(needed.clone()));
                                // A number that its uses have not decided is decided by
                                // them, and not by the range of a `mut` that is solved.
                                if !(matches!(gives, Ty::Flex(_))
                                    && self.inferred.contains_key(&at))
                                {
                                    self.expect(body, value, &gives, &needed);
                                }
                                self.assign(body, at, value);
                            } else {
                                self.expr(body, value, &Want::Any);
                                self.errors.push(not_a_var(body, name, *pos, at));
                            }
                        }
                        _ => {
                            let mut named = Vec::new();
                            let mut first = None;
                            let mut registered = false;
                            let bound = match ty {
                                Some(t)
                                    if t.range.as_ref().is_some_and(|(a, b)| {
                                        matches!(a, Bound::Name(_) | Bound::Size(_))
                                            || matches!(b, Bound::Name(_) | Bound::Size(_))
                                    }) =>
                                {
                                    let needed = match self.named_range(body, t) {
                                        Some((needed, bounds)) => {
                                            named = bounds;
                                            needed
                                        }
                                        None => Ty::Unknown,
                                    };
                                    let gives = self.expr(body, value, &Want::Ty(needed.clone()));
                                    // What is not shown of the names is said once, not
                                    // again of the range that holds every number the
                                    // range can have.
                                    let before = self.errors.len();
                                    for (bound, end) in &named {
                                        self.bounded(body, value, (bound, *end), t.pos);
                                    }
                                    let taken = match (&gives, &needed) {
                                        (Ty::Int(g), Ty::Int(n)) if self.errors.len() > before => {
                                            g.hull(*n).map_or(needed.clone(), Ty::Int)
                                        }
                                        _ => needed.clone(),
                                    };
                                    self.expect(body, value, &gives, &taken);
                                    needed
                                }
                                Some(t) if self.defs.prop_of(t, body.scope, &[]).is_some() => {
                                    let owed = self
                                        .defs
                                        .prop_of(t, body.scope, &[])
                                        .expect("checked above");
                                    self.check_prop_well_formed(body, &owed);
                                    let needed = self.ty(t, body.scope);
                                    self.check_proof_expr(body, value, &owed);
                                    self.types.insert(addr(value), needed.clone());
                                    body.expr_props.insert(addr(value), owed);
                                    needed
                                }
                                Some(t) => {
                                    let needed = self.ty_in_body(body, t);
                                    let defs = self.defs;
                                    defs.writing(&needed, Some(written_type(t)), || {
                                        let gives =
                                            self.expr(body, value, &Want::Ty(needed.clone()));
                                        self.expect(body, value, &gives, &needed);
                                    });
                                    needed
                                }
                                None if defined.is_none() && self.infers_empty(body, value) => {
                                    registered = true;
                                    self.infer_empty(body, *pos, value)
                                }
                                None if *var && defined.is_none() && self.infers(body, name) => {
                                    let (bound, held) = self.infer_var(body, *pos, name, value);
                                    first = held;
                                    bound
                                }
                                None if (matches!(value, Expr::Number { .. })
                                    || matches!(value, Expr::Match(m) if literal_blocks(m)))
                                    && !matches!(body.numbers, Numbers::Off) =>
                                {
                                    self.literal_binding(body, (name, *var), value)
                                }
                                None => self.expr(body, value, &Want::Any),
                            };
                            let bound = match self.fn_values.get(&addr(value)) {
                                Some(&f) if want_any_fn(&bound) => {
                                    self.named.insert(addr(value));
                                    self.types.insert(addr(value), Ty::Named(f));
                                    Ty::Named(f)
                                }
                                _ => self.not_stored(value, bound),
                            };
                            if defined.is_some() {
                                self.errors.push(self.defined_twice(body, name, *pos));
                            } else {
                                body.names.push((name.clone(), bound));
                                if registered {
                                    self.inferred.insert(body.names.len() - 1, *pos);
                                }
                                if *var {
                                    body.vars.push(name.clone());
                                    self.track_var(body, value);
                                    if let Some(held) = first {
                                        self.inferred.insert(body.names.len() - 1, *pos);
                                        if self.solve.is_some() {
                                            body.facts.set_step(body.names.len() - 1, held);
                                        }
                                    }
                                } else {
                                    if body.comptime_known.contains(&addr(value)) {
                                        body.comptime_names.push(body.names.len() - 1);
                                    }
                                    if let Some(v) = for_arrays::eval_const_nat(
                                        value,
                                        &|e| self.types.get(&addr(e)).cloned(),
                                        &|n| body.lookup_const_int(n),
                                    ) {
                                        body.const_ints.push((body.names.len() - 1, v));
                                    }
                                    self.assume_binding(body, value);
                                    self.note_bounds(body, &named);
                                    self.hold_called_proof(body, name, value);
                                    if let Some(prop) = body.expr_props.get(&addr(value)).cloned() {
                                        let prop = self.evaluate_prop(body, &prop);
                                        self.assume_prop(body, &prop);
                                        if let statements::Prop::Bool { held: Some(h), .. } = &prop
                                            && !body.proofs.iter().any(|(n, _)| n == name)
                                        {
                                            body.proofs.push((name.clone(), h.clone()));
                                        }
                                        body.push_prop(name.clone(), prop);
                                    }
                                }
                            }
                        }
                    }
                    End::Binding(*pos)
                }
                Stmt::Assign {
                    name,
                    pos,
                    fields,
                    at,
                    value,
                } => {
                    let mut needed = self.place(body, name, *pos, fields, at.is_some());
                    // An element of an array or a list is the place, and its index is proven
                    // as when it is read.
                    if let (Some(at), Some(held)) = (at, &needed) {
                        needed = match held {
                            Ty::Array(..) | Ty::Matrix(..) | Ty::DynArray(..) | Ty::List(_) => {
                                Some(self.index(body, &at.0, &at.1, *pos))
                            }
                            held if self.defs.is_secret_array(held) => {
                                Some(self.index(body, &at.0, &at.1, *pos))
                            }
                            Ty::Unknown => None,
                            given => {
                                let given = self.defs.describe(given, body.scope);
                                self.errors.push(Error::new(
                                    *pos,
                                    format!(
                                        "an element is assigned in an array or a list, and this is {given}"
                                    ),
                                ));
                                None
                            }
                        };
                    }
                    let want = needed.clone().map_or(Want::Any, Want::Ty);
                    let gives = self.expr(body, value, &want);
                    if let Some(needed) = &needed {
                        self.expect(body, value, &gives, needed);
                    }
                    if at.is_none()
                        && let Some(place) = body.names.iter().position(|(n, _)| n == name)
                    {
                        self.assign_field(body, place, fields, (needed.as_ref(), value));
                    }
                    End::Binding(*pos)
                }
                Stmt::Destructure { pattern, ty, value } => {
                    let gives = match ty {
                        Some(t) => {
                            let needed = self.ty_in_body(body, t);
                            let defs = self.defs;
                            defs.writing(&needed, Some(written_type(t)), || {
                                let gives = self.expr(body, value, &Want::Ty(needed.clone()));
                                self.expect(body, value, &gives, &needed);
                            });
                            needed
                        }
                        None => {
                            let want = self.kept_place(body, pattern, value, stmts.get(i + 1));
                            self.expr(body, value, &want)
                        }
                    };
                    let gives = self.not_stored(value, gives);
                    let mut binds = Vec::new();
                    let mut assigned = Vec::new();
                    self.pattern(body, pattern, &gives, &mut binds, Some(&mut assigned));
                    body.define(binds);
                    if let Some(prop) = body.expr_props.get(&addr(value)).cloned() {
                        self.bind_proof_pattern_facts(body, pattern, &prop);
                    }
                    let held = self.assigned_vars(body, &[std::slice::from_ref(stmt)]);
                    self.forget(body, &held);
                    End::Binding(pattern.pos())
                }
                Stmt::Expr(value) => {
                    let want = if is_last { last } else { &Want::Unused };
                    let gives = self.expr(body, value, want);
                    if !is_last {
                        self.dropped(body, value, &gives);
                    }
                    End::Value(gives, value)
                }
            };
        }
        end
    }

    /// What a call that passes `mut` and keeps what its function gives, which
    /// is lowered to taking apart what it gives back, is wanted to give: the
    /// places it gives back are settled by its arguments, and what its
    /// function gives by the place it is kept in, as for any call. That place
    /// is a binding written with a type, which is the statement after, or a
    /// `mut` that it is assigned to.
    fn kept_place(
        &mut self,
        body: &Body<'a>,
        pattern: &Pattern,
        value: &Expr,
        next: Option<&Stmt>,
    ) -> Want {
        let (Expr::Call(call), Pattern::Tuple { items, .. }) = (value, pattern) else {
            return Want::Any;
        };
        let Some(Pattern::Bind { name: kept, .. }) = items.last() else {
            return Want::Any;
        };
        if !call.args.iter().any(|a| a.keeps) {
            return Want::Any;
        }
        let placed = match next {
            Some(Stmt::Define {
                ty: Some(t),
                value: Expr::Name { name, .. },
                ..
            }) if name == kept => {
                // The binding reports what is wrong with its type itself.
                let before = self.errors.len();
                let t = self.ty_in_body(body, t);
                self.errors.truncate(before);
                t
            }
            Some(Stmt::Define {
                ty: Some(t),
                value: Expr::Match(m),
                ..
            }) if matches!(m.form, Form::Try)
                && matches!(
                    &m.of,
                    Expr::Call(split_call)
                        if matches!(
                            split_call.args.first().map(|a| &a.value),
                            Some(Expr::Name { name, .. }) if name == kept
                        )
                ) =>
            {
                let before = self.errors.len();
                let t = self.ty_in_body(body, t);
                self.errors.truncate(before);
                match match_and_patterns::try_return_ty(body) {
                    Ty::Enum(e, _) if e == self.defs.result => {
                        Ty::Enum(self.defs.result, vec![t, Ty::Unknown])
                    }
                    Ty::Enum(e, _) if e == self.defs.option => Ty::Enum(self.defs.option, vec![t]),
                    Ty::Enum(e, _) if e == self.defs.flow => {
                        Ty::Enum(self.defs.flow, vec![t, Ty::Unknown])
                    }
                    _ => return Want::Any,
                }
            }
            Some(Stmt::Define {
                name: target,
                ty: None,
                var: false,
                value: Expr::Match(m),
                ..
            }) if matches!(m.form, Form::Try)
                && body.vars.iter().any(|v| v == target)
                && matches!(
                    &m.of,
                    Expr::Call(split_call)
                        if matches!(
                            split_call.args.first().map(|a| &a.value),
                            Some(Expr::Name { name, .. }) if name == kept
                        )
                ) =>
            {
                let Some((_, t)) = body.names.iter().rfind(|(n, _)| n == target) else {
                    return Want::Any;
                };
                match match_and_patterns::try_return_ty(body) {
                    Ty::Enum(e, _) if e == self.defs.result => {
                        Ty::Enum(self.defs.result, vec![t.clone(), Ty::Unknown])
                    }
                    Ty::Enum(e, _) if e == self.defs.option => {
                        Ty::Enum(self.defs.option, vec![t.clone()])
                    }
                    Ty::Enum(e, _) if e == self.defs.flow => {
                        Ty::Enum(self.defs.flow, vec![t.clone(), Ty::Unknown])
                    }
                    _ => return Want::Any,
                }
            }
            _ if body.vars.iter().any(|v| v == kept) => {
                match body.names.iter().rfind(|(n, _)| n == kept) {
                    Some((_, t)) => t.clone(),
                    None => return Want::Any,
                }
            }
            _ => return Want::Any,
        };
        let mut parts = vec![Ty::Unknown; items.len() - 1];
        parts.push(placed);
        Want::Ty(Ty::Tuple(parts))
    }

    /// Reports a value of type `ty` that holds a function, which a binding
    /// cannot store yet, and gives the type the binding then has.
    fn not_stored(&mut self, value: &Expr, ty: Ty) -> Ty {
        if ty.holds_fn() {
            self.errors.push(Error::unsupported(
                value.pos(),
                "a function stored in a binding",
            ));
            return Ty::Unknown;
        }
        ty
    }

    /// Checks an expression against what is wanted of it, and gives its
    /// type, which is recorded.
    fn expr(&mut self, body: &mut Body<'a>, expr: &Expr, want: &Want) -> Ty {
        crate::work::step(1);
        let ty = self.expr_of(body, expr, want);
        self.types.insert(addr(expr), ty.clone());
        if let Expr::Call(call) = expr {
            self.types.insert(addr(call), ty.clone());
        }
        if !body.contract && self.expr_is_comptime_known(body, expr, &ty) {
            body.comptime_known.insert(addr(expr));
            if !matches!(body.numbers, Numbers::Finding(_)) && self.solve.is_none() {
                self.comptime_known.insert(addr(expr));
            }
        }
        self.refuse_decided_comparison(expr);
        if body.tails.contains(&addr(expr)) {
            self.ensure(body, expr);
        }
        ty
    }

    fn expr_is_comptime_known(&self, body: &Body<'a>, expr: &Expr, ty: &Ty) -> bool {
        if !is_comptime_immutable(self.defs, ty) {
            return false;
        }
        match expr {
            Expr::Text { .. } | Expr::Number { .. } | Expr::Float { .. } => true,
            Expr::Interp { .. } => body.comptime_known.contains(&addr(expr)),
            Expr::Call(call) => body.comptime_known.contains(&addr(call)),
            Expr::Name { name, .. } => {
                if let Some(at) = body.names.iter().rposition(|(n, _)| n == name) {
                    body.comptime_names.contains(&at) && !body.vars.contains(name)
                } else {
                    (name == "true" || name == "false") && !self.fn_values.contains_key(&addr(expr))
                }
            }
            Expr::Arith { left, right, .. } => {
                body.comptime_known.contains(&addr(&**left))
                    && body.comptime_known.contains(&addr(&**right))
            }
            Expr::Field { of, .. } => {
                body.comptime_known.contains(&addr(&**of))
                    || matches!(
                        &**of,
                        Expr::Name { name, pos }
                            if !body.names.iter().any(|(n, _)| n == name)
                                && self.defs.enum_with_args_at(*pos, name).is_some()
                    )
            }
            Expr::Case { payload, .. } => payload
                .as_deref()
                .is_none_or(|p| body.comptime_known.contains(&addr(p))),
            Expr::Tuple { items, .. } => items
                .iter()
                .all(|it| body.comptime_known.contains(&addr(it))),
            Expr::List { items, .. } => {
                matches!(ty, Ty::Array(..) | Ty::Matrix(..) | Ty::Slice(_))
                    && items
                        .iter()
                        .all(|it| body.comptime_known.contains(&addr(it)))
            }
            Expr::Index { of, index, .. } => {
                body.comptime_known.contains(&addr(&**of))
                    && body.comptime_known.contains(&addr(&**index))
            }
            Expr::Slice { of, from, to, .. } => {
                body.comptime_known.contains(&addr(&**of))
                    && from
                        .as_deref()
                        .is_none_or(|e| body.comptime_known.contains(&addr(e)))
                    && to
                        .as_deref()
                        .is_none_or(|e| body.comptime_known.contains(&addr(e)))
            }
            Expr::Match(m) => {
                body.comptime_known.contains(&addr(&m.of))
                    && m.arms.iter().all(|arm| {
                        matches!(
                            arm.body.as_slice(),
                            [Stmt::Expr(tail)] if body.comptime_known.contains(&addr(tail))
                        )
                    })
            }
            Expr::Unbuilt { .. }
            | Expr::Hole { .. }
            | Expr::Lambda(_)
            | Expr::Loop(_)
            | Expr::For(_)
            | Expr::Break { .. }
            | Expr::Return { .. } => false,
        }
    }

    fn expr_of(&mut self, body: &mut Body<'a>, expr: &Expr, want: &Want) -> Ty {
        let defs = self.defs;
        match expr {
            Expr::Unbuilt { .. } => Ty::Unknown,
            Expr::Hole { name, pos } => {
                body.has_hole = true;
                if matches!(want, Want::Proof) {
                    return Ty::Proof;
                }
                let ty = match want {
                    Want::Ty(t) => t.clone(),
                    Want::Unused => Ty::Nothing,
                    Want::Any | Want::Proof => Ty::Unknown,
                };
                if !matches!(body.numbers, Numbers::Finding(_)) && self.solve.is_none() {
                    self.record_expr_hole(body, expr, *pos, name, &ty);
                }
                ty
            }
            Expr::Text { .. } => Ty::Text,
            Expr::Number {
                magnitude,
                negative,
                pos,
                ..
            } => self.number(body, expr, *magnitude, *negative, *pos, want),
            Expr::Float {
                text,
                negative,
                pos,
            } => self.float_literal(body, expr, (text, *negative), *pos, want),
            Expr::Interp { pos, parts } => self.interpolation(body, addr(expr), *pos, parts),
            Expr::Name { name, pos } => {
                if name == "arith"
                    && (matches!(want, Want::Proof)
                        || matches!(want, Want::Ty(t) if defs.is_proof_ty(t)))
                {
                    self.proof_names.insert(addr(expr));
                    return Ty::Proof;
                }
                if let Some(read) = body
                    .names
                    .iter()
                    .rposition(|(n, _)| n == name)
                    .and_then(|at| self.read_inferred(body, at))
                {
                    read
                } else if let Some((_, ty)) = body.names.iter().rfind(|(n, _)| n == name) {
                    let ty = ty.clone();
                    if let Some(prop) = body.lookup_prop(name) {
                        self.proof_names.insert(addr(expr));
                        body.expr_props.insert(addr(expr), prop);
                    }
                    ty
                } else if let Some(f) = defs.imported_top_value(*pos, name) {
                    self.top_value_names.insert(addr(expr), f);
                    defs.signatures[f].gives.clone()
                } else if let (Some(f), None) = (defs.function(*pos, name), &body.default) {
                    if let Some(prop) = defs.fn_prop(f) {
                        self.proof_names.insert(addr(expr));
                        body.expr_props.insert(addr(expr), prop);
                    }
                    self.function_value(body, expr, f, *pos)
                } else if name == "true" || name == "false" {
                    defs.bool_ty()
                } else {
                    let message = match &body.default {
                        Some(params) if params.contains(&name.as_str()) => {
                            format!("a default uses no parameter, and `{name}` is one")
                        }
                        Some(_) => format!("there is no name `{name}` for a default to use"),
                        None => format!(
                            "there is no name `{name}` defined before this{}",
                            body.in_owner()
                        ),
                    };
                    self.errors.push(Error::new(*pos, message));
                    Ty::Unknown
                }
            }
            Expr::Call(call) => self.call(body, call, want),
            Expr::Arith {
                op,
                left,
                right,
                op_pos,
            } => self.arith(body, expr, (*op, left, right, *op_pos), want),
            Expr::List { pos, items } => self.list_literal(body, *pos, items, want),
            Expr::Index { of, index, pos } => self.index(body, of, index, *pos),
            Expr::Slice { of, from, to, pos } => {
                self.piece(body, expr, of, (from.as_deref(), to.as_deref()), *pos)
            }
            Expr::Field { of, name, pos } => {
                let ty = self.field_expr(body, of, name, *pos, want);
                if let Some(Ty::Struct(s, type_args)) = self.types.get(&addr(&**of)).cloned() {
                    let def = &defs.file.structs[s];
                    if let Some(fi) = def.fields.iter().position(|f| f.name == *name)
                        && let Some(raw) =
                            defs.prop_of(&def.fields[fi].ty, &defs.struct_scopes[s], &[])
                    {
                        let mut map = HashMap::new();
                        for f in &def.fields {
                            map.insert(
                                f.name.clone(),
                                Expr::Field {
                                    of: of.clone(),
                                    name: f.name.clone(),
                                    pos: *pos,
                                },
                            );
                        }
                        let mut sol: Vec<Option<Ty>> = type_args.into_iter().map(Some).collect();
                        sol.resize(defs.struct_scopes[s].names.len(), None);
                        let prop =
                            statements::subst_prop_ty(&statements::subst_prop(&raw, &map), &sol);
                        body.expr_props.insert(addr(expr), prop);
                    }
                }
                ty
            }
            Expr::Case { name, pos, payload } => {
                let at = Pos {
                    line: pos.line,
                    col: pos.col + 1,
                };
                self.case(body, None, name, *pos, at, payload.as_deref(), want)
            }
            Expr::Match(m) => self.match_expr(body, m, want),
            // A lambda that reads names, stored in a field.
            Expr::Lambda(l) if defs.env_of(l).is_some_and(|s| !defs.is_call_env(s)) => {
                self.held_lambda(body, l, "stored in a field", true)
            }
            Expr::Lambda(l) => match want {
                Want::Ty(Ty::Fn(items)) => self.lambda(body, l, items, false),
                Want::Ty(Ty::Unknown) => {
                    let unknown = vec![Ty::Unknown; l.params.len() + 1];
                    self.lambda(body, l, &unknown, true);
                    Ty::Unknown
                }
                Want::Ty(t) => {
                    let needed = defs.describe(t, body.scope);
                    self.errors.push(Error::new(
                        l.pos,
                        format!("this is a lambda, where {needed} is needed"),
                    ));
                    Ty::Unknown
                }
                Want::Any | Want::Unused | Want::Proof => {
                    self.errors
                        .push(Error::new(l.pos, "a lambda is only passed to a call"));
                    Ty::Unknown
                }
            },
            Expr::Loop(l) => self.loop_expr(body, l),
            Expr::For(f) => self.for_expr(body, f, want),
            Expr::Break { pos } => self.break_expr(body, *pos),
            Expr::Return { value, pos } => {
                self.returning(body, value.as_deref(), *pos);
                Ty::Nothing
            }
            Expr::Tuple { items, .. } => {
                let ty = self.tuple_expr(body, items, want);
                if !items.is_empty()
                    && items
                        .iter()
                        .all(|it| body.expr_props.contains_key(&addr(it)))
                {
                    let props: Vec<statements::Prop> = items
                        .iter()
                        .map(|it| body.expr_props[&addr(it)].clone())
                        .collect();
                    body.expr_props
                        .insert(addr(expr), statements::Prop::Tuple(props));
                }
                ty
            }
        }
    }

    /// Checks the block of an arm of a `match`, or of an `if`, which an
    /// error names as `what`, against what is wanted of the whole or what
    /// the first block gives, which is `first` once known.
    ///
    /// Where nothing says the type yet, a block that ends in a literal does
    /// not decide it: the literal waits in `later` for the type of a block
    /// that follows, which `settle` gives it.
    /// Refuses a type that mentions a runtime array dimension bound inside the
    /// scope starting at `outer` (so it would escape its block). Returns `true`
    /// if an error was reported.
    pub(super) fn check_dyn_dims_escape(
        &mut self,
        body: &Body<'a>,
        outer: usize,
        ty: &Ty,
        pos: Pos,
    ) -> bool {
        let mut vars = Vec::new();
        ty.collect_dyn_vars(&mut vars);
        let mut bad = false;
        for d in vars {
            let root = dyn_dim_root(&d);
            let local = body.names[outer..].iter().any(|(n, _)| n == root);
            let in_outer = body.names[..outer].iter().any(|(n, _)| n == root);
            if local || !in_outer {
                self.errors.push(
                    Error::new(
                        pos,
                        format!(
                            "runtime array dimension `{d}` is bound inside this block and cannot escape it"
                        ),
                    )
                    .with_fix(format!(
                        "bind `{d}` before the block so it stays in scope where the array is used"
                    )),
                );
                bad = true;
            }
        }
        bad
    }

    fn arm<'e>(
        &mut self,
        body: &mut Body<'a>,
        outer: usize,
        arm: &'e Arm,
        want: &Want,
        (first, later, ends): (&mut Option<Ty>, &mut Vec<&'e Expr>, &mut Vec<(usize, Int)>),
        what: &str,
    ) {
        if let (Want::Any, None, Some((Stmt::Expr(tail), rest))) =
            (want, &*first, arm.body.split_last())
            && flexible(tail)
            && !proof::ends_in_exit(&arm.body)
        {
            self.block(body, rest, &Want::Unused);
            later.push(tail);
            return;
        }
        let arm_want = match (want, &*first) {
            (Want::Unused, _) => Want::Unused,
            (Want::Proof, _) => Want::Proof,
            (Want::Ty(t), _) => Want::Ty(t.clone()),
            // A block that gives a range may give another, so only a number
            // written out waits for the type of the first.
            (Want::Any, Some(Ty::Int(_))) if !matches!(arm.body.last(), Some(Stmt::Expr(e)) if flexible(e)) => {
                Want::Any
            }
            (Want::Any, Some(t)) => Want::Ty(t.clone()),
            (Want::Any, None) => Want::Any,
        };
        let end = self.block(body, &arm.body, &arm_want);
        // With no type needed, the blocks that give ranges give the smallest
        // range that holds them all, and each is taken as it.
        if let (Want::Any, End::Value(Ty::Int(g), value), false) =
            (want, &end, proof::ends_in_exit(&arm.body))
        {
            let held = match &*first {
                None => Some(*g),
                Some(Ty::Int(f)) => f.hull(*g),
                Some(_) => None,
            };
            if let Some(h) = held {
                ends.push((addr(*value), *g));
                for (at, int) in ends.iter() {
                    if *int == h {
                        self.widened.remove(at);
                    } else {
                        self.widened.insert(*at, h);
                    }
                }
                *first = Some(Ty::Int(h));
                return;
            }
        }
        if matches!(want, Want::Unused) {
            if let End::Value(gives, value) = &end {
                self.dropped(body, value, gives);
            }
        } else {
            let tail_pos = match &end {
                End::Value(_, value) => value.pos(),
                End::Binding(pos) => *pos,
                End::Empty => arm.end,
            };
            let mut gives = self.arm_gives(body, arm, end, want, first, what);
            if !proof::ends_in_exit(&arm.body) {
                if !gives.unknown() && self.check_dyn_dims_escape(body, outer, &gives, tail_pos) {
                    gives = Ty::Unknown;
                }
                first.get_or_insert(gives);
            }
        }
    }

    /// Gives the blocks that ended in a literal, which waited for a type,
    /// the type of the first block that gave one, or an `i64` when none did.
    fn settle(&mut self, body: &mut Body<'a>, later: Vec<&Expr>, first: &mut Option<Ty>) {
        if later.is_empty() {
            return;
        }
        let ty = first.clone().unwrap_or(Ty::Int(Int::I64));
        for value in later {
            let gives = self.expr(body, value, &Want::Ty(ty.clone()));
            self.expect(body, value, &gives, &ty);
        }
        first.get_or_insert(ty);
    }

    /// Checks an `if`: its condition, which is a `bool`, and its blocks.
    /// Without `else`, it gives `()`, and what its block gives is not read,
    /// unless it is a `Result`, whose failure must not be dropped.
    fn if_expr(&mut self, body: &mut Body<'a>, m: &Match, otherwise: bool, want: &Want) -> Ty {
        self.condition(body, &m.of);
        if m.checked.is_some() {
            self.checkable(body, &m.of);
        }
        let ok_formula = self.if_ok_formula(body, m, otherwise);
        let outer = body.names.len();
        let vars = body.vars.len();
        let proofs = body.proofs.len();
        let known = body.facts.mark();
        let blocks: Vec<&[Stmt]> = m.arms.iter().map(|a| a.body.as_slice()).collect();
        let assigned = self.assigned_vars(body, &blocks);
        let (mut paths, mut excluded) = (Vec::new(), false);
        if !otherwise {
            let arm = &m.arms[0];
            self.assume(body, &m.of, true);
            self.hold_proof(body, m);
            if let End::Value(gives, value) = self.block(body, &arm.body, &Want::Unused) {
                self.dropped(body, value, &gives);
            }
            if proof::ends_in_exit(&arm.body) {
                excluded = true;
            } else {
                paths.push(self.leave_arm(body, &known, &assigned));
            }
            body.truncate_names(outer);
            body.vars.truncate(vars);
            body.proofs.truncate(proofs);
            body.facts.reset(&known);
            // Where the condition is not so, nothing runs.
            self.assume(body, &m.of, false);
            paths.push(self.leave_arm(body, &known, &assigned));
            body.facts.reset(&known);
            self.join(body, outer, paths, &assigned, excluded);
            return Ty::Nothing;
        }
        let mut first = None;
        let mut later = Vec::new();
        let mut ends = Vec::new();
        for (k, arm) in m.arms.iter().enumerate() {
            self.assume(body, &m.of, k == 0);
            if k == 0 {
                self.hold_proof(body, m);
            }
            self.arm(
                body,
                outer,
                arm,
                want,
                (&mut first, &mut later, &mut ends),
                "an `if`",
            );
            if proof::ends_in_exit(&arm.body) {
                excluded = true;
            } else {
                paths.push(self.leave_arm(body, &known, &assigned));
            }
            body.truncate_names(outer);
            body.vars.truncate(vars);
            body.proofs.truncate(proofs);
            body.facts.reset(&known);
        }
        self.settle(body, later, &mut first);
        self.join(body, outer, paths, &assigned, excluded);
        let res_ty = match want {
            Want::Unused => Ty::Nothing,
            Want::Ty(t) if !t.unknown() => t.clone(),
            _ => first.unwrap_or(Ty::Nothing),
        };
        self.record_ok_match(body, m, &res_ty, ok_formula);
        res_ty
    }

    /// Where a `check` held, the name it bound is a proof of what it tested.
    fn hold_proof(&mut self, body: &mut Body<'a>, m: &Match) {
        if let Some((name, _)) = &m.checked {
            body.names.push((name.clone(), Ty::Proof));
            let held = self.held(body, &m.of);
            body.proofs.push((name.clone(), held.clone()));
            body.push_prop(
                name.clone(),
                statements::Prop::Bool {
                    expr: Box::new(m.of.clone()),
                    held: Some(held),
                },
            );
        }
    }

    /// Refuses what `check` is given when the statement names a `mut`, which
    /// holds another value later, or calls a function that carries an effect,
    /// as a proof is erased and says nothing of a value that changes.
    fn checkable(&mut self, body: &Body<'a>, test: &Expr) {
        let mut all = Vec::new();
        walk(test, &mut all);
        for e in all {
            match e {
                Expr::Name { name, pos } if body.vars.contains(name) => {
                    self.errors.push(
                        Error::new(
                            *pos,
                            format!("`check` tests a statement, which names no `mut`, and `{name}` is one"),
                        )
                        .with_fix("bind its value to a name that is not a `mut` first"),
                    );
                }
                Expr::Call(c) => {
                    let carries = c.qualifier.is_none()
                        && self.defs.function(c.name_pos, &c.callee).is_some_and(|f| {
                            !self.defs.file.functions[f].effects.is_empty()
                                || !self.defs.signatures[f].effects.is_empty()
                        });
                    if carries {
                        self.errors.push(
                            Error::new(
                                c.name_pos,
                                format!(
                                    "`check` tests a statement, which carries no effect, and `{}` does",
                                    c.callee
                                ),
                            )
                            .with_fix("call it first and test what it gave"),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    /// Checks `not`, `and`, or `or`, each of whose sides is a `bool`, and
    /// which gives a `bool`.
    fn logic(&mut self, body: &mut Body<'a>, m: &Match) -> Ty {
        let truth = self.defs.bool_ty();
        if matches!(m.form, Form::Not) {
            self.negated.insert(addr(&m.of));
        }
        self.condition(body, &m.of);
        let known = body.facts.mark();
        let blocks: Vec<&[Stmt]> = m.arms.iter().map(|a| a.body.as_slice()).collect();
        let assigned = self.assigned_vars(body, &blocks);
        for (k, arm) in m.arms.iter().enumerate() {
            self.assume(body, &m.of, k == 0);
            if let End::Value(gives, value) = self.block(body, &arm.body, &Want::Ty(truth.clone()))
            {
                self.expect(body, value, &gives, &truth);
            }
            body.facts.reset(&known);
        }
        self.forget(body, &assigned);
        truth
    }

    /// Checks a value that must be a `bool`.
    fn condition(&mut self, body: &mut Body<'a>, value: &Expr) {
        let truth = self.defs.bool_ty();
        let gives = self.expr(body, value, &Want::Ty(truth.clone()));
        self.expect(body, value, &gives, &truth);
    }

    /// Reports a value that a statement gives and nothing uses, when it is not
    /// `()`: a `Result` says that a failure would be dropped.
    fn dropped(&mut self, body: &Body, value: &Expr, gives: &Ty) {
        // A value that cannot be dropped is reported where it is dropped, as
        // ownership says.
        if matches!(gives, Ty::Nothing)
            || self.defs.is_proof_ty(gives)
            || gives.unknown()
            || !ownership::discards(self.defs, body.scope, gives)
        {
            return;
        }
        let described = format!("a `{}`", self.defs.text(gives, body.scope));
        let (message, fix) = if self.defs.is_result(gives) {
            (
                format!(
                    "this gives {described}, which nothing uses, so a failure would be dropped"
                ),
                "write `try` before it, match on it, or write `_ =` before it to throw it away",
            )
        } else {
            (
                format!("this gives {described}, which nothing uses"),
                "bind it to a name, or write `_ =` before it to throw it away",
            )
        };
        self.errors
            .push(Error::new(value.pos(), message).with_fix(fix));
    }

    /// Checks what the block of an arm gives, where the `match` or the `if`
    /// is used as an expression, against what is wanted of it or what the
    /// first block gives, and gives it.
    fn arm_gives(
        &mut self,
        body: &mut Body<'a>,
        arm: &Arm,
        end: End,
        want: &Want,
        first: &Option<Ty>,
        what: &str,
    ) -> Ty {
        let defs = self.defs;
        let needed = match (want, first) {
            (Want::Ty(t), _) => Some(t),
            (_, Some(t)) => Some(t),
            _ => None,
        };
        let describe = |t: &Ty| defs.describe(t, body.scope);
        if proof::ends_in_exit(&arm.body) {
            return Ty::Unknown;
        }
        let (gives, at) = match &end {
            End::Value(gives, value) => (gives.clone(), value.pos()),
            End::Empty => (Ty::Nothing, arm.end),
            End::Binding(pos) => (Ty::Nothing, *pos),
        };
        let Some(needed) = needed else {
            return gives;
        };
        if agrees(needed, &gives) {
            return gives;
        }
        // A number whose type its uses decide is asked to be the type needed.
        use_at(at);
        if flex_pair(needed, &gives) {
            return gives;
        }
        // A range is taken where a wider one is wanted, with nothing written.
        if let (Want::Ty(Ty::Int(n)), Ty::Int(g), End::Value(_, value)) = (want, &gives, &end) {
            self.widened.insert(addr(*value), *n);
            if !n.holds(*g) {
                self.enters(body, value, (*g, *n));
            }
            return gives;
        }
        // A value is wrapped into an enum with a unique matching case.
        if let (Ty::Enum(e, args), End::Value(_, value)) = (needed, &end)
            && self.try_wrap_enum(body, value, &gives, *e, args)
        {
            return needed.clone();
        }
        let gives_what = match (&end, &gives) {
            (End::Empty, _) => "this block is empty, which gives nothing".to_string(),
            (End::Binding(_), _) => {
                "this block ends with a binding or an assignment, which gives nothing".to_string()
            }
            (End::Value(_, Expr::Call(call)), Ty::Nothing) => {
                format!("`{}` returns nothing", call.callee)
            }
            _ => format!("this gives {}", describe(&gives)),
        };
        let message = match want {
            Want::Ty(t) => format!("{gives_what}, where {} is needed", describe(t)),
            _ => format!(
                "{gives_what}, and the first block gives {}, where the blocks of {what} give \
                 the same type",
                describe(needed)
            ),
        };
        self.errors.push(Error::new(at, message));
        gives
    }
}

/// Whether a function is a proof: its result is a statement.
fn is_proof(f: &Function) -> bool {
    f.result.as_ref().is_some_and(|t| t.statement.is_some())
}

impl Checker<'_> {
    /// The types of the parameters and of the result of each lambda that leaves
    /// some out, as the look that was made last gave them: each parameter is the
    /// smallest range that holds what the calls of the lambda pass it, joined
    /// before the lambda is checked, and the result is what the lambda gave.
    fn inferred_items(&self) -> Map<usize, Vec<Ty>> {
        let mut items = Map::default();
        for (&s, gave) in &self.gave {
            let Some((l, held)) = self.defs.env_lambda(s) else {
                continue;
            };
            let mut found = held.clone();
            if let Some(calls) = self.seen.get(&s) {
                for (i, slot) in found[..l.params.len()].iter_mut().enumerate() {
                    if l.types[i].is_some() {
                        continue;
                    }
                    let mut joined = Ty::Unknown;
                    for (_, _, passed) in calls {
                        joined = match (joined, &passed[i]) {
                            (Ty::Unknown, t) => t.clone(),
                            (Ty::Int(a), Ty::Int(b)) => Ty::Int(a.hull(*b).unwrap_or(a)),
                            (kept, _) => kept,
                        };
                    }
                    *slot = joined;
                }
            }
            if let Some(last) = found.last_mut() {
                *last = gave.clone();
            }
            items.insert(s, found);
        }
        items
    }
}

/// Finds the types of the names that a lambda reads and its function defines,
/// as the body of the function gives them, for the signature of a function that
/// gives the lambda, which is made before any body is checked. A function whose
/// signature needs the types of another's is checked after it, as often as there
/// are functions.
/// Infers the types of top-level value bindings that omit `: Type`, iterating
/// to a fixed point so values may depend on other inferred values in any order.
fn settle_top_values(defs: &mut Defs) {
    let untyped: Vec<usize> = (defs.file.functions.iter().enumerate())
        .filter(|(_, f)| f.result.is_none() && crate::parser::value_name(&f.name).is_some())
        .map(|(i, _)| i)
        .collect();
    if untyped.is_empty() {
        return;
    }
    for _ in 0..=untyped.len() {
        let mut found: Map<usize, Ty> = Map::default();
        for &f in &untyped {
            let mut probe = Checker::new(defs, Vec::new());
            probe.probing = true;
            probe.body(Template::Free(f));
            if let Some(ty) = probe.probed_values.remove(&f) {
                found.insert(f, ty);
            }
        }
        let mut changed = false;
        for (f, ty) in found {
            if defs.signatures[f].gives != ty {
                defs.signatures[f].gives = ty;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// Computes proven `(min, max)` integer bounds for every top-level whole-number
/// value function from its declared/inferred range and pure constant initializer
/// expressions, so `arith` can reason about both local and imported `pub`
/// constants without requiring singleton range annotations.
fn settle_top_value_bounds(defs: &mut Defs) {
    let mut cache: Map<usize, Option<(i128, i128)>> = Map::default();
    let mut visiting: Set<usize> = Set::default();
    for f in 0..defs.file.functions.len() {
        if crate::parser::value_name(&defs.file.functions[f].name).is_some()
            && let Some(bounds) = compute_top_value_bounds(defs, f, &mut cache, &mut visiting)
        {
            defs.top_value_bounds.insert(f, bounds);
        }
    }
}

fn compute_top_value_bounds(
    defs: &Defs,
    f: usize,
    cache: &mut Map<usize, Option<(i128, i128)>>,
    visiting: &mut Set<usize>,
) -> Option<(i128, i128)> {
    if let Some(&cached) = cache.get(&f) {
        return cached;
    }
    if !visiting.insert(f) {
        return None;
    }
    let result = (|| {
        let Ty::Int(t) = defs.signatures[f].gives else {
            return None;
        };
        let (ty_lo, ty_hi) = t.ends()?;
        if ty_lo == ty_hi {
            return Some((ty_lo, ty_hi));
        }
        let init = match defs.file.functions[f].body.as_slice() {
            [Stmt::Expr(e)] => Some(e),
            [Stmt::Define { value, .. }, Stmt::Expr(_)] => Some(value),
            _ => None,
        };
        let bounds = match init.and_then(|e| eval_top_value_expr_bounds(defs, e, cache, visiting)) {
            Some((e_lo, e_hi)) if e_lo >= ty_lo && e_hi <= ty_hi => (e_lo, e_hi),
            _ => (ty_lo, ty_hi),
        };
        Some(bounds)
    })();
    visiting.remove(&f);
    cache.insert(f, result);
    result
}

fn eval_top_value_expr_bounds(
    defs: &Defs,
    e: &Expr,
    cache: &mut Map<usize, Option<(i128, i128)>>,
    visiting: &mut Set<usize>,
) -> Option<(i128, i128)> {
    match e {
        Expr::Number {
            magnitude,
            negative,
            ..
        } => {
            let n = i128::try_from(*magnitude).ok()?;
            let v = if *negative { n.checked_neg()? } else { n };
            Some((v, v))
        }
        Expr::Name { name, pos } => {
            let target = defs.top_value_at(*pos, name)?;
            compute_top_value_bounds(defs, target, cache, visiting)
        }
        Expr::Call(call)
            if call.qualifier.is_none()
                && call.args.is_empty()
                && crate::parser::value_name(&call.callee).is_some() =>
        {
            let target = defs.function(call.name_pos, &call.callee)?;
            compute_top_value_bounds(defs, target, cache, visiting)
        }
        Expr::Arith {
            op, left, right, ..
        } => {
            let (a_lo, a_hi) = eval_top_value_expr_bounds(defs, left, cache, visiting)?;
            let (b_lo, b_hi) = eval_top_value_expr_bounds(defs, right, cache, visiting)?;
            match op {
                ArithOp::Add => Some((a_lo.checked_add(b_lo)?, a_hi.checked_add(b_hi)?)),
                ArithOp::Sub => Some((a_lo.checked_sub(b_hi)?, a_hi.checked_sub(b_lo)?)),
                ArithOp::Mul => {
                    let p1 = a_lo.checked_mul(b_lo)?;
                    let p2 = a_lo.checked_mul(b_hi)?;
                    let p3 = a_hi.checked_mul(b_lo)?;
                    let p4 = a_hi.checked_mul(b_hi)?;
                    Some((p1.min(p2).min(p3).min(p4), p1.max(p2).max(p3).max(p4)))
                }
                ArithOp::Div => {
                    if b_lo == b_hi && b_lo != 0 {
                        let q1 = a_lo.checked_div(b_lo)?;
                        let q2 = a_hi.checked_div(b_lo)?;
                        Some((q1.min(q2), q1.max(q2)))
                    } else {
                        None
                    }
                }
                ArithOp::Rem => {
                    if a_lo == a_hi && b_lo == b_hi && b_lo != 0 {
                        let r = a_lo.checked_rem(b_lo)?;
                        Some((r, r))
                    } else {
                        None
                    }
                }
                ArithOp::Pow => None,
            }
        }
        _ => None,
    }
}

fn settle_env_types(defs: &mut Defs) {
    let mut owners: Vec<usize> = Vec::new();
    for (s, owner) in defs.env_owner.iter().enumerate() {
        let Some(f) = *owner else { continue };
        if defs.is_call_env(s) {
            let func = &defs.file.functions[f];
            let scope = &defs.signatures[f].scope;
            let returns_fn_or_implicit = func
                .result
                .as_ref()
                .is_some_and(|t| t.function || defs.implicit_result(t, scope).is_some());
            if !returns_fn_or_implicit {
                continue;
            }
            let params = &func.params;
            let defined = (defs.file.structs[s].fields.iter())
                .any(|field| !params.iter().any(|p| p.name == field.name));
            if defined && !owners.contains(&f) {
                owners.push(f);
            }
            continue;
        }
        let params = &defs.file.functions[f].params;
        let defined = (defs.file.structs[s].fields.iter())
            .any(|field| !params.iter().any(|p| p.name == field.name));
        let inferred = defs
            .env_lambda(s)
            .is_some_and(|(l, _)| leaves_a_type_out(l));
        if (defined || inferred) && !owners.contains(&f) {
            owners.push(f);
        }
    }
    // The types a lambda that leaves some out is given by the calls of it are
    // found a look after the types of what the calls pass, as often again as
    // a call passes what another call gave.
    for round in 0.. {
        let mut found: Map<usize, Vec<Ty>> = Map::default();
        let mut inferred: Map<usize, Vec<Ty>> = Map::default();
        let mut calls: Map<usize, Vec<(Pos, String)>> = Map::default();
        for &f in &owners {
            let mut probe = Checker::new(defs, Vec::new());
            probe.probing = true;
            probe.body(Template::Free(f));
            inferred.extend(probe.inferred_items());
            for (s, seen) in &probe.seen {
                calls.insert(*s, seen.iter().map(|(p, t, _)| (*p, t.clone())).collect());
            }
            found.extend(probe.probed);
        }
        defs.env_calls = calls;
        let same = (found.iter()).all(|(s, types)| defs.env_types.get(s) == Some(types))
            && (inferred.iter())
                .all(|(s, items)| defs.env_lambda(*s).is_some_and(|(_, held)| held == items));
        if same {
            break;
        }
        // Parameters that grow with each look are of calls that pass what other
        // calls of the same lambda give, and have no range that holds them.
        if round >= owners.len() + 8 {
            defs.env_unsettled.extend(inferred.keys().copied());
            break;
        }
        defs.env_types.extend(found);
        for (s, items) in inferred {
            if let Some((_, held)) = defs.env_lambdas[s].as_mut() {
                *held = items;
            }
        }
        for &f in &owners {
            defs.signatures[f] = defs.signature_of(&defs.file.functions[f]);
        }
    }
}

/// The lambda that a struct the parser made for it holds the values of what it
/// reads, and the types its parameters and its result are written with.
type EnvLambda<'a> = Option<(&'a Lambda, Vec<Ty>)>;

/// The lambda that each struct the parser made for one holds the values of what
/// it reads, with the types its parameters and its result are written with.
fn env_lambdas<'a>(defs: &Defs<'a>) -> (Vec<EnvLambda<'a>>, Vec<Option<usize>>) {
    let file = defs.file;
    if !file
        .structs
        .iter()
        .any(|s| s.name.starts_with("env@lambda@") || s.name.starts_with("env@call@"))
    {
        return (
            vec![None; file.structs.len()],
            vec![None; file.structs.len()],
        );
    }
    let mut found: Map<String, (&'a Lambda, usize)> = Map::default();
    for (at, f) in file.functions.iter().enumerate() {
        for stmt in statements(&f.body) {
            let (Stmt::Define { value, .. }
            | Stmt::Destructure { value, .. }
            | Stmt::Assign { value, .. }
            | Stmt::Expr(value)) = stmt;
            let mut all = Vec::new();
            walk(value, &mut all);
            for e in all {
                if let Expr::Lambda(l) = e {
                    found.insert(crate::parser::env_name(l.pos), (l, at));
                    found.insert(crate::parser::call_env_name(l.pos), (l, at));
                }
            }
        }
    }
    let lambdas = (file.structs.iter().enumerate())
        .map(|(i, s)| {
            let (l, _) = *found.get(&s.name)?;
            let scope = &defs.struct_scopes[i];
            let mut items: Vec<Ty> = l
                .types
                .iter()
                .map(|t| t.as_ref().map_or(Ty::Unknown, |t| defs.quietly(t, scope)))
                .collect();
            items.push(
                l.result
                    .as_ref()
                    .map_or(Ty::Unknown, |t| defs.quietly(t, scope)),
            );
            Some((l, items))
        })
        .collect();
    let owners = file
        .structs
        .iter()
        .map(|s| found.get(&s.name).map(|(_, f)| *f))
        .collect();
    (lambdas, owners)
}

/// Whether a type is a function type, which a name bound to a function with a
/// name takes the type of that function in place of.
fn want_any_fn(t: &Ty) -> bool {
    matches!(t, Ty::Fn(_))
}

/// What is said where two values hold different functions where one type is
/// needed.
pub(crate) const WHICH_FUNCTION: &str = "which function this is depends on what the program does when it \
                              runs, and a function value must be known when the program is built";

/// The types a solution settled, and unknown for the others.
fn sol_types(sol: &[Option<Ty>]) -> Vec<Ty> {
    sol.iter()
        .map(|t| t.clone().unwrap_or(Ty::Unknown))
        .collect()
}

/// The expressions a body can end with: the last of it, and the last of each
/// block of an `if` or a `match` that ends it.
fn tails(body: &[Stmt]) -> Vec<&Expr> {
    fn tail<'e>(body: &'e [Stmt], found: &mut Vec<&'e Expr>) {
        match body.last() {
            Some(Stmt::Expr(Expr::Match(m))) => {
                for arm in &m.arms {
                    tail(&arm.body, found);
                }
            }
            Some(Stmt::Expr(e)) => found.push(e),
            _ => {}
        }
    }
    let mut found = Vec::new();
    tail(body, &mut found);
    found
}

/// The functions an expression holds, when they are known from the source.
#[derive(Clone, Debug, PartialEq)]
enum Holds {
    /// A function, as the type whose one value it is.
    Func(Ty),
    /// A struct that holds functions, with the types that stand for them.
    Struct(usize, Vec<Ty>),
}

/// The place that stands, among what a function holds, for the function that
/// its parameter `i` is, which each call settles from the argument.
fn param_slot(i: usize) -> Ty {
    Ty::Param(PARAM_SLOTS + i)
}

/// The parameter a place stands for, if it is one made by `param_slot`.
fn slot_param(t: &Ty) -> Option<usize> {
    match t {
        Ty::Param(p) if *p >= PARAM_SLOTS => Some(p - PARAM_SLOTS),
        _ => None,
    }
}

/// Where the places of `param_slot` begin, above every type parameter.
const PARAM_SLOTS: usize = 1 << 20;

/// Whether a lambda written with `fn` leaves out the type of a parameter or of
/// its result. A block that takes nothing has no `fn` to write them after.
fn leaves_a_type_out(l: &Lambda) -> bool {
    !l.params.is_empty() && (l.types.iter().any(Option::is_none) || l.result.is_none())
}

/// Where a lambda ends an arm of an `if` or a `match` that is given to a name:
/// a choice between lambdas, which is a choice between functions.
fn lambda_choice(value: &Expr) -> Option<Pos> {
    let Expr::Match(m) = value else { return None };
    m.arms.iter().find_map(|arm| match arm.body.last() {
        Some(Stmt::Expr(Expr::Lambda(l))) => Some(l.pos),
        _ => None,
    })
}
