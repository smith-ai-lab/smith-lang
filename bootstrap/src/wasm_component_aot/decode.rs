//! Zero-dependency WebAssembly Component Model binary decoder and structural
//! validator.
//!
//! Decodes Component Model binaries (`\0asm\x0d\x00\x01\x00`) across all
//! standard component sections (0..=12), delegating embedded core modules
//! (section 1) to [`crate::wasm_decode::decode_module`] and
//! [`crate::wasm_decode::validate_module`]. Every malformed, truncated, or
//! out-of-bounds input returns `Err(ComponentDecodeError)` and never panics.

use std::fmt;

use crate::wasm_decode::{self, FuncType, ValType, WasmModule};

/// WebAssembly Component binary magic + version 13 + layer 1
/// (`\0asm\x0d\x00\x01\x00`).
pub const COMPONENT_HEADER: [u8; 8] = [0x00, 0x61, 0x73, 0x6D, 0x0D, 0x00, 0x01, 0x00];

/// Maximum nested component / type recursion depth to guard against malicious
/// deeply-nested inputs.
const MAX_NESTING_DEPTH: usize = 32;

/// Maximum vector element count sanity cap (guards against malformed LEB128
/// lengths requesting gigabytes of allocation before hitting EOF).
const MAX_VEC_PREALLOC: usize = 4096;

/// Returns `true` when `bytes` begins with the 8-byte WebAssembly Component
/// Model header (`\0asm\x0d\x00\x01\x00`).
pub fn is_component_binary(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && bytes[..8] == COMPONENT_HEADER
}

/// Error returned when decoding or validating a WebAssembly Component binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentDecodeError {
    /// Byte offset in the component binary where the error occurred (0 for
    /// component-level validation errors).
    pub offset: usize,
    /// Human-readable description of the error.
    pub message: String,
}

impl ComponentDecodeError {
    pub fn new(offset: usize, message: impl Into<String>) -> Self {
        Self {
            offset,
            message: message.into(),
        }
    }
}

impl fmt::Display for ComponentDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "component decode error at byte {}: {}",
            self.offset, self.message
        )
    }
}

impl std::error::Error for ComponentDecodeError {}

/// Core WebAssembly entity sort used in aliases and core instance export bags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreSort {
    Func,
    Table,
    Memory,
    Global,
    Type,
    Module,
    Instance,
}

/// Component-level entity sort used in aliases, instances, and exports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Core(CoreSort),
    Func,
    Value,
    Type,
    Component,
    Instance,
}

/// Core instance creation expression (Section 2).
#[derive(Clone, Debug, PartialEq)]
pub enum CoreInstanceExpr {
    /// Instantiate a core module with named core instance arguments.
    Instantiate {
        module_idx: u32,
        args: Vec<(String, u32)>,
    },
    /// Inline core export bag mapping names to core items.
    FromExports(Vec<(String, CoreSort, u32)>),
}

/// Core type definition (Section 3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreTypeDef {
    /// Core function signature (`0x60`).
    Func(FuncType),
    /// Core module type (`0x50`) — raw declarations count preserved.
    Module { decl_count: usize },
}

/// Component instance creation expression (Section 5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComponentInstanceExpr {
    /// Instantiate a nested component with named arguments.
    Instantiate {
        component_idx: u32,
        args: Vec<(String, Sort, u32)>,
    },
    /// Inline component export bag.
    FromExports(Vec<(String, Sort, u32)>),
}

/// Target of an alias declaration (Section 6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AliasTarget {
    /// Export of a component instance (`0x00`).
    Export { instance_idx: u32, name: String },
    /// Export of a core instance (`0x01`).
    CoreExport { instance_idx: u32, name: String },
    /// Outer alias (`0x02`) referencing an enclosing component scope.
    Outer { count: u32, idx: u32 },
}

/// An alias entry (Section 6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alias {
    pub sort: Sort,
    pub target: AliasTarget,
}

/// Primitive Component Model value type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PrimValType {
    Bool,
    S8,
    U8,
    S16,
    U16,
    S32,
    U32,
    S64,
    U64,
    F32,
    F64,
    Char,
    String,
}

/// A Component Model value type (either an inline primitive or a type index).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentValType {
    Primitive(PrimValType),
    TypeIdx(u32),
}

/// One case of a Component Model `variant` type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantCase {
    pub name: String,
    pub ty: Option<ComponentValType>,
    pub refines: Option<u32>,
}

/// Component Model function type (`0x40`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentFuncType {
    pub params: Vec<(String, ComponentValType)>,
    pub results: ComponentFuncResults,
}

/// Result list of a Component Model function type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComponentFuncResults {
    /// Single anonymous result (`0x00 <valtype>`).
    Single(ComponentValType),
    /// Named result list (`0x01 <vec(name, valtype)>`); empty means void.
    Named(Vec<(String, ComponentValType)>),
}

impl ComponentFuncResults {
    /// Returns the single result type if there is one (anonymous or 1-element named).
    pub fn single(&self) -> Option<ComponentValType> {
        match self {
            ComponentFuncResults::Single(vt) => Some(*vt),
            ComponentFuncResults::Named(list) if list.len() == 1 => Some(list[0].1),
            ComponentFuncResults::Named(_) => None,
        }
    }
}

/// Type bound for an imported or exported component type (`0x03`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeBound {
    /// Equal to an existing type index (`0x00 <typeidx>`).
    Eq(u32),
    /// Fresh abstract resource type (`0x01`).
    SubResource,
}

/// External descriptor used in imports, exports, and instance type declarations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternDesc {
    CoreModule(u32),
    Func(u32),
    Value(ComponentValType),
    Type(TypeBound),
    Component(u32),
    Instance(u32),
}

/// Declaration inside an `instancetype` (`0x42`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstanceDecl {
    CoreType(CoreTypeDef),
    Type(ComponentTypeDef),
    Alias(Alias),
    Export { name: String, desc: ExternDesc },
}

/// Declaration inside a `componenttype` (`0x41`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComponentDecl {
    CoreType(CoreTypeDef),
    Type(ComponentTypeDef),
    Alias(Alias),
    Import { name: String, desc: ExternDesc },
    Export { name: String, desc: ExternDesc },
}

/// A Component Model type definition (Section 7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComponentTypeDef {
    Primitive(PrimValType),
    Record(Vec<(String, ComponentValType)>),
    Variant(Vec<VariantCase>),
    List(ComponentValType),
    Tuple(Vec<ComponentValType>),
    Flags(Vec<String>),
    Enum(Vec<String>),
    Option(ComponentValType),
    Result {
        ok: Option<ComponentValType>,
        err: Option<ComponentValType>,
    },
    Own(u32),
    Borrow(u32),
    Func(ComponentFuncType),
    Instance(Vec<InstanceDecl>),
    Component(Vec<ComponentDecl>),
    /// Resource type definition (used when introduced via `SubResource` import/type).
    Resource,
}

/// Canonical ABI option on `canon lift` or `canon lower`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanonOpt {
    Utf8,
    Utf16,
    CompactUtf16,
    Memory(u32),
    Realloc(u32),
    PostReturn(u32),
}

/// Canonical ABI string encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StringEncoding {
    #[default]
    Utf8,
    Utf16,
    CompactUtf16,
}

/// Parsed options block for `canon lift` / `canon lower`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CanonOptions {
    pub encoding: StringEncoding,
    pub memory: Option<u32>,
    pub realloc: Option<u32>,
    pub post_return: Option<u32>,
}

impl CanonOptions {
    pub fn from_opts(opts: &[CanonOpt]) -> Result<Self, ComponentDecodeError> {
        let mut out = Self::default();
        let mut seen_enc = false;
        for &opt in opts {
            match opt {
                CanonOpt::Utf8 | CanonOpt::Utf16 | CanonOpt::CompactUtf16 => {
                    if seen_enc {
                        return Err(ComponentDecodeError::new(
                            0,
                            "duplicate string encoding option in canonical section",
                        ));
                    }
                    seen_enc = true;
                    out.encoding = match opt {
                        CanonOpt::Utf8 => StringEncoding::Utf8,
                        CanonOpt::Utf16 => StringEncoding::Utf16,
                        CanonOpt::CompactUtf16 => StringEncoding::CompactUtf16,
                        _ => unreachable!(),
                    };
                }
                CanonOpt::Memory(m) => {
                    if out.memory.is_some() {
                        return Err(ComponentDecodeError::new(
                            0,
                            "duplicate memory option in canonical section",
                        ));
                    }
                    out.memory = Some(m);
                }
                CanonOpt::Realloc(r) => {
                    if out.realloc.is_some() {
                        return Err(ComponentDecodeError::new(
                            0,
                            "duplicate realloc option in canonical section",
                        ));
                    }
                    out.realloc = Some(r);
                }
                CanonOpt::PostReturn(p) => {
                    if out.post_return.is_some() {
                        return Err(ComponentDecodeError::new(
                            0,
                            "duplicate post-return option in canonical section",
                        ));
                    }
                    out.post_return = Some(p);
                }
            }
        }
        Ok(out)
    }
}

/// Canonical section entry (Section 8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Canon {
    /// `canon lift` (`0x00 0x00`): lifts a core function into a component function.
    Lift {
        core_func_idx: u32,
        opts: Vec<CanonOpt>,
        type_idx: u32,
    },
    /// `canon lower` (`0x01 0x00`): lowers a component function into a core function.
    Lower { func_idx: u32, opts: Vec<CanonOpt> },
    /// `canon resource.new` (`0x02`): creates a core func `(i32) -> (i32)`.
    ResourceNew { type_idx: u32 },
    /// `canon resource.drop` (`0x03`): creates a core func `(i32) -> ()`.
    ResourceDrop { type_idx: u32 },
    /// `canon resource.rep` (`0x04`): creates a core func `(i32) -> (i32)`.
    ResourceRep { type_idx: u32 },
}

/// Component start section (Section 9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentStart {
    pub func_idx: u32,
    pub args: Vec<u32>,
    pub results: u32,
}

/// Component import entry (Section 10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentImport {
    pub name: String,
    pub desc: ExternDesc,
}

/// Component export entry (Section 11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentExport {
    pub name: String,
    pub sort: Sort,
    pub idx: u32,
    pub desc: Option<ExternDesc>,
}

/// Ordered declaration event recorded during decoding so index spaces can be
/// reconstructed in exact section order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentEvent {
    CoreModule(usize),
    CoreInstance(usize),
    CoreType(usize),
    NestedComponent(usize),
    Instance(usize),
    Alias(usize),
    Type(usize),
    Canon(usize),
    Import(usize),
    Export(usize),
    Start,
}

/// A decoded WebAssembly Component Model binary.
#[derive(Clone, Debug, Default)]
pub struct WasmComponent {
    pub custom_sections: Vec<(String, Vec<u8>)>,
    pub core_modules: Vec<WasmModule>,
    pub core_instances: Vec<CoreInstanceExpr>,
    pub core_types: Vec<CoreTypeDef>,
    pub nested_components: Vec<WasmComponent>,
    pub instances: Vec<ComponentInstanceExpr>,
    pub aliases: Vec<Alias>,
    pub types: Vec<ComponentTypeDef>,
    pub canons: Vec<Canon>,
    pub start: Option<ComponentStart>,
    pub imports: Vec<ComponentImport>,
    pub exports: Vec<ComponentExport>,
    /// Exact declaration order of all items across interleaved sections.
    pub events: Vec<ComponentEvent>,
}

// ============================================================================
// Binary Reader
// ============================================================================

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    base_offset: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], base_offset: usize) -> Self {
        Self {
            data,
            pos: 0,
            base_offset,
        }
    }

    fn abs_offset(&self) -> usize {
        self.base_offset + self.pos
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn err(&self, msg: impl Into<String>) -> ComponentDecodeError {
        ComponentDecodeError::new(self.abs_offset(), msg)
    }

    fn byte(&mut self) -> Result<u8, ComponentDecodeError> {
        if self.pos >= self.data.len() {
            return Err(self.err("unexpected end of component binary"));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8], ComponentDecodeError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| self.err("byte length overflow"))?;
        if end > self.data.len() {
            return Err(self.err(format!(
                "unexpected EOF reading {n} bytes (only {} remaining)",
                self.remaining()
            )));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32, ComponentDecodeError> {
        let start = self.abs_offset();
        let mut result = 0u32;
        let mut shift = 0u32;
        for i in 0..5 {
            let b = self.byte()?;
            if i == 4 && (b & 0xF0) != 0 {
                return Err(ComponentDecodeError::new(start, "u32 LEB128 overflow"));
            }
            result |= u32::from(b & 0x7F) << shift;
            if (b & 0x80) == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err(ComponentDecodeError::new(start, "u32 LEB128 too long"))
    }

    fn s33(&mut self) -> Result<i64, ComponentDecodeError> {
        let start = self.abs_offset();
        let mut result = 0i64;
        let mut shift = 0u32;
        for _ in 0..5 {
            let b = self.byte()?;
            result |= i64::from(b & 0x7F) << shift;
            shift += 7;
            if (b & 0x80) == 0 {
                if shift < 64 && (b & 0x40) != 0 {
                    result |= !0i64 << shift;
                }
                return Ok(result);
            }
        }
        Err(ComponentDecodeError::new(start, "s33 LEB128 overflow"))
    }

    fn name(&mut self) -> Result<String, ComponentDecodeError> {
        let start = self.abs_offset();
        let len = self.u32()? as usize;
        let raw = self.bytes(len)?;
        std::str::from_utf8(raw)
            .map(str::to_string)
            .map_err(|e| ComponentDecodeError::new(start, format!("invalid UTF-8 name: {e}")))
    }

    fn import_or_export_name(&mut self) -> Result<String, ComponentDecodeError> {
        let kind = self.byte()?;
        match kind {
            0x00 | 0x01 => self.name(),
            other => Err(self.err(format!("invalid import/export name kind {other:#x}"))),
        }
    }

    fn vec_count(&mut self) -> Result<usize, ComponentDecodeError> {
        let n = self.u32()? as usize;
        if n > self.remaining() {
            return Err(self.err(format!(
                "vector count {n} exceeds remaining {} bytes",
                self.remaining()
            )));
        }
        Ok(n)
    }

    fn core_sort(&mut self) -> Result<CoreSort, ComponentDecodeError> {
        match self.byte()? {
            0x00 => Ok(CoreSort::Func),
            0x01 => Ok(CoreSort::Table),
            0x02 => Ok(CoreSort::Memory),
            0x03 => Ok(CoreSort::Global),
            0x10 => Ok(CoreSort::Type),
            0x11 => Ok(CoreSort::Module),
            0x12 => Ok(CoreSort::Instance),
            other => Err(self.err(format!("unknown core sort {other:#x}"))),
        }
    }

    fn sort(&mut self) -> Result<Sort, ComponentDecodeError> {
        match self.byte()? {
            0x00 => Ok(Sort::Core(self.core_sort()?)),
            0x01 => Ok(Sort::Func),
            0x02 => Ok(Sort::Value),
            0x03 => Ok(Sort::Type),
            0x04 => Ok(Sort::Component),
            0x05 => Ok(Sort::Instance),
            other => Err(self.err(format!("unknown component sort {other:#x}"))),
        }
    }

    fn valtype(&mut self) -> Result<ComponentValType, ComponentDecodeError> {
        let start = self.abs_offset();
        let v = self.s33()?;
        if v >= 0 {
            let idx = u32::try_from(v).map_err(|_| {
                ComponentDecodeError::new(start, format!("valtype index {v} overflows u32"))
            })?;
            Ok(ComponentValType::TypeIdx(idx))
        } else if (-128..0).contains(&v) {
            let byte = (v & 0x7F) as u8;
            let prim = decode_prim_byte(byte).ok_or_else(|| {
                ComponentDecodeError::new(start, format!("unknown primitive valtype {byte:#x}"))
            })?;
            Ok(ComponentValType::Primitive(prim))
        } else {
            Err(ComponentDecodeError::new(
                start,
                format!("invalid primitive valtype encoding {v}"),
            ))
        }
    }

    fn externdesc(&mut self) -> Result<ExternDesc, ComponentDecodeError> {
        match self.byte()? {
            0x00 => {
                let sub = self.byte()?;
                if sub != 0x11 {
                    return Err(self.err(format!(
                        "expected core:module (0x11) after 0x00 in externdesc, got {sub:#x}"
                    )));
                }
                Ok(ExternDesc::CoreModule(self.u32()?))
            }
            0x01 => Ok(ExternDesc::Func(self.u32()?)),
            0x02 => Ok(ExternDesc::Value(self.valtype()?)),
            0x03 => {
                let bound = match self.byte()? {
                    0x00 => TypeBound::Eq(self.u32()?),
                    0x01 => TypeBound::SubResource,
                    other => return Err(self.err(format!("unknown typebound {other:#x}"))),
                };
                Ok(ExternDesc::Type(bound))
            }
            0x04 => Ok(ExternDesc::Component(self.u32()?)),
            0x05 => Ok(ExternDesc::Instance(self.u32()?)),
            other => Err(self.err(format!("unknown externdesc tag {other:#x}"))),
        }
    }

    fn alias(&mut self) -> Result<Alias, ComponentDecodeError> {
        let sort = self.sort()?;
        let target = match self.byte()? {
            0x00 => {
                let instance_idx = self.u32()?;
                let name = self.name()?;
                AliasTarget::Export { instance_idx, name }
            }
            0x01 => {
                let instance_idx = self.u32()?;
                let name = self.name()?;
                AliasTarget::CoreExport { instance_idx, name }
            }
            0x02 => {
                let count = self.u32()?;
                let idx = self.u32()?;
                AliasTarget::Outer { count, idx }
            }
            other => return Err(self.err(format!("unknown alias target {other:#x}"))),
        };
        Ok(Alias { sort, target })
    }

    fn core_valtype(&mut self) -> Result<ValType, ComponentDecodeError> {
        match self.byte()? {
            0x7F => Ok(ValType::I32),
            0x7E => Ok(ValType::I64),
            0x7D => Ok(ValType::F32),
            0x7C => Ok(ValType::F64),
            0x70 => Ok(ValType::FuncRef),
            0x6F => Ok(ValType::ExternRef),
            other => Err(self.err(format!("unknown core valtype {other:#x}"))),
        }
    }

    fn core_type(&mut self, depth: usize) -> Result<CoreTypeDef, ComponentDecodeError> {
        if depth > MAX_NESTING_DEPTH {
            return Err(self.err("core type nesting depth exceeded"));
        }
        match self.byte()? {
            0x60 => {
                let np = self.vec_count()?;
                let mut params = Vec::with_capacity(np.min(MAX_VEC_PREALLOC));
                for _ in 0..np {
                    params.push(self.core_valtype()?);
                }
                let nr = self.vec_count()?;
                let mut results = Vec::with_capacity(nr.min(MAX_VEC_PREALLOC));
                for _ in 0..nr {
                    results.push(self.core_valtype()?);
                }
                Ok(CoreTypeDef::Func(FuncType { params, results }))
            }
            0x50 => {
                // Core module type: skip/validate declarations structurally.
                let n = self.vec_count()?;
                for _ in 0..n {
                    match self.byte()? {
                        0x00 => {
                            // import: module name, field name, importdesc
                            let _ = self.name()?;
                            let _ = self.name()?;
                            self.skip_core_importdesc()?;
                        }
                        0x01 => {
                            // nested core type
                            let _ = self.core_type(depth + 1)?;
                        }
                        0x02 => {
                            // core alias (outer)
                            let _ = self.core_sort()?;
                            let target = self.byte()?;
                            if target != 0x01 {
                                return Err(self.err(format!(
                                    "unexpected core module type alias target {target:#x}"
                                )));
                            }
                            let _ = self.u32()?;
                            let _ = self.u32()?;
                        }
                        0x03 => {
                            // export: name, importdesc
                            let _ = self.name()?;
                            self.skip_core_importdesc()?;
                        }
                        other => {
                            return Err(self
                                .err(format!("unknown core module type declaration {other:#x}")));
                        }
                    }
                }
                Ok(CoreTypeDef::Module { decl_count: n })
            }
            other => Err(self.err(format!("unknown core type tag {other:#x}"))),
        }
    }

    fn skip_core_importdesc(&mut self) -> Result<(), ComponentDecodeError> {
        match self.byte()? {
            0x00 => {
                let _ = self.u32()?;
            }
            0x01 => {
                let _ = self.core_valtype()?;
                self.skip_core_limits()?;
            }
            0x02 => {
                self.skip_core_limits()?;
            }
            0x03 => {
                let _ = self.core_valtype()?;
                let m = self.byte()?;
                if m > 1 {
                    return Err(self.err(format!("invalid core global mutability {m:#x}")));
                }
            }
            other => return Err(self.err(format!("unknown core importdesc {other:#x}"))),
        }
        Ok(())
    }

    fn skip_core_limits(&mut self) -> Result<(), ComponentDecodeError> {
        match self.byte()? {
            0x00 => {
                let _ = self.u32()?;
            }
            0x01 => {
                let _ = self.u32()?;
                let _ = self.u32()?;
            }
            other => return Err(self.err(format!("invalid core limits flag {other:#x}"))),
        }
        Ok(())
    }

    fn component_type(&mut self, depth: usize) -> Result<ComponentTypeDef, ComponentDecodeError> {
        if depth > MAX_NESTING_DEPTH {
            return Err(self.err("component type nesting depth exceeded"));
        }
        let tag = self.byte()?;
        if let Some(prim) = decode_prim_byte(tag) {
            return Ok(ComponentTypeDef::Primitive(prim));
        }
        match tag {
            0x72 => {
                // record
                let n = self.vec_count()?;
                let mut fields = Vec::with_capacity(n.min(MAX_VEC_PREALLOC));
                for _ in 0..n {
                    let name = self.name()?;
                    let vt = self.valtype()?;
                    fields.push((name, vt));
                }
                Ok(ComponentTypeDef::Record(fields))
            }
            0x71 => {
                // variant
                let n = self.vec_count()?;
                let mut cases = Vec::with_capacity(n.min(MAX_VEC_PREALLOC));
                for _ in 0..n {
                    let name = self.name()?;
                    let ty = match self.byte()? {
                        0x00 => None,
                        0x01 => Some(self.valtype()?),
                        other => {
                            return Err(
                                self.err(format!("invalid variant case payload flag {other:#x}"))
                            );
                        }
                    };
                    let refines = match self.byte()? {
                        0x00 => None,
                        0x01 => Some(self.u32()?),
                        other => {
                            return Err(
                                self.err(format!("invalid variant case refines flag {other:#x}"))
                            );
                        }
                    };
                    cases.push(VariantCase { name, ty, refines });
                }
                Ok(ComponentTypeDef::Variant(cases))
            }
            0x70 => Ok(ComponentTypeDef::List(self.valtype()?)),
            0x6F => {
                // tuple
                let n = self.vec_count()?;
                let mut elems = Vec::with_capacity(n.min(MAX_VEC_PREALLOC));
                for _ in 0..n {
                    elems.push(self.valtype()?);
                }
                Ok(ComponentTypeDef::Tuple(elems))
            }
            0x6E => {
                // flags
                let n = self.vec_count()?;
                let mut labels = Vec::with_capacity(n.min(MAX_VEC_PREALLOC));
                for _ in 0..n {
                    labels.push(self.name()?);
                }
                Ok(ComponentTypeDef::Flags(labels))
            }
            0x6D => {
                // enum
                let n = self.vec_count()?;
                let mut labels = Vec::with_capacity(n.min(MAX_VEC_PREALLOC));
                for _ in 0..n {
                    labels.push(self.name()?);
                }
                Ok(ComponentTypeDef::Enum(labels))
            }
            0x6B => Ok(ComponentTypeDef::Option(self.valtype()?)),
            0x6A => {
                let ok = match self.byte()? {
                    0x00 => None,
                    0x01 => Some(self.valtype()?),
                    other => {
                        return Err(self.err(format!("invalid result ok flag {other:#x}")));
                    }
                };
                let err = match self.byte()? {
                    0x00 => None,
                    0x01 => Some(self.valtype()?),
                    other => {
                        return Err(self.err(format!("invalid result err flag {other:#x}")));
                    }
                };
                Ok(ComponentTypeDef::Result { ok, err })
            }
            0x69 => Ok(ComponentTypeDef::Own(self.u32()?)),
            0x68 => Ok(ComponentTypeDef::Borrow(self.u32()?)),
            0x40 => {
                // functype
                let np = self.vec_count()?;
                let mut params = Vec::with_capacity(np.min(MAX_VEC_PREALLOC));
                for _ in 0..np {
                    let name = self.name()?;
                    let vt = self.valtype()?;
                    params.push((name, vt));
                }
                let results = match self.byte()? {
                    0x00 => ComponentFuncResults::Single(self.valtype()?),
                    0x01 => {
                        let nr = self.vec_count()?;
                        let mut named = Vec::with_capacity(nr.min(MAX_VEC_PREALLOC));
                        for _ in 0..nr {
                            let name = self.name()?;
                            let vt = self.valtype()?;
                            named.push((name, vt));
                        }
                        ComponentFuncResults::Named(named)
                    }
                    other => {
                        return Err(self.err(format!("invalid functype resultlist tag {other:#x}")));
                    }
                };
                Ok(ComponentTypeDef::Func(ComponentFuncType {
                    params,
                    results,
                }))
            }
            0x41 => {
                // componenttype
                let n = self.vec_count()?;
                let mut decls = Vec::with_capacity(n.min(MAX_VEC_PREALLOC));
                for _ in 0..n {
                    match self.byte()? {
                        0x00 => decls.push(ComponentDecl::CoreType(self.core_type(depth + 1)?)),
                        0x01 => decls.push(ComponentDecl::Type(self.component_type(depth + 1)?)),
                        0x02 => decls.push(ComponentDecl::Alias(self.alias()?)),
                        0x03 => {
                            let name = self.import_or_export_name()?;
                            let desc = self.externdesc()?;
                            decls.push(ComponentDecl::Import { name, desc });
                        }
                        0x04 => {
                            let name = self.import_or_export_name()?;
                            let desc = self.externdesc()?;
                            decls.push(ComponentDecl::Export { name, desc });
                        }
                        other => {
                            return Err(self.err(format!("unknown componenttype decl {other:#x}")));
                        }
                    }
                }
                Ok(ComponentTypeDef::Component(decls))
            }
            0x42 => {
                // instancetype
                let n = self.vec_count()?;
                let mut decls = Vec::with_capacity(n.min(MAX_VEC_PREALLOC));
                for _ in 0..n {
                    match self.byte()? {
                        0x00 => decls.push(InstanceDecl::CoreType(self.core_type(depth + 1)?)),
                        0x01 => decls.push(InstanceDecl::Type(self.component_type(depth + 1)?)),
                        0x02 => decls.push(InstanceDecl::Alias(self.alias()?)),
                        0x04 => {
                            let name = self.import_or_export_name()?;
                            let desc = self.externdesc()?;
                            decls.push(InstanceDecl::Export { name, desc });
                        }
                        other => {
                            return Err(self.err(format!("unknown instancetype decl {other:#x}")));
                        }
                    }
                }
                Ok(ComponentTypeDef::Instance(decls))
            }
            other => Err(self.err(format!("unknown component type tag {other:#x}"))),
        }
    }

    fn canon_opts(&mut self) -> Result<Vec<CanonOpt>, ComponentDecodeError> {
        let n = self.vec_count()?;
        let mut opts = Vec::with_capacity(n.min(MAX_VEC_PREALLOC));
        for _ in 0..n {
            match self.byte()? {
                0x00 => opts.push(CanonOpt::Utf8),
                0x01 => opts.push(CanonOpt::Utf16),
                0x02 => opts.push(CanonOpt::CompactUtf16),
                0x03 => opts.push(CanonOpt::Memory(self.u32()?)),
                0x04 => opts.push(CanonOpt::Realloc(self.u32()?)),
                0x05 => opts.push(CanonOpt::PostReturn(self.u32()?)),
                other => return Err(self.err(format!("unknown canonopt {other:#x}"))),
            }
        }
        Ok(opts)
    }
}

fn decode_prim_byte(tag: u8) -> Option<PrimValType> {
    match tag {
        0x7F => Some(PrimValType::Bool),
        0x7E => Some(PrimValType::S8),
        0x7D => Some(PrimValType::U8),
        0x7C => Some(PrimValType::S16),
        0x7B => Some(PrimValType::U16),
        0x7A => Some(PrimValType::S32),
        0x79 => Some(PrimValType::U32),
        0x78 => Some(PrimValType::S64),
        0x77 => Some(PrimValType::U64),
        0x76 => Some(PrimValType::F32),
        0x75 => Some(PrimValType::F64),
        0x74 => Some(PrimValType::Char),
        0x73 => Some(PrimValType::String),
        _ => None,
    }
}

// ============================================================================
// Public Decode & Validate Entry Points
// ============================================================================

/// Decodes a WebAssembly Component Model binary into a [`WasmComponent`].
///
/// Validates all embedded core modules via [`wasm_decode::decode_module`] and
/// [`wasm_decode::validate_module`], and verifies component-level index bounds.
pub fn decode_component(bytes: &[u8]) -> Result<WasmComponent, ComponentDecodeError> {
    decode_component_inner(bytes, 0, 0)
}

fn decode_component_inner(
    bytes: &[u8],
    base_offset: usize,
    depth: usize,
) -> Result<WasmComponent, ComponentDecodeError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(ComponentDecodeError::new(
            base_offset,
            "component nesting depth exceeded",
        ));
    }
    if bytes.len() < 8 {
        return Err(ComponentDecodeError::new(
            base_offset,
            format!(
                "component binary shorter than 8-byte header ({} bytes)",
                bytes.len()
            ),
        ));
    }
    if bytes[..8] != COMPONENT_HEADER {
        return Err(ComponentDecodeError::new(
            base_offset,
            format!(
                "invalid component header: expected {:02x?}, got {:02x?}",
                COMPONENT_HEADER,
                &bytes[..8]
            ),
        ));
    }

    let mut comp = WasmComponent::default();
    let mut r = Reader::new(&bytes[8..], base_offset + 8);

    while r.remaining() > 0 {
        let sec_offset = r.abs_offset();
        let sec_id = r.byte()?;
        let sec_len = r.u32()? as usize;
        let payload_offset = r.abs_offset();
        let payload = r.bytes(sec_len)?;
        let mut s = Reader::new(payload, payload_offset);

        match sec_id {
            0 => {
                // Custom section: name + arbitrary data bytes.
                let name = s.name()?;
                let rest = payload[s.pos..].to_vec();
                comp.custom_sections.push((name, rest));
            }
            1 => {
                // Core Module section: decode & validate embedded core Wasm binary.
                let core_mod = wasm_decode::decode_module(payload).map_err(|e| {
                    ComponentDecodeError::new(
                        payload_offset + e.offset,
                        format!("embedded core module decode error: {}", e.message),
                    )
                })?;
                wasm_decode::validate_module(&core_mod).map_err(|e| {
                    ComponentDecodeError::new(
                        payload_offset,
                        format!("embedded core module validation error: {}", e.message),
                    )
                })?;
                let idx = comp.core_modules.len();
                comp.core_modules.push(core_mod);
                comp.events.push(ComponentEvent::CoreModule(idx));
            }
            2 => {
                // Core Instance section.
                let count = s.vec_count()?;
                for _ in 0..count {
                    let expr = match s.byte()? {
                        0x00 => {
                            let module_idx = s.u32()?;
                            let nargs = s.vec_count()?;
                            let mut args = Vec::with_capacity(nargs.min(MAX_VEC_PREALLOC));
                            for _ in 0..nargs {
                                let name = s.name()?;
                                let kind = s.byte()?;
                                if kind != 0x12 {
                                    return Err(s.err(format!(
                                        "expected core:instance arg kind 0x12, got {kind:#x}"
                                    )));
                                }
                                let inst_idx = s.u32()?;
                                args.push((name, inst_idx));
                            }
                            CoreInstanceExpr::Instantiate { module_idx, args }
                        }
                        0x01 => {
                            let nexports = s.vec_count()?;
                            let mut exports = Vec::with_capacity(nexports.min(MAX_VEC_PREALLOC));
                            for _ in 0..nexports {
                                let name = s.name()?;
                                let sort = s.core_sort()?;
                                let idx = s.u32()?;
                                exports.push((name, sort, idx));
                            }
                            CoreInstanceExpr::FromExports(exports)
                        }
                        other => {
                            return Err(s.err(format!("unknown core instance kind {other:#x}")));
                        }
                    };
                    let idx = comp.core_instances.len();
                    comp.core_instances.push(expr);
                    comp.events.push(ComponentEvent::CoreInstance(idx));
                }
                if s.remaining() != 0 {
                    return Err(s.err("trailing bytes in core instance section"));
                }
            }
            3 => {
                // Core Type section.
                let count = s.vec_count()?;
                for _ in 0..count {
                    let ct = s.core_type(0)?;
                    let idx = comp.core_types.len();
                    comp.core_types.push(ct);
                    comp.events.push(ComponentEvent::CoreType(idx));
                }
                if s.remaining() != 0 {
                    return Err(s.err("trailing bytes in core type section"));
                }
            }
            4 => {
                // Nested Component section.
                let nested = decode_component_inner(payload, payload_offset, depth + 1)?;
                let idx = comp.nested_components.len();
                comp.nested_components.push(nested);
                comp.events.push(ComponentEvent::NestedComponent(idx));
            }
            5 => {
                // Component Instance section.
                let count = s.vec_count()?;
                for _ in 0..count {
                    let expr = match s.byte()? {
                        0x00 => {
                            let component_idx = s.u32()?;
                            let nargs = s.vec_count()?;
                            let mut args = Vec::with_capacity(nargs.min(MAX_VEC_PREALLOC));
                            for _ in 0..nargs {
                                let name = s.name()?;
                                let sort = s.sort()?;
                                let idx = s.u32()?;
                                args.push((name, sort, idx));
                            }
                            ComponentInstanceExpr::Instantiate {
                                component_idx,
                                args,
                            }
                        }
                        0x01 => {
                            let nexports = s.vec_count()?;
                            let mut exports = Vec::with_capacity(nexports.min(MAX_VEC_PREALLOC));
                            for _ in 0..nexports {
                                let name = s.import_or_export_name()?;
                                let sort = s.sort()?;
                                let idx = s.u32()?;
                                exports.push((name, sort, idx));
                            }
                            ComponentInstanceExpr::FromExports(exports)
                        }
                        other => {
                            return Err(
                                s.err(format!("unknown component instance kind {other:#x}"))
                            );
                        }
                    };
                    let idx = comp.instances.len();
                    comp.instances.push(expr);
                    comp.events.push(ComponentEvent::Instance(idx));
                }
                if s.remaining() != 0 {
                    return Err(s.err("trailing bytes in component instance section"));
                }
            }
            6 => {
                // Alias section.
                let count = s.vec_count()?;
                for _ in 0..count {
                    let alias = s.alias()?;
                    let idx = comp.aliases.len();
                    comp.aliases.push(alias);
                    comp.events.push(ComponentEvent::Alias(idx));
                }
                if s.remaining() != 0 {
                    return Err(s.err("trailing bytes in alias section"));
                }
            }
            7 => {
                // Component Type section.
                let count = s.vec_count()?;
                for _ in 0..count {
                    let ty = s.component_type(0)?;
                    let idx = comp.types.len();
                    comp.types.push(ty);
                    comp.events.push(ComponentEvent::Type(idx));
                }
                if s.remaining() != 0 {
                    return Err(s.err("trailing bytes in component type section"));
                }
            }
            8 => {
                // Canonical section.
                let count = s.vec_count()?;
                for _ in 0..count {
                    let canon = match s.byte()? {
                        0x00 => {
                            if s.byte()? != 0x00 {
                                return Err(s.err("expected 0x00 func tag in canon lift"));
                            }
                            let core_func_idx = s.u32()?;
                            let opts = s.canon_opts()?;
                            let type_idx = s.u32()?;
                            Canon::Lift {
                                core_func_idx,
                                opts,
                                type_idx,
                            }
                        }
                        0x01 => {
                            if s.byte()? != 0x00 {
                                return Err(s.err("expected 0x00 func tag in canon lower"));
                            }
                            let func_idx = s.u32()?;
                            let opts = s.canon_opts()?;
                            Canon::Lower { func_idx, opts }
                        }
                        0x02 => Canon::ResourceNew { type_idx: s.u32()? },
                        0x03 => Canon::ResourceDrop { type_idx: s.u32()? },
                        0x04 => Canon::ResourceRep { type_idx: s.u32()? },
                        other => return Err(s.err(format!("unknown canon opcode {other:#x}"))),
                    };
                    let idx = comp.canons.len();
                    comp.canons.push(canon);
                    comp.events.push(ComponentEvent::Canon(idx));
                }
                if s.remaining() != 0 {
                    return Err(s.err("trailing bytes in canonical section"));
                }
            }
            9 => {
                // Start section.
                if comp.start.is_some() {
                    return Err(ComponentDecodeError::new(
                        sec_offset,
                        "duplicate component start section",
                    ));
                }
                let func_idx = s.u32()?;
                let nargs = s.vec_count()?;
                let mut args = Vec::with_capacity(nargs.min(MAX_VEC_PREALLOC));
                for _ in 0..nargs {
                    args.push(s.u32()?);
                }
                let results = s.u32()?;
                if s.remaining() != 0 {
                    return Err(s.err("trailing bytes in start section"));
                }
                comp.start = Some(ComponentStart {
                    func_idx,
                    args,
                    results,
                });
                comp.events.push(ComponentEvent::Start);
            }
            10 => {
                // Import section.
                let count = s.vec_count()?;
                for _ in 0..count {
                    let name = s.import_or_export_name()?;
                    let desc = s.externdesc()?;
                    let idx = comp.imports.len();
                    comp.imports.push(ComponentImport { name, desc });
                    comp.events.push(ComponentEvent::Import(idx));
                }
                if s.remaining() != 0 {
                    return Err(s.err("trailing bytes in import section"));
                }
            }
            11 => {
                // Export section.
                let count = s.vec_count()?;
                for _ in 0..count {
                    let name = s.import_or_export_name()?;
                    let sort = s.sort()?;
                    let idx = s.u32()?;
                    let desc = match s.byte()? {
                        0x00 => None,
                        0x01 => Some(s.externdesc()?),
                        other => {
                            return Err(
                                s.err(format!("invalid export type ascription flag {other:#x}"))
                            );
                        }
                    };
                    let eidx = comp.exports.len();
                    comp.exports.push(ComponentExport {
                        name,
                        sort,
                        idx,
                        desc,
                    });
                    comp.events.push(ComponentEvent::Export(eidx));
                }
                if s.remaining() != 0 {
                    return Err(s.err("trailing bytes in export section"));
                }
            }
            12 => {
                return Err(ComponentDecodeError::new(
                    sec_offset,
                    "component value section (12) is not supported",
                ));
            }
            other => {
                return Err(ComponentDecodeError::new(
                    sec_offset,
                    format!("unknown component section id {other}"),
                ));
            }
        }
    }

    validate_component_structure(&comp)?;
    Ok(comp)
}

/// Validates index bounds across all component and core index spaces in exact
/// declaration order.
pub fn validate_component_structure(comp: &WasmComponent) -> Result<(), ComponentDecodeError> {
    let mut core_modules = 0u32;
    let mut core_instances = 0u32;
    let mut core_funcs = 0u32;
    let mut core_tables = 0u32;
    let mut core_memories = 0u32;
    let mut core_globals = 0u32;
    let mut core_types = 0u32;
    let mut comp_types = 0u32;
    let mut comp_instances = 0u32;
    let mut comp_funcs = 0u32;
    let mut comp_values = 0u32;
    let mut nested_comps = 0u32;

    let check_valtype =
        |vt: ComponentValType, max_types: u32| -> Result<(), ComponentDecodeError> {
            if let ComponentValType::TypeIdx(idx) = vt
                && idx >= max_types
            {
                return Err(ComponentDecodeError::new(
                    0,
                    format!("valtype index {idx} out of bounds ({max_types} types defined)"),
                ));
            }
            Ok(())
        };

    for &ev in &comp.events {
        match ev {
            ComponentEvent::CoreModule(_) => core_modules += 1,
            ComponentEvent::CoreType(_) => core_types += 1,
            ComponentEvent::NestedComponent(_) => nested_comps += 1,
            ComponentEvent::CoreInstance(i) => {
                match &comp.core_instances[i] {
                    CoreInstanceExpr::Instantiate { module_idx, args } => {
                        if *module_idx >= core_modules {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!(
                                    "core instance references out-of-bounds core module {module_idx}"
                                ),
                            ));
                        }
                        for (_, inst_idx) in args {
                            if *inst_idx >= core_instances {
                                return Err(ComponentDecodeError::new(
                                    0,
                                    format!(
                                        "core instantiate arg references out-of-bounds core instance {inst_idx}"
                                    ),
                                ));
                            }
                        }
                    }
                    CoreInstanceExpr::FromExports(exports) => {
                        for (_, sort, idx) in exports {
                            let limit = match sort {
                                CoreSort::Func => core_funcs,
                                CoreSort::Table => core_tables,
                                CoreSort::Memory => core_memories,
                                CoreSort::Global => core_globals,
                                CoreSort::Type => core_types,
                                CoreSort::Module => core_modules,
                                CoreSort::Instance => core_instances,
                            };
                            if *idx >= limit {
                                return Err(ComponentDecodeError::new(
                                    0,
                                    format!(
                                        "inline core instance references out-of-bounds {sort:?} {idx}"
                                    ),
                                ));
                            }
                        }
                    }
                }
                core_instances += 1;
            }
            ComponentEvent::Instance(i) => {
                match &comp.instances[i] {
                    ComponentInstanceExpr::Instantiate {
                        component_idx,
                        args,
                    } => {
                        if *component_idx >= nested_comps {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!(
                                    "component instantiate references out-of-bounds component {component_idx}"
                                ),
                            ));
                        }
                        for (_, sort, idx) in args {
                            check_sort_bounds(
                                *sort,
                                *idx,
                                core_funcs,
                                core_tables,
                                core_memories,
                                core_globals,
                                core_types,
                                core_modules,
                                core_instances,
                                comp_funcs,
                                comp_values,
                                comp_types,
                                nested_comps,
                                comp_instances,
                            )?;
                        }
                    }
                    ComponentInstanceExpr::FromExports(exports) => {
                        for (_, sort, idx) in exports {
                            check_sort_bounds(
                                *sort,
                                *idx,
                                core_funcs,
                                core_tables,
                                core_memories,
                                core_globals,
                                core_types,
                                core_modules,
                                core_instances,
                                comp_funcs,
                                comp_values,
                                comp_types,
                                nested_comps,
                                comp_instances,
                            )?;
                        }
                    }
                }
                comp_instances += 1;
            }
            ComponentEvent::Alias(i) => {
                let alias = &comp.aliases[i];
                match &alias.target {
                    AliasTarget::Export { instance_idx, .. } => {
                        if *instance_idx >= comp_instances {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!(
                                    "alias references out-of-bounds component instance {instance_idx}"
                                ),
                            ));
                        }
                    }
                    AliasTarget::CoreExport { instance_idx, .. } => {
                        if *instance_idx >= core_instances {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!(
                                    "core alias references out-of-bounds core instance {instance_idx}"
                                ),
                            ));
                        }
                    }
                    AliasTarget::Outer { .. } => {}
                }
                match alias.sort {
                    Sort::Core(CoreSort::Func) => core_funcs += 1,
                    Sort::Core(CoreSort::Table) => core_tables += 1,
                    Sort::Core(CoreSort::Memory) => core_memories += 1,
                    Sort::Core(CoreSort::Global) => core_globals += 1,
                    Sort::Core(CoreSort::Type) => core_types += 1,
                    Sort::Core(CoreSort::Module) => core_modules += 1,
                    Sort::Core(CoreSort::Instance) => core_instances += 1,
                    Sort::Func => comp_funcs += 1,
                    Sort::Value => comp_values += 1,
                    Sort::Type => comp_types += 1,
                    Sort::Component => nested_comps += 1,
                    Sort::Instance => comp_instances += 1,
                }
            }
            ComponentEvent::Type(i) => {
                validate_type_def(&comp.types[i], comp_types)?;
                comp_types += 1;
            }
            ComponentEvent::Canon(i) => match &comp.canons[i] {
                Canon::Lift {
                    core_func_idx,
                    opts,
                    type_idx,
                } => {
                    if *core_func_idx >= core_funcs {
                        return Err(ComponentDecodeError::new(
                            0,
                            format!(
                                "canon lift references out-of-bounds core func {core_func_idx}"
                            ),
                        ));
                    }
                    validate_canon_opts_bounds(opts, core_memories, core_funcs)?;
                    if *type_idx >= comp_types {
                        return Err(ComponentDecodeError::new(
                            0,
                            format!("canon lift references out-of-bounds type {type_idx}"),
                        ));
                    }
                    comp_funcs += 1;
                }
                Canon::Lower { func_idx, opts } => {
                    if *func_idx >= comp_funcs {
                        return Err(ComponentDecodeError::new(
                            0,
                            format!(
                                "canon lower references out-of-bounds component func {func_idx}"
                            ),
                        ));
                    }
                    validate_canon_opts_bounds(opts, core_memories, core_funcs)?;
                    core_funcs += 1;
                }
                Canon::ResourceNew { type_idx }
                | Canon::ResourceDrop { type_idx }
                | Canon::ResourceRep { type_idx } => {
                    if *type_idx >= comp_types {
                        return Err(ComponentDecodeError::new(
                            0,
                            format!("canon resource op references out-of-bounds type {type_idx}"),
                        ));
                    }
                    core_funcs += 1;
                }
            },
            ComponentEvent::Import(i) => {
                let imp = &comp.imports[i];
                match imp.desc {
                    ExternDesc::CoreModule(ty) => {
                        if ty >= core_types {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!(
                                    "import `{}` references out-of-bounds core type {ty}",
                                    imp.name
                                ),
                            ));
                        }
                        core_modules += 1;
                    }
                    ExternDesc::Func(ty) => {
                        if ty >= comp_types {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!("import `{}` references out-of-bounds type {ty}", imp.name),
                            ));
                        }
                        comp_funcs += 1;
                    }
                    ExternDesc::Value(vt) => {
                        check_valtype(vt, comp_types)?;
                        comp_values += 1;
                    }
                    ExternDesc::Type(bound) => {
                        if let TypeBound::Eq(ty) = bound
                            && ty >= comp_types
                        {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!(
                                    "type import `{}` references out-of-bounds type {ty}",
                                    imp.name
                                ),
                            ));
                        }
                        comp_types += 1;
                    }
                    ExternDesc::Component(ty) => {
                        if ty >= comp_types {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!(
                                    "component import `{}` references out-of-bounds type {ty}",
                                    imp.name
                                ),
                            ));
                        }
                        nested_comps += 1;
                    }
                    ExternDesc::Instance(ty) => {
                        if ty >= comp_types {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!(
                                    "instance import `{}` references out-of-bounds type {ty}",
                                    imp.name
                                ),
                            ));
                        }
                        comp_instances += 1;
                    }
                }
            }
            ComponentEvent::Export(i) => {
                let exp = &comp.exports[i];
                check_sort_bounds(
                    exp.sort,
                    exp.idx,
                    core_funcs,
                    core_tables,
                    core_memories,
                    core_globals,
                    core_types,
                    core_modules,
                    core_instances,
                    comp_funcs,
                    comp_values,
                    comp_types,
                    nested_comps,
                    comp_instances,
                )?;
                // Per the Component Model spec, exporting an entity also adds a
                // new index to its sort's index space.
                match exp.sort {
                    Sort::Core(CoreSort::Func) => core_funcs += 1,
                    Sort::Core(CoreSort::Table) => core_tables += 1,
                    Sort::Core(CoreSort::Memory) => core_memories += 1,
                    Sort::Core(CoreSort::Global) => core_globals += 1,
                    Sort::Core(CoreSort::Type) => core_types += 1,
                    Sort::Core(CoreSort::Module) => core_modules += 1,
                    Sort::Core(CoreSort::Instance) => core_instances += 1,
                    Sort::Func => comp_funcs += 1,
                    Sort::Value => comp_values += 1,
                    Sort::Type => comp_types += 1,
                    Sort::Component => nested_comps += 1,
                    Sort::Instance => comp_instances += 1,
                }
            }
            ComponentEvent::Start => {
                if let Some(st) = &comp.start {
                    if st.func_idx >= comp_funcs {
                        return Err(ComponentDecodeError::new(
                            0,
                            format!(
                                "start section references out-of-bounds func {}",
                                st.func_idx
                            ),
                        ));
                    }
                    for &arg in &st.args {
                        if arg >= comp_values {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!("start section references out-of-bounds value {arg}"),
                            ));
                        }
                    }
                    comp_values = comp_values.checked_add(st.results).ok_or_else(|| {
                        ComponentDecodeError::new(
                            0,
                            "start section result count overflows component value index space",
                        )
                    })?;
                }
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn check_sort_bounds(
    sort: Sort,
    idx: u32,
    core_funcs: u32,
    core_tables: u32,
    core_memories: u32,
    core_globals: u32,
    core_types: u32,
    core_modules: u32,
    core_instances: u32,
    comp_funcs: u32,
    comp_values: u32,
    comp_types: u32,
    nested_comps: u32,
    comp_instances: u32,
) -> Result<(), ComponentDecodeError> {
    let limit = match sort {
        Sort::Core(CoreSort::Func) => core_funcs,
        Sort::Core(CoreSort::Table) => core_tables,
        Sort::Core(CoreSort::Memory) => core_memories,
        Sort::Core(CoreSort::Global) => core_globals,
        Sort::Core(CoreSort::Type) => core_types,
        Sort::Core(CoreSort::Module) => core_modules,
        Sort::Core(CoreSort::Instance) => core_instances,
        Sort::Func => comp_funcs,
        Sort::Value => comp_values,
        Sort::Type => comp_types,
        Sort::Component => nested_comps,
        Sort::Instance => comp_instances,
    };
    if idx >= limit {
        return Err(ComponentDecodeError::new(
            0,
            format!("reference to out-of-bounds {sort:?} index {idx} (count {limit})"),
        ));
    }
    Ok(())
}

fn validate_canon_opts_bounds(
    opts: &[CanonOpt],
    core_memories: u32,
    core_funcs: u32,
) -> Result<(), ComponentDecodeError> {
    let _ = CanonOptions::from_opts(opts)?;
    for &opt in opts {
        match opt {
            CanonOpt::Memory(m) if m >= core_memories => {
                return Err(ComponentDecodeError::new(
                    0,
                    format!("canonopt memory {m} out of bounds ({core_memories})"),
                ));
            }
            CanonOpt::Realloc(f) | CanonOpt::PostReturn(f) if f >= core_funcs => {
                return Err(ComponentDecodeError::new(
                    0,
                    format!("canonopt core func {f} out of bounds ({core_funcs})"),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_type_def(ty: &ComponentTypeDef, max_types: u32) -> Result<(), ComponentDecodeError> {
    let check_vt = |vt: ComponentValType| -> Result<(), ComponentDecodeError> {
        if let ComponentValType::TypeIdx(idx) = vt
            && idx >= max_types
        {
            return Err(ComponentDecodeError::new(
                0,
                format!("type index {idx} out of bounds ({max_types})"),
            ));
        }
        Ok(())
    };
    match ty {
        ComponentTypeDef::Primitive(_)
        | ComponentTypeDef::Flags(_)
        | ComponentTypeDef::Enum(_)
        | ComponentTypeDef::Resource => Ok(()),
        ComponentTypeDef::Record(fields) => {
            for (_, vt) in fields {
                check_vt(*vt)?;
            }
            Ok(())
        }
        ComponentTypeDef::Variant(cases) => {
            for case in cases {
                if let Some(vt) = case.ty {
                    check_vt(vt)?;
                }
            }
            Ok(())
        }
        ComponentTypeDef::List(vt) | ComponentTypeDef::Option(vt) => check_vt(*vt),
        ComponentTypeDef::Tuple(elems) => {
            for &vt in elems {
                check_vt(vt)?;
            }
            Ok(())
        }
        ComponentTypeDef::Result { ok, err } => {
            if let Some(vt) = ok {
                check_vt(*vt)?;
            }
            if let Some(vt) = err {
                check_vt(*vt)?;
            }
            Ok(())
        }
        ComponentTypeDef::Own(r) | ComponentTypeDef::Borrow(r) => {
            if *r >= max_types {
                return Err(ComponentDecodeError::new(
                    0,
                    format!("resource handle references out-of-bounds type {r} ({max_types})"),
                ));
            }
            Ok(())
        }
        ComponentTypeDef::Func(ft) => {
            for (_, vt) in &ft.params {
                check_vt(*vt)?;
            }
            match &ft.results {
                ComponentFuncResults::Single(vt) => check_vt(*vt)?,
                ComponentFuncResults::Named(rs) => {
                    for (_, vt) in rs {
                        check_vt(*vt)?;
                    }
                }
            }
            Ok(())
        }
        ComponentTypeDef::Instance(decls) => {
            let mut local_types = 0u32;
            for d in decls {
                match d {
                    InstanceDecl::CoreType(_) => {}
                    InstanceDecl::Type(t) => {
                        validate_type_def(t, local_types)?;
                        local_types += 1;
                    }
                    InstanceDecl::Alias(a) => {
                        if a.sort == Sort::Type {
                            local_types += 1;
                        }
                    }
                    InstanceDecl::Export { desc, .. } => {
                        if let ExternDesc::Func(idx) = desc
                            && *idx >= local_types
                        {
                            return Err(ComponentDecodeError::new(
                                0,
                                format!(
                                    "instancetype export func type {idx} out of bounds ({local_types})"
                                ),
                            ));
                        }
                        if matches!(desc, ExternDesc::Type(_)) {
                            local_types += 1;
                        }
                    }
                }
            }
            Ok(())
        }
        ComponentTypeDef::Component(decls) => {
            let mut local_types = 0u32;
            for d in decls {
                match d {
                    ComponentDecl::CoreType(_) => {}
                    ComponentDecl::Type(t) => {
                        validate_type_def(t, local_types)?;
                        local_types += 1;
                    }
                    ComponentDecl::Alias(a) => {
                        if a.sort == Sort::Type {
                            local_types += 1;
                        }
                    }
                    ComponentDecl::Import { desc, .. } | ComponentDecl::Export { desc, .. } => {
                        if matches!(desc, ExternDesc::Type(_)) {
                            local_types += 1;
                        }
                    }
                }
            }
            Ok(())
        }
    }
}
