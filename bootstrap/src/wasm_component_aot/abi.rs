//! Canonical ABI layout, value representation, and scalar IR lowering/lifting
//! helpers for the WebAssembly Component Model.

use crate::scalar::{Binary, Bits, Builder, Compare, Constant, Datum, FloatBits, Op, Type, Value};
use crate::wasm_decode::ValType;
use crate::wasm_lower::HostMemLayout;

/// Maximum number of flat core Wasm parameters before Canonical ABI spills
/// parameters into a linear-memory record (`MAX_FLAT_PARAMS = 16`).
pub const MAX_FLAT_PARAMS: usize = 16;

/// Maximum number of flat core Wasm results before Canonical ABI switches to
/// an indirect return pointer (`MAX_FLAT_RESULTS = 1`).
pub const MAX_FLAT_RESULTS: usize = 1;

/// Fully resolved Canonical ABI value type (no component type-table indices).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ResolvedType {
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
    List(Box<ResolvedType>),
    Record(Vec<(String, ResolvedType)>),
    Tuple(Vec<ResolvedType>),
    Flags(Vec<String>),
    Enum(Vec<String>),
    Variant(Vec<(String, Option<ResolvedType>)>),
    Option(Box<ResolvedType>),
    Result {
        ok: Option<Box<ResolvedType>>,
        err: Option<Box<ResolvedType>>,
    },
    /// Owned resource handle (`own<R>`), identifying resource type ID `R`.
    Own(u32),
    /// Borrowed resource handle (`borrow<R>`), identifying resource type ID `R`.
    Borrow(u32),
}

/// Fully resolved Canonical ABI function signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedFuncType {
    pub params: Vec<(String, ResolvedType)>,
    pub result: Option<ResolvedType>,
}

/// Aligns `offset` up to the next multiple of `align` (power of two).
pub fn align_to(offset: u32, align: u32) -> u32 {
    if align <= 1 {
        offset
    } else {
        (offset + align - 1) & !(align - 1)
    }
}

/// Canonical ABI discriminant byte size for a variant/enum with `case_count` cases.
pub fn discriminant_size(case_count: usize) -> u32 {
    if case_count <= 256 {
        1
    } else if case_count <= 65_536 {
        2
    } else {
        4
    }
}

/// Canonical ABI `join(a, b)` for flattened variant payload slots.
pub fn cabi_join(a: ValType, b: ValType) -> ValType {
    match (a, b) {
        (x, y) if x == y => x,
        (ValType::I32, ValType::F32) | (ValType::F32, ValType::I32) => ValType::I32,
        _ => ValType::I64,
    }
}

/// Number of `u32` words needed to represent a `flags` type with `n` labels.
pub fn flags_u32_count(n: usize) -> usize {
    if n == 0 { 0 } else { n.div_ceil(32) }
}

/// Computes `(field_offsets, total_size, alignment)` for a Canonical ABI record
/// or tuple.
pub fn record_layout<'a>(
    fields: impl IntoIterator<Item = &'a ResolvedType>,
) -> (Vec<u32>, u32, u32) {
    let mut offsets = Vec::new();
    let mut off = 0u32;
    let mut max_align = 1u32;
    for ty in fields {
        let a = ty.align();
        max_align = max_align.max(a);
        off = align_to(off, a);
        offsets.push(off);
        off += ty.size();
    }
    let total = align_to(off, max_align);
    (offsets, total, max_align)
}

/// Computes `(disc_size, payload_offset, total_size, alignment)` for a
/// Canonical ABI variant, option, or result.
pub fn variant_layout<'a>(
    cases: impl IntoIterator<Item = Option<&'a ResolvedType>>,
) -> (u32, u32, u32, u32) {
    let mut count = 0usize;
    let mut max_case_align = 1u32;
    let mut max_case_size = 0u32;
    for payload in cases {
        count += 1;
        if let Some(ty) = payload {
            max_case_align = max_case_align.max(ty.align());
            max_case_size = max_case_size.max(ty.size());
        }
    }
    let d = discriminant_size(count);
    let align = d.max(max_case_align);
    let payload_off = align_to(d, max_case_align);
    let total = align_to(payload_off + max_case_size, align);
    (d, payload_off, total, align)
}

impl ResolvedType {
    /// Canonical ABI alignment in linear memory (bytes).
    pub fn align(&self) -> u32 {
        match self {
            ResolvedType::Bool | ResolvedType::U8 | ResolvedType::S8 => 1,
            ResolvedType::U16 | ResolvedType::S16 => 2,
            ResolvedType::U32
            | ResolvedType::S32
            | ResolvedType::F32
            | ResolvedType::Char
            | ResolvedType::String
            | ResolvedType::List(_)
            | ResolvedType::Own(_)
            | ResolvedType::Borrow(_) => 4,
            ResolvedType::U64 | ResolvedType::S64 | ResolvedType::F64 => 8,
            ResolvedType::Record(fields) => {
                fields.iter().map(|(_, t)| t.align()).max().unwrap_or(1)
            }
            ResolvedType::Tuple(elems) => elems.iter().map(ResolvedType::align).max().unwrap_or(1),
            ResolvedType::Flags(labels) => match labels.len() {
                0..=8 => 1,
                9..=16 => 2,
                _ => 4,
            },
            ResolvedType::Enum(labels) => discriminant_size(labels.len()),
            ResolvedType::Variant(cases) => variant_layout(cases.iter().map(|(_, t)| t.as_ref())).3,
            ResolvedType::Option(inner) => variant_layout([None, Some(inner.as_ref())]).3,
            ResolvedType::Result { ok, err } => variant_layout([ok.as_deref(), err.as_deref()]).3,
        }
    }

    /// Canonical ABI byte size in linear memory.
    pub fn size(&self) -> u32 {
        match self {
            ResolvedType::Bool | ResolvedType::U8 | ResolvedType::S8 => 1,
            ResolvedType::U16 | ResolvedType::S16 => 2,
            ResolvedType::U32
            | ResolvedType::S32
            | ResolvedType::F32
            | ResolvedType::Char
            | ResolvedType::Own(_)
            | ResolvedType::Borrow(_) => 4,
            ResolvedType::U64
            | ResolvedType::S64
            | ResolvedType::F64
            | ResolvedType::String
            | ResolvedType::List(_) => 8,
            ResolvedType::Record(fields) => record_layout(fields.iter().map(|(_, t)| t)).1,
            ResolvedType::Tuple(elems) => record_layout(elems.iter()).1,
            ResolvedType::Flags(labels) => match labels.len() {
                0 => 0,
                1..=8 => 1,
                9..=16 => 2,
                n => (flags_u32_count(n) * 4) as u32,
            },
            ResolvedType::Enum(labels) => discriminant_size(labels.len()),
            ResolvedType::Variant(cases) => variant_layout(cases.iter().map(|(_, t)| t.as_ref())).2,
            ResolvedType::Option(inner) => variant_layout([None, Some(inner.as_ref())]).2,
            ResolvedType::Result { ok, err } => variant_layout([ok.as_deref(), err.as_deref()]).2,
        }
    }

    /// Flattened core WebAssembly value types under the Canonical ABI.
    pub fn flat_types(&self) -> Vec<ValType> {
        match self {
            ResolvedType::Bool
            | ResolvedType::U8
            | ResolvedType::S8
            | ResolvedType::U16
            | ResolvedType::S16
            | ResolvedType::U32
            | ResolvedType::S32
            | ResolvedType::Char
            | ResolvedType::Enum(_)
            | ResolvedType::Own(_)
            | ResolvedType::Borrow(_) => vec![ValType::I32],
            ResolvedType::U64 | ResolvedType::S64 => vec![ValType::I64],
            ResolvedType::F32 => vec![ValType::F32],
            ResolvedType::F64 => vec![ValType::F64],
            ResolvedType::String | ResolvedType::List(_) => vec![ValType::I32, ValType::I32],
            ResolvedType::Record(fields) => {
                fields.iter().flat_map(|(_, t)| t.flat_types()).collect()
            }
            ResolvedType::Tuple(elems) => elems.iter().flat_map(ResolvedType::flat_types).collect(),
            ResolvedType::Flags(labels) => vec![ValType::I32; flags_u32_count(labels.len())],
            ResolvedType::Variant(cases) => {
                let mut payload_flat: Vec<ValType> = Vec::new();
                for (_, ty) in cases {
                    if let Some(t) = ty {
                        let cf = t.flat_types();
                        for (i, &ft) in cf.iter().enumerate() {
                            if i < payload_flat.len() {
                                payload_flat[i] = cabi_join(payload_flat[i], ft);
                            } else {
                                payload_flat.push(ft);
                            }
                        }
                    }
                }
                let mut out = Vec::with_capacity(1 + payload_flat.len());
                out.push(ValType::I32);
                out.extend(payload_flat);
                out
            }
            ResolvedType::Option(inner) => {
                let mut out = vec![ValType::I32];
                out.extend(inner.flat_types());
                out
            }
            ResolvedType::Result { ok, err } => {
                let mut payload_flat: Vec<ValType> = Vec::new();
                for t in [ok.as_deref(), err.as_deref()].into_iter().flatten() {
                    let cf = t.flat_types();
                    for (i, &ft) in cf.iter().enumerate() {
                        if i < payload_flat.len() {
                            payload_flat[i] = cabi_join(payload_flat[i], ft);
                        } else {
                            payload_flat.push(ft);
                        }
                    }
                }
                let mut out = Vec::with_capacity(1 + payload_flat.len());
                out.push(ValType::I32);
                out.extend(payload_flat);
                out
            }
        }
    }

    /// Returns `true` if values of this type reference linear memory directly
    /// (`string` or `list<T>` anywhere inside).
    pub fn needs_memory(&self) -> bool {
        match self {
            ResolvedType::String | ResolvedType::List(_) => true,
            ResolvedType::Record(fields) => fields.iter().any(|(_, t)| t.needs_memory()),
            ResolvedType::Tuple(elems) => elems.iter().any(ResolvedType::needs_memory),
            ResolvedType::Variant(cases) => cases
                .iter()
                .any(|(_, t)| t.as_ref().is_some_and(ResolvedType::needs_memory)),
            ResolvedType::Option(inner) => inner.needs_memory(),
            ResolvedType::Result { ok, err } => {
                ok.as_deref().is_some_and(ResolvedType::needs_memory)
                    || err.as_deref().is_some_and(ResolvedType::needs_memory)
            }
            _ => false,
        }
    }
}

impl ResolvedFuncType {
    /// Total number of flattened parameters (before `MAX_FLAT_PARAMS` spilling).
    pub fn flat_param_count(&self) -> usize {
        self.params.iter().map(|(_, t)| t.flat_types().len()).sum()
    }

    /// Whether parameters are spilled into a single `i32` linear-memory pointer.
    pub fn params_indirect(&self) -> bool {
        self.flat_param_count() > MAX_FLAT_PARAMS
    }

    /// Whether the return value is returned indirectly via `retptr`.
    pub fn result_indirect(&self) -> bool {
        self.result
            .as_ref()
            .is_some_and(|r| r.flat_types().len() > MAX_FLAT_RESULTS)
    }

    /// Core Wasm parameter and result types for a `canon lift` export.
    pub fn core_lift_signature(&self) -> (Vec<ValType>, Vec<ValType>) {
        let params = if self.params_indirect() {
            vec![ValType::I32]
        } else {
            self.params
                .iter()
                .flat_map(|(_, t)| t.flat_types())
                .collect()
        };
        let results = match &self.result {
            None => Vec::new(),
            Some(r) => {
                let f = r.flat_types();
                if f.len() > MAX_FLAT_RESULTS {
                    vec![ValType::I32]
                } else {
                    f
                }
            }
        };
        (params, results)
    }

    /// Core Wasm parameter and result types for a `canon lower` import.
    pub fn core_lower_signature(&self) -> (Vec<ValType>, Vec<ValType>) {
        let mut params = if self.params_indirect() {
            vec![ValType::I32]
        } else {
            self.params
                .iter()
                .flat_map(|(_, t)| t.flat_types())
                .collect()
        };
        let results = match &self.result {
            None => Vec::new(),
            Some(r) => {
                let f = r.flat_types();
                if f.len() > MAX_FLAT_RESULTS {
                    params.push(ValType::I32); // trailing retptr
                    Vec::new()
                } else {
                    f
                }
            }
        };
        (params, results)
    }
}

/// Converts a core `ValType` to its corresponding `scalar::Type`.
pub fn valtype_to_scalar(vt: ValType) -> Type {
    match vt {
        ValType::I32 | ValType::FuncRef | ValType::ExternRef => Type::Int(Bits::B32),
        ValType::I64 => Type::Int(Bits::B64),
        ValType::F32 => Type::Float(FloatBits::F32),
        ValType::F64 => Type::Float(FloatBits::F64),
    }
}

// ============================================================================
// Host-side Component Model Values
// ============================================================================

/// A typed WebAssembly Component Model value passed across a Canonical ABI
/// boundary (host <-> AOT-compiled component).
#[derive(Clone, Debug, PartialEq)]
pub enum ComponentValue {
    Bool(bool),
    S8(i8),
    U8(u8),
    S16(i16),
    U16(u16),
    S32(i32),
    U32(u32),
    S64(i64),
    U64(u64),
    F32(f32),
    F64(f64),
    Char(char),
    String(String),
    List(Vec<ComponentValue>),
    Record(Vec<(String, ComponentValue)>),
    Tuple(Vec<ComponentValue>),
    /// Bitmask words (little-endian `u32` chunks, length = `flags_u32_count(n)`).
    Flags(Vec<u32>),
    /// 0-based enum discriminant.
    Enum(u32),
    Variant {
        discriminant: u32,
        payload: Option<Box<ComponentValue>>,
    },
    Option(Option<Box<ComponentValue>>),
    Result(Result<Option<Box<ComponentValue>>, Option<Box<ComponentValue>>>),
    /// Owned resource handle ID (`own<R>`).
    Own(u32),
    /// Borrowed resource handle ID (`borrow<R>`).
    Borrow(u32),
}

// ============================================================================
// Scalar IR Canonical ABI Lowering & Lifting Helpers (for Driver & Host Shims)
// ============================================================================

/// Context for emitting Canonical ABI lowering/lifting IR inside a driver
/// function targeting a lowered core module instance.
pub struct CabiEmitCtx<'a> {
    pub ctx_val: Option<Value>,
    pub memory0: Option<HostMemLayout>,
    pub realloc_fn: Option<usize>,
    pub data: &'a mut Vec<Datum>,
}

impl<'a> CabiEmitCtx<'a> {
    fn add_datum(&mut self, bytes: Vec<u8>) -> usize {
        let idx = self.data.len();
        self.data.push(Datum::from(bytes));
        idx
    }

    /// Calls `cabi_realloc(ctx, 0, 0, align, size)` and returns the allocated
    /// 32-bit guest linear-memory pointer (`Bits::B32`).
    pub fn emit_realloc(&self, b: &mut Builder, align: u32, size: u32) -> Result<Value, String> {
        let realloc = self.realloc_fn.ok_or_else(|| {
            "component function requires cabi_realloc, but none was provided".to_string()
        })?;
        let zero = b.int(Bits::B32, 0);
        let align_v = b.int(Bits::B32, u64::from(align));
        let size_v = b.int(Bits::B32, u64::from(size));
        let mut args = Vec::with_capacity(5);
        if let Some(ctx) = self.ctx_val {
            args.push(ctx);
        }
        args.extend([zero, zero, align_v, size_v]);
        Ok(b.call(realloc, args, &[Type::Int(Bits::B32)])[0])
    }

    /// Computes a bounds-checked host `Address` for `[guest_ptr, guest_ptr + len)`
    /// in memory 0, trapping if out of bounds.
    pub fn emit_checked_host_ptr(
        &self,
        b: &mut Builder,
        guest_ptr: Value,
        len: Value,
    ) -> Result<Value, String> {
        let mem = self.memory0.ok_or_else(|| {
            "Canonical ABI accesses linear memory, but no memory0 is present".to_string()
        })?;
        let ctx = self.ctx_val.ok_or_else(|| {
            "Canonical ABI accesses linear memory without instance context".to_string()
        })?;
        let ptr64 = b.widen(false, guest_ptr, Bits::B64);
        let len64 = if b.type_of(len) == Type::Int(Bits::B32) {
            b.widen(false, len, Bits::B64)
        } else {
            len
        };
        let end = b.binary(Binary::Add, ptr64, len64);
        let bytes_off = b.int(Bits::B64, mem.bytes_off);
        let bytes_addr = b.binary(Binary::Add, ctx, bytes_off);
        let mem_bytes = b.load(Type::Int(Bits::B64), bytes_addr);
        let oob = b.compare(Compare::LessU, mem_bytes, end);
        emit_trap_if(b, oob, &[]);
        let base_off = b.int(Bits::B64, mem.base_off);
        let base_addr = b.binary(Binary::Add, ctx, base_off);
        let mem_base = b.load(Type::Address, base_addr);
        Ok(b.binary(Binary::Add, mem_base, ptr64))
    }

    /// Allocates `bytes.len()` in guest linear memory via `cabi_realloc` and
    /// copies `bytes` from static `Program::data` into guest memory.
    /// Returns `(guest_ptr: B32, byte_len: B32)`.
    pub fn emit_copy_bytes_to_guest(
        &mut self,
        b: &mut Builder,
        bytes: &[u8],
        align: u32,
    ) -> Result<(Value, Value), String> {
        let len = bytes.len() as u32;
        if len == 0 {
            return Ok((b.int(Bits::B32, 0), b.int(Bits::B32, 0)));
        }
        let guest_ptr = self.emit_realloc(b, align, len)?;
        let len_v = b.int(Bits::B32, u64::from(len));
        let dst = self.emit_checked_host_ptr(b, guest_ptr, len_v)?;
        let didx = self.add_datum(bytes.to_vec());
        let src = b.emit(Op::Constant(Constant::Data(didx)), &[Type::Address])[0];
        let len64 = b.int(Bits::B64, u64::from(len));
        emit_memcpy_loop(b, dst, src, len64);
        Ok((guest_ptr, len_v))
    }

    /// Lowers a host `ComponentValue` into its Canonical ABI flattened
    /// `Vec<scalar::Value>` (allocating strings/lists in guest memory via
    /// `cabi_realloc` as needed).
    pub fn emit_lower_to_flat(
        &mut self,
        b: &mut Builder,
        ty: &ResolvedType,
        val: &ComponentValue,
    ) -> Result<Vec<Value>, String> {
        match (ty, val) {
            (ResolvedType::Bool, ComponentValue::Bool(v)) => {
                Ok(vec![b.int(Bits::B32, u64::from(*v))])
            }
            (ResolvedType::S8, ComponentValue::S8(v)) => {
                Ok(vec![b.int(Bits::B32, (*v as i32) as u32 as u64)])
            }
            (ResolvedType::U8, ComponentValue::U8(v)) => Ok(vec![b.int(Bits::B32, u64::from(*v))]),
            (ResolvedType::S16, ComponentValue::S16(v)) => {
                Ok(vec![b.int(Bits::B32, (*v as i32) as u32 as u64)])
            }
            (ResolvedType::U16, ComponentValue::U16(v)) => {
                Ok(vec![b.int(Bits::B32, u64::from(*v))])
            }
            (ResolvedType::S32, ComponentValue::S32(v)) => {
                Ok(vec![b.int(Bits::B32, (*v as u32) as u64)])
            }
            (ResolvedType::U32, ComponentValue::U32(v)) => {
                Ok(vec![b.int(Bits::B32, u64::from(*v))])
            }
            (ResolvedType::S64, ComponentValue::S64(v)) => Ok(vec![b.int(Bits::B64, *v as u64)]),
            (ResolvedType::U64, ComponentValue::U64(v)) => Ok(vec![b.int(Bits::B64, *v)]),
            (ResolvedType::F32, ComponentValue::F32(v)) => {
                Ok(vec![b.float(FloatBits::F32, u64::from(v.to_bits()))])
            }
            (ResolvedType::F64, ComponentValue::F64(v)) => {
                Ok(vec![b.float(FloatBits::F64, v.to_bits())])
            }
            (ResolvedType::Char, ComponentValue::Char(v)) => {
                Ok(vec![b.int(Bits::B32, u64::from(*v as u32))])
            }
            (ResolvedType::String, ComponentValue::String(s)) => {
                let (ptr, len) = self.emit_copy_bytes_to_guest(b, s.as_bytes(), 1)?;
                Ok(vec![ptr, len])
            }
            (ResolvedType::List(elem_ty), ComponentValue::List(elems)) => {
                let (ptr, len) = self.emit_lower_list_to_guest(b, elem_ty, elems)?;
                Ok(vec![ptr, len])
            }
            (ResolvedType::Record(fields), ComponentValue::Record(vals)) => {
                if fields.len() != vals.len() {
                    return Err(format!(
                        "record field count mismatch: expected {}, got {}",
                        fields.len(),
                        vals.len()
                    ));
                }
                let mut out = Vec::new();
                for ((_, fty), (_, fv)) in fields.iter().zip(vals.iter()) {
                    out.extend(self.emit_lower_to_flat(b, fty, fv)?);
                }
                Ok(out)
            }
            (ResolvedType::Tuple(types), ComponentValue::Tuple(vals)) => {
                if types.len() != vals.len() {
                    return Err(format!(
                        "tuple length mismatch: expected {}, got {}",
                        types.len(),
                        vals.len()
                    ));
                }
                let mut out = Vec::new();
                for (ety, ev) in types.iter().zip(vals.iter()) {
                    out.extend(self.emit_lower_to_flat(b, ety, ev)?);
                }
                Ok(out)
            }
            (ResolvedType::Flags(labels), ComponentValue::Flags(words)) => {
                let n = flags_u32_count(labels.len());
                let mut out = Vec::with_capacity(n);
                for i in 0..n {
                    let w = words.get(i).copied().unwrap_or(0);
                    out.push(b.int(Bits::B32, u64::from(w)));
                }
                Ok(out)
            }
            (ResolvedType::Enum(labels), ComponentValue::Enum(disc)) => {
                if (*disc as usize) >= labels.len() {
                    return Err(format!(
                        "enum discriminant {disc} out of range ({})",
                        labels.len()
                    ));
                }
                Ok(vec![b.int(Bits::B32, u64::from(*disc))])
            }
            (ResolvedType::Own(_), ComponentValue::Own(h))
            | (ResolvedType::Borrow(_), ComponentValue::Borrow(h)) => {
                Ok(vec![b.int(Bits::B32, u64::from(*h))])
            }
            (ResolvedType::Option(inner), ComponentValue::Option(opt)) => {
                let target_flat = ty.flat_types();
                let mut out = Vec::with_capacity(target_flat.len());
                match opt {
                    None => {
                        out.push(b.int(Bits::B32, 0));
                        for &ft in &target_flat[1..] {
                            out.push(zero_of_valtype(b, ft));
                        }
                    }
                    Some(v) => {
                        out.push(b.int(Bits::B32, 1));
                        let inner_vals = self.emit_lower_to_flat(b, inner, v)?;
                        out.extend(coerce_flat_values(b, &inner_vals, &target_flat[1..]));
                    }
                }
                Ok(out)
            }
            (ResolvedType::Result { ok, err }, ComponentValue::Result(res)) => {
                let target_flat = ty.flat_types();
                let mut out = Vec::with_capacity(target_flat.len());
                match res {
                    Ok(payload) => {
                        out.push(b.int(Bits::B32, 0));
                        let inner_vals = match (ok.as_deref(), payload.as_deref()) {
                            (Some(t), Some(v)) => self.emit_lower_to_flat(b, t, v)?,
                            (None, None) => Vec::new(),
                            _ => return Err("result::ok payload mismatch".to_string()),
                        };
                        out.extend(coerce_flat_values(b, &inner_vals, &target_flat[1..]));
                    }
                    Err(payload) => {
                        out.push(b.int(Bits::B32, 1));
                        let inner_vals = match (err.as_deref(), payload.as_deref()) {
                            (Some(t), Some(v)) => self.emit_lower_to_flat(b, t, v)?,
                            (None, None) => Vec::new(),
                            _ => return Err("result::err payload mismatch".to_string()),
                        };
                        out.extend(coerce_flat_values(b, &inner_vals, &target_flat[1..]));
                    }
                }
                Ok(out)
            }
            (
                ResolvedType::Variant(cases),
                ComponentValue::Variant {
                    discriminant,
                    payload,
                },
            ) => {
                let (_, case_ty) = cases.get(*discriminant as usize).ok_or_else(|| {
                    format!(
                        "variant discriminant {discriminant} out of range ({})",
                        cases.len()
                    )
                })?;
                let target_flat = ty.flat_types();
                let mut out = Vec::with_capacity(target_flat.len());
                out.push(b.int(Bits::B32, u64::from(*discriminant)));
                let inner_vals = match (case_ty.as_ref(), payload.as_deref()) {
                    (Some(t), Some(v)) => self.emit_lower_to_flat(b, t, v)?,
                    (None, None) => Vec::new(),
                    _ => return Err("variant payload mismatch".to_string()),
                };
                out.extend(coerce_flat_values(b, &inner_vals, &target_flat[1..]));
                Ok(out)
            }
            _ => Err(format!(
                "ComponentValue {val:?} does not match expected ResolvedType {ty:?}"
            )),
        }
    }

    /// Allocates a `list<elem_ty>` in guest linear memory via `cabi_realloc`
    /// and stores every element. Returns `(guest_ptr: B32, elem_count: B32)`.
    pub fn emit_lower_list_to_guest(
        &mut self,
        b: &mut Builder,
        elem_ty: &ResolvedType,
        elems: &[ComponentValue],
    ) -> Result<(Value, Value), String> {
        let count = elems.len() as u32;
        if count == 0 {
            return Ok((b.int(Bits::B32, 0), b.int(Bits::B32, 0)));
        }
        let elem_size = elem_ty.size();
        let elem_align = elem_ty.align();
        let total_bytes = elem_size
            .checked_mul(count)
            .ok_or_else(|| "list byte size overflow".to_string())?;
        let guest_ptr = self.emit_realloc(b, elem_align, total_bytes)?;
        let total_v = b.int(Bits::B32, u64::from(total_bytes));
        let _ = self.emit_checked_host_ptr(b, guest_ptr, total_v)?;
        for (i, elem) in elems.iter().enumerate() {
            let off = (i as u32) * elem_size;
            let off_v = b.int(Bits::B32, u64::from(off));
            let elem_ptr = b.binary(Binary::Add, guest_ptr, off_v);
            self.emit_store_to_guest_mem(b, elem_ty, elem, elem_ptr)?;
        }
        Ok((guest_ptr, b.int(Bits::B32, u64::from(count))))
    }

    /// Stores a host `ComponentValue` into guest linear memory at `guest_ptr`
    /// (`Bits::B32`), allocating nested strings/lists via `cabi_realloc`.
    pub fn emit_store_to_guest_mem(
        &mut self,
        b: &mut Builder,
        ty: &ResolvedType,
        val: &ComponentValue,
        guest_ptr: Value,
    ) -> Result<(), String> {
        let sz = ty.size();
        if sz == 0 {
            return Ok(());
        }
        let sz_v = b.int(Bits::B32, u64::from(sz));
        let host_addr = self.emit_checked_host_ptr(b, guest_ptr, sz_v)?;
        match (ty, val) {
            (ResolvedType::Bool, ComponentValue::Bool(v)) => {
                let x = b.int(Bits::B8, u64::from(*v));
                b.store(host_addr, x);
            }
            (ResolvedType::S8, ComponentValue::S8(v)) => {
                let x = b.int(Bits::B8, u64::from(*v as u8));
                b.store(host_addr, x);
            }
            (ResolvedType::U8, ComponentValue::U8(v)) => {
                let x = b.int(Bits::B8, u64::from(*v));
                b.store(host_addr, x);
            }
            (ResolvedType::S16, ComponentValue::S16(v)) => {
                let x = b.int(Bits::B16, u64::from(*v as u16));
                b.store(host_addr, x);
            }
            (ResolvedType::U16, ComponentValue::U16(v)) => {
                let x = b.int(Bits::B16, u64::from(*v));
                b.store(host_addr, x);
            }
            (ResolvedType::S32, ComponentValue::S32(v)) => {
                let x = b.int(Bits::B32, u64::from(*v as u32));
                b.store(host_addr, x);
            }
            (ResolvedType::U32, ComponentValue::U32(v)) => {
                let x = b.int(Bits::B32, u64::from(*v));
                b.store(host_addr, x);
            }
            (ResolvedType::S64, ComponentValue::S64(v)) => {
                let x = b.int(Bits::B64, *v as u64);
                b.store(host_addr, x);
            }
            (ResolvedType::U64, ComponentValue::U64(v)) => {
                let x = b.int(Bits::B64, *v);
                b.store(host_addr, x);
            }
            (ResolvedType::F32, ComponentValue::F32(v)) => {
                let x = b.float(FloatBits::F32, u64::from(v.to_bits()));
                b.store(host_addr, x);
            }
            (ResolvedType::F64, ComponentValue::F64(v)) => {
                let x = b.float(FloatBits::F64, v.to_bits());
                b.store(host_addr, x);
            }
            (ResolvedType::Char, ComponentValue::Char(v)) => {
                let x = b.int(Bits::B32, u64::from(*v as u32));
                b.store(host_addr, x);
            }
            (ResolvedType::String, ComponentValue::String(s)) => {
                let (ptr, len) = self.emit_copy_bytes_to_guest(b, s.as_bytes(), 1)?;
                // Re-compute host_addr after realloc (memory may have grown!).
                let host_addr = self.emit_checked_host_ptr(b, guest_ptr, sz_v)?;
                b.store(host_addr, ptr);
                let four = b.int(Bits::B64, 4);
                let len_addr = b.binary(Binary::Add, host_addr, four);
                b.store(len_addr, len);
            }
            (ResolvedType::List(elem_ty), ComponentValue::List(elems)) => {
                let (ptr, len) = self.emit_lower_list_to_guest(b, elem_ty, elems)?;
                // Re-compute host_addr after realloc (memory may have grown!).
                let host_addr = self.emit_checked_host_ptr(b, guest_ptr, sz_v)?;
                b.store(host_addr, ptr);
                let four = b.int(Bits::B64, 4);
                let len_addr = b.binary(Binary::Add, host_addr, four);
                b.store(len_addr, len);
            }
            (ResolvedType::Record(fields), ComponentValue::Record(vals)) => {
                if fields.len() != vals.len() {
                    return Err("record field count mismatch".to_string());
                }
                let (offsets, _, _) = record_layout(fields.iter().map(|(_, t)| t));
                for (((_, fty), (_, fv)), off) in fields.iter().zip(vals.iter()).zip(offsets) {
                    let off_v = b.int(Bits::B32, u64::from(off));
                    let fptr = b.binary(Binary::Add, guest_ptr, off_v);
                    self.emit_store_to_guest_mem(b, fty, fv, fptr)?;
                }
            }
            (ResolvedType::Tuple(types), ComponentValue::Tuple(vals)) => {
                if types.len() != vals.len() {
                    return Err("tuple length mismatch".to_string());
                }
                let (offsets, _, _) = record_layout(types.iter());
                for ((ety, ev), off) in types.iter().zip(vals.iter()).zip(offsets) {
                    let off_v = b.int(Bits::B32, u64::from(off));
                    let eptr = b.binary(Binary::Add, guest_ptr, off_v);
                    self.emit_store_to_guest_mem(b, ety, ev, eptr)?;
                }
            }
            (ResolvedType::Flags(labels), ComponentValue::Flags(words)) => {
                let n = labels.len();
                if n <= 8 {
                    let w = words.first().copied().unwrap_or(0) as u8;
                    let x = b.int(Bits::B8, u64::from(w));
                    b.store(host_addr, x);
                } else if n <= 16 {
                    let w = words.first().copied().unwrap_or(0) as u16;
                    let x = b.int(Bits::B16, u64::from(w));
                    b.store(host_addr, x);
                } else {
                    for i in 0..flags_u32_count(n) {
                        let w = words.get(i).copied().unwrap_or(0);
                        let off_v = b.int(Bits::B64, (i * 4) as u64);
                        let a = b.binary(Binary::Add, host_addr, off_v);
                        let x = b.int(Bits::B32, u64::from(w));
                        b.store(a, x);
                    }
                }
            }
            (ResolvedType::Enum(labels), ComponentValue::Enum(disc)) => {
                store_discriminant(b, host_addr, discriminant_size(labels.len()), *disc);
            }
            (ResolvedType::Own(_), ComponentValue::Own(h))
            | (ResolvedType::Borrow(_), ComponentValue::Borrow(h)) => {
                let x = b.int(Bits::B32, u64::from(*h));
                b.store(host_addr, x);
            }
            (ResolvedType::Option(inner), ComponentValue::Option(opt)) => {
                let (d, payload_off, _, _) = variant_layout([None, Some(inner.as_ref())]);
                match opt {
                    None => store_discriminant(b, host_addr, d, 0),
                    Some(v) => {
                        store_discriminant(b, host_addr, d, 1);
                        let off_v = b.int(Bits::B32, u64::from(payload_off));
                        let pptr = b.binary(Binary::Add, guest_ptr, off_v);
                        self.emit_store_to_guest_mem(b, inner, v, pptr)?;
                    }
                }
            }
            (ResolvedType::Result { ok, err }, ComponentValue::Result(res)) => {
                let (d, payload_off, _, _) = variant_layout([ok.as_deref(), err.as_deref()]);
                match res {
                    Ok(payload) => {
                        store_discriminant(b, host_addr, d, 0);
                        if let (Some(t), Some(v)) = (ok.as_deref(), payload.as_deref()) {
                            let off_v = b.int(Bits::B32, u64::from(payload_off));
                            let pptr = b.binary(Binary::Add, guest_ptr, off_v);
                            self.emit_store_to_guest_mem(b, t, v, pptr)?;
                        }
                    }
                    Err(payload) => {
                        store_discriminant(b, host_addr, d, 1);
                        if let (Some(t), Some(v)) = (err.as_deref(), payload.as_deref()) {
                            let off_v = b.int(Bits::B32, u64::from(payload_off));
                            let pptr = b.binary(Binary::Add, guest_ptr, off_v);
                            self.emit_store_to_guest_mem(b, t, v, pptr)?;
                        }
                    }
                }
            }
            (
                ResolvedType::Variant(cases),
                ComponentValue::Variant {
                    discriminant,
                    payload,
                },
            ) => {
                let (d, payload_off, _, _) = variant_layout(cases.iter().map(|(_, t)| t.as_ref()));
                let (_, case_ty) = cases
                    .get(*discriminant as usize)
                    .ok_or_else(|| "variant discriminant out of range".to_string())?;
                store_discriminant(b, host_addr, d, *discriminant);
                if let (Some(t), Some(v)) = (case_ty.as_ref(), payload.as_deref()) {
                    let off_v = b.int(Bits::B32, u64::from(payload_off));
                    let pptr = b.binary(Binary::Add, guest_ptr, off_v);
                    self.emit_store_to_guest_mem(b, t, v, pptr)?;
                }
            }
            _ => {
                return Err(format!(
                    "ComponentValue {val:?} does not match expected ResolvedType {ty:?}"
                ));
            }
        }
        Ok(())
    }

    /// Emits scalar IR that lifts a single flat result value `flat_val` of type
    /// `ty` (whose `flat_types().len() == 1`) and writes its wire encoding to
    /// stdout via `b.write_output`.
    pub fn emit_serialize_flat_result(
        &self,
        b: &mut Builder,
        ty: &ResolvedType,
        flat_val: Value,
    ) -> Result<(), String> {
        let sz8 = b.int(Bits::B64, 8);
        let scratch = b.allocate(sz8);
        match ty {
            ResolvedType::Bool => {
                let zero = b.int(Bits::B32, 0);
                let nz = b.compare(Compare::Equal, flat_val, zero);
                let one = b.int(Bits::B8, 1);
                let z8 = b.int(Bits::B8, 0);
                let byte = b.choose(nz, z8, one);
                b.store(scratch, byte);
                let n = b.int(Bits::B64, 1);
                b.write_output(scratch, n);
            }
            ResolvedType::S8 | ResolvedType::U8 => {
                let byte = b.narrow(flat_val, Bits::B8);
                b.store(scratch, byte);
                let n = b.int(Bits::B64, 1);
                b.write_output(scratch, n);
            }
            ResolvedType::S16 | ResolvedType::U16 => {
                let half = b.narrow(flat_val, Bits::B16);
                b.store(scratch, half);
                let n = b.int(Bits::B64, 2);
                b.write_output(scratch, n);
            }
            ResolvedType::S32
            | ResolvedType::U32
            | ResolvedType::Char
            | ResolvedType::Enum(_)
            | ResolvedType::Own(_)
            | ResolvedType::Borrow(_) => {
                b.store(scratch, flat_val);
                let n = b.int(Bits::B64, 4);
                b.write_output(scratch, n);
            }
            ResolvedType::S64 | ResolvedType::U64 => {
                b.store(scratch, flat_val);
                let n = b.int(Bits::B64, 8);
                b.write_output(scratch, n);
            }
            ResolvedType::F32 => {
                let bits = b.float_bits(flat_val);
                b.store(scratch, bits);
                let n = b.int(Bits::B64, 4);
                b.write_output(scratch, n);
            }
            ResolvedType::F64 => {
                let bits = b.float_bits(flat_val);
                b.store(scratch, bits);
                let n = b.int(Bits::B64, 8);
                b.write_output(scratch, n);
            }
            ResolvedType::Flags(labels) => {
                if !labels.is_empty() {
                    b.store(scratch, flat_val);
                    let n = b.int(Bits::B64, 4);
                    b.write_output(scratch, n);
                }
            }
            ResolvedType::Record(fields) => {
                // Single-flat-slot record: find the one non-empty field.
                for (_, fty) in fields {
                    if !fty.flat_types().is_empty() {
                        self.emit_serialize_flat_result(b, fty, flat_val)?;
                        break;
                    }
                }
            }
            ResolvedType::Tuple(elems) => {
                for ety in elems {
                    if !ety.flat_types().is_empty() {
                        self.emit_serialize_flat_result(b, ety, flat_val)?;
                        break;
                    }
                }
            }
            ResolvedType::Variant(_) | ResolvedType::Result { .. } => {
                // Single-flat-slot variant/result means no case has a payload:
                // flat_val is the u32 discriminant.
                b.store(scratch, flat_val);
                let n = b.int(Bits::B64, 4);
                b.write_output(scratch, n);
            }
            ResolvedType::Option(inner) if inner.flat_types().is_empty() => {
                // Option of a zero-flat-slot type (e.g. empty record/tuple/flags):
                // single flat i32 discriminant (0 = none, 1 = some).
                let one32 = b.int(Bits::B32, 1);
                let invalid = b.compare(Compare::LessU, one32, flat_val);
                emit_trap_if(b, invalid, &[]);
                b.store(scratch, flat_val);
                let n = b.int(Bits::B64, 4);
                b.write_output(scratch, n);
            }
            ResolvedType::String | ResolvedType::List(_) | ResolvedType::Option(_) => {
                return Err(format!(
                    "type {ty:?} has >1 flat slot and must be serialized from retptr memory"
                ));
            }
        }
        Ok(())
    }

    /// Emits scalar IR that lifts a result stored in guest linear memory at
    /// `guest_ptr` (`Bits::B32`) and writes its wire encoding to stdout.
    pub fn emit_serialize_mem_result(
        &self,
        b: &mut Builder,
        ty: &ResolvedType,
        guest_ptr: Value,
    ) -> Result<(), String> {
        let sz = ty.size();
        if sz == 0 {
            return Ok(());
        }
        let sz_v = b.int(Bits::B32, u64::from(sz));
        let host_addr = self.emit_checked_host_ptr(b, guest_ptr, sz_v)?;
        match ty {
            ResolvedType::Bool => {
                let raw = b.load(Type::Int(Bits::B8), host_addr);
                let z = b.int(Bits::B8, 0);
                let eq = b.compare(Compare::Equal, raw, z);
                let one = b.int(Bits::B8, 1);
                let byte = b.choose(eq, z, one);
                let n1 = b.int(Bits::B64, 1);
                let scratch = b.allocate(n1);
                b.store(scratch, byte);
                b.write_output(scratch, n1);
            }
            ResolvedType::S8 | ResolvedType::U8 => {
                let n = b.int(Bits::B64, 1);
                b.write_output(host_addr, n);
            }
            ResolvedType::S16 | ResolvedType::U16 => {
                let n = b.int(Bits::B64, 2);
                b.write_output(host_addr, n);
            }
            ResolvedType::S32
            | ResolvedType::U32
            | ResolvedType::F32
            | ResolvedType::Char
            | ResolvedType::Own(_)
            | ResolvedType::Borrow(_) => {
                let n = b.int(Bits::B64, 4);
                b.write_output(host_addr, n);
            }
            ResolvedType::S64 | ResolvedType::U64 | ResolvedType::F64 => {
                let n = b.int(Bits::B64, 8);
                b.write_output(host_addr, n);
            }
            ResolvedType::String => {
                let ptr = b.load(Type::Int(Bits::B32), host_addr);
                let four = b.int(Bits::B64, 4);
                let len_addr = b.binary(Binary::Add, host_addr, four);
                let len = b.load(Type::Int(Bits::B32), len_addr);
                let n4 = b.int(Bits::B64, 4);
                let scratch = b.allocate(n4);
                b.store(scratch, len);
                b.write_output(scratch, n4);
                let bytes_host = self.emit_checked_host_ptr(b, ptr, len)?;
                let len64 = b.widen(false, len, Bits::B64);
                b.write_output(bytes_host, len64);
            }
            ResolvedType::List(elem_ty) => {
                let ptr = b.load(Type::Int(Bits::B32), host_addr);
                let four = b.int(Bits::B64, 4);
                let len_addr = b.binary(Binary::Add, host_addr, four);
                let len = b.load(Type::Int(Bits::B32), len_addr);
                let elem_sz = elem_ty.size();
                // 64-bit overflow-free bounds check before writing `len` or looping,
                // preventing u32 wraparound in `len * elem_sz` or `ptr + len * elem_sz`.
                let len64 = b.widen(false, len, Bits::B64);
                let elem_sz64 = b.int(Bits::B64, u64::from(elem_sz));
                let total_bytes64 = b.binary(Binary::Mul, len64, elem_sz64);
                let _ = self.emit_checked_host_ptr(b, ptr, total_bytes64)?;

                let n4 = b.int(Bits::B64, 4);
                let scratch = b.allocate(n4);
                b.store(scratch, len);
                b.write_output(scratch, n4);

                // Loop i = 0..len, serializing each element at ptr + i * elem_size.
                let (loop_blk, loop_params) = b.block(&[Type::Int(Bits::B32)]);
                let (body_blk, _) = b.block(&[]);
                let (done_blk, _) = b.block(&[]);
                let zero = b.int(Bits::B32, 0);
                b.jump(loop_blk, vec![zero]);

                b.at(loop_blk);
                let idx = loop_params[0];
                let more = b.compare(Compare::LessU, idx, len);
                b.switch(more, vec![(done_blk, vec![]), (body_blk, vec![])]);

                b.at(body_blk);
                let elem_sz_v = b.int(Bits::B32, u64::from(elem_sz));
                let off = b.binary(Binary::Mul, idx, elem_sz_v);
                let eptr = b.binary(Binary::Add, ptr, off);
                self.emit_serialize_mem_result(b, elem_ty, eptr)?;
                let one32 = b.int(Bits::B32, 1);
                let next = b.binary(Binary::Add, idx, one32);
                b.jump(loop_blk, vec![next]);

                b.at(done_blk);
            }
            ResolvedType::Record(fields) => {
                let (offsets, _, _) = record_layout(fields.iter().map(|(_, t)| t));
                for ((_, fty), off) in fields.iter().zip(offsets) {
                    let off_v = b.int(Bits::B32, u64::from(off));
                    let fptr = b.binary(Binary::Add, guest_ptr, off_v);
                    self.emit_serialize_mem_result(b, fty, fptr)?;
                }
            }
            ResolvedType::Tuple(elems) => {
                let (offsets, _, _) = record_layout(elems.iter());
                for (ety, off) in elems.iter().zip(offsets) {
                    let off_v = b.int(Bits::B32, u64::from(off));
                    let eptr = b.binary(Binary::Add, guest_ptr, off_v);
                    self.emit_serialize_mem_result(b, ety, eptr)?;
                }
            }
            ResolvedType::Flags(labels) => {
                let n = labels.len();
                let n4 = b.int(Bits::B64, 4);
                let scratch = b.allocate(n4);
                if n <= 8 {
                    let raw = b.load(Type::Int(Bits::B8), host_addr);
                    let w = b.widen(false, raw, Bits::B32);
                    b.store(scratch, w);
                    b.write_output(scratch, n4);
                } else if n <= 16 {
                    let raw = b.load(Type::Int(Bits::B16), host_addr);
                    let w = b.widen(false, raw, Bits::B32);
                    b.store(scratch, w);
                    b.write_output(scratch, n4);
                } else {
                    let bytes = (flags_u32_count(n) * 4) as u64;
                    let nb = b.int(Bits::B64, bytes);
                    b.write_output(host_addr, nb);
                }
            }
            ResolvedType::Enum(labels) => {
                let d = load_discriminant(b, host_addr, discriminant_size(labels.len()));
                let n4 = b.int(Bits::B64, 4);
                let scratch = b.allocate(n4);
                b.store(scratch, d);
                b.write_output(scratch, n4);
            }
            ResolvedType::Option(inner) => {
                let (d_sz, payload_off, _, _) = variant_layout([None, Some(inner.as_ref())]);
                let disc = load_discriminant(b, host_addr, d_sz);
                let one32 = b.int(Bits::B32, 1);
                let invalid = b.compare(Compare::LessU, one32, disc);
                emit_trap_if(b, invalid, &[]);
                let n4 = b.int(Bits::B64, 4);
                let scratch = b.allocate(n4);
                b.store(scratch, disc);
                b.write_output(scratch, n4);

                let (none_blk, _) = b.block(&[]);
                let (some_blk, _) = b.block(&[]);
                let (done_blk, _) = b.block(&[]);
                let is_some = b.compare(Compare::Equal, disc, one32);
                b.switch(is_some, vec![(none_blk, vec![]), (some_blk, vec![])]);

                b.at(none_blk);
                b.jump(done_blk, vec![]);

                b.at(some_blk);
                let poff = b.int(Bits::B32, u64::from(payload_off));
                let pptr = b.binary(Binary::Add, guest_ptr, poff);
                self.emit_serialize_mem_result(b, inner, pptr)?;
                b.jump(done_blk, vec![]);

                b.at(done_blk);
            }
            ResolvedType::Result { ok, err } => {
                let (d_sz, payload_off, _, _) = variant_layout([ok.as_deref(), err.as_deref()]);
                let disc = load_discriminant(b, host_addr, d_sz);
                let one32 = b.int(Bits::B32, 1);
                let invalid = b.compare(Compare::LessU, one32, disc);
                emit_trap_if(b, invalid, &[]);
                let n4 = b.int(Bits::B64, 4);
                let scratch = b.allocate(n4);
                b.store(scratch, disc);
                b.write_output(scratch, n4);

                let (ok_blk, _) = b.block(&[]);
                let (err_blk, _) = b.block(&[]);
                let (done_blk, _) = b.block(&[]);
                let is_err = b.compare(Compare::Equal, disc, one32);
                b.switch(is_err, vec![(ok_blk, vec![]), (err_blk, vec![])]);

                b.at(ok_blk);
                if let Some(ok_ty) = ok.as_deref() {
                    let poff = b.int(Bits::B32, u64::from(payload_off));
                    let pptr = b.binary(Binary::Add, guest_ptr, poff);
                    self.emit_serialize_mem_result(b, ok_ty, pptr)?;
                }
                b.jump(done_blk, vec![]);

                b.at(err_blk);
                if let Some(err_ty) = err.as_deref() {
                    let poff = b.int(Bits::B32, u64::from(payload_off));
                    let pptr = b.binary(Binary::Add, guest_ptr, poff);
                    self.emit_serialize_mem_result(b, err_ty, pptr)?;
                }
                b.jump(done_blk, vec![]);

                b.at(done_blk);
            }
            ResolvedType::Variant(cases) => {
                let (d_sz, payload_off, _, _) =
                    variant_layout(cases.iter().map(|(_, t)| t.as_ref()));
                let disc = load_discriminant(b, host_addr, d_sz);
                let n4 = b.int(Bits::B64, 4);
                let scratch = b.allocate(n4);
                b.store(scratch, disc);
                b.write_output(scratch, n4);

                let (done_blk, _) = b.block(&[]);
                let mut case_blocks = Vec::with_capacity(cases.len());
                for _ in cases {
                    let (blk, _) = b.block(&[]);
                    case_blocks.push(blk);
                }
                let (trap_blk, _) = b.block(&[]);
                let mut jumps: Vec<(usize, Vec<Value>)> =
                    case_blocks.iter().map(|&blk| (blk, vec![])).collect();
                jumps.push((trap_blk, vec![]));
                b.switch(disc, jumps);

                for (i, (_, case_ty)) in cases.iter().enumerate() {
                    b.at(case_blocks[i]);
                    if let Some(cty) = case_ty {
                        let poff = b.int(Bits::B32, u64::from(payload_off));
                        let pptr = b.binary(Binary::Add, guest_ptr, poff);
                        self.emit_serialize_mem_result(b, cty, pptr)?;
                    }
                    b.jump(done_blk, vec![]);
                }

                b.at(trap_blk);
                let code = b.int(Bits::B32, 1);
                b.exit(code);
                b.ret(Vec::new());

                b.at(done_blk);
            }
        }
        Ok(())
    }
}

/// Decodes a wire-encoded [`ComponentValue`] emitted by
/// [`CabiEmitCtx::emit_serialize_flat_result`] or
/// [`CabiEmitCtx::emit_serialize_mem_result`].
pub fn decode_wire_value(bytes: &[u8], ty: &ResolvedType) -> Result<ComponentValue, String> {
    let mut pos = 0usize;
    let val = decode_wire_inner(bytes, &mut pos, ty)?;
    if pos != bytes.len() {
        return Err(format!(
            "trailing {} bytes after decoding {ty:?} from wire output",
            bytes.len() - pos
        ));
    }
    Ok(val)
}

fn read_n<'a>(bytes: &'a [u8], pos: &mut usize, n: usize) -> Result<&'a [u8], String> {
    if *pos + n > bytes.len() {
        return Err(format!(
            "unexpected EOF decoding wire value: need {n} bytes at offset {}, len {}",
            *pos,
            bytes.len()
        ));
    }
    let s = &bytes[*pos..*pos + n];
    *pos += n;
    Ok(s)
}

fn decode_wire_inner(
    bytes: &[u8],
    pos: &mut usize,
    ty: &ResolvedType,
) -> Result<ComponentValue, String> {
    match ty {
        ResolvedType::Bool => Ok(ComponentValue::Bool(read_n(bytes, pos, 1)?[0] != 0)),
        ResolvedType::S8 => Ok(ComponentValue::S8(read_n(bytes, pos, 1)?[0] as i8)),
        ResolvedType::U8 => Ok(ComponentValue::U8(read_n(bytes, pos, 1)?[0])),
        ResolvedType::S16 => Ok(ComponentValue::S16(i16::from_le_bytes(
            read_n(bytes, pos, 2)?.try_into().unwrap(),
        ))),
        ResolvedType::U16 => Ok(ComponentValue::U16(u16::from_le_bytes(
            read_n(bytes, pos, 2)?.try_into().unwrap(),
        ))),
        ResolvedType::S32 => Ok(ComponentValue::S32(i32::from_le_bytes(
            read_n(bytes, pos, 4)?.try_into().unwrap(),
        ))),
        ResolvedType::U32 => Ok(ComponentValue::U32(u32::from_le_bytes(
            read_n(bytes, pos, 4)?.try_into().unwrap(),
        ))),
        ResolvedType::S64 => Ok(ComponentValue::S64(i64::from_le_bytes(
            read_n(bytes, pos, 8)?.try_into().unwrap(),
        ))),
        ResolvedType::U64 => Ok(ComponentValue::U64(u64::from_le_bytes(
            read_n(bytes, pos, 8)?.try_into().unwrap(),
        ))),
        ResolvedType::F32 => Ok(ComponentValue::F32(f32::from_le_bytes(
            read_n(bytes, pos, 4)?.try_into().unwrap(),
        ))),
        ResolvedType::F64 => Ok(ComponentValue::F64(f64::from_le_bytes(
            read_n(bytes, pos, 8)?.try_into().unwrap(),
        ))),
        ResolvedType::Char => {
            let code = u32::from_le_bytes(read_n(bytes, pos, 4)?.try_into().unwrap());
            let ch = char::from_u32(code)
                .ok_or_else(|| format!("invalid Unicode scalar value {code:#x}"))?;
            Ok(ComponentValue::Char(ch))
        }
        ResolvedType::String => {
            let len = u32::from_le_bytes(read_n(bytes, pos, 4)?.try_into().unwrap()) as usize;
            let raw = read_n(bytes, pos, len)?;
            let s = std::str::from_utf8(raw)
                .map_err(|e| format!("invalid UTF-8 in lifted string: {e}"))?;
            Ok(ComponentValue::String(s.to_string()))
        }
        ResolvedType::List(elem_ty) => {
            let len = u32::from_le_bytes(read_n(bytes, pos, 4)?.try_into().unwrap()) as usize;
            let mut elems = Vec::with_capacity(len.min(4096));
            for _ in 0..len {
                elems.push(decode_wire_inner(bytes, pos, elem_ty)?);
            }
            Ok(ComponentValue::List(elems))
        }
        ResolvedType::Record(fields) => {
            let mut out = Vec::with_capacity(fields.len());
            for (name, fty) in fields {
                let v = decode_wire_inner(bytes, pos, fty)?;
                out.push((name.clone(), v));
            }
            Ok(ComponentValue::Record(out))
        }
        ResolvedType::Tuple(elems) => {
            let mut out = Vec::with_capacity(elems.len());
            for ety in elems {
                out.push(decode_wire_inner(bytes, pos, ety)?);
            }
            Ok(ComponentValue::Tuple(out))
        }
        ResolvedType::Flags(labels) => {
            let n = flags_u32_count(labels.len());
            let mut words = Vec::with_capacity(n);
            for _ in 0..n {
                words.push(u32::from_le_bytes(
                    read_n(bytes, pos, 4)?.try_into().unwrap(),
                ));
            }
            Ok(ComponentValue::Flags(words))
        }
        ResolvedType::Enum(_) => {
            let d = u32::from_le_bytes(read_n(bytes, pos, 4)?.try_into().unwrap());
            Ok(ComponentValue::Enum(d))
        }
        ResolvedType::Own(_) => {
            let h = u32::from_le_bytes(read_n(bytes, pos, 4)?.try_into().unwrap());
            Ok(ComponentValue::Own(h))
        }
        ResolvedType::Borrow(_) => {
            let h = u32::from_le_bytes(read_n(bytes, pos, 4)?.try_into().unwrap());
            Ok(ComponentValue::Borrow(h))
        }
        ResolvedType::Option(inner) => {
            let disc = u32::from_le_bytes(read_n(bytes, pos, 4)?.try_into().unwrap());
            match disc {
                0 => Ok(ComponentValue::Option(None)),
                1 => Ok(ComponentValue::Option(Some(Box::new(decode_wire_inner(
                    bytes, pos, inner,
                )?)))),
                other => Err(format!("invalid option discriminant {other}")),
            }
        }
        ResolvedType::Result { ok, err } => {
            let disc = u32::from_le_bytes(read_n(bytes, pos, 4)?.try_into().unwrap());
            match disc {
                0 => {
                    let payload = match ok.as_deref() {
                        Some(t) => Some(Box::new(decode_wire_inner(bytes, pos, t)?)),
                        None => None,
                    };
                    Ok(ComponentValue::Result(Ok(payload)))
                }
                1 => {
                    let payload = match err.as_deref() {
                        Some(t) => Some(Box::new(decode_wire_inner(bytes, pos, t)?)),
                        None => None,
                    };
                    Ok(ComponentValue::Result(Err(payload)))
                }
                other => Err(format!("invalid result discriminant {other}")),
            }
        }
        ResolvedType::Variant(cases) => {
            let disc = u32::from_le_bytes(read_n(bytes, pos, 4)?.try_into().unwrap());
            let (_, case_ty) = cases
                .get(disc as usize)
                .ok_or_else(|| format!("variant discriminant {disc} out of bounds"))?;
            let payload = match case_ty {
                Some(t) => Some(Box::new(decode_wire_inner(bytes, pos, t)?)),
                None => None,
            };
            Ok(ComponentValue::Variant {
                discriminant: disc,
                payload,
            })
        }
    }
}

fn store_discriminant(b: &mut Builder, host_addr: Value, disc_size: u32, disc: u32) {
    match disc_size {
        1 => {
            let v = b.int(Bits::B8, u64::from(disc as u8));
            b.store(host_addr, v);
        }
        2 => {
            let v = b.int(Bits::B16, u64::from(disc as u16));
            b.store(host_addr, v);
        }
        _ => {
            let v = b.int(Bits::B32, u64::from(disc));
            b.store(host_addr, v);
        }
    }
}

fn load_discriminant(b: &mut Builder, host_addr: Value, disc_size: u32) -> Value {
    match disc_size {
        1 => {
            let v = b.load(Type::Int(Bits::B8), host_addr);
            b.widen(false, v, Bits::B32)
        }
        2 => {
            let v = b.load(Type::Int(Bits::B16), host_addr);
            b.widen(false, v, Bits::B32)
        }
        _ => b.load(Type::Int(Bits::B32), host_addr),
    }
}

fn zero_of_valtype(b: &mut Builder, vt: ValType) -> Value {
    match vt {
        ValType::I32 | ValType::FuncRef | ValType::ExternRef => b.int(Bits::B32, 0),
        ValType::I64 => b.int(Bits::B64, 0),
        ValType::F32 => b.float(FloatBits::F32, 0),
        ValType::F64 => b.float(FloatBits::F64, 0),
    }
}

fn coerce_flat_values(b: &mut Builder, vals: &[Value], targets: &[ValType]) -> Vec<Value> {
    let mut out = Vec::with_capacity(targets.len());
    for (i, &target) in targets.iter().enumerate() {
        let Some(&v) = vals.get(i) else {
            out.push(zero_of_valtype(b, target));
            continue;
        };
        let src_ty = b.type_of(v);
        let coerced = match (src_ty, target) {
            (Type::Int(Bits::B32), ValType::I32)
            | (Type::Int(Bits::B64), ValType::I64)
            | (Type::Float(FloatBits::F32), ValType::F32)
            | (Type::Float(FloatBits::F64), ValType::F64) => v,
            (Type::Float(FloatBits::F32), ValType::I32) => b.float_bits(v),
            (Type::Int(Bits::B32), ValType::I64) => b.widen(false, v, Bits::B64),
            (Type::Float(FloatBits::F32), ValType::I64) => {
                let bits32 = b.float_bits(v);
                b.widen(false, bits32, Bits::B64)
            }
            (Type::Float(FloatBits::F64), ValType::I64) => b.float_bits(v),
            _ => v,
        };
        out.push(coerced);
    }
    out
}

pub(crate) fn emit_trap_if(b: &mut Builder, cond: Value, results: &[Type]) {
    let (trap_blk, _) = b.block(&[]);
    let (cont_blk, _) = b.block(&[]);
    b.switch(cond, vec![(cont_blk, vec![]), (trap_blk, vec![])]);
    b.at(trap_blk);
    let code = b.int(Bits::B8, 1);
    b.exit(code);
    let dummy: Vec<Value> = results
        .iter()
        .map(|&ty| match ty {
            Type::Int(bits) => b.int(bits, 0),
            Type::Float(bits) => b.float(bits, 0),
            Type::Address => b.null(),
            Type::Vector(lane) => b.vector(lane, 0),
        })
        .collect();
    b.ret(dummy);
    b.at(cont_blk);
}

pub(crate) fn emit_memcpy_loop(b: &mut Builder, dst: Value, src: Value, len: Value) {
    let (loop_blk, params) = b.block(&[Type::Int(Bits::B64)]);
    let (body_blk, _) = b.block(&[]);
    let (done_blk, _) = b.block(&[]);
    let zero = b.int(Bits::B64, 0);
    b.jump(loop_blk, vec![zero]);

    b.at(loop_blk);
    let i = params[0];
    let more = b.compare(Compare::LessU, i, len);
    b.switch(more, vec![(done_blk, vec![]), (body_blk, vec![])]);

    b.at(body_blk);
    let s = b.binary(Binary::Add, src, i);
    let d = b.binary(Binary::Add, dst, i);
    let byte = b.load(Type::Int(Bits::B8), s);
    b.store(d, byte);
    let one = b.int(Bits::B64, 1);
    let next = b.binary(Binary::Add, i, one);
    b.jump(loop_blk, vec![next]);

    b.at(done_blk);
}
