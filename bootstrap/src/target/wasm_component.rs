//! WebAssembly Component Model (`--target wasm_component`):
//!
//! Emits a self-contained WebAssembly Component binary (`\0asm\x0d\x00\x01\x00`)
//! and its matching `.wit` interface description directly from Smith with zero
//! external dependencies.
//!
//! - Unhandled Smith algebraic effects map 1:1 to WIT `import` interfaces.
//! - Public entrypoints (and `main` when present) map to WIT `export` functions.
//! - The embedded core 32-bit Wasm module exports `memory`, `cabi_realloc`
//!   (backed by Smith's linear memory allocator), and Canonical ABI lift/lower
//!   adapters for `string`, `list`, `record`, `variant`, `option`, `result`,
//!   and numeric primitives.
//! - Every emitted component binary passes a built-in structural validator
//!   (`validate_component`) before being returned.

use std::collections::{BTreeMap, BTreeSet};

use super::wasm::{self, CoreForComponent, cabi_realloc_body};
use super::wasm_code::*;
use super::wasm_module::{Body, Export, Signature};
use super::{Named, Part};
use crate::scalar::{self, Bits, FloatBits, Place, Program, Type};

/// WebAssembly Component binary magic + version 13 + layer 1 (`\0asm\x0d\x00\x01\x00`).
pub const COMPONENT_HEADER: [u8; 8] = [0x00, 0x61, 0x73, 0x6D, 0x0D, 0x00, 0x01, 0x00];

/// Maximum number of flat core Wasm parameters before Canonical ABI switches to
/// an indirect linear-memory pointer (`MAX_FLAT_PARAMS = 16`).
pub const MAX_FLAT_PARAMS: usize = 16;

/// Maximum number of flat core Wasm results before Canonical ABI switches to
/// a return pointer (`MAX_FLAT_RESULTS = 1`).
pub const MAX_FLAT_RESULTS: usize = 1;

/// A compiled WebAssembly Component: the self-contained `.wasm` component binary,
/// the generated `.wit` interface text, and the embedded core `.wasm` module
/// (useful for direct runtime inspection and testing).
#[derive(Clone, Debug)]
pub struct CompiledComponent {
    pub bytes: Vec<u8>,
    pub wit: String,
    pub core_bytes: Vec<u8>,
}

/// A WIT / Canonical ABI type corresponding to a Smith type at a component boundary.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum WitType {
    Bool,
    U8,
    S8,
    U16,
    S16,
    U32,
    S32,
    U64,
    S64,
    F32,
    F64,
    Char,
    String,
    List(Box<WitType>),
    Record {
        name: String,
        fields: Vec<(String, WitType)>,
    },
    Variant {
        name: String,
        cases: Vec<(String, Option<WitType>)>,
    },
    Option(Box<WitType>),
    Result {
        ok: Option<Box<WitType>>,
        err: Option<Box<WitType>>,
    },
    /// A Smith bounded integer range (e.g. `0..24` -> `min: 0, max: 23`, widened
    /// to `base` such as `WitType::U8` on export and range-validated on import).
    Range {
        base: Box<WitType>,
        min: i128,
        max: i128,
    },
}

/// A single function on a WIT interface or world export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WitFunc {
    /// Original Smith function name.
    pub smith_name: String,
    /// WIT kebab-case function name.
    pub wit_name: String,
    /// `(wit_kebab_name, WitType)` parameters in order.
    pub params: Vec<(String, WitType)>,
    /// Optional return type (`None` for unit / void).
    pub result: Option<WitType>,
    /// For exported functions: index in `scalar::Program::functions` (or `None`
    /// for the synthesized `<start>` wrapper of `main`).
    /// For imported functions: `System::ComponentImport(idx)` index.
    pub index: usize,
}

/// A WIT `interface` representing one unhandled Smith algebraic effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WitInterface {
    /// Original Smith effect name.
    pub smith_name: String,
    /// WIT kebab-case interface name (e.g. `"ui"`).
    pub wit_name: String,
    /// Operations of the effect in declaration/use order.
    pub funcs: Vec<WitFunc>,
}

/// The complete WIT world & component boundary specification for a Smith program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentSpec {
    /// WIT package name (e.g. `"smith:app"`).
    pub package: String,
    /// WIT world name (e.g. `"app"`).
    pub world: String,
    /// Unhandled user-defined effects mapped 1:1 to WIT `import` interfaces.
    pub imports: Vec<WitInterface>,
    /// Built-in core effects (`console`, `entropy`, `fetch`, `sql`) present in the program.
    pub builtin_imports: Vec<(&'static str, &'static str)>,
    /// Exported entrypoints (`pub fn` and/or `main`).
    pub exports: Vec<WitFunc>,
    /// Whether `main` is exported via the `<start>` wrapper (when no typed `exports`
    /// were collected from `check_component`, i.e. direct `Target::emit(&program)`).
    pub export_start_as_main: bool,
}

/// Converts a Smith identifier (`snake_case` or `PascalCase`) into a valid WIT
/// `kebab-case` identifier.
pub fn to_kebab_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_lower_or_digit = false;
    for ch in name.chars() {
        if ch == '_' || ch == '-' || ch == '.' || ch == ' ' {
            if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
            prev_lower_or_digit = false;
        } else if ch.is_ascii_uppercase() {
            if prev_lower_or_digit && !out.ends_with('-') {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = false;
        } else {
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "item".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Aligns `offset` up to the next multiple of `align` (power of two).
fn align_to(offset: u32, align: u32) -> u32 {
    if align <= 1 {
        offset
    } else {
        (offset + align - 1) & !(align - 1)
    }
}

/// Canonical ABI `join(a, b)` for variant payload flat types.
fn cabi_join(a: Kind, b: Kind) -> Kind {
    match (a, b) {
        (x, y) if x == y => x,
        (Kind::I32, Kind::F32) | (Kind::F32, Kind::I32) => Kind::I32,
        _ => Kind::I64,
    }
}

/// Smith's shared-slot enum layout (`to_scalar/structs_tuples_and_enums.rs`):
/// each scalar type in order of first appearance, with as many slots as the
/// case that needs the most of it.
#[derive(Clone, Debug)]
struct SmithEnumLayout {
    places: Vec<Type>,
    cases: Vec<Vec<usize>>,
}

fn compute_smith_enum_layout(case_payloads: &[Option<&WitType>]) -> SmithEnumLayout {
    let held: Vec<Vec<Type>> = case_payloads
        .iter()
        .map(|opt| match opt {
            Some(ty) => ty.smith_scalars(),
            None => Vec::new(),
        })
        .collect();
    let mut kinds: Vec<(Type, usize)> = Vec::new();
    for scalars in &held {
        let mut counts: Vec<(Type, usize)> = Vec::new();
        for &s in scalars {
            if let Some((_, c)) = counts.iter_mut().find(|(t, _)| *t == s) {
                *c += 1;
            } else {
                counts.push((s, 1));
            }
        }
        for (t, c) in counts {
            if let Some((_, max_c)) = kinds.iter_mut().find(|(k, _)| *k == t) {
                if c > *max_c {
                    *max_c = c;
                }
            } else {
                kinds.push((t, c));
            }
        }
    }
    let mut places = Vec::new();
    for &(t, count) in &kinds {
        for _ in 0..count {
            places.push(t);
        }
    }
    let mut cases = Vec::with_capacity(held.len());
    for scalars in &held {
        let mut used = vec![false; places.len()];
        let mut mapping = Vec::with_capacity(scalars.len());
        for &s in scalars {
            let slot = places
                .iter()
                .enumerate()
                .position(|(i, &p)| p == s && !used[i])
                .expect("enum slot exists");
            used[slot] = true;
            mapping.push(slot);
        }
        cases.push(mapping);
    }
    SmithEnumLayout { places, cases }
}

impl WitType {
    /// Canonical ABI alignment in linear memory (bytes).
    pub fn cabi_align(&self) -> u32 {
        match self {
            WitType::Bool | WitType::U8 | WitType::S8 => 1,
            WitType::U16 | WitType::S16 => 2,
            WitType::U32 | WitType::S32 | WitType::F32 | WitType::Char => 4,
            WitType::U64 | WitType::S64 | WitType::F64 => 8,
            WitType::String | WitType::List(_) => 4,
            WitType::Record { fields, .. } => fields
                .iter()
                .map(|(_, ty)| ty.cabi_align())
                .max()
                .unwrap_or(1),
            WitType::Variant { cases, .. } => {
                let disc_align = Self::disc_size(cases.len());
                let payload_align = cases
                    .iter()
                    .filter_map(|(_, ty)| ty.as_ref().map(WitType::cabi_align))
                    .max()
                    .unwrap_or(1);
                disc_align.max(payload_align)
            }
            WitType::Option(inner) => 1u32.max(inner.cabi_align()),
            WitType::Result { ok, err } => {
                let a = ok.as_deref().map_or(1, WitType::cabi_align);
                let b = err.as_deref().map_or(1, WitType::cabi_align);
                1u32.max(a).max(b)
            }
            WitType::Range { base, .. } => base.cabi_align(),
        }
    }

    /// Canonical ABI size in linear memory (bytes).
    pub fn cabi_size(&self) -> u32 {
        match self {
            WitType::Bool | WitType::U8 | WitType::S8 => 1,
            WitType::U16 | WitType::S16 => 2,
            WitType::U32 | WitType::S32 | WitType::F32 | WitType::Char => 4,
            WitType::U64 | WitType::S64 | WitType::F64 => 8,
            WitType::String | WitType::List(_) => 8,
            WitType::Record { fields, .. } => {
                let mut offset = 0u32;
                let mut max_align = 1u32;
                for (_, ty) in fields {
                    let a = ty.cabi_align();
                    max_align = max_align.max(a);
                    offset = align_to(offset, a) + ty.cabi_size();
                }
                align_to(offset, max_align)
            }
            WitType::Variant { cases, .. } => {
                let (payload_off, total) = Self::variant_mem_layout(cases);
                let _ = payload_off;
                total
            }
            WitType::Option(inner) => {
                let align = self.cabi_align();
                let payload_off = align_to(1, inner.cabi_align());
                align_to(payload_off + inner.cabi_size(), align)
            }
            WitType::Result { ok, err } => {
                let align = self.cabi_align();
                let payload_align = ok
                    .as_deref()
                    .map_or(1, WitType::cabi_align)
                    .max(err.as_deref().map_or(1, WitType::cabi_align));
                let payload_size = ok
                    .as_deref()
                    .map_or(0, WitType::cabi_size)
                    .max(err.as_deref().map_or(0, WitType::cabi_size));
                let payload_off = align_to(1, payload_align);
                align_to(payload_off + payload_size, align)
            }
            WitType::Range { base, .. } => base.cabi_size(),
        }
    }

    fn disc_size(num_cases: usize) -> u32 {
        if num_cases <= 256 {
            1
        } else if num_cases <= 65536 {
            2
        } else {
            4
        }
    }

    fn variant_mem_layout(cases: &[(String, Option<WitType>)]) -> (u32, u32) {
        let disc = Self::disc_size(cases.len());
        let payload_align = cases
            .iter()
            .filter_map(|(_, ty)| ty.as_ref().map(WitType::cabi_align))
            .max()
            .unwrap_or(1);
        let payload_size = cases
            .iter()
            .filter_map(|(_, ty)| ty.as_ref().map(WitType::cabi_size))
            .max()
            .unwrap_or(0);
        let total_align = disc.max(payload_align);
        let payload_off = align_to(disc, payload_align);
        let total_size = align_to(payload_off + payload_size, total_align);
        (payload_off, total_size)
    }

    /// Flat core Wasm value types for this WIT type under the Canonical ABI.
    pub fn cabi_flat_types(&self) -> Vec<Kind> {
        match self {
            WitType::Bool
            | WitType::U8
            | WitType::S8
            | WitType::U16
            | WitType::S16
            | WitType::U32
            | WitType::S32
            | WitType::Char => vec![Kind::I32],
            WitType::U64 | WitType::S64 => vec![Kind::I64],
            WitType::F32 => vec![Kind::F32],
            WitType::F64 => vec![Kind::F64],
            WitType::String | WitType::List(_) => vec![Kind::I32, Kind::I32],
            WitType::Record { fields, .. } => fields
                .iter()
                .flat_map(|(_, ty)| ty.cabi_flat_types())
                .collect(),
            WitType::Variant { cases, .. } => {
                let mut payload: Vec<Kind> = Vec::new();
                for (_, case_ty) in cases {
                    if let Some(ty) = case_ty {
                        let flat = ty.cabi_flat_types();
                        for (i, k) in flat.into_iter().enumerate() {
                            if i < payload.len() {
                                payload[i] = cabi_join(payload[i], k);
                            } else {
                                payload.push(k);
                            }
                        }
                    }
                }
                let mut out = Vec::with_capacity(1 + payload.len());
                out.push(Kind::I32);
                out.extend(payload);
                out
            }
            WitType::Option(inner) => {
                let mut out = vec![Kind::I32];
                out.extend(inner.cabi_flat_types());
                out
            }
            WitType::Result { ok, err } => {
                let mut payload: Vec<Kind> = Vec::new();
                for side in [ok.as_deref(), err.as_deref()].into_iter().flatten() {
                    let flat = side.cabi_flat_types();
                    for (i, k) in flat.into_iter().enumerate() {
                        if i < payload.len() {
                            payload[i] = cabi_join(payload[i], k);
                        } else {
                            payload.push(k);
                        }
                    }
                }
                let mut out = Vec::with_capacity(1 + payload.len());
                out.push(Kind::I32);
                out.extend(payload);
                out
            }
            WitType::Range { base, .. } => base.cabi_flat_types(),
        }
    }

    /// Whether lowering or lifting this type requires linear memory access.
    pub fn needs_memory(&self) -> bool {
        match self {
            WitType::String | WitType::List(_) => true,
            WitType::Record { fields, .. } => fields.iter().any(|(_, t)| t.needs_memory()),
            WitType::Variant { cases, .. } => cases
                .iter()
                .any(|(_, t)| t.as_ref().is_some_and(WitType::needs_memory)),
            WitType::Option(inner) => inner.needs_memory(),
            WitType::Result { ok, err } => {
                ok.as_deref().is_some_and(WitType::needs_memory)
                    || err.as_deref().is_some_and(WitType::needs_memory)
            }
            _ => false,
        }
    }

    /// Whether this type has identical in-memory element layout in Smith and the
    /// Canonical ABI (enabling zero-copy `List[T]` bridging).
    fn same_mem_layout_as_smith(&self) -> bool {
        matches!(
            self,
            WitType::Bool
                | WitType::U8
                | WitType::S8
                | WitType::U16
                | WitType::S16
                | WitType::U32
                | WitType::S32
                | WitType::U64
                | WitType::S64
                | WitType::F32
                | WitType::F64
                | WitType::Char
        )
    }

    /// Smith's scalar IR types for this WIT type.
    pub fn smith_scalars(&self) -> Vec<Type> {
        match self {
            WitType::Bool | WitType::U8 | WitType::S8 => vec![Type::Int(Bits::B8)],
            WitType::U16 | WitType::S16 => vec![Type::Int(Bits::B16)],
            WitType::U32 | WitType::S32 | WitType::Char => vec![Type::Int(Bits::B32)],
            WitType::U64 | WitType::S64 => vec![Type::Int(Bits::B64)],
            WitType::F32 => vec![Type::Float(FloatBits::F32)],
            WitType::F64 => vec![Type::Float(FloatBits::F64)],
            WitType::String => vec![Type::Address, Type::Int(Bits::B64)],
            WitType::List(_) => vec![Type::Address, Type::Int(Bits::B64), Type::Int(Bits::B64)],
            WitType::Record { fields, .. } => fields
                .iter()
                .flat_map(|(_, ty)| ty.smith_scalars())
                .collect(),
            WitType::Variant { cases, .. } => {
                let payloads: Vec<Option<&WitType>> =
                    cases.iter().map(|(_, t)| t.as_ref()).collect();
                let layout = compute_smith_enum_layout(&payloads);
                let mut out = vec![Type::Int(Bits::B8)];
                out.extend(layout.places);
                out
            }
            WitType::Option(inner) => {
                // Smith prelude: `enum Option[T] { some: T, none }`
                let layout = compute_smith_enum_layout(&[Some(inner.as_ref()), None]);
                let mut out = vec![Type::Int(Bits::B8)];
                out.extend(layout.places);
                out
            }
            WitType::Result { ok, err } => {
                // Smith prelude: `enum Result[T, E] { ok: T, err: E }`
                let layout = compute_smith_enum_layout(&[ok.as_deref(), err.as_deref()]);
                let mut out = vec![Type::Int(Bits::B8)];
                out.extend(layout.places);
                out
            }
            WitType::Range { base, .. } => base.smith_scalars(),
        }
    }

    /// Core Wasm `Kind`s for Smith's scalar IR representation of this type.
    pub fn smith_wasm_kinds(&self) -> Vec<Kind> {
        self.smith_scalars().into_iter().map(scalar_kind).collect()
    }

    /// Formats this type in WIT syntax.
    pub fn wit_syntax(&self) -> String {
        match self {
            WitType::Bool => "bool".to_string(),
            WitType::U8 => "u8".to_string(),
            WitType::S8 => "s8".to_string(),
            WitType::U16 => "u16".to_string(),
            WitType::S16 => "s16".to_string(),
            WitType::U32 => "u32".to_string(),
            WitType::S32 => "s32".to_string(),
            WitType::U64 => "u64".to_string(),
            WitType::S64 => "s64".to_string(),
            WitType::F32 => "f32".to_string(),
            WitType::F64 => "f64".to_string(),
            WitType::Char => "char".to_string(),
            WitType::String => "string".to_string(),
            WitType::List(elem) => format!("list<{}>", elem.wit_syntax()),
            WitType::Record { name, .. } | WitType::Variant { name, .. } => to_kebab_case(name),
            WitType::Option(inner) => format!("option<{}>", inner.wit_syntax()),
            WitType::Result { ok, err } => match (ok, err) {
                (Some(o), Some(e)) => format!("result<{}, {}>", o.wit_syntax(), e.wit_syntax()),
                (Some(o), None) => format!("result<{}>", o.wit_syntax()),
                (None, Some(e)) => format!("result<_, {}>", e.wit_syntax()),
                (None, None) => "result".to_string(),
            },
            WitType::Range { base, .. } => base.wit_syntax(),
        }
    }
}

fn scalar_kind(ty: Type) -> Kind {
    match ty {
        Type::Int(Bits::B64) => Kind::I64,
        Type::Float(FloatBits::F32) => Kind::F32,
        Type::Float(FloatBits::F64) => Kind::F64,
        _ => Kind::I32,
    }
}

impl WitFunc {
    /// Core Wasm signature of this function under the Canonical ABI when exported
    /// (`canon lift`).
    pub fn cabi_export_signature(&self) -> Signature {
        let flat_params: Vec<Kind> = self
            .params
            .iter()
            .flat_map(|(_, ty)| ty.cabi_flat_types())
            .collect();
        let params = if flat_params.len() > MAX_FLAT_PARAMS {
            vec![Kind::I32]
        } else {
            flat_params
        };
        let flat_results: Vec<Kind> = self
            .result
            .as_ref()
            .map(WitType::cabi_flat_types)
            .unwrap_or_default();
        let results = if flat_results.len() > MAX_FLAT_RESULTS {
            vec![Kind::I32]
        } else {
            flat_results
        };
        Signature { params, results }
    }

    /// Core Wasm signature of this function under the Canonical ABI when imported
    /// (`canon lower`).
    pub fn cabi_import_signature(&self) -> Signature {
        let flat_params: Vec<Kind> = self
            .params
            .iter()
            .flat_map(|(_, ty)| ty.cabi_flat_types())
            .collect();
        let mut params = if flat_params.len() > MAX_FLAT_PARAMS {
            vec![Kind::I32]
        } else {
            flat_params
        };
        let flat_results: Vec<Kind> = self
            .result
            .as_ref()
            .map(WitType::cabi_flat_types)
            .unwrap_or_default();
        let results = if flat_results.len() > MAX_FLAT_RESULTS {
            params.push(Kind::I32); // trailing retptr
            Vec::new()
        } else {
            flat_results
        };
        Signature { params, results }
    }

    /// Whether `canon lift` or `canon lower` for this function requires `(memory ...)`.
    pub fn needs_memory(&self) -> bool {
        let flat_param_count: usize = self
            .params
            .iter()
            .map(|(_, ty)| ty.cabi_flat_types().len())
            .sum();
        let flat_result_count: usize = self
            .result
            .as_ref()
            .map_or(0, |ty| ty.cabi_flat_types().len());
        flat_param_count > MAX_FLAT_PARAMS
            || flat_result_count > MAX_FLAT_RESULTS
            || self.params.iter().any(|(_, ty)| ty.needs_memory())
            || self.result.as_ref().is_some_and(WitType::needs_memory)
    }

    /// Whether `canon lift` (export) needs `(realloc ...)`: true when any parameter
    /// contains a `string` or `list` or when params are passed indirectly.
    pub fn lift_needs_realloc(&self) -> bool {
        let flat_param_count: usize = self
            .params
            .iter()
            .map(|(_, ty)| ty.cabi_flat_types().len())
            .sum();
        flat_param_count > MAX_FLAT_PARAMS || self.params.iter().any(|(_, ty)| ty.needs_memory())
    }

    /// Whether `canon lower` (import) needs `(realloc ...)`: true when the result
    /// contains a `string` or `list`.
    pub fn lower_needs_realloc(&self) -> bool {
        self.result.as_ref().is_some_and(WitType::needs_memory)
    }

    /// Required static return-area size in bytes for this function (0 if flat result <= 1).
    pub fn ret_area_bytes(&self) -> u32 {
        match &self.result {
            Some(ty) if ty.cabi_flat_types().len() > MAX_FLAT_RESULTS => ty.cabi_size(),
            _ => 0,
        }
    }
}

/// Builds a default `ComponentSpec` from a standalone `scalar::Program`
/// (used when `Target::WasmComponent::emit(program)` or `Target::beside(program)`
/// is invoked directly without `check_component`).
pub fn default_spec(program: &Program) -> ComponentSpec {
    let builtin_imports = wasm::imports(program);
    ComponentSpec {
        package: "smith:app".to_string(),
        world: "app".to_string(),
        imports: Vec::new(),
        builtin_imports,
        exports: vec![WitFunc {
            smith_name: "main".to_string(),
            wit_name: "main".to_string(),
            params: Vec::new(),
            result: None,
            index: program.main,
        }],
        export_start_as_main: true,
    }
}

// ============================================================================
// WIT Generator
// ============================================================================

/// Generates the `.wit` interface description for a standalone `scalar::Program`.
pub fn wit(program: &Program) -> String {
    wit_from_spec(&default_spec(program))
}

/// Generates the `.wit` interface description for a `ComponentSpec`.
pub fn wit_from_spec(spec: &ComponentSpec) -> String {
    let mut out = String::new();
    out.push_str(&format!("package {};\n", spec.package));

    // Collect named record/variant definitions referenced in each interface and in the world.
    for iface in &spec.imports {
        out.push('\n');
        out.push_str(&format!("interface {} {{\n", iface.wit_name));
        let mut named = Vec::new();
        let mut seen = BTreeSet::new();
        for f in &iface.funcs {
            for (_, ty) in &f.params {
                collect_named_types(ty, &mut seen, &mut named);
            }
            if let Some(r) = &f.result {
                collect_named_types(r, &mut seen, &mut named);
            }
        }
        for decl in &named {
            write_named_type_decl(&mut out, decl, "  ");
        }
        for f in &iface.funcs {
            write_wit_func(&mut out, f, "  ");
        }
        out.push_str("}\n");
    }

    // Built-in core effects (console, entropy, fetch, sql, telemetry) when present.
    let mut builtin_groups: BTreeMap<&'static str, Vec<&'static str>> = BTreeMap::new();
    for &(eff, op) in &spec.builtin_imports {
        builtin_groups.entry(eff).or_default().push(op);
    }
    for (eff, ops) in &builtin_groups {
        out.push('\n');
        out.push_str(&format!("interface {eff} {{\n"));
        for &op in ops {
            match (*eff, op) {
                ("console", "print") => {
                    out.push_str("  print: func(stream: u32, text: u32, len: u32);\n");
                }
                ("console", "read") => {
                    out.push_str("  read: func(ptr: u32, len: u32) -> s32;\n");
                }
                ("entropy", "fill") => {
                    out.push_str("  fill: func(ptr: u32, len: u32) -> s32;\n");
                }
                ("fetch", "send") => {
                    out.push_str("  send: func(ptr: u32, len: u32) -> s32;\n");
                }
                ("fetch", "take") => {
                    out.push_str("  take: func(ptr: u32);\n");
                }
                ("sql", "send") => {
                    out.push_str("  send: func(ptr: u32, len: u32) -> s32;\n");
                }
                ("sql", "take") => {
                    out.push_str("  take: func(ptr: u32, len: u32);\n");
                }
                ("telemetry", "emit") => {
                    out.push_str("  emit: func(ptr: u32, len: u32);\n");
                }
                ("telemetry", "span_enter") => {
                    out.push_str("  span-enter: func(ptr: u32, len: u32) -> s32;\n");
                }
                ("telemetry", "span_exit") => {
                    out.push_str("  span-exit: func(span-id: u32);\n");
                }
                _ => {
                    out.push_str(&format!("  {op}: func();\n"));
                }
            }
        }
        out.push_str("}\n");
    }

    // World definition.
    out.push('\n');
    out.push_str(&format!("world {} {{\n", spec.world));
    let mut world_named = Vec::new();
    let mut world_seen = BTreeSet::new();
    for f in &spec.exports {
        for (_, ty) in &f.params {
            collect_named_types(ty, &mut world_seen, &mut world_named);
        }
        if let Some(r) = &f.result {
            collect_named_types(r, &mut world_seen, &mut world_named);
        }
    }
    for decl in &world_named {
        write_named_type_decl(&mut out, decl, "  ");
    }
    for iface in &spec.imports {
        out.push_str(&format!("  import {};\n", iface.wit_name));
    }
    for eff in builtin_groups.keys() {
        out.push_str(&format!("  import {eff};\n"));
    }
    for f in &spec.exports {
        out.push_str("  export ");
        write_wit_func_inline(&mut out, f);
        out.push_str(";\n");
    }
    out.push_str("}\n");
    out
}

fn collect_named_types(ty: &WitType, seen: &mut BTreeSet<String>, out: &mut Vec<WitType>) {
    match ty {
        WitType::List(elem) | WitType::Option(elem) => collect_named_types(elem, seen, out),
        WitType::Result { ok, err } => {
            if let Some(o) = ok {
                collect_named_types(o, seen, out);
            }
            if let Some(e) = err {
                collect_named_types(e, seen, out);
            }
        }
        WitType::Record { name, fields } => {
            for (_, fty) in fields {
                collect_named_types(fty, seen, out);
            }
            let key = to_kebab_case(name);
            if seen.insert(key) {
                out.push(ty.clone());
            }
        }
        WitType::Variant { name, cases } => {
            for (_, cty) in cases {
                if let Some(t) = cty {
                    collect_named_types(t, seen, out);
                }
            }
            let key = to_kebab_case(name);
            if seen.insert(key) {
                out.push(ty.clone());
            }
        }
        _ => {}
    }
}

fn write_named_type_decl(out: &mut String, ty: &WitType, indent: &str) {
    match ty {
        WitType::Record { name, fields } => {
            out.push_str(&format!("{indent}record {} {{\n", to_kebab_case(name)));
            for (fname, fty) in fields {
                out.push_str(&format!(
                    "{indent}  {}: {},\n",
                    to_kebab_case(fname),
                    fty.wit_syntax()
                ));
            }
            out.push_str(&format!("{indent}}}\n"));
        }
        WitType::Variant { name, cases } => {
            out.push_str(&format!("{indent}variant {} {{\n", to_kebab_case(name)));
            for (cname, cty) in cases {
                match cty {
                    Some(t) => out.push_str(&format!(
                        "{indent}  {}({}),\n",
                        to_kebab_case(cname),
                        t.wit_syntax()
                    )),
                    None => out.push_str(&format!("{indent}  {},\n", to_kebab_case(cname))),
                }
            }
            out.push_str(&format!("{indent}}}\n"));
        }
        _ => {}
    }
}

fn write_wit_func(out: &mut String, f: &WitFunc, indent: &str) {
    out.push_str(indent);
    write_wit_func_inline(out, f);
    out.push_str(";\n");
}

fn write_wit_func_inline(out: &mut String, f: &WitFunc) {
    out.push_str(&format!("{}: func(", f.wit_name));
    for (i, (pname, pty)) in f.params.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&format!("{}: {}", to_kebab_case(pname), pty.wit_syntax()));
    }
    out.push(')');
    if let Some(res) = &f.result {
        out.push_str(&format!(" -> {}", res.wit_syntax()));
    }
}

// ============================================================================
// Canonical ABI Core Adapter Codegen
// ============================================================================

/// Helper for emitting Wasm bytecode in Canonical ABI adapter and bridge functions.
struct AbiEmitter {
    code: Code,
    param_count: u32,
    extra_locals: Vec<Kind>,
    allocate_fn: u32,
}

impl AbiEmitter {
    fn new(param_count: u32, allocate_fn: u32) -> Self {
        Self {
            code: Code::default(),
            param_count,
            extra_locals: Vec::new(),
            allocate_fn,
        }
    }

    fn alloc_local(&mut self, kind: Kind) -> u32 {
        let idx = self.param_count + self.extra_locals.len() as u32;
        self.extra_locals.push(kind);
        idx
    }

    fn finish(mut self) -> Body {
        self.code.op(END);
        // Group consecutive locals of the same kind into runs.
        let mut runs: Vec<(u32, Kind)> = Vec::new();
        for k in self.extra_locals {
            if let Some((count, last)) = runs.last_mut()
                && *last == k
            {
                *count += 1;
            } else {
                runs.push((1, k));
            }
        }
        Body {
            locals: runs,
            code: self.code.bytes,
            places: Vec::new(),
        }
    }

    /// Emits a zero value for `kind` onto the Wasm stack.
    fn push_zero(&mut self, kind: Kind) {
        match kind {
            Kind::I32 => self.code.i32_const(0),
            Kind::I64 => self.code.i64_const(0),
            Kind::F32 => self.code.f32_const(0),
            Kind::F64 => self.code.f64_const(0),
        }
    }

    /// Coerces a joined Canonical ABI flat local `src_local` (of `joined_kind`)
    /// back into `target_kind` (used when unpacking a variant/result case).
    fn unjoin_flat(&mut self, src_local: u32, joined_kind: Kind, target_kind: Kind) -> u32 {
        if joined_kind == target_kind {
            return src_local;
        }
        let dst = self.alloc_local(target_kind);
        self.code.local_get(src_local);
        match (joined_kind, target_kind) {
            (Kind::I64, Kind::I32) => self.code.op(I32_WRAP_I64),
            (Kind::I64, Kind::F32) => {
                self.code.op(I32_WRAP_I64);
                self.code.op(F32_REINTERPRET_I32);
            }
            (Kind::I64, Kind::F64) => self.code.op(F64_REINTERPRET_I64),
            (Kind::I32, Kind::F32) => self.code.op(F32_REINTERPRET_I32),
            _ => unreachable!("invalid Canonical ABI unjoin {joined_kind:?} -> {target_kind:?}"),
        }
        self.code.local_set(dst);
        dst
    }

    /// Coerces a case's flat local `src_local` (of `src_kind`) into the joined
    /// Canonical ABI flat local `dst_local` (of `joined_kind`).
    fn join_flat_into(
        &mut self,
        src_local: u32,
        src_kind: Kind,
        dst_local: u32,
        joined_kind: Kind,
    ) {
        self.code.local_get(src_local);
        match (src_kind, joined_kind) {
            (a, b) if a == b => {}
            (Kind::I32, Kind::I64) => self.code.op(I64_EXTEND_I32_U),
            (Kind::F32, Kind::I32) => self.code.op(I32_REINTERPRET_F32),
            (Kind::F32, Kind::I64) => {
                self.code.op(I32_REINTERPRET_F32);
                self.code.op(I64_EXTEND_I32_U);
            }
            (Kind::F64, Kind::I64) => self.code.op(I64_REINTERPRET_F64),
            _ => unreachable!("invalid Canonical ABI join {src_kind:?} -> {joined_kind:?}"),
        }
        self.code.local_set(dst_local);
    }

    /// Converts Canonical ABI flat locals into Smith scalar locals.
    fn cabi_flat_to_smith(&mut self, ty: &WitType, cabi: &[u32]) -> Vec<u32> {
        match ty {
            WitType::Bool => {
                let dst = self.alloc_local(Kind::I32);
                self.code.local_get(cabi[0]);
                self.code.i32_const(0);
                self.code.op(I32_NE);
                self.code.local_set(dst);
                vec![dst]
            }
            WitType::U8 | WitType::S8 => {
                let dst = self.alloc_local(Kind::I32);
                self.code.local_get(cabi[0]);
                self.code.i32_const(0xFF);
                self.code.op(I32_AND);
                self.code.local_set(dst);
                vec![dst]
            }
            WitType::U16 | WitType::S16 => {
                let dst = self.alloc_local(Kind::I32);
                self.code.local_get(cabi[0]);
                self.code.i32_const(0xFFFF);
                self.code.op(I32_AND);
                self.code.local_set(dst);
                vec![dst]
            }
            WitType::U32
            | WitType::S32
            | WitType::Char
            | WitType::U64
            | WitType::S64
            | WitType::F32
            | WitType::F64 => vec![cabi[0]],
            WitType::String => {
                let len64 = self.alloc_local(Kind::I64);
                self.code.local_get(cabi[1]);
                self.code.op(I64_EXTEND_I32_U);
                self.code.local_set(len64);
                vec![cabi[0], len64]
            }
            WitType::List(elem) => {
                let src_ptr = cabi[0];
                let len32 = cabi[1];
                let len64 = self.alloc_local(Kind::I64);
                self.code.local_get(len32);
                self.code.op(I64_EXTEND_I32_U);
                self.code.local_set(len64);
                if elem.same_mem_layout_as_smith() {
                    // Zero-copy: Smith List[T] is (ptr, len, cap=0).
                    let cap64 = self.alloc_local(Kind::I64);
                    self.code.i64_const(0);
                    self.code.local_set(cap64);
                    vec![src_ptr, len64, cap64]
                } else {
                    // Allocate Smith-layout buffer and convert element-by-element.
                    let elem_scalars = elem.smith_scalars();
                    let (_, smith_stride) = scalar::element(&elem_scalars);
                    let cabi_stride = align_to(elem.cabi_size(), elem.cabi_align());
                    let dst_ptr = self.alloc_local(Kind::I32);
                    self.code.local_get(len64);
                    self.code.i64_const(smith_stride as i64);
                    self.code.op(I64_MUL);
                    self.code.call(self.allocate_fn);
                    self.code.local_set(dst_ptr);

                    let idx = self.alloc_local(Kind::I32);
                    let cur_src = self.alloc_local(Kind::I32);
                    let cur_dst = self.alloc_local(Kind::I32);
                    self.code.i32_const(0);
                    self.code.local_set(idx);
                    self.code.open(BLOCK);
                    self.code.open(LOOP);
                    self.code.local_get(idx);
                    self.code.local_get(len32);
                    self.code.op(I32_GE_U);
                    self.code.br_if(1);

                    // cur_src = src_ptr + idx * cabi_stride
                    self.code.local_get(src_ptr);
                    self.code.local_get(idx);
                    self.code.i32_const(cabi_stride as i32);
                    self.code.op(I32_MUL);
                    self.code.op(I32_ADD);
                    self.code.local_set(cur_src);

                    // cur_dst = dst_ptr + idx * smith_stride
                    self.code.local_get(dst_ptr);
                    self.code.local_get(idx);
                    self.code.i32_const(smith_stride as i32);
                    self.code.op(I32_MUL);
                    self.code.op(I32_ADD);
                    self.code.local_set(cur_dst);

                    let elem_smith = self.cabi_mem_to_smith(elem, cur_src, 0);
                    self.smith_store_to_mem(elem, cur_dst, &elem_smith);

                    self.code.local_get(idx);
                    self.code.i32_const(1);
                    self.code.op(I32_ADD);
                    self.code.local_set(idx);
                    self.code.br(0);
                    self.code.op(END); // loop
                    self.code.op(END); // block

                    vec![dst_ptr, len64, len64]
                }
            }
            WitType::Record { fields, .. } => {
                let mut out = Vec::new();
                let mut at = 0;
                for (_, fty) in fields {
                    let n = fty.cabi_flat_types().len();
                    out.extend(self.cabi_flat_to_smith(fty, &cabi[at..at + n]));
                    at += n;
                }
                out
            }
            WitType::Option(inner) => {
                // Canonical ABI: 0 = none, 1 = some(T)
                // Smith prelude: 0 = some(T), 1 = none
                let layout = compute_smith_enum_layout(&[Some(inner.as_ref()), None]);
                let smith_tag = self.alloc_local(Kind::I32);
                self.code.local_get(cabi[0]);
                self.code.op(I32_EQZ); // 1 if none, 0 if some
                self.code.local_set(smith_tag);

                let places: Vec<u32> = layout
                    .places
                    .iter()
                    .map(|&t| {
                        let k = scalar_kind(t);
                        let l = self.alloc_local(k);
                        self.push_zero(k);
                        self.code.local_set(l);
                        l
                    })
                    .collect();

                self.code.local_get(cabi[0]);
                self.code.open(IF);
                let inner_smith = self.cabi_flat_to_smith(inner, &cabi[1..]);
                for (&val, &slot) in inner_smith.iter().zip(&layout.cases[0]) {
                    self.code.local_get(val);
                    self.code.local_set(places[slot]);
                }
                self.code.op(END);

                let mut out = Vec::with_capacity(1 + places.len());
                out.push(smith_tag);
                out.extend(places);
                out
            }
            WitType::Result { ok, err } => {
                let case_types: Vec<Option<&WitType>> = vec![ok.as_deref(), err.as_deref()];
                self.cabi_flat_variant_to_smith(&case_types, cabi)
            }
            WitType::Variant { cases, .. } => {
                let case_types: Vec<Option<&WitType>> =
                    cases.iter().map(|(_, t)| t.as_ref()).collect();
                self.cabi_flat_variant_to_smith(&case_types, cabi)
            }
            WitType::Range { base, min, max } => {
                let out = self.cabi_flat_to_smith(base, cabi);
                self.emit_range_check(base, out[0], *min, *max);
                out
            }
        }
    }

    /// Validates that a host-provided integer in `local` lies within `[min, max]`
    /// (inclusive) for a Smith range type, trapping with `unreachable` otherwise.
    fn emit_range_check(&mut self, base: &WitType, local: u32, min: i128, max: i128) {
        match base {
            WitType::U8 => {
                if min > 0 {
                    self.code.local_get(local);
                    self.code.i32_const(min as i32);
                    self.code.op(I32_LT_U);
                    self.code.open(IF);
                    self.code.op(UNREACHABLE);
                    self.code.op(END);
                }
                if max < u8::MAX as i128 {
                    self.code.local_get(local);
                    self.code.i32_const(max as i32);
                    self.code.op(I32_GT_U);
                    self.code.open(IF);
                    self.code.op(UNREACHABLE);
                    self.code.op(END);
                }
            }
            WitType::U16 => {
                if min > 0 {
                    self.code.local_get(local);
                    self.code.i32_const(min as i32);
                    self.code.op(I32_LT_U);
                    self.code.open(IF);
                    self.code.op(UNREACHABLE);
                    self.code.op(END);
                }
                if max < u16::MAX as i128 {
                    self.code.local_get(local);
                    self.code.i32_const(max as i32);
                    self.code.op(I32_GT_U);
                    self.code.open(IF);
                    self.code.op(UNREACHABLE);
                    self.code.op(END);
                }
            }
            WitType::U32 => {
                if min > 0 {
                    self.code.local_get(local);
                    self.code.i32_const(min as u32 as i32);
                    self.code.op(I32_LT_U);
                    self.code.open(IF);
                    self.code.op(UNREACHABLE);
                    self.code.op(END);
                }
                if max < u32::MAX as i128 {
                    self.code.local_get(local);
                    self.code.i32_const(max as u32 as i32);
                    self.code.op(I32_GT_U);
                    self.code.open(IF);
                    self.code.op(UNREACHABLE);
                    self.code.op(END);
                }
            }
            WitType::U64 => {
                if min > 0 {
                    self.code.local_get(local);
                    self.code.i64_const(min as u64 as i64);
                    self.code.op(I64_LT_U);
                    self.code.open(IF);
                    self.code.op(UNREACHABLE);
                    self.code.op(END);
                }
                if max < u64::MAX as i128 {
                    self.code.local_get(local);
                    self.code.i64_const(max as u64 as i64);
                    self.code.op(I64_GT_U);
                    self.code.open(IF);
                    self.code.op(UNREACHABLE);
                    self.code.op(END);
                }
            }
            WitType::S8 | WitType::S16 | WitType::S32 => {
                let signed_val = match base {
                    WitType::S8 => {
                        let s = self.alloc_local(Kind::I32);
                        self.code.local_get(local);
                        self.code.i32_const(24);
                        self.code.op(I32_SHL);
                        self.code.i32_const(24);
                        self.code.op(I32_SHR_S);
                        self.code.local_set(s);
                        s
                    }
                    WitType::S16 => {
                        let s = self.alloc_local(Kind::I32);
                        self.code.local_get(local);
                        self.code.i32_const(16);
                        self.code.op(I32_SHL);
                        self.code.i32_const(16);
                        self.code.op(I32_SHR_S);
                        self.code.local_set(s);
                        s
                    }
                    _ => local,
                };
                self.code.local_get(signed_val);
                self.code.i32_const(min as i32);
                self.code.op(I32_LT_S);
                self.code.open(IF);
                self.code.op(UNREACHABLE);
                self.code.op(END);
                self.code.local_get(signed_val);
                self.code.i32_const(max as i32);
                self.code.op(I32_GT_S);
                self.code.open(IF);
                self.code.op(UNREACHABLE);
                self.code.op(END);
            }
            WitType::S64 => {
                self.code.local_get(local);
                self.code.i64_const(min as i64);
                self.code.op(I64_LT_S);
                self.code.open(IF);
                self.code.op(UNREACHABLE);
                self.code.op(END);
                self.code.local_get(local);
                self.code.i64_const(max as i64);
                self.code.op(I64_GT_S);
                self.code.open(IF);
                self.code.op(UNREACHABLE);
                self.code.op(END);
            }
            _ => {}
        }
    }

    fn cabi_flat_variant_to_smith(&mut self, cases: &[Option<&WitType>], cabi: &[u32]) -> Vec<u32> {
        let layout = compute_smith_enum_layout(cases);
        let disc = cabi[0];
        let payload_cabi = &cabi[1..];
        // Recompute joined payload kinds.
        let mut joined_kinds: Vec<Kind> = Vec::new();
        for case_ty in cases.iter().flatten() {
            for (i, k) in case_ty.cabi_flat_types().into_iter().enumerate() {
                if i < joined_kinds.len() {
                    joined_kinds[i] = cabi_join(joined_kinds[i], k);
                } else {
                    joined_kinds.push(k);
                }
            }
        }
        let places: Vec<u32> = layout
            .places
            .iter()
            .map(|&t| {
                let k = scalar_kind(t);
                let l = self.alloc_local(k);
                self.push_zero(k);
                self.code.local_set(l);
                l
            })
            .collect();

        for (case_idx, case_ty) in cases.iter().enumerate() {
            if let Some(ty) = case_ty {
                self.code.local_get(disc);
                self.code.i32_const(case_idx as i32);
                self.code.op(I32_EQ);
                self.code.open(IF);
                let case_flat_kinds = ty.cabi_flat_types();
                let unjoined: Vec<u32> = case_flat_kinds
                    .iter()
                    .enumerate()
                    .map(|(i, &k)| self.unjoin_flat(payload_cabi[i], joined_kinds[i], k))
                    .collect();
                let case_smith = self.cabi_flat_to_smith(ty, &unjoined);
                for (&val, &slot) in case_smith.iter().zip(&layout.cases[case_idx]) {
                    self.code.local_get(val);
                    self.code.local_set(places[slot]);
                }
                self.code.op(END);
            }
        }

        let mut out = Vec::with_capacity(1 + places.len());
        out.push(disc);
        out.extend(places);
        out
    }

    /// Converts Smith scalar locals into Canonical ABI flat locals.
    fn smith_to_cabi_flat(&mut self, ty: &WitType, smith: &[u32]) -> Vec<u32> {
        match ty {
            WitType::Bool
            | WitType::U8
            | WitType::S8
            | WitType::U16
            | WitType::S16
            | WitType::U32
            | WitType::S32
            | WitType::Char
            | WitType::U64
            | WitType::S64
            | WitType::F32
            | WitType::F64 => vec![smith[0]],
            WitType::String => {
                let len32 = self.alloc_local(Kind::I32);
                self.code.local_get(smith[1]);
                self.code.op(I32_WRAP_I64);
                self.code.local_set(len32);
                vec![smith[0], len32]
            }
            WitType::List(elem) => {
                let src_ptr = smith[0];
                let len64 = smith[1];
                let len32 = self.alloc_local(Kind::I32);
                self.code.local_get(len64);
                self.code.op(I32_WRAP_I64);
                self.code.local_set(len32);
                if elem.same_mem_layout_as_smith() {
                    vec![src_ptr, len32]
                } else {
                    let elem_scalars = elem.smith_scalars();
                    let (_, smith_stride) = scalar::element(&elem_scalars);
                    let cabi_stride = align_to(elem.cabi_size(), elem.cabi_align());
                    let dst_ptr = self.alloc_local(Kind::I32);
                    self.code.local_get(len64);
                    self.code.i64_const(cabi_stride as i64);
                    self.code.op(I64_MUL);
                    self.code.call(self.allocate_fn);
                    self.code.local_set(dst_ptr);

                    let idx = self.alloc_local(Kind::I32);
                    let cur_src = self.alloc_local(Kind::I32);
                    let cur_dst = self.alloc_local(Kind::I32);
                    self.code.i32_const(0);
                    self.code.local_set(idx);
                    self.code.open(BLOCK);
                    self.code.open(LOOP);
                    self.code.local_get(idx);
                    self.code.local_get(len32);
                    self.code.op(I32_GE_U);
                    self.code.br_if(1);

                    self.code.local_get(src_ptr);
                    self.code.local_get(idx);
                    self.code.i32_const(smith_stride as i32);
                    self.code.op(I32_MUL);
                    self.code.op(I32_ADD);
                    self.code.local_set(cur_src);

                    self.code.local_get(dst_ptr);
                    self.code.local_get(idx);
                    self.code.i32_const(cabi_stride as i32);
                    self.code.op(I32_MUL);
                    self.code.op(I32_ADD);
                    self.code.local_set(cur_dst);

                    let elem_smith = self.smith_load_from_mem(elem, cur_src);
                    self.smith_to_cabi_mem(elem, cur_dst, 0, &elem_smith);

                    self.code.local_get(idx);
                    self.code.i32_const(1);
                    self.code.op(I32_ADD);
                    self.code.local_set(idx);
                    self.code.br(0);
                    self.code.op(END); // loop
                    self.code.op(END); // block

                    vec![dst_ptr, len32]
                }
            }
            WitType::Record { fields, .. } => {
                let mut out = Vec::new();
                let mut at = 0;
                for (_, fty) in fields {
                    let n = fty.smith_scalars().len();
                    out.extend(self.smith_to_cabi_flat(fty, &smith[at..at + n]));
                    at += n;
                }
                out
            }
            WitType::Option(inner) => {
                // Smith: 0 = some(T), 1 = none -> Canonical ABI: 0 = none, 1 = some(T)
                let layout = compute_smith_enum_layout(&[Some(inner.as_ref()), None]);
                let cabi_disc = self.alloc_local(Kind::I32);
                self.code.local_get(smith[0]);
                self.code.op(I32_EQZ); // 1 if some, 0 if none
                self.code.local_set(cabi_disc);

                let inner_flat_kinds = inner.cabi_flat_types();
                let payload: Vec<u32> = inner_flat_kinds
                    .iter()
                    .map(|&k| {
                        let l = self.alloc_local(k);
                        self.push_zero(k);
                        self.code.local_set(l);
                        l
                    })
                    .collect();

                self.code.local_get(cabi_disc);
                self.code.open(IF);
                let inner_smith: Vec<u32> = layout.cases[0]
                    .iter()
                    .map(|&slot| smith[1 + slot])
                    .collect();
                let inner_cabi = self.smith_to_cabi_flat(inner, &inner_smith);
                for (&src, &dst) in inner_cabi.iter().zip(&payload) {
                    self.code.local_get(src);
                    self.code.local_set(dst);
                }
                self.code.op(END);

                let mut out = Vec::with_capacity(1 + payload.len());
                out.push(cabi_disc);
                out.extend(payload);
                out
            }
            WitType::Result { ok, err } => {
                let case_types: Vec<Option<&WitType>> = vec![ok.as_deref(), err.as_deref()];
                self.smith_variant_to_cabi_flat(&case_types, smith)
            }
            WitType::Variant { cases, .. } => {
                let case_types: Vec<Option<&WitType>> =
                    cases.iter().map(|(_, t)| t.as_ref()).collect();
                self.smith_variant_to_cabi_flat(&case_types, smith)
            }
            WitType::Range { base, .. } => self.smith_to_cabi_flat(base, smith),
        }
    }

    fn smith_variant_to_cabi_flat(
        &mut self,
        cases: &[Option<&WitType>],
        smith: &[u32],
    ) -> Vec<u32> {
        let layout = compute_smith_enum_layout(cases);
        let tag = smith[0];
        let mut joined_kinds: Vec<Kind> = Vec::new();
        for case_ty in cases.iter().flatten() {
            for (i, k) in case_ty.cabi_flat_types().into_iter().enumerate() {
                if i < joined_kinds.len() {
                    joined_kinds[i] = cabi_join(joined_kinds[i], k);
                } else {
                    joined_kinds.push(k);
                }
            }
        }
        let payload: Vec<u32> = joined_kinds
            .iter()
            .map(|&k| {
                let l = self.alloc_local(k);
                self.push_zero(k);
                self.code.local_set(l);
                l
            })
            .collect();

        for (case_idx, case_ty) in cases.iter().enumerate() {
            if let Some(ty) = case_ty {
                self.code.local_get(tag);
                self.code.i32_const(case_idx as i32);
                self.code.op(I32_EQ);
                self.code.open(IF);
                let case_smith: Vec<u32> = layout.cases[case_idx]
                    .iter()
                    .map(|&slot| smith[1 + slot])
                    .collect();
                let case_cabi = self.smith_to_cabi_flat(ty, &case_smith);
                let case_kinds = ty.cabi_flat_types();
                for (i, (&src, &src_k)) in case_cabi.iter().zip(&case_kinds).enumerate() {
                    self.join_flat_into(src, src_k, payload[i], joined_kinds[i]);
                }
                self.code.op(END);
            }
        }

        let mut out = Vec::with_capacity(1 + payload.len());
        out.push(tag);
        out.extend(payload);
        out
    }

    /// Loads a Canonical ABI value from `base_ptr + offset` and returns its
    /// Smith scalar locals.
    fn cabi_mem_to_smith(&mut self, ty: &WitType, base_ptr: u32, offset: u32) -> Vec<u32> {
        match ty {
            WitType::Bool => {
                let l = self.alloc_local(Kind::I32);
                self.code.local_get(base_ptr);
                self.code.load_store(I32_LOAD8_U, 0, offset);
                self.code.i32_const(0);
                self.code.op(I32_NE);
                self.code.local_set(l);
                vec![l]
            }
            WitType::U8 | WitType::S8 => {
                let l = self.alloc_local(Kind::I32);
                self.code.local_get(base_ptr);
                self.code.load_store(I32_LOAD8_U, 0, offset);
                self.code.local_set(l);
                vec![l]
            }
            WitType::U16 | WitType::S16 => {
                let l = self.alloc_local(Kind::I32);
                self.code.local_get(base_ptr);
                self.code.load_store(I32_LOAD16_U, 1, offset);
                self.code.local_set(l);
                vec![l]
            }
            WitType::U32 | WitType::S32 | WitType::Char => {
                let l = self.alloc_local(Kind::I32);
                self.code.local_get(base_ptr);
                self.code.load_store(I32_LOAD, 2, offset);
                self.code.local_set(l);
                vec![l]
            }
            WitType::U64 | WitType::S64 => {
                let l = self.alloc_local(Kind::I64);
                self.code.local_get(base_ptr);
                self.code.load_store(I64_LOAD, 3, offset);
                self.code.local_set(l);
                vec![l]
            }
            WitType::F32 => {
                let l = self.alloc_local(Kind::F32);
                self.code.local_get(base_ptr);
                self.code.load_store(F32_LOAD, 2, offset);
                self.code.local_set(l);
                vec![l]
            }
            WitType::F64 => {
                let l = self.alloc_local(Kind::F64);
                self.code.local_get(base_ptr);
                self.code.load_store(F64_LOAD, 3, offset);
                self.code.local_set(l);
                vec![l]
            }
            WitType::String => {
                let ptr = self.alloc_local(Kind::I32);
                let len32 = self.alloc_local(Kind::I32);
                self.code.local_get(base_ptr);
                self.code.load_store(I32_LOAD, 2, offset);
                self.code.local_set(ptr);
                self.code.local_get(base_ptr);
                self.code.load_store(I32_LOAD, 2, offset + 4);
                self.code.local_set(len32);
                self.cabi_flat_to_smith(ty, &[ptr, len32])
            }
            WitType::List(_) => {
                let ptr = self.alloc_local(Kind::I32);
                let len32 = self.alloc_local(Kind::I32);
                self.code.local_get(base_ptr);
                self.code.load_store(I32_LOAD, 2, offset);
                self.code.local_set(ptr);
                self.code.local_get(base_ptr);
                self.code.load_store(I32_LOAD, 2, offset + 4);
                self.code.local_set(len32);
                self.cabi_flat_to_smith(ty, &[ptr, len32])
            }
            WitType::Record { fields, .. } => {
                let mut out = Vec::new();
                let mut field_off = 0u32;
                for (_, fty) in fields {
                    field_off = align_to(field_off, fty.cabi_align());
                    out.extend(self.cabi_mem_to_smith(fty, base_ptr, offset + field_off));
                    field_off += fty.cabi_size();
                }
                out
            }
            WitType::Option(inner) => {
                let layout = compute_smith_enum_layout(&[Some(inner.as_ref()), None]);
                let cabi_disc = self.alloc_local(Kind::I32);
                self.code.local_get(base_ptr);
                self.code.load_store(I32_LOAD8_U, 0, offset);
                self.code.local_set(cabi_disc);

                let smith_tag = self.alloc_local(Kind::I32);
                self.code.local_get(cabi_disc);
                self.code.op(I32_EQZ);
                self.code.local_set(smith_tag);

                let places: Vec<u32> = layout
                    .places
                    .iter()
                    .map(|&t| {
                        let k = scalar_kind(t);
                        let l = self.alloc_local(k);
                        self.push_zero(k);
                        self.code.local_set(l);
                        l
                    })
                    .collect();

                let payload_off = align_to(1, inner.cabi_align());
                self.code.local_get(cabi_disc);
                self.code.open(IF);
                let inner_smith = self.cabi_mem_to_smith(inner, base_ptr, offset + payload_off);
                for (&val, &slot) in inner_smith.iter().zip(&layout.cases[0]) {
                    self.code.local_get(val);
                    self.code.local_set(places[slot]);
                }
                self.code.op(END);

                let mut out = Vec::with_capacity(1 + places.len());
                out.push(smith_tag);
                out.extend(places);
                out
            }
            WitType::Result { ok, err } => {
                let case_types: Vec<Option<&WitType>> = vec![ok.as_deref(), err.as_deref()];
                self.cabi_mem_variant_to_smith(&case_types, base_ptr, offset)
            }
            WitType::Variant { cases, .. } => {
                let case_types: Vec<Option<&WitType>> =
                    cases.iter().map(|(_, t)| t.as_ref()).collect();
                self.cabi_mem_variant_to_smith(&case_types, base_ptr, offset)
            }
            WitType::Range { base, min, max } => {
                let out = self.cabi_mem_to_smith(base, base_ptr, offset);
                self.emit_range_check(base, out[0], *min, *max);
                out
            }
        }
    }

    fn cabi_mem_variant_to_smith(
        &mut self,
        cases: &[Option<&WitType>],
        base_ptr: u32,
        offset: u32,
    ) -> Vec<u32> {
        let layout = compute_smith_enum_layout(cases);
        let disc_size = WitType::disc_size(cases.len());
        let disc = self.alloc_local(Kind::I32);
        self.code.local_get(base_ptr);
        match disc_size {
            1 => self.code.load_store(I32_LOAD8_U, 0, offset),
            2 => self.code.load_store(I32_LOAD16_U, 1, offset),
            _ => self.code.load_store(I32_LOAD, 2, offset),
        }
        self.code.local_set(disc);

        let payload_align = cases
            .iter()
            .filter_map(|t| t.map(WitType::cabi_align))
            .max()
            .unwrap_or(1);
        let payload_off = align_to(disc_size, payload_align);

        let places: Vec<u32> = layout
            .places
            .iter()
            .map(|&t| {
                let k = scalar_kind(t);
                let l = self.alloc_local(k);
                self.push_zero(k);
                self.code.local_set(l);
                l
            })
            .collect();

        for (case_idx, case_ty) in cases.iter().enumerate() {
            if let Some(ty) = case_ty {
                self.code.local_get(disc);
                self.code.i32_const(case_idx as i32);
                self.code.op(I32_EQ);
                self.code.open(IF);
                let case_smith = self.cabi_mem_to_smith(ty, base_ptr, offset + payload_off);
                for (&val, &slot) in case_smith.iter().zip(&layout.cases[case_idx]) {
                    self.code.local_get(val);
                    self.code.local_set(places[slot]);
                }
                self.code.op(END);
            }
        }

        let mut out = Vec::with_capacity(1 + places.len());
        out.push(disc);
        out.extend(places);
        out
    }

    /// Stores Smith scalar locals into Canonical ABI linear memory at `base_ptr + offset`.
    fn smith_to_cabi_mem(&mut self, ty: &WitType, base_ptr: u32, offset: u32, smith: &[u32]) {
        match ty {
            WitType::Bool | WitType::U8 | WitType::S8 => {
                self.code.local_get(base_ptr);
                self.code.local_get(smith[0]);
                self.code.load_store(I32_STORE8, 0, offset);
            }
            WitType::U16 | WitType::S16 => {
                self.code.local_get(base_ptr);
                self.code.local_get(smith[0]);
                self.code.load_store(I32_STORE16, 1, offset);
            }
            WitType::U32 | WitType::S32 | WitType::Char => {
                self.code.local_get(base_ptr);
                self.code.local_get(smith[0]);
                self.code.load_store(I32_STORE, 2, offset);
            }
            WitType::U64 | WitType::S64 => {
                self.code.local_get(base_ptr);
                self.code.local_get(smith[0]);
                self.code.load_store(I64_STORE, 3, offset);
            }
            WitType::F32 => {
                self.code.local_get(base_ptr);
                self.code.local_get(smith[0]);
                self.code.load_store(F32_STORE, 2, offset);
            }
            WitType::F64 => {
                self.code.local_get(base_ptr);
                self.code.local_get(smith[0]);
                self.code.load_store(F64_STORE, 3, offset);
            }
            WitType::String | WitType::List(_) => {
                let flat = self.smith_to_cabi_flat(ty, smith);
                self.code.local_get(base_ptr);
                self.code.local_get(flat[0]);
                self.code.load_store(I32_STORE, 2, offset);
                self.code.local_get(base_ptr);
                self.code.local_get(flat[1]);
                self.code.load_store(I32_STORE, 2, offset + 4);
            }
            WitType::Record { fields, .. } => {
                let mut field_off = 0u32;
                let mut at = 0usize;
                for (_, fty) in fields {
                    field_off = align_to(field_off, fty.cabi_align());
                    let n = fty.smith_scalars().len();
                    self.smith_to_cabi_mem(fty, base_ptr, offset + field_off, &smith[at..at + n]);
                    field_off += fty.cabi_size();
                    at += n;
                }
            }
            WitType::Option(inner) => {
                let layout = compute_smith_enum_layout(&[Some(inner.as_ref()), None]);
                let cabi_disc = self.alloc_local(Kind::I32);
                self.code.local_get(smith[0]);
                self.code.op(I32_EQZ);
                self.code.local_set(cabi_disc);

                self.code.local_get(base_ptr);
                self.code.local_get(cabi_disc);
                self.code.load_store(I32_STORE8, 0, offset);

                let payload_off = align_to(1, inner.cabi_align());
                self.code.local_get(cabi_disc);
                self.code.open(IF);
                let inner_smith: Vec<u32> = layout.cases[0]
                    .iter()
                    .map(|&slot| smith[1 + slot])
                    .collect();
                self.smith_to_cabi_mem(inner, base_ptr, offset + payload_off, &inner_smith);
                self.code.op(END);
            }
            WitType::Result { ok, err } => {
                let case_types: Vec<Option<&WitType>> = vec![ok.as_deref(), err.as_deref()];
                self.smith_variant_to_cabi_mem(&case_types, base_ptr, offset, smith);
            }
            WitType::Variant { cases, .. } => {
                let case_types: Vec<Option<&WitType>> =
                    cases.iter().map(|(_, t)| t.as_ref()).collect();
                self.smith_variant_to_cabi_mem(&case_types, base_ptr, offset, smith);
            }
            WitType::Range { base, .. } => {
                self.smith_to_cabi_mem(base, base_ptr, offset, smith);
            }
        }
    }

    fn smith_variant_to_cabi_mem(
        &mut self,
        cases: &[Option<&WitType>],
        base_ptr: u32,
        offset: u32,
        smith: &[u32],
    ) {
        let layout = compute_smith_enum_layout(cases);
        let disc_size = WitType::disc_size(cases.len());
        let tag = smith[0];
        self.code.local_get(base_ptr);
        self.code.local_get(tag);
        match disc_size {
            1 => self.code.load_store(I32_STORE8, 0, offset),
            2 => self.code.load_store(I32_STORE16, 1, offset),
            _ => self.code.load_store(I32_STORE, 2, offset),
        }
        let payload_align = cases
            .iter()
            .filter_map(|t| t.map(WitType::cabi_align))
            .max()
            .unwrap_or(1);
        let payload_off = align_to(disc_size, payload_align);
        for (case_idx, case_ty) in cases.iter().enumerate() {
            if let Some(ty) = case_ty {
                self.code.local_get(tag);
                self.code.i32_const(case_idx as i32);
                self.code.op(I32_EQ);
                self.code.open(IF);
                let case_smith: Vec<u32> = layout.cases[case_idx]
                    .iter()
                    .map(|&slot| smith[1 + slot])
                    .collect();
                self.smith_to_cabi_mem(ty, base_ptr, offset + payload_off, &case_smith);
                self.code.op(END);
            }
        }
    }

    /// Stores Smith scalar locals into Smith's internal element memory layout at `base_ptr`.
    fn smith_store_to_mem(&mut self, ty: &WitType, base_ptr: u32, smith: &[u32]) {
        let scalars = ty.smith_scalars();
        let (places, _) = scalar::element(&scalars);
        for ((&s_ty, &off), &val) in scalars.iter().zip(&places).zip(smith) {
            let off = off as u32;
            self.code.local_get(base_ptr);
            self.code.local_get(val);
            match s_ty {
                Type::Address => {
                    self.code.op(I64_EXTEND_I32_U);
                    self.code.load_store(I64_STORE, 3, off);
                }
                Type::Int(Bits::B8) => self.code.load_store(I32_STORE8, 0, off),
                Type::Int(Bits::B16) => self.code.load_store(I32_STORE16, 1, off),
                Type::Int(Bits::B32) => self.code.load_store(I32_STORE, 2, off),
                Type::Int(Bits::B64) => self.code.load_store(I64_STORE, 3, off),
                Type::Float(FloatBits::F32) => self.code.load_store(F32_STORE, 2, off),
                Type::Float(FloatBits::F64) => self.code.load_store(F64_STORE, 3, off),
                Type::Vector(_) => unreachable!("wasm_component does not build vectors"),
            }
        }
    }

    /// Loads Smith scalar locals from Smith's internal element memory layout at `base_ptr`.
    fn smith_load_from_mem(&mut self, ty: &WitType, base_ptr: u32) -> Vec<u32> {
        let scalars = ty.smith_scalars();
        let (places, _) = scalar::element(&scalars);
        let mut out = Vec::with_capacity(scalars.len());
        for (&s_ty, &off) in scalars.iter().zip(&places) {
            let off = off as u32;
            let k = scalar_kind(s_ty);
            let l = self.alloc_local(k);
            self.code.local_get(base_ptr);
            match s_ty {
                Type::Address | Type::Int(Bits::B32) => {
                    self.code.load_store(I32_LOAD, 2, off);
                }
                Type::Int(Bits::B8) => self.code.load_store(I32_LOAD8_U, 0, off),
                Type::Int(Bits::B16) => self.code.load_store(I32_LOAD16_U, 1, off),
                Type::Int(Bits::B64) => self.code.load_store(I64_LOAD, 3, off),
                Type::Float(FloatBits::F32) => self.code.load_store(F32_LOAD, 2, off),
                Type::Float(FloatBits::F64) => self.code.load_store(F64_LOAD, 3, off),
                Type::Vector(_) => unreachable!("wasm_component does not build vectors"),
            }
            self.code.local_set(l);
            out.push(l);
        }
        out
    }
}

/// Builds the Canonical ABI core bridge function for a WIT-imported effect operation:
/// called by Smith code with Smith scalar args, converts to Canonical ABI, invokes
/// `core_import_fn`, and converts the Canonical ABI result back to Smith scalars.
fn build_import_bridge(
    func: &WitFunc,
    core_import_fn: u32,
    allocate_fn: u32,
    ret_area: u32,
) -> (Signature, Body) {
    let smith_param_kinds: Vec<Kind> = func
        .params
        .iter()
        .flat_map(|(_, ty)| ty.smith_wasm_kinds())
        .collect();
    let smith_result_kinds: Vec<Kind> = func
        .result
        .as_ref()
        .map(WitType::smith_wasm_kinds)
        .unwrap_or_default();

    let mut em = AbiEmitter::new(smith_param_kinds.len() as u32, allocate_fn);

    // Lower Smith params -> Canonical ABI flat or indirect memory buffer.
    let total_flat_params: usize = func
        .params
        .iter()
        .map(|(_, ty)| ty.cabi_flat_types().len())
        .sum();
    if total_flat_params > MAX_FLAT_PARAMS {
        let mut total_size = 0u32;
        let mut max_align = 1u32;
        for (_, ty) in &func.params {
            max_align = max_align.max(ty.cabi_align());
            total_size = align_to(total_size, ty.cabi_align()) + ty.cabi_size();
        }
        total_size = align_to(total_size, max_align);
        let arg_ptr = em.alloc_local(Kind::I32);
        em.code.i64_const(i64::from(total_size));
        em.code.call(allocate_fn);
        em.code.local_set(arg_ptr);

        let mut at = 0u32;
        let mut off = 0u32;
        for (_, ty) in &func.params {
            off = align_to(off, ty.cabi_align());
            let n = ty.smith_scalars().len() as u32;
            let locals: Vec<u32> = (at..at + n).collect();
            em.smith_to_cabi_mem(ty, arg_ptr, off, &locals);
            off += ty.cabi_size();
            at += n;
        }
        em.code.local_get(arg_ptr);
    } else {
        let mut at = 0u32;
        let mut cabi_arg_locals = Vec::with_capacity(total_flat_params);
        for (_, ty) in &func.params {
            let n = ty.smith_scalars().len() as u32;
            let locals: Vec<u32> = (at..at + n).collect();
            cabi_arg_locals.extend(em.smith_to_cabi_flat(ty, &locals));
            at += n;
        }
        for l in cabi_arg_locals {
            em.code.local_get(l);
        }
    }

    // Handle result: indirect retptr when > 1 flat result, direct otherwise.
    let flat_result_kinds = func
        .result
        .as_ref()
        .map(WitType::cabi_flat_types)
        .unwrap_or_default();
    if flat_result_kinds.len() > MAX_FLAT_RESULTS {
        let ret_ptr = em.alloc_local(Kind::I32);
        em.code.i32_const(ret_area as i32);
        em.code.local_set(ret_ptr);
        em.code.local_get(ret_ptr);
        em.code.call(core_import_fn);
        let res_ty = func.result.as_ref().expect("has result");
        let smith_res = em.cabi_mem_to_smith(res_ty, ret_ptr, 0);
        for l in smith_res {
            em.code.local_get(l);
        }
    } else {
        em.code.call(core_import_fn);
        if let Some(res_ty) = &func.result {
            let cabi_res: Vec<u32> = flat_result_kinds
                .iter()
                .map(|&k| em.alloc_local(k))
                .collect();
            for &l in cabi_res.iter().rev() {
                em.code.local_set(l);
            }
            let smith_res = em.cabi_flat_to_smith(res_ty, &cabi_res);
            for l in smith_res {
                em.code.local_get(l);
            }
        }
    }

    (
        Signature {
            params: smith_param_kinds,
            results: smith_result_kinds,
        },
        em.finish(),
    )
}

/// Builds the Canonical ABI core export adapter for a WIT-exported function:
/// receives Canonical ABI params, lowers to Smith scalars, calls `target_core_fn`,
/// and lifts the result back to Canonical ABI (returning `ret_area` pointer when
/// flat results > 1).
fn build_export_adapter(
    func: &WitFunc,
    target_core_fn: u32,
    allocate_fn: u32,
    ret_area: u32,
) -> (Signature, Body) {
    let sig = func.cabi_export_signature();
    let mut em = AbiEmitter::new(sig.params.len() as u32, allocate_fn);

    let total_flat_params: usize = func
        .params
        .iter()
        .map(|(_, ty)| ty.cabi_flat_types().len())
        .sum();
    let mut smith_arg_locals = Vec::new();
    if total_flat_params > MAX_FLAT_PARAMS {
        let param_ptr = 0u32;
        let mut off = 0u32;
        for (_, ty) in &func.params {
            off = align_to(off, ty.cabi_align());
            smith_arg_locals.extend(em.cabi_mem_to_smith(ty, param_ptr, off));
            off += ty.cabi_size();
        }
    } else {
        let mut at = 0u32;
        for (_, ty) in &func.params {
            let n = ty.cabi_flat_types().len() as u32;
            let locals: Vec<u32> = (at..at + n).collect();
            smith_arg_locals.extend(em.cabi_flat_to_smith(ty, &locals));
            at += n;
        }
    }

    for l in smith_arg_locals {
        em.code.local_get(l);
    }
    em.code.call(target_core_fn);

    if let Some(res_ty) = &func.result {
        let smith_res_kinds = res_ty.smith_wasm_kinds();
        let smith_res: Vec<u32> = smith_res_kinds.iter().map(|&k| em.alloc_local(k)).collect();
        for &l in smith_res.iter().rev() {
            em.code.local_set(l);
        }
        let flat_res_kinds = res_ty.cabi_flat_types();
        if flat_res_kinds.len() > MAX_FLAT_RESULTS {
            let ret_ptr = em.alloc_local(Kind::I32);
            em.code.i32_const(ret_area as i32);
            em.code.local_set(ret_ptr);
            em.smith_to_cabi_mem(res_ty, ret_ptr, 0, &smith_res);
            em.code.local_get(ret_ptr);
        } else {
            let cabi_res = em.smith_to_cabi_flat(res_ty, &smith_res);
            for l in cabi_res {
                em.code.local_get(l);
            }
        }
    }

    (sig, em.finish())
}

// ============================================================================
// Core Module Assembly + Component Binary Encoding
// ============================================================================

/// Emits a self-contained WebAssembly Component binary for a standalone
/// `scalar::Program` (called by `Target::WasmComponent::emit_parts`).
pub fn emit(program: &Program) -> (Vec<u8>, Vec<Part>) {
    let spec = default_spec(program);
    let (compiled, parts) = emit_with_spec_parts(program, &spec);
    (compiled.bytes, parts)
}

/// Emits a full `CompiledComponent` (`.wasm` component binary, `.wit` interface,
/// and embedded core `.wasm` module) for a `scalar::Program` + `ComponentSpec`.
pub fn emit_with_spec(program: &Program, spec: &ComponentSpec) -> CompiledComponent {
    emit_with_spec_parts(program, spec).0
}

/// Emits a `CompiledComponent` and code map `Part`s.
pub fn emit_with_spec_parts(
    program: &Program,
    spec: &ComponentSpec,
) -> (CompiledComponent, Vec<Part>) {
    // 1. Collect all custom component core imports in exact `System::ComponentImport(idx)` order.
    let mut flat_imports: Vec<(&WitInterface, &WitFunc)> = Vec::new();
    for iface in &spec.imports {
        for f in &iface.funcs {
            flat_imports.push((iface, f));
        }
    }
    flat_imports.sort_by_key(|(_, f)| f.index);
    let extra_imports: Vec<(String, String, Signature)> = flat_imports
        .iter()
        .map(|(iface, f)| {
            (
                iface.wit_name.clone(),
                f.wit_name.clone(),
                f.cabi_import_signature(),
            )
        })
        .collect();

    // Compute maximum static return area needed across all imports and exports.
    let max_ret_area = spec
        .exports
        .iter()
        .map(WitFunc::ret_area_bytes)
        .chain(flat_imports.iter().map(|(_, f)| f.ret_area_bytes()))
        .max()
        .unwrap_or(0);

    // 2. Build core Wasm module using `wasm::build_core_for_component`.
    let CoreForComponent {
        mut module,
        first_program_fn,
        component_core_imports,
        allocate_fn,
        start_fn,
        ret_area,
        helper_count,
    } = wasm::build_core_for_component(program, &extra_imports, max_ret_area);

    // Export `cabi_realloc` immediately after `<status>` (at `ends + 4`).
    let cabi_realloc_fn = module.function(
        Signature {
            params: vec![Kind::I32; 4],
            results: vec![Kind::I32],
        },
        cabi_realloc_body(),
    );
    module.export("cabi_realloc", Export::Function(cabi_realloc_fn));

    // Emit import bridge functions at `ends + 5 .. ends + 5 + flat_imports.len()`.
    for (i, (_, f)) in flat_imports.iter().enumerate() {
        let (sig, body) = build_import_bridge(f, component_core_imports[i], allocate_fn, ret_area);
        module.function(sig, body);
    }

    // Emit Canonical ABI export adapters and export them from the core module.
    if spec.export_start_as_main {
        module.export("main", Export::Function(start_fn));
    } else {
        for f in &spec.exports {
            let target_fn = if f.smith_name == "main" && f.params.is_empty() && f.result.is_none() {
                start_fn
            } else {
                first_program_fn + f.index as u32
            };
            let (sig, body) = build_export_adapter(f, target_fn, allocate_fn, ret_area);
            let adapter_idx = module.function(sig, body);
            module.export(&f.wit_name, Export::Function(adapter_idx));
        }
    }

    let (core_wasm, bodies) = module.finish();

    // 3. Wrap the core Wasm module in a self-contained Wasm Component binary.
    let component_wasm = encode_component(&core_wasm, spec, &flat_imports);

    // 4. Validate the emitted component binary structurally before returning.
    if let Err(why) = validate_component(&component_wasm) {
        panic!("the emitted WebAssembly component is not valid: {why}");
    }

    // Build source-map `Part`s for the program functions.
    let pieces = (0..helper_count)
        .map(|k| ["<high_unsigned>", "<high_signed>"][k])
        .chain([
            "<allocate>",
            "<exit>",
            "<start>",
            "<status>",
            "<cabi_realloc>",
        ]);
    let named = (0..program.functions.len())
        .map(Named::Function)
        .chain(pieces.map(Named::Piece));
    let parts = named
        .zip(bodies)
        .map(|(named, body)| Part {
            named: named.clone(),
            address: body.at as u64,
            size: body.size as u64,
            frame: 0,
            at: super::runs(
                &body.places,
                body.at,
                body.at + body.size,
                match &named {
                    Named::Function(k) => Place::of(&program.functions[*k].name),
                    Named::Piece(_) => Place::NONE,
                },
            ),
        })
        .collect();

    let wit = wit_from_spec(spec);
    (
        CompiledComponent {
            bytes: component_wasm,
            wit,
            core_bytes: core_wasm,
        },
        parts,
    )
}

// ============================================================================
// WebAssembly Component Model Binary Encoder (Pure Rust, Zero Dependencies)
// ============================================================================

/// Helper for building a WebAssembly Component Model binary.
struct ComponentWriter {
    bytes: Vec<u8>,
    core_module_count: u32,
    core_instance_count: u32,
    core_func_count: u32,
    core_memory_count: u32,
    core_table_count: u32,
    type_count: u32,
    instance_count: u32,
    func_count: u32,
    type_cache: BTreeMap<Vec<u8>, u32>,
}

impl ComponentWriter {
    fn new() -> Self {
        Self {
            bytes: COMPONENT_HEADER.to_vec(),
            core_module_count: 0,
            core_instance_count: 0,
            core_func_count: 0,
            core_memory_count: 0,
            core_table_count: 0,
            type_count: 0,
            instance_count: 0,
            func_count: 0,
            type_cache: BTreeMap::new(),
        }
    }

    fn write_section(&mut self, id: u8, payload: &[u8]) {
        self.bytes.push(id);
        unsigned(&mut self.bytes, payload.len() as u64);
        self.bytes.extend_from_slice(payload);
    }

    /// Section 1: embed a raw core Wasm module (`core:module`).
    fn core_module(&mut self, core_bytes: &[u8]) -> u32 {
        self.write_section(1, core_bytes);
        let idx = self.core_module_count;
        self.core_module_count += 1;
        idx
    }

    /// Section 7: define a component type (deduplicated by encoded bytes).
    fn define_type(&mut self, encoded: Vec<u8>) -> u32 {
        if let Some(&existing) = self.type_cache.get(&encoded) {
            return existing;
        }
        let mut sec = Vec::with_capacity(1 + encoded.len());
        unsigned(&mut sec, 1);
        sec.extend_from_slice(&encoded);
        self.write_section(7, &sec);
        let idx = self.type_count;
        self.type_count += 1;
        self.type_cache.insert(encoded, idx);
        idx
    }

    /// Encodes a `WitType` as a Component Model `valtype` (inline primitive byte
    /// or `s33` type index for compound types defined in Section 7).
    fn encode_valtype(&mut self, ty: &WitType) -> Vec<u8> {
        match ty {
            WitType::Bool => vec![0x7F],
            WitType::S8 => vec![0x7E],
            WitType::U8 => vec![0x7D],
            WitType::S16 => vec![0x7C],
            WitType::U16 => vec![0x7B],
            WitType::S32 => vec![0x7A],
            WitType::U32 => vec![0x79],
            WitType::S64 => vec![0x78],
            WitType::U64 => vec![0x77],
            WitType::F32 => vec![0x76],
            WitType::F64 => vec![0x75],
            WitType::Char => vec![0x74],
            WitType::String => vec![0x73],
            WitType::Range { base, .. } => self.encode_valtype(base),
            WitType::List(elem) => {
                let inner = self.encode_valtype(elem);
                let mut def = vec![0x70];
                def.extend_from_slice(&inner);
                let idx = self.define_type(def);
                let mut out = Vec::new();
                signed(&mut out, i64::from(idx));
                out
            }
            WitType::Option(elem) => {
                let inner = self.encode_valtype(elem);
                let mut def = vec![0x6B];
                def.extend_from_slice(&inner);
                let idx = self.define_type(def);
                let mut out = Vec::new();
                signed(&mut out, i64::from(idx));
                out
            }
            WitType::Result { ok, err } => {
                let ok_vt = ok.as_deref().map(|t| self.encode_valtype(t));
                let err_vt = err.as_deref().map(|t| self.encode_valtype(t));
                let mut def = vec![0x6A];
                match ok_vt {
                    Some(vt) => {
                        def.push(0x01);
                        def.extend_from_slice(&vt);
                    }
                    None => def.push(0x00),
                }
                match err_vt {
                    Some(vt) => {
                        def.push(0x01);
                        def.extend_from_slice(&vt);
                    }
                    None => def.push(0x00),
                }
                let idx = self.define_type(def);
                let mut out = Vec::new();
                signed(&mut out, i64::from(idx));
                out
            }
            WitType::Record { fields, .. } => {
                let encoded_fields: Vec<(String, Vec<u8>)> = fields
                    .iter()
                    .map(|(name, fty)| (to_kebab_case(name), self.encode_valtype(fty)))
                    .collect();
                let mut def = vec![0x72];
                unsigned(&mut def, encoded_fields.len() as u64);
                for (name, vt) in encoded_fields {
                    write_name(&mut def, &name);
                    def.extend_from_slice(&vt);
                }
                let idx = self.define_type(def);
                let mut out = Vec::new();
                signed(&mut out, i64::from(idx));
                out
            }
            WitType::Variant { cases, .. } => {
                let encoded_cases: Vec<(String, Option<Vec<u8>>)> = cases
                    .iter()
                    .map(|(name, cty)| {
                        (
                            to_kebab_case(name),
                            cty.as_ref().map(|t| self.encode_valtype(t)),
                        )
                    })
                    .collect();
                let mut def = vec![0x71];
                unsigned(&mut def, encoded_cases.len() as u64);
                for (name, vt) in encoded_cases {
                    write_name(&mut def, &name);
                    match vt {
                        Some(v) => {
                            def.push(0x01);
                            def.extend_from_slice(&v);
                        }
                        None => def.push(0x00),
                    }
                    def.push(0x00); // no refines
                }
                let idx = self.define_type(def);
                let mut out = Vec::new();
                signed(&mut out, i64::from(idx));
                out
            }
        }
    }

    /// Defines a Component Model function type (`0x40`) and returns its `typeidx`.
    fn define_func_type(&mut self, params: &[(String, WitType)], result: Option<&WitType>) -> u32 {
        let encoded_params: Vec<(String, Vec<u8>)> = params
            .iter()
            .map(|(name, ty)| (to_kebab_case(name), self.encode_valtype(ty)))
            .collect();
        let encoded_result = result.map(|r| self.encode_valtype(r));
        let mut def = vec![0x40];
        unsigned(&mut def, encoded_params.len() as u64);
        for (name, vt) in encoded_params {
            write_name(&mut def, &name);
            def.extend_from_slice(&vt);
        }
        match encoded_result {
            Some(vt) => {
                def.push(0x00); // single anonymous result
                def.extend_from_slice(&vt);
            }
            None => {
                def.push(0x01); // result list
                def.push(0x00); // length 0 (void)
            }
        }
        self.define_type(def)
    }

    /// Defines a Component Model instance type (`0x42`) containing exported functions
    /// for an imported WIT interface, and returns its `typeidx`.
    fn define_interface_instance_type(&mut self, funcs: &[WitFunc]) -> u32 {
        // Inside an `instancetype`, type indices are scoped to that instance type,
        // so we encode any needed compound types + func types as `0x01 <type>` decls
        // followed by `0x04 <exportname> 0x01 <local_typeidx>` export decls.
        let mut decls: Vec<Vec<u8>> = Vec::new();
        let mut local_types: BTreeMap<Vec<u8>, u32> = BTreeMap::new();
        let mut local_type_count = 0u32;

        fn encode_local_vt(
            ty: &WitType,
            decls: &mut Vec<Vec<u8>>,
            cache: &mut BTreeMap<Vec<u8>, u32>,
            count: &mut u32,
        ) -> Vec<u8> {
            let def = match ty {
                WitType::Bool => return vec![0x7F],
                WitType::S8 => return vec![0x7E],
                WitType::U8 => return vec![0x7D],
                WitType::S16 => return vec![0x7C],
                WitType::U16 => return vec![0x7B],
                WitType::S32 => return vec![0x7A],
                WitType::U32 => return vec![0x79],
                WitType::S64 => return vec![0x78],
                WitType::U64 => return vec![0x77],
                WitType::F32 => return vec![0x76],
                WitType::F64 => return vec![0x75],
                WitType::Char => return vec![0x74],
                WitType::String => return vec![0x73],
                WitType::Range { base, .. } => {
                    return encode_local_vt(base, decls, cache, count);
                }
                WitType::List(elem) => {
                    let inner = encode_local_vt(elem, decls, cache, count);
                    let mut d = vec![0x70];
                    d.extend_from_slice(&inner);
                    d
                }
                WitType::Option(elem) => {
                    let inner = encode_local_vt(elem, decls, cache, count);
                    let mut d = vec![0x6B];
                    d.extend_from_slice(&inner);
                    d
                }
                WitType::Result { ok, err } => {
                    let ok_vt = ok
                        .as_deref()
                        .map(|t| encode_local_vt(t, decls, cache, count));
                    let err_vt = err
                        .as_deref()
                        .map(|t| encode_local_vt(t, decls, cache, count));
                    let mut d = vec![0x6A];
                    match ok_vt {
                        Some(v) => {
                            d.push(0x01);
                            d.extend_from_slice(&v);
                        }
                        None => d.push(0x00),
                    }
                    match err_vt {
                        Some(v) => {
                            d.push(0x01);
                            d.extend_from_slice(&v);
                        }
                        None => d.push(0x00),
                    }
                    d
                }
                WitType::Record { fields, .. } => {
                    let fs: Vec<(String, Vec<u8>)> = fields
                        .iter()
                        .map(|(n, fty)| {
                            (to_kebab_case(n), encode_local_vt(fty, decls, cache, count))
                        })
                        .collect();
                    let mut d = vec![0x72];
                    unsigned(&mut d, fs.len() as u64);
                    for (n, v) in fs {
                        write_name(&mut d, &n);
                        d.extend_from_slice(&v);
                    }
                    d
                }
                WitType::Variant { cases, .. } => {
                    let cs: Vec<(String, Option<Vec<u8>>)> = cases
                        .iter()
                        .map(|(n, cty)| {
                            (
                                to_kebab_case(n),
                                cty.as_ref()
                                    .map(|t| encode_local_vt(t, decls, cache, count)),
                            )
                        })
                        .collect();
                    let mut d = vec![0x71];
                    unsigned(&mut d, cs.len() as u64);
                    for (n, v) in cs {
                        write_name(&mut d, &n);
                        match v {
                            Some(vt) => {
                                d.push(0x01);
                                d.extend_from_slice(&vt);
                            }
                            None => d.push(0x00),
                        }
                        d.push(0x00);
                    }
                    d
                }
            };
            let idx = if let Some(&existing) = cache.get(&def) {
                existing
            } else {
                let mut decl = vec![0x01]; // instancedecl: type
                decl.extend_from_slice(&def);
                decls.push(decl);
                let idx = *count;
                *count += 1;
                cache.insert(def, idx);
                idx
            };
            let mut out = Vec::new();
            signed(&mut out, i64::from(idx));
            out
        }

        for f in funcs {
            let ps: Vec<(String, Vec<u8>)> = f
                .params
                .iter()
                .map(|(n, ty)| {
                    (
                        to_kebab_case(n),
                        encode_local_vt(ty, &mut decls, &mut local_types, &mut local_type_count),
                    )
                })
                .collect();
            let res = f
                .result
                .as_ref()
                .map(|r| encode_local_vt(r, &mut decls, &mut local_types, &mut local_type_count));
            let mut fdef = vec![0x40];
            unsigned(&mut fdef, ps.len() as u64);
            for (n, vt) in ps {
                write_name(&mut fdef, &n);
                fdef.extend_from_slice(&vt);
            }
            match res {
                Some(vt) => {
                    fdef.push(0x00);
                    fdef.extend_from_slice(&vt);
                }
                None => {
                    fdef.push(0x01);
                    fdef.push(0x00);
                }
            }
            let ftype_idx = if let Some(&existing) = local_types.get(&fdef) {
                existing
            } else {
                let mut decl = vec![0x01];
                decl.extend_from_slice(&fdef);
                decls.push(decl);
                let idx = local_type_count;
                local_type_count += 1;
                local_types.insert(fdef, idx);
                idx
            };
            // Export decl: 0x04 <exportname: 0x00 name> <externdesc: 0x01 typeidx>
            let mut edecl = vec![0x04, 0x00];
            write_name(&mut edecl, &f.wit_name);
            edecl.push(0x01); // func externdesc
            unsigned(&mut edecl, u64::from(ftype_idx));
            decls.push(edecl);
        }

        let mut inst_def = vec![0x42];
        unsigned(&mut inst_def, decls.len() as u64);
        for d in decls {
            inst_def.extend_from_slice(&d);
        }
        self.define_type(inst_def)
    }

    /// Section 10: import a component instance of `inst_type_idx`.
    fn import_instance(&mut self, name: &str, inst_type_idx: u32) -> u32 {
        let mut sec = Vec::new();
        unsigned(&mut sec, 1);
        sec.push(0x00); // plain kebab name (or 0x01 for interface path)
        write_name(&mut sec, name);
        sec.push(0x05); // instance externdesc
        unsigned(&mut sec, u64::from(inst_type_idx));
        self.write_section(10, &sec);
        let idx = self.instance_count;
        self.instance_count += 1;
        idx
    }

    /// Section 6: alias a component function exported from component instance `inst`.
    fn alias_instance_func(&mut self, inst: u32, name: &str) -> u32 {
        let mut sec = Vec::new();
        unsigned(&mut sec, 1);
        sec.push(0x01); // sort: func
        sec.push(0x00); // aliastarget: export
        unsigned(&mut sec, u64::from(inst));
        write_name(&mut sec, name);
        self.write_section(6, &sec);
        let idx = self.func_count;
        self.func_count += 1;
        idx
    }

    /// Section 6: alias a core export (`core_sort`: `0x00` func, `0x01` table, `0x02` memory)
    /// from core instance `core_inst`.
    fn alias_core_export(&mut self, core_sort: u8, core_inst: u32, name: &str) -> u32 {
        let mut sec = Vec::new();
        unsigned(&mut sec, 1);
        sec.push(0x00); // core sort prefix
        sec.push(core_sort);
        sec.push(0x01); // aliastarget: core:export
        unsigned(&mut sec, u64::from(core_inst));
        write_name(&mut sec, name);
        self.write_section(6, &sec);
        match core_sort {
            0x00 => {
                let idx = self.core_func_count;
                self.core_func_count += 1;
                idx
            }
            0x01 => {
                let idx = self.core_table_count;
                self.core_table_count += 1;
                idx
            }
            0x02 => {
                let idx = self.core_memory_count;
                self.core_memory_count += 1;
                idx
            }
            _ => unreachable!("unsupported core sort {core_sort}"),
        }
    }

    /// Section 2: create an inline core instance from `(export_name, core_sort, core_idx)` items.
    fn core_instance_from_exports(&mut self, exports: &[(String, u8, u32)]) -> u32 {
        let mut sec = Vec::new();
        unsigned(&mut sec, 1);
        sec.push(0x01); // from exports
        unsigned(&mut sec, exports.len() as u64);
        for (name, core_sort, idx) in exports {
            write_name(&mut sec, name);
            sec.push(*core_sort);
            unsigned(&mut sec, u64::from(*idx));
        }
        self.write_section(2, &sec);
        let idx = self.core_instance_count;
        self.core_instance_count += 1;
        idx
    }

    /// Section 2: instantiate `core_module_idx` with `(arg_name, core_instance_idx)` arguments.
    fn core_instantiate(&mut self, core_module_idx: u32, args: &[(&str, u32)]) -> u32 {
        let mut sec = Vec::new();
        unsigned(&mut sec, 1);
        sec.push(0x00); // instantiate module
        unsigned(&mut sec, u64::from(core_module_idx));
        unsigned(&mut sec, args.len() as u64);
        for &(name, inst_idx) in args {
            write_name(&mut sec, name);
            sec.push(0x12); // core:instance arg
            unsigned(&mut sec, u64::from(inst_idx));
        }
        self.write_section(2, &sec);
        let idx = self.core_instance_count;
        self.core_instance_count += 1;
        idx
    }

    /// Section 8: `canon lower` a component function into a core function.
    fn canon_lower(
        &mut self,
        comp_func_idx: u32,
        memory: Option<u32>,
        realloc: Option<u32>,
        utf8: bool,
    ) -> u32 {
        let mut opts = Vec::new();
        if utf8 {
            opts.push(vec![0x00]); // string-encoding=utf8
        }
        if let Some(m) = memory {
            let mut o = vec![0x03];
            unsigned(&mut o, u64::from(m));
            opts.push(o);
        }
        if let Some(r) = realloc {
            let mut o = vec![0x04];
            unsigned(&mut o, u64::from(r));
            opts.push(o);
        }
        let mut sec = Vec::new();
        unsigned(&mut sec, 1);
        sec.push(0x01); // canon lower
        sec.push(0x00); // func
        unsigned(&mut sec, u64::from(comp_func_idx));
        unsigned(&mut sec, opts.len() as u64);
        for o in opts {
            sec.extend_from_slice(&o);
        }
        self.write_section(8, &sec);
        let idx = self.core_func_count;
        self.core_func_count += 1;
        idx
    }

    /// Section 8: `canon lift` a core function into a component function.
    fn canon_lift(
        &mut self,
        core_func_idx: u32,
        func_type_idx: u32,
        memory: Option<u32>,
        realloc: Option<u32>,
        utf8: bool,
    ) -> u32 {
        let mut opts = Vec::new();
        if utf8 {
            opts.push(vec![0x00]); // string-encoding=utf8
        }
        if let Some(m) = memory {
            let mut o = vec![0x03];
            unsigned(&mut o, u64::from(m));
            opts.push(o);
        }
        if let Some(r) = realloc {
            let mut o = vec![0x04];
            unsigned(&mut o, u64::from(r));
            opts.push(o);
        }
        let mut sec = Vec::new();
        unsigned(&mut sec, 1);
        sec.push(0x00); // canon lift
        sec.push(0x00); // func
        unsigned(&mut sec, u64::from(core_func_idx));
        unsigned(&mut sec, opts.len() as u64);
        for o in opts {
            sec.extend_from_slice(&o);
        }
        unsigned(&mut sec, u64::from(func_type_idx));
        self.write_section(8, &sec);
        let idx = self.func_count;
        self.func_count += 1;
        idx
    }

    /// Section 11: export a component function.
    fn export_func(&mut self, name: &str, comp_func_idx: u32) {
        let mut sec = Vec::new();
        unsigned(&mut sec, 1);
        sec.push(0x00); // plain kebab name
        write_name(&mut sec, name);
        sec.push(0x01); // sort: func
        unsigned(&mut sec, u64::from(comp_func_idx));
        sec.push(0x00); // no type ascription
        self.write_section(11, &sec);
        self.func_count += 1;
    }
}

fn write_name(out: &mut Vec<u8>, text: &str) {
    unsigned(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

/// Builds the tiny core Wasm shim module (`Core Module 1`) for the official
/// Component Model indirect-table trampoline: exports a `funcref` table
/// `"$imports"` of size `sigs.len()` and stub functions `"0"`, `"1"`, ...
/// that `call_indirect` into slot `i`.
fn build_trampoline_shim_core_module(sigs: &[Signature]) -> Vec<u8> {
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    // Section 1: Type section (one signature per import)
    core_section(&mut out, 1, sigs.len(), |s| {
        for sig in sigs {
            s.push(0x60);
            unsigned(s, sig.params.len() as u64);
            for p in &sig.params {
                s.push(p.byte());
            }
            unsigned(s, sig.results.len() as u64);
            for r in &sig.results {
                s.push(r.byte());
            }
        }
    });
    // Section 3: Function section (func i has type i)
    core_section(&mut out, 3, sigs.len(), |s| {
        for i in 0..sigs.len() {
            unsigned(s, i as u64);
        }
    });
    // Section 4: Table section (1 funcref table of size sigs.len())
    core_section(&mut out, 4, 1, |s| {
        s.push(0x70); // funcref
        s.push(0x01); // min + max
        unsigned(s, sigs.len() as u64);
        unsigned(s, sigs.len() as u64);
    });
    // Section 7: Export section ("$imports" table + "0", "1", ... funcs)
    core_section(&mut out, 7, 1 + sigs.len(), |s| {
        write_name(s, "$imports");
        s.push(0x01); // table
        s.push(0x00);
        for i in 0..sigs.len() {
            write_name(s, &i.to_string());
            s.push(0x00); // func
            unsigned(s, i as u64);
        }
    });
    // Section 10: Code section (each stub forwards params and call_indirects slot i)
    core_section(&mut out, 10, sigs.len(), |s| {
        for (i, sig) in sigs.iter().enumerate() {
            let mut body = vec![0x00]; // 0 local decls
            for p in 0..sig.params.len() {
                body.push(LOCAL_GET);
                unsigned(&mut body, p as u64);
            }
            body.push(I32_CONST);
            signed(&mut body, i as i64);
            body.push(CALL_INDIRECT);
            unsigned(&mut body, i as u64); // typeidx
            body.push(0x00); // tableidx 0
            body.push(END);
            unsigned(s, body.len() as u64);
            s.extend_from_slice(&body);
        }
    });
    out
}

/// Builds the tiny core Wasm fixup module (`Core Module 2`) that imports
/// `("", "$imports")` table and `("", "0") .. ("", "N-1")` lowered core functions,
/// and populates the table via an active `elem` segment (Section 9).
fn build_trampoline_fixup_core_module(sigs: &[Signature]) -> Vec<u8> {
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    // Section 1: Type section
    core_section(&mut out, 1, sigs.len(), |s| {
        for sig in sigs {
            s.push(0x60);
            unsigned(s, sig.params.len() as u64);
            for p in &sig.params {
                s.push(p.byte());
            }
            unsigned(s, sig.results.len() as u64);
            for r in &sig.results {
                s.push(r.byte());
            }
        }
    });
    // Section 2: Import section (table "$imports" + N funcs "0".."N-1")
    core_section(&mut out, 2, 1 + sigs.len(), |s| {
        write_name(s, "");
        write_name(s, "$imports");
        s.push(0x01); // table
        s.push(0x70); // funcref
        s.push(0x01); // min + max
        unsigned(s, sigs.len() as u64);
        unsigned(s, sigs.len() as u64);
        for i in 0..sigs.len() {
            write_name(s, "");
            write_name(s, &i.to_string());
            s.push(0x00); // func
            unsigned(s, i as u64);
        }
    });
    // Section 9: Element section (active elem segment at offset 0 with func indices 0..N)
    core_section(&mut out, 9, 1, |s| {
        s.push(0x00); // active, table 0, funcidx vec
        s.push(I32_CONST);
        signed(s, 0);
        s.push(END);
        unsigned(s, sigs.len() as u64);
        for i in 0..sigs.len() {
            unsigned(s, i as u64);
        }
    });
    out
}

fn core_section(out: &mut Vec<u8>, id: u8, count: usize, f: impl FnOnce(&mut Vec<u8>)) {
    if count == 0 {
        return;
    }
    let mut body = Vec::new();
    unsigned(&mut body, count as u64);
    f(&mut body);
    out.push(id);
    unsigned(out, body.len() as u64);
    out.extend_from_slice(&body);
}

/// Encodes the complete self-contained WebAssembly Component binary wrapping
/// `core_wasm` with all WIT imports, Canonical ABI lowers/lifts, and exports.
fn encode_component(
    core_wasm: &[u8],
    spec: &ComponentSpec,
    flat_imports: &[(&WitInterface, &WitFunc)],
) -> Vec<u8> {
    let mut cw = ComponentWriter::new();

    // Embed Core Module 0: the compiled Smith core module.
    let main_core_mod = cw.core_module(core_wasm);

    // Collect all WIT imported interfaces (custom effects + built-in effects).
    let mut builtin_ifaces: Vec<WitInterface> = Vec::new();
    let mut builtin_groups: BTreeMap<&'static str, Vec<&'static str>> = BTreeMap::new();
    for &(eff, op) in &spec.builtin_imports {
        builtin_groups.entry(eff).or_default().push(op);
    }
    for (eff, ops) in builtin_groups {
        let funcs = ops
            .into_iter()
            .map(|op| match (eff, op) {
                ("console", "print") => WitFunc {
                    smith_name: "print".to_string(),
                    wit_name: "print".to_string(),
                    params: vec![
                        ("stream".to_string(), WitType::U32),
                        ("ptr".to_string(), WitType::U32),
                        ("len".to_string(), WitType::U32),
                    ],
                    result: None,
                    index: 0,
                },
                ("console", "read") | ("entropy", "fill") | ("fetch", "send") | ("sql", "send") => {
                    WitFunc {
                        smith_name: op.to_string(),
                        wit_name: op.to_string(),
                        params: vec![
                            ("ptr".to_string(), WitType::U32),
                            ("len".to_string(), WitType::U32),
                        ],
                        result: Some(WitType::S32),
                        index: 0,
                    }
                }
                ("fetch", "take") => WitFunc {
                    smith_name: "take".to_string(),
                    wit_name: "take".to_string(),
                    params: vec![("ptr".to_string(), WitType::U32)],
                    result: None,
                    index: 0,
                },
                ("sql", "take") => WitFunc {
                    smith_name: "take".to_string(),
                    wit_name: "take".to_string(),
                    params: vec![
                        ("ptr".to_string(), WitType::U32),
                        ("len".to_string(), WitType::U32),
                    ],
                    result: None,
                    index: 0,
                },
                ("telemetry", "emit") => WitFunc {
                    smith_name: "emit".to_string(),
                    wit_name: "emit".to_string(),
                    params: vec![
                        ("ptr".to_string(), WitType::U32),
                        ("len".to_string(), WitType::U32),
                    ],
                    result: None,
                    index: 0,
                },
                ("telemetry", "span_enter") => WitFunc {
                    smith_name: "span_enter".to_string(),
                    wit_name: "span-enter".to_string(),
                    params: vec![
                        ("ptr".to_string(), WitType::U32),
                        ("len".to_string(), WitType::U32),
                    ],
                    result: Some(WitType::S32),
                    index: 0,
                },
                ("telemetry", "span_exit") => WitFunc {
                    smith_name: "span_exit".to_string(),
                    wit_name: "span-exit".to_string(),
                    params: vec![("span-id".to_string(), WitType::U32)],
                    result: None,
                    index: 0,
                },
                _ => WitFunc {
                    smith_name: op.to_string(),
                    wit_name: to_kebab_case(op),
                    params: Vec::new(),
                    result: None,
                    index: 0,
                },
            })
            .collect();
        builtin_ifaces.push(WitInterface {
            smith_name: eff.to_string(),
            wit_name: eff.to_string(),
            funcs,
        });
    }

    // Import each WIT interface as a component instance and alias its functions.
    struct ImportedEntry<'a> {
        iface_name: &'a str,
        core_field_name: &'a str,
        func: &'a WitFunc,
        comp_func_idx: u32,
    }
    let mut imported_entries: Vec<ImportedEntry<'_>> = Vec::new();
    for (iface, is_builtin) in spec
        .imports
        .iter()
        .map(|i| (i, false))
        .chain(builtin_ifaces.iter().map(|i| (i, true)))
    {
        let inst_ty = cw.define_interface_instance_type(&iface.funcs);
        let inst_idx = cw.import_instance(&iface.wit_name, inst_ty);
        for f in &iface.funcs {
            let comp_fn = cw.alias_instance_func(inst_idx, &f.wit_name);
            imported_entries.push(ImportedEntry {
                iface_name: &iface.wit_name,
                core_field_name: if is_builtin {
                    &f.smith_name
                } else {
                    &f.wit_name
                },
                func: f,
                comp_func_idx: comp_fn,
            });
        }
    }

    let any_import_needs_mem = imported_entries.iter().any(|e| e.func.needs_memory());

    let (main_core_inst, core_mem, core_realloc) = if !any_import_needs_mem {
        // Direct instantiation: lower all scalar imports first, group by interface,
        // and instantiate Core Module 0 directly.
        let mut by_iface: BTreeMap<&str, Vec<(String, u8, u32)>> = BTreeMap::new();
        for entry in &imported_entries {
            let lowered = cw.canon_lower(entry.comp_func_idx, None, None, false);
            by_iface.entry(entry.iface_name).or_default().push((
                entry.core_field_name.to_string(),
                0x00,
                lowered,
            ));
        }
        let mut inst_args: Vec<(&str, u32)> = Vec::new();
        for (iface_name, exports) in &by_iface {
            let core_inst = cw.core_instance_from_exports(exports);
            inst_args.push((iface_name, core_inst));
        }
        let main_inst = cw.core_instantiate(main_core_mod, &inst_args);
        let mem = cw.alias_core_export(0x02, main_inst, "memory");
        let realloc = cw.alias_core_export(0x00, main_inst, "cabi_realloc");
        (main_inst, mem, realloc)
    } else {
        // Official Component Model 3-module indirect-table trampoline:
        //   1. Embed & instantiate shim module (exports "$imports" table + stubs "0".."N-1")
        //   2. Instantiate Core Module 0 with shim stubs
        //   3. Alias `memory` and `cabi_realloc` from Core Module 0
        //   4. Emit `canon lower` for every imported func with `(memory) (realloc) utf8`
        //   5. Embed & instantiate fixup module populating "$imports" table
        let sigs: Vec<Signature> = imported_entries
            .iter()
            .map(|e| e.func.cabi_import_signature())
            .collect();
        let shim_bytes = build_trampoline_shim_core_module(&sigs);
        let shim_mod = cw.core_module(&shim_bytes);
        let shim_inst = cw.core_instantiate(shim_mod, &[]);
        let imports_table = cw.alias_core_export(0x01, shim_inst, "$imports");

        let mut by_iface: BTreeMap<&str, Vec<(String, u8, u32)>> = BTreeMap::new();
        for (i, entry) in imported_entries.iter().enumerate() {
            let stub_fn = cw.alias_core_export(0x00, shim_inst, &i.to_string());
            by_iface.entry(entry.iface_name).or_default().push((
                entry.core_field_name.to_string(),
                0x00,
                stub_fn,
            ));
        }
        let mut inst_args: Vec<(&str, u32)> = Vec::new();
        for (iface_name, exports) in &by_iface {
            let core_inst = cw.core_instance_from_exports(exports);
            inst_args.push((iface_name, core_inst));
        }
        let main_inst = cw.core_instantiate(main_core_mod, &inst_args);
        let mem = cw.alias_core_export(0x02, main_inst, "memory");
        let realloc = cw.alias_core_export(0x00, main_inst, "cabi_realloc");

        // Now lower every imported function with memory + realloc + utf8!
        let mut fixup_exports: Vec<(String, u8, u32)> =
            Vec::with_capacity(1 + imported_entries.len());
        fixup_exports.push(("$imports".to_string(), 0x01, imports_table));
        for (i, entry) in imported_entries.iter().enumerate() {
            let needs_mem = entry.func.needs_memory();
            let needs_realloc = entry.func.lower_needs_realloc();
            let lowered = cw.canon_lower(
                entry.comp_func_idx,
                needs_mem.then_some(mem),
                needs_realloc.then_some(realloc),
                needs_mem,
            );
            fixup_exports.push((i.to_string(), 0x00, lowered));
        }
        let fixup_arg_inst = cw.core_instance_from_exports(&fixup_exports);
        let fixup_bytes = build_trampoline_fixup_core_module(&sigs);
        let fixup_mod = cw.core_module(&fixup_bytes);
        let _fixup_inst = cw.core_instantiate(fixup_mod, &[("", fixup_arg_inst)]);

        (main_inst, mem, realloc)
    };

    // Suppress unused parameter warning while keeping flat_imports signature clear.
    let _ = flat_imports;

    // Lift all component entrypoints first, then export them. Per the
    // Component Model binary spec, each export appends to its sort's index
    // space, so emitting all `canon lift`s before all `export`s keeps every
    // lifted index contiguous (`0..N`) for both spec-compliant decoders and
    // `validate_component`.
    let mut lifted_exports: Vec<(&str, u32)> = Vec::with_capacity(spec.exports.len());
    for f in &spec.exports {
        let core_export_fn = cw.alias_core_export(0x00, main_core_inst, &f.wit_name);
        let comp_func_ty = cw.define_func_type(&f.params, f.result.as_ref());
        let needs_mem = f.needs_memory();
        let needs_realloc = f.lift_needs_realloc();
        let lifted = cw.canon_lift(
            core_export_fn,
            comp_func_ty,
            needs_mem.then_some(core_mem),
            needs_realloc.then_some(core_realloc),
            needs_mem,
        );
        lifted_exports.push((&f.wit_name, lifted));
    }
    for (wit_name, lifted) in lifted_exports {
        cw.export_func(wit_name, lifted);
    }

    cw.bytes
}

// ============================================================================
// Built-in WebAssembly Component Binary Structural Validator
// ============================================================================

/// Summary returned by [`validate_component`] on a valid Wasm Component binary.
#[derive(Clone, Debug)]
pub struct ValidatedComponent {
    pub core_modules: Vec<Vec<u8>>,
    pub imports: Vec<String>,
    pub exports: Vec<String>,
    pub canon_lifts: usize,
    pub canon_lowers: usize,
    pub core_instances: usize,
    pub component_types: usize,
}

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn byte(&mut self) -> Result<u8, String> {
        if self.pos >= self.data.len() {
            return Err(format!("unexpected EOF at byte {}", self.pos));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.data.len() {
            return Err(format!(
                "unexpected EOF reading {n} bytes at offset {}",
                self.pos
            ));
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32, String> {
        let mut result = 0u32;
        let mut shift = 0u32;
        for _ in 0..5 {
            let b = self.byte()?;
            result |= u32::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err("u32 LEB128 overflow".to_string())
    }

    fn s33(&mut self) -> Result<i64, String> {
        let mut result = 0i64;
        let mut shift = 0u32;
        for _ in 0..5 {
            let b = self.byte()?;
            result |= i64::from(b & 0x7F) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                if shift < 64 && (b & 0x40) != 0 {
                    result |= !0i64 << shift;
                }
                return Ok(result);
            }
        }
        Err("s33 LEB128 overflow".to_string())
    }

    fn name(&mut self) -> Result<String, String> {
        let len = self.u32()? as usize;
        let raw = self.bytes(len)?;
        std::str::from_utf8(raw)
            .map(str::to_string)
            .map_err(|e| format!("invalid UTF-8 name: {e}"))
    }
}

/// Validates a WebAssembly Component Model binary structurally, verifying header,
/// section framing, embedded core module magic/sections, UTF-8 names, and index
/// bounds across all component and core index spaces.
pub fn validate_component(bytes: &[u8]) -> Result<ValidatedComponent, String> {
    if bytes.len() < 8 {
        return Err("component binary shorter than 8-byte header".to_string());
    }
    if bytes[..8] != COMPONENT_HEADER {
        return Err(format!(
            "invalid component header: expected {:02x?}, got {:02x?}",
            COMPONENT_HEADER,
            &bytes[..8]
        ));
    }

    let mut r = BinReader::new(&bytes[8..]);
    let mut core_modules: Vec<Vec<u8>> = Vec::new();
    let mut imports: Vec<String> = Vec::new();
    let mut exports: Vec<String> = Vec::new();
    let mut canon_lifts = 0usize;
    let mut canon_lowers = 0usize;
    let mut core_instances = 0u32;
    let mut core_funcs = 0u32;
    let mut core_memories = 0u32;
    let mut core_tables = 0u32;
    let mut comp_types = 0u32;
    let mut comp_instances = 0u32;
    let mut comp_funcs = 0u32;

    while r.remaining() > 0 {
        let sec_id = r.byte()?;
        let sec_len = r.u32()? as usize;
        let payload = r.bytes(sec_len)?;
        let mut s = BinReader::new(payload);
        match sec_id {
            0 => {
                // Custom section: name + arbitrary bytes
                let _ = s.name()?;
            }
            1 => {
                // Core Module section: raw core Wasm binary
                if payload.len() < 8 || &payload[..8] != b"\0asm\x01\0\0\0" {
                    return Err("embedded core module has invalid header".to_string());
                }
                // Verify core module section framing
                let mut cr = BinReader::new(&payload[8..]);
                while cr.remaining() > 0 {
                    let _cid = cr.byte()?;
                    let clen = cr.u32()? as usize;
                    let _ = cr.bytes(clen)?;
                }
                core_modules.push(payload.to_vec());
            }
            2 => {
                // Core Instance section
                let count = s.u32()?;
                for _ in 0..count {
                    match s.byte()? {
                        0x00 => {
                            let mod_idx = s.u32()?;
                            if mod_idx as usize >= core_modules.len() {
                                return Err(format!(
                                    "core instance references out-of-bounds core module {mod_idx}"
                                ));
                            }
                            let nargs = s.u32()?;
                            for _ in 0..nargs {
                                let _ = s.name()?;
                                let kind = s.byte()?;
                                if kind != 0x12 {
                                    return Err(format!(
                                        "unexpected core instantiate arg kind {kind:#x}"
                                    ));
                                }
                                let inst_idx = s.u32()?;
                                if inst_idx >= core_instances {
                                    return Err(format!(
                                        "core instantiate arg references out-of-bounds core instance {inst_idx}"
                                    ));
                                }
                            }
                        }
                        0x01 => {
                            let nexports = s.u32()?;
                            for _ in 0..nexports {
                                let _ = s.name()?;
                                let sort = s.byte()?;
                                let idx = s.u32()?;
                                match sort {
                                    0x00 if idx >= core_funcs => {
                                        return Err(format!(
                                            "inline core instance references out-of-bounds core func {idx}"
                                        ));
                                    }
                                    0x01 if idx >= core_tables => {
                                        return Err(format!(
                                            "inline core instance references out-of-bounds core table {idx}"
                                        ));
                                    }
                                    0x02 if idx >= core_memories => {
                                        return Err(format!(
                                            "inline core instance references out-of-bounds core memory {idx}"
                                        ));
                                    }
                                    0x00..=0x03 => {}
                                    _ => return Err(format!("unknown core export sort {sort:#x}")),
                                }
                            }
                        }
                        other => return Err(format!("unknown core instance kind {other:#x}")),
                    }
                    core_instances += 1;
                }
                if s.remaining() != 0 {
                    return Err("trailing bytes in core instance section".to_string());
                }
            }
            6 => {
                // Alias section
                let count = s.u32()?;
                for _ in 0..count {
                    let sort = s.byte()?;
                    if sort == 0x00 {
                        let core_sort = s.byte()?;
                        let target = s.byte()?;
                        if target != 0x01 {
                            return Err(format!("unexpected core alias target {target:#x}"));
                        }
                        let inst = s.u32()?;
                        if inst >= core_instances {
                            return Err(format!(
                                "core alias references out-of-bounds core instance {inst}"
                            ));
                        }
                        let _ = s.name()?;
                        match core_sort {
                            0x00 => core_funcs += 1,
                            0x01 => core_tables += 1,
                            0x02 => core_memories += 1,
                            _ => {}
                        }
                    } else {
                        let target = s.byte()?;
                        if target != 0x00 {
                            return Err(format!("unexpected alias target {target:#x}"));
                        }
                        let inst = s.u32()?;
                        if inst >= comp_instances {
                            return Err(format!(
                                "alias references out-of-bounds component instance {inst}"
                            ));
                        }
                        let _ = s.name()?;
                        if sort == 0x01 {
                            comp_funcs += 1;
                        } else if sort == 0x05 {
                            comp_instances += 1;
                        }
                    }
                }
                if s.remaining() != 0 {
                    return Err("trailing bytes in alias section".to_string());
                }
            }
            7 => {
                // Component Type section
                let count = s.u32()?;
                for _ in 0..count {
                    validate_component_type(&mut s, comp_types)?;
                    comp_types += 1;
                }
                if s.remaining() != 0 {
                    return Err("trailing bytes in component type section".to_string());
                }
            }
            8 => {
                // Canonical section
                let count = s.u32()?;
                for _ in 0..count {
                    match s.byte()? {
                        0x00 => {
                            // canon lift
                            if s.byte()? != 0x00 {
                                return Err("expected 0x00 in canon lift".to_string());
                            }
                            let core_fn = s.u32()?;
                            if core_fn >= core_funcs {
                                return Err(format!(
                                    "canon lift references out-of-bounds core func {core_fn}"
                                ));
                            }
                            validate_canon_opts(&mut s, core_memories, core_funcs)?;
                            let ty_idx = s.u32()?;
                            if ty_idx >= comp_types {
                                return Err(format!(
                                    "canon lift references out-of-bounds type {ty_idx}"
                                ));
                            }
                            comp_funcs += 1;
                            canon_lifts += 1;
                        }
                        0x01 => {
                            // canon lower
                            if s.byte()? != 0x00 {
                                return Err("expected 0x00 in canon lower".to_string());
                            }
                            let comp_fn = s.u32()?;
                            if comp_fn >= comp_funcs {
                                return Err(format!(
                                    "canon lower references out-of-bounds component func {comp_fn}"
                                ));
                            }
                            validate_canon_opts(&mut s, core_memories, core_funcs)?;
                            core_funcs += 1;
                            canon_lowers += 1;
                        }
                        other => return Err(format!("unknown canon opcode {other:#x}")),
                    }
                }
                if s.remaining() != 0 {
                    return Err("trailing bytes in canonical section".to_string());
                }
            }
            10 => {
                // Component Import section
                let count = s.u32()?;
                for _ in 0..count {
                    let name_kind = s.byte()?;
                    if name_kind != 0x00 && name_kind != 0x01 {
                        return Err(format!("invalid import name kind {name_kind:#x}"));
                    }
                    let name = s.name()?;
                    let desc = s.byte()?;
                    let ty_idx = s.u32()?;
                    if ty_idx >= comp_types {
                        return Err(format!(
                            "import `{name}` references out-of-bounds type {ty_idx}"
                        ));
                    }
                    match desc {
                        0x01 => comp_funcs += 1,
                        0x05 => comp_instances += 1,
                        _ => return Err(format!("unsupported import externdesc {desc:#x}")),
                    }
                    imports.push(name);
                }
                if s.remaining() != 0 {
                    return Err("trailing bytes in import section".to_string());
                }
            }
            11 => {
                // Component Export section
                let count = s.u32()?;
                for _ in 0..count {
                    let name_kind = s.byte()?;
                    if name_kind != 0x00 && name_kind != 0x01 {
                        return Err(format!("invalid export name kind {name_kind:#x}"));
                    }
                    let name = s.name()?;
                    let sort = s.byte()?;
                    let idx = s.u32()?;
                    if sort == 0x01 && idx >= comp_funcs {
                        return Err(format!(
                            "export `{name}` references out-of-bounds component func {idx}"
                        ));
                    }
                    let has_ascription = s.byte()?;
                    if has_ascription != 0x00 {
                        return Err("unexpected type ascription in export".to_string());
                    }
                    exports.push(name);
                }
                if s.remaining() != 0 {
                    return Err("trailing bytes in export section".to_string());
                }
            }
            other => return Err(format!("unexpected component section id {other}")),
        }
    }

    Ok(ValidatedComponent {
        core_modules,
        imports,
        exports,
        canon_lifts,
        canon_lowers,
        core_instances: core_instances as usize,
        component_types: comp_types as usize,
    })
}

fn validate_canon_opts(
    s: &mut BinReader<'_>,
    core_memories: u32,
    core_funcs: u32,
) -> Result<(), String> {
    let n = s.u32()?;
    for _ in 0..n {
        match s.byte()? {
            0x00..=0x02 => {} // utf8 / utf16 / latin1+utf16
            0x03 => {
                let mem = s.u32()?;
                if mem >= core_memories {
                    return Err(format!("canonopt memory {mem} out of bounds"));
                }
            }
            0x04 | 0x05 => {
                let f = s.u32()?;
                if f >= core_funcs {
                    return Err(format!("canonopt func {f} out of bounds"));
                }
            }
            other => return Err(format!("unknown canonopt {other:#x}")),
        }
    }
    Ok(())
}

fn validate_valtype(s: &mut BinReader<'_>, type_count: u32) -> Result<(), String> {
    let v = s.s33()?;
    if v >= 0 {
        if (v as u32) >= type_count {
            return Err(format!(
                "valtype type index {v} out of bounds ({type_count})"
            ));
        }
        Ok(())
    } else {
        // Primitive valtypes are negative in s33 (-1..-13 -> 0x7F..0x73)
        let byte = (v & 0x7F) as u8;
        if (0x73..=0x7F).contains(&byte) {
            Ok(())
        } else {
            Err(format!("unknown primitive valtype {byte:#x}"))
        }
    }
}

fn validate_component_type(s: &mut BinReader<'_>, type_count: u32) -> Result<(), String> {
    match s.byte()? {
        0x72 => {
            // record
            let n = s.u32()?;
            for _ in 0..n {
                let _ = s.name()?;
                validate_valtype(s, type_count)?;
            }
            Ok(())
        }
        0x71 => {
            // variant
            let n = s.u32()?;
            for _ in 0..n {
                let _ = s.name()?;
                if s.byte()? == 0x01 {
                    validate_valtype(s, type_count)?;
                }
                if s.byte()? != 0x00 {
                    let _ = s.u32()?;
                }
            }
            Ok(())
        }
        0x70 | 0x6B => {
            // list / option
            validate_valtype(s, type_count)
        }
        0x6A => {
            // result
            if s.byte()? == 0x01 {
                validate_valtype(s, type_count)?;
            }
            if s.byte()? == 0x01 {
                validate_valtype(s, type_count)?;
            }
            Ok(())
        }
        0x40 => {
            // functype
            let nparams = s.u32()?;
            for _ in 0..nparams {
                let _ = s.name()?;
                validate_valtype(s, type_count)?;
            }
            match s.byte()? {
                0x00 => validate_valtype(s, type_count),
                0x01 => {
                    let nres = s.u32()?;
                    for _ in 0..nres {
                        let _ = s.name()?;
                        validate_valtype(s, type_count)?;
                    }
                    Ok(())
                }
                other => Err(format!("invalid functype resultlist tag {other:#x}")),
            }
        }
        0x42 => {
            // instancetype
            let ndecls = s.u32()?;
            let mut local_types = 0u32;
            for _ in 0..ndecls {
                match s.byte()? {
                    0x01 => {
                        validate_component_type(s, local_types)?;
                        local_types += 1;
                    }
                    0x04 => {
                        let nk = s.byte()?;
                        if nk != 0x00 && nk != 0x01 {
                            return Err(format!("invalid instancetype export name kind {nk:#x}"));
                        }
                        let _ = s.name()?;
                        let desc = s.byte()?;
                        let idx = s.u32()?;
                        if desc == 0x01 && idx >= local_types {
                            return Err(format!(
                                "instancetype export references out-of-bounds local type {idx}"
                            ));
                        }
                    }
                    other => return Err(format!("unsupported instancetype decl {other:#x}")),
                }
            }
            Ok(())
        }
        other => Err(format!("unsupported component type tag {other:#x}")),
    }
}

// ============================================================================
// WIT Contract Parser & Verifier (`--check-wit`)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedWitDoc {
    interfaces: BTreeMap<String, ParsedWitInterface>,
    world: Option<ParsedWitWorld>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ParsedWitInterface {
    types: BTreeMap<String, ParsedWitTypeDef>,
    funcs: BTreeMap<String, ParsedWitFunc>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ParsedWitWorld {
    types: BTreeMap<String, ParsedWitTypeDef>,
    import_interfaces: BTreeMap<String, Option<ParsedWitInterface>>,
    import_funcs: BTreeMap<String, ParsedWitFunc>,
    export_funcs: BTreeMap<String, ParsedWitFunc>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ParsedWitTypeDef {
    Alias(String),
    Record(Vec<(String, String)>),
    Variant(Vec<(String, Option<String>)>),
    Enum(Vec<String>),
    Flags(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedWitFunc {
    params: Vec<(String, String)>,
    result: Option<String>,
}

impl ParsedWitFunc {
    fn display(&self) -> String {
        let mut s = String::from("func(");
        for (i, (name, ty)) in self.params.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            s.push_str(name);
            s.push_str(": ");
            s.push_str(ty);
        }
        s.push(')');
        if let Some(res) = &self.result {
            s.push_str(" -> ");
            s.push_str(res);
        }
        s
    }
}

struct WitParser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> WitParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else if b == b'/' && self.pos + 1 < self.src.len() && self.src[self.pos + 1] == b'/' {
                self.pos += 2;
                while self.pos < self.src.len() && self.src[self.pos] != b'\n' {
                    self.pos += 1;
                }
            } else if b == b'/' && self.pos + 1 < self.src.len() && self.src[self.pos + 1] == b'*' {
                self.pos += 2;
                while self.pos + 1 < self.src.len()
                    && !(self.src[self.pos] == b'*' && self.src[self.pos + 1] == b'/')
                {
                    self.pos += 1;
                }
                if self.pos + 1 < self.src.len() {
                    self.pos += 2;
                }
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.src.get(self.pos).copied()
    }

    fn eat(&mut self, ch: u8) -> bool {
        if self.peek() == Some(ch) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, ch: u8) -> Result<(), String> {
        if self.eat(ch) {
            Ok(())
        } else {
            Err(format!("expected `{}` at byte {}", ch as char, self.pos))
        }
    }

    fn read_ident(&mut self) -> Result<String, String> {
        self.skip_ws();
        if self.pos < self.src.len() && self.src[self.pos] == b'%' {
            self.pos += 1;
        }
        let start = self.pos;
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(format!("expected identifier at byte {}", self.pos));
        }
        Ok(String::from_utf8_lossy(&self.src[start..self.pos]).into_owned())
    }

    fn read_until(&mut self, stops: &[u8]) -> String {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.src.len() && !stops.contains(&self.src[self.pos]) {
            self.pos += 1;
        }
        String::from_utf8_lossy(&self.src[start..self.pos])
            .trim()
            .to_string()
    }

    fn skip_balanced_braces(&mut self) -> Result<(), String> {
        self.expect(b'{')?;
        let mut depth = 1usize;
        while depth > 0 {
            self.skip_ws();
            if self.pos >= self.src.len() {
                return Err("unclosed `{` in WIT".to_string());
            }
            match self.src[self.pos] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            self.pos += 1;
        }
        Ok(())
    }

    fn read_type_expr(&mut self) -> Result<String, String> {
        self.skip_ws();
        let mut out = String::new();
        let mut angle_depth = 0usize;
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if angle_depth == 0 && matches!(b, b',' | b')' | b';' | b'}') {
                break;
            }
            if b == b'<' {
                angle_depth += 1;
                out.push('<');
                self.pos += 1;
            } else if b == b'>' {
                if angle_depth == 0 {
                    break;
                }
                angle_depth -= 1;
                out.push('>');
                self.pos += 1;
            } else if b == b'/'
                && self.pos + 1 < self.src.len()
                && (self.src[self.pos + 1] == b'/' || self.src[self.pos + 1] == b'*')
            {
                self.skip_ws();
            } else if b.is_ascii_whitespace() {
                self.pos += 1;
            } else if b == b',' {
                out.push_str(", ");
                self.pos += 1;
            } else {
                out.push(b as char);
                self.pos += 1;
            }
        }
        if out.is_empty() {
            return Err(format!("expected WIT type at byte {}", self.pos));
        }
        Ok(out)
    }

    fn parse_func_sig(&mut self) -> Result<ParsedWitFunc, String> {
        let kw = self.read_ident()?;
        if kw != "func" {
            return Err(format!("expected `func`, found `{kw}`"));
        }
        self.expect(b'(')?;
        let mut params = Vec::new();
        while self.peek() != Some(b')') {
            let pname = self.read_ident()?;
            self.expect(b':')?;
            let pty = self.read_type_expr()?;
            params.push((pname, pty));
            if !self.eat(b',') {
                break;
            }
        }
        self.expect(b')')?;
        let result = if self.peek() == Some(b'-') && self.src.get(self.pos + 1) == Some(&b'>') {
            self.pos += 2;
            Some(self.read_type_expr()?)
        } else {
            None
        };
        self.expect(b';')?;
        Ok(ParsedWitFunc { params, result })
    }

    fn parse_record(&mut self) -> Result<(String, ParsedWitTypeDef), String> {
        let name = self.read_ident()?;
        self.expect(b'{')?;
        let mut fields = Vec::new();
        while self.peek() != Some(b'}') {
            let fname = self.read_ident()?;
            self.expect(b':')?;
            let fty = self.read_type_expr()?;
            fields.push((fname, fty));
            let _ = self.eat(b',');
        }
        self.expect(b'}')?;
        Ok((name, ParsedWitTypeDef::Record(fields)))
    }

    fn parse_variant(&mut self) -> Result<(String, ParsedWitTypeDef), String> {
        let name = self.read_ident()?;
        self.expect(b'{')?;
        let mut cases = Vec::new();
        while self.peek() != Some(b'}') {
            let cname = self.read_ident()?;
            let payload = if self.eat(b'(') {
                let ty = self.read_type_expr()?;
                self.expect(b')')?;
                Some(ty)
            } else {
                None
            };
            cases.push((cname, payload));
            let _ = self.eat(b',');
        }
        self.expect(b'}')?;
        Ok((name, ParsedWitTypeDef::Variant(cases)))
    }

    fn parse_enum_or_flags(
        &mut self,
        is_flags: bool,
    ) -> Result<(String, ParsedWitTypeDef), String> {
        let name = self.read_ident()?;
        self.expect(b'{')?;
        let mut items = Vec::new();
        while self.peek() != Some(b'}') {
            items.push(self.read_ident()?);
            let _ = self.eat(b',');
        }
        self.expect(b'}')?;
        Ok((
            name,
            if is_flags {
                ParsedWitTypeDef::Flags(items)
            } else {
                ParsedWitTypeDef::Enum(items)
            },
        ))
    }

    fn parse_interface_body(&mut self) -> Result<ParsedWitInterface, String> {
        self.expect(b'{')?;
        let mut iface = ParsedWitInterface::default();
        while self.peek() != Some(b'}') {
            let head = self.read_ident()?;
            match head.as_str() {
                "record" => {
                    let (name, def) = self.parse_record()?;
                    iface.types.insert(name, def);
                }
                "variant" => {
                    let (name, def) = self.parse_variant()?;
                    iface.types.insert(name, def);
                }
                "enum" => {
                    let (name, def) = self.parse_enum_or_flags(false)?;
                    iface.types.insert(name, def);
                }
                "flags" => {
                    let (name, def) = self.parse_enum_or_flags(true)?;
                    iface.types.insert(name, def);
                }
                "type" => {
                    let name = self.read_ident()?;
                    self.expect(b'=')?;
                    let target = self.read_type_expr()?;
                    self.expect(b';')?;
                    iface.types.insert(name, ParsedWitTypeDef::Alias(target));
                }
                "use" => {
                    let _ = self.read_until(b";");
                    self.expect(b';')?;
                }
                "resource" => {
                    let _ = self.read_ident()?;
                    if self.peek() == Some(b'{') {
                        self.skip_balanced_braces()?;
                    } else {
                        self.expect(b';')?;
                    }
                }
                func_name => {
                    self.expect(b':')?;
                    let sig = self.parse_func_sig()?;
                    iface.funcs.insert(func_name.to_string(), sig);
                }
            }
        }
        self.expect(b'}')?;
        Ok(iface)
    }

    fn parse_world_body(&mut self) -> Result<ParsedWitWorld, String> {
        self.expect(b'{')?;
        let mut world = ParsedWitWorld::default();
        while self.peek() != Some(b'}') {
            let head = self.read_ident()?;
            match head.as_str() {
                "record" => {
                    let (name, def) = self.parse_record()?;
                    world.types.insert(name, def);
                }
                "variant" => {
                    let (name, def) = self.parse_variant()?;
                    world.types.insert(name, def);
                }
                "enum" => {
                    let (name, def) = self.parse_enum_or_flags(false)?;
                    world.types.insert(name, def);
                }
                "flags" => {
                    let (name, def) = self.parse_enum_or_flags(true)?;
                    world.types.insert(name, def);
                }
                "type" => {
                    let name = self.read_ident()?;
                    self.expect(b'=')?;
                    let target = self.read_type_expr()?;
                    self.expect(b';')?;
                    world.types.insert(name, ParsedWitTypeDef::Alias(target));
                }
                "use" | "include" => {
                    let _ = self.read_until(b";");
                    self.expect(b';')?;
                }
                "import" => {
                    let saved = self.pos;
                    let first = self.read_ident()?;
                    if self.eat(b':') {
                        let next_saved = self.pos;
                        let kw = self.read_ident()?;
                        if kw == "interface" {
                            let inline = self.parse_interface_body()?;
                            world.import_interfaces.insert(first, Some(inline));
                        } else if kw == "func" {
                            self.pos = next_saved;
                            let sig = self.parse_func_sig()?;
                            world.import_funcs.insert(first, sig);
                        } else {
                            // Package-qualified path `ns:pkg/iface@ver;`
                            self.pos = saved;
                            let raw = self.read_until(b";");
                            self.expect(b';')?;
                            let iface_name = extract_wit_interface_name(&raw);
                            world.import_interfaces.insert(iface_name, None);
                        }
                    } else {
                        self.expect(b';')?;
                        world.import_interfaces.insert(first, None);
                    }
                }
                "export" => {
                    let saved = self.pos;
                    let first = self.read_ident()?;
                    if self.eat(b':') {
                        let next_saved = self.pos;
                        let kw = self.read_ident()?;
                        if kw == "func" {
                            self.pos = next_saved;
                            let sig = self.parse_func_sig()?;
                            world.export_funcs.insert(first, sig);
                        } else if kw == "interface" {
                            let _ = self.parse_interface_body()?;
                        } else {
                            self.pos = saved;
                            let _ = self.read_until(b";");
                            self.expect(b';')?;
                        }
                    } else {
                        self.expect(b';')?;
                    }
                }
                other => {
                    return Err(format!("unexpected item `{other}` in WIT world"));
                }
            }
        }
        self.expect(b'}')?;
        Ok(world)
    }

    fn parse_doc(&mut self) -> Result<ParsedWitDoc, String> {
        let mut interfaces = BTreeMap::new();
        let mut world = None;
        while self.peek().is_some() {
            let head = self.read_ident()?;
            match head.as_str() {
                "package" => {
                    let _ = self.read_until(b";");
                    self.expect(b';')?;
                }
                "interface" => {
                    let name = self.read_ident()?;
                    let body = self.parse_interface_body()?;
                    interfaces.insert(name, body);
                }
                "world" => {
                    let _name = self.read_ident()?;
                    world = Some(self.parse_world_body()?);
                }
                other => {
                    return Err(format!("unexpected top-level WIT keyword `{other}`"));
                }
            }
        }
        Ok(ParsedWitDoc { interfaces, world })
    }
}

fn extract_wit_interface_name(path: &str) -> String {
    let after_slash = path.rsplit('/').next().unwrap_or(path);
    let before_at = after_slash.split('@').next().unwrap_or(after_slash);
    before_at.trim().to_string()
}

fn resolve_wit_type(ty: &str, types: &BTreeMap<String, ParsedWitTypeDef>, depth: usize) -> String {
    if depth > 16 {
        return ty.to_string();
    }
    let ty = ty.trim();
    if let Some(inner) = ty.strip_prefix("list<").and_then(|s| s.strip_suffix('>')) {
        return format!("list<{}>", resolve_wit_type(inner, types, depth + 1));
    }
    if let Some(inner) = ty.strip_prefix("option<").and_then(|s| s.strip_suffix('>')) {
        return format!("option<{}>", resolve_wit_type(inner, types, depth + 1));
    }
    if let Some(inner) = ty.strip_prefix("result<").and_then(|s| s.strip_suffix('>')) {
        let parts = split_wit_type_args(inner);
        let resolved: Vec<String> = parts
            .into_iter()
            .map(|p| {
                if p.trim() == "_" {
                    "_".to_string()
                } else {
                    resolve_wit_type(p, types, depth + 1)
                }
            })
            .collect();
        return format!("result<{}>", resolved.join(", "));
    }
    if let Some(def) = types.get(ty) {
        match def {
            ParsedWitTypeDef::Alias(target) => return resolve_wit_type(target, types, depth + 1),
            ParsedWitTypeDef::Record(fields) => {
                let fs: Vec<String> = fields
                    .iter()
                    .map(|(n, t)| format!("{n}: {}", resolve_wit_type(t, types, depth + 1)))
                    .collect();
                return format!("record {{{}}}", fs.join(", "));
            }
            ParsedWitTypeDef::Variant(cases) => {
                let cs: Vec<String> = cases
                    .iter()
                    .map(|(n, t)| match t {
                        Some(pt) => format!("{n}({})", resolve_wit_type(pt, types, depth + 1)),
                        None => n.clone(),
                    })
                    .collect();
                return format!("variant {{{}}}", cs.join(", "));
            }
            ParsedWitTypeDef::Enum(cases) => return format!("enum {{{}}}", cases.join(", ")),
            ParsedWitTypeDef::Flags(flags) => return format!("flags {{{}}}", flags.join(", ")),
        }
    }
    ty.to_string()
}

fn split_wit_type_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < s.len() {
        out.push(s[start..].trim());
    }
    out
}

fn wit_funcs_match(
    a: &ParsedWitFunc,
    a_types: &BTreeMap<String, ParsedWitTypeDef>,
    b: &ParsedWitFunc,
    b_types: &BTreeMap<String, ParsedWitTypeDef>,
) -> bool {
    if a.params.len() != b.params.len() {
        return false;
    }
    for ((_, aty), (_, bty)) in a.params.iter().zip(&b.params) {
        if resolve_wit_type(aty, a_types, 0) != resolve_wit_type(bty, b_types, 0) {
            return false;
        }
    }
    match (&a.result, &b.result) {
        (None, None) => true,
        (Some(ar), Some(br)) => {
            resolve_wit_type(ar, a_types, 0) == resolve_wit_type(br, b_types, 0)
        }
        _ => false,
    }
}

/// Checks that a compiled component's generated WIT (`generated_wit`) satisfies
/// an external host WIT contract (`contract_wit`):
///
/// - Every world `export` function declared in the contract must be exported by
///   the component with a matching signature.
/// - Every `import` interface (and its called functions) required by the
///   component must be provided by the contract with matching signatures.
pub fn check_wit(generated_wit: &str, contract_wit: &str) -> Result<(), Vec<String>> {
    let generated = WitParser::new(generated_wit)
        .parse_doc()
        .map_err(|e| vec![format!("internal error parsing generated WIT: {e}")])?;
    let contract = WitParser::new(contract_wit)
        .parse_doc()
        .map_err(|e| vec![format!("invalid WIT contract: {e}")])?;

    let gen_world = generated
        .world
        .as_ref()
        .ok_or_else(|| vec!["generated WIT is missing a world".to_string()])?;
    let contract_world = contract
        .world
        .as_ref()
        .ok_or_else(|| vec!["WIT contract is missing a `world` declaration".to_string()])?;

    let mut mismatches = Vec::new();

    // 1. Every contract export must be exported by the component with a matching signature.
    for (exp_name, expected_sig) in &contract_world.export_funcs {
        match gen_world.export_funcs.get(exp_name) {
            None => {
                mismatches.push(format!(
                    "WIT contract mismatch: missing export `{exp_name}` (expected `{}`)",
                    expected_sig.display()
                ));
            }
            Some(actual_sig) => {
                if !wit_funcs_match(
                    actual_sig,
                    &gen_world.types,
                    expected_sig,
                    &contract_world.types,
                ) {
                    mismatches.push(format!(
                        "WIT contract mismatch: export `{exp_name}` has signature `{}`, expected `{}`",
                        actual_sig.display(),
                        expected_sig.display()
                    ));
                }
            }
        }
    }

    // 2. Every component import interface (and each imported function in it) must be
    //    provided by the contract with a matching signature.
    for (iface_name, gen_inline) in &gen_world.import_interfaces {
        let Some(contract_inline) = contract_world.import_interfaces.get(iface_name) else {
            mismatches.push(format!(
                "WIT contract mismatch: component imports `{iface_name}` which is not provided by the WIT contract"
            ));
            continue;
        };
        let gen_iface = gen_inline
            .as_ref()
            .or_else(|| generated.interfaces.get(iface_name));
        let contract_iface = contract_inline
            .as_ref()
            .or_else(|| contract.interfaces.get(iface_name));
        if let (Some(gi), Some(ci)) = (gen_iface, contract_iface) {
            for (fn_name, actual_sig) in &gi.funcs {
                match ci.funcs.get(fn_name) {
                    None => {
                        mismatches.push(format!(
                            "WIT contract mismatch: component imports `{iface_name}.{fn_name}` which is not declared in contract interface `{iface_name}`"
                        ));
                    }
                    Some(expected_sig) => {
                        if !wit_funcs_match(actual_sig, &gi.types, expected_sig, &ci.types) {
                            mismatches.push(format!(
                                "WIT contract mismatch: import `{iface_name}.{fn_name}` has signature `{}`, expected `{}`",
                                actual_sig.display(),
                                expected_sig.display()
                            ));
                        }
                    }
                }
            }
        }
    }

    if mismatches.is_empty() {
        Ok(())
    } else {
        Err(mismatches)
    }
}
