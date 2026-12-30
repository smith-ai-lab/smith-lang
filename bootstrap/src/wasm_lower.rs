//! Lowering from decoded core WebAssembly (`wasm_decode::WasmModule`) to
//! Smith's typed SSA scalar IR (`scalar::Program` / `scalar::Function`).
//!
//! Covers core WebAssembly numeric operations (`i32`, `i64`, `f32`, `f64`),
//! sign-extension and saturating/trapping float-to-int conversions, parametric
//! operations (`drop`, `select`), SSA-versioned locals (`local.get`,
//! `local.set`, `local.tee`), direct function `call` (including recursion and
//! multi-value returns), `nop`, `unreachable`, structured control flow
//! (`block`, `loop`, `if`/`else`, `br`, `br_if`, `br_table`, `return`),
//! linear memory (`load`/`store` all widths & signs, `memory.size`,
//! `memory.grow`, `memory.copy`, `memory.fill`, `memory.init`, `data.drop`),
//! mutable & immutable globals (`global.get`, `global.set`), active/passive
//! data segments, tables & active element segments (`call_indirect`,
//! `table.size`), and `start` section initialization.

use std::collections::{BTreeSet, HashMap};
use std::fmt;

use crate::scalar::{
    Binary, Bits, Builder, Compare, Constant, Datum, FloatBinary, FloatBits, FloatCompare,
    Function, Op, Program, Rounding, Type, Value,
};
use crate::wasm_decode::{
    BlockType, DataMode, ElemItems, ElemMode, ExportKind, FuncBody, FuncType, ImportDesc, Instr,
    MemArg, ValType, WasmModule,
};

/// WebAssembly linear memory page size in bytes (64 KiB).
const WASM_PAGE_BYTES: u64 = 65_536;
/// Maximum number of 64 KiB pages in a 32-bit WebAssembly linear memory (4 GiB).
const WASM_MAX_PAGES: u64 = 65_536;

/// Error returned when lowering a decoded WebAssembly module to scalar IR fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LowerError {
    /// Defined function index where the error occurred, if applicable.
    pub function: Option<usize>,
    /// Human-readable description of the error.
    pub message: String,
}

impl LowerError {
    fn module(message: impl Into<String>) -> Self {
        Self {
            function: None,
            message: message.into(),
        }
    }

    fn func(function: usize, message: impl Into<String>) -> Self {
        Self {
            function: Some(function),
            message: message.into(),
        }
    }
}

impl fmt::Display for LowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.function {
            Some(idx) => write!(f, "wasm lower error in function {idx}: {}", self.message),
            None => write!(f, "wasm lower error: {}", self.message),
        }
    }
}

impl std::error::Error for LowerError {}

/// Result of lowering a decoded WebAssembly module's defined functions to
/// scalar IR.
#[derive(Clone, Debug)]
pub struct LoweredModule {
    /// Lowered scalar functions: defined Wasm functions at
    /// `0..WasmModule::functions.len()`, followed by any runtime helper
    /// functions (memory grow/copy/fill/init, indirect-call dispatchers, and
    /// instance initializer).
    pub functions: Vec<Function>,
    /// Static read-only data blobs (for active/passive Wasm data segments).
    pub data: Vec<Datum>,
    /// Exported defined functions as `(export_name, index_in_functions)`.
    pub exports: Vec<(String, usize)>,
    /// Entry function index (`start`, or exported `main` / `_start` with
    /// signature `() -> ()`), if present.
    pub entry: Option<usize>,
    /// Instance initializer function index (`() -> Address`) when the module
    /// has instance state (memories, globals, tables, data, or element
    /// segments). When `Some(idx)`, every lowered Wasm function takes the
    /// instance context `Address` returned by `init_fn` as its first parameter.
    pub init_fn: Option<usize>,
    /// Defined function index of the module's `start` section, if any.
    pub start_fn: Option<usize>,
}

impl LoweredModule {
    /// Looks up the index in `self.functions` for an exported function name.
    pub fn export_index(&self, name: &str) -> Option<usize> {
        self.exports
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, idx)| *idx)
    }

    /// Returns `true` when lowered Wasm functions take an instance-context
    /// pointer (`Type::Address`) as their first parameter.
    pub fn takes_ctx(&self) -> bool {
        self.init_fn.is_some()
    }

    /// Converts this lowered module into a well-formed `scalar::Program`.
    ///
    /// For stateful modules (`init_fn.is_some()`), synthesizes an `<entry>`
    /// `main() -> ()` that initializes the module instance (including running
    /// any `start` function) and then invokes the exported `main` / `_start`
    /// entry function if present and distinct from `start`.
    ///
    /// For stateless modules, uses `entry` directly as `Program::main`, or
    /// appends a trivial empty `<entry>` so `scalar::check` succeeds and any
    /// lowered function can be invoked via `scalar::call`.
    pub fn into_program(mut self) -> Program {
        let main = if let Some(init_idx) = self.init_fn {
            let mut b = Builder::new();
            let ctx = b.call(init_idx, Vec::new(), &[Type::Address])[0];
            if let Some(entry_idx) = self.entry
                && self.start_fn != Some(entry_idx)
            {
                let _ = b.call(entry_idx, vec![ctx], &[]);
            }
            b.ret(Vec::new());
            let f = b.finish(&[]).named("<entry>");
            let idx = self.functions.len();
            self.functions.push(f);
            idx
        } else if let Some(start_idx) = self.start_fn
            && self.entry != Some(start_idx)
        {
            let mut b = Builder::new();
            let _ = b.call(start_idx, Vec::new(), &[]);
            if let Some(entry_idx) = self.entry {
                let _ = b.call(entry_idx, Vec::new(), &[]);
            }
            b.ret(Vec::new());
            let f = b.finish(&[]).named("<entry>");
            let idx = self.functions.len();
            self.functions.push(f);
            idx
        } else {
            match self.entry {
                Some(idx) => idx,
                None => {
                    let mut b = Builder::new();
                    b.ret(Vec::new());
                    let f = b.finish(&[]).named("<entry>");
                    let idx = self.functions.len();
                    self.functions.push(f);
                    idx
                }
            }
        };
        Program {
            data: self.data,
            functions: self.functions,
            main,
        }
    }
}

/// Evaluated constant value from a Wasm constant expression.
#[derive(Clone, Copy, Debug)]
enum ConstVal {
    I32(u32),
    I64(u64),
    F32(u32),
    F64(u64),
    FuncRef(Option<u32>),
}

/// Layout of one linear memory inside the instance context struct.
#[derive(Clone, Copy, Debug)]
struct MemLayout {
    base_off: u64,
    bytes_off: u64,
    max_pages_off: u64,
}

/// Layout of one table inside the instance context struct.
#[derive(Clone, Copy, Debug)]
struct TableLayout {
    ptr_off: u64,
    len_off: u64,
}

/// Module-wide state layout and canonical type mapping computed once before
/// lowering functions.
struct ModuleLayout {
    needs_ctx: bool,
    ctx_bytes: u64,
    memories: Vec<MemLayout>,
    global_offsets: Vec<u64>,
    global_types: Vec<Type>,
    global_inits: Vec<ConstVal>,
    tables: Vec<TableLayout>,
    /// Offset of the 1-byte `dropped` flag for each data segment in `ctx`.
    data_dropped_offsets: Vec<u64>,
    /// Index in `Program::data` for each non-empty data segment.
    data_datum_indices: Vec<Option<usize>>,
    /// Static `Datum` blobs for `Program::data`.
    data: Vec<Datum>,
    /// Maps Wasm type index -> canonical structural type ID.
    canon_type_id: Vec<u32>,
    /// For each canonical type ID, the list of defined function indices
    /// (`0..module.functions.len()`) with that signature.
    funcs_by_canon_type: Vec<Vec<usize>>,
    /// For each defined function `def_idx`, its `(slot_in_type, canon_type_id)`.
    func_dispatch_slot: Vec<(u32, u32)>,
}

impl ModuleLayout {
    fn build(module: &WasmModule) -> Result<Self, LowerError> {
        for imp in &module.imports {
            match imp.desc {
                ImportDesc::Func(_) => {}
                ImportDesc::Memory(_) => {
                    return Err(LowerError::module(
                        "imported memories are not supported in core lowering",
                    ));
                }
                ImportDesc::Global(_) => {
                    return Err(LowerError::module(
                        "imported globals are not supported in core lowering",
                    ));
                }
                ImportDesc::Table(_) => {
                    return Err(LowerError::module(
                        "imported tables are not supported in core lowering",
                    ));
                }
            }
        }

        let needs_ctx = !module.memories.is_empty()
            || !module.globals.is_empty()
            || !module.tables.is_empty()
            || !module.data.is_empty()
            || !module.elements.is_empty();

        // Canonical structural type IDs: two FuncTypes with equal params and
        // results share the same canonical ID (per Wasm call_indirect spec).
        let mut unique_types: Vec<&FuncType> = Vec::new();
        let mut canon_type_id = Vec::with_capacity(module.types.len());
        for ft in &module.types {
            if let Some(pos) = unique_types.iter().position(|&u| u == ft) {
                canon_type_id.push(pos as u32);
            } else {
                let id = unique_types.len() as u32;
                unique_types.push(ft);
                canon_type_id.push(id);
            }
        }

        let mut funcs_by_canon_type: Vec<Vec<usize>> = vec![Vec::new(); unique_types.len()];
        let mut func_dispatch_slot = Vec::with_capacity(module.functions.len());
        for (def_idx, &type_idx) in module.functions.iter().enumerate() {
            let cid = *canon_type_id.get(type_idx as usize).ok_or_else(|| {
                LowerError::func(def_idx, format!("type index {type_idx} out of bounds"))
            })?;
            let slot = funcs_by_canon_type[cid as usize].len() as u32;
            funcs_by_canon_type[cid as usize].push(def_idx);
            func_dispatch_slot.push((slot, cid));
        }

        let mut off: u64 = 0;

        // Memories: 24 bytes each (base: Address, bytes: B64, max_pages: B64).
        let mut memories = Vec::with_capacity(module.memories.len());
        for _ in &module.memories {
            let base_off = off;
            let bytes_off = off + 8;
            let max_pages_off = off + 16;
            off += 24;
            memories.push(MemLayout {
                base_off,
                bytes_off,
                max_pages_off,
            });
        }

        // Globals: 8 bytes each (aligned to 8).
        let mut global_offsets = Vec::with_capacity(module.globals.len());
        let mut global_types = Vec::with_capacity(module.globals.len());
        let mut global_inits = Vec::with_capacity(module.globals.len());
        for (gidx, g) in module.globals.iter().enumerate() {
            let ty = lower_val_type(g.ty.val_type, 0)
                .map_err(|e| LowerError::module(format!("global {gidx}: {}", e.message)))?;
            let init_val = eval_const_expr(&g.init, &global_inits)?;
            // Verify init value matches declared global type.
            match (g.ty.val_type, init_val) {
                (ValType::I32, ConstVal::I32(_))
                | (ValType::I64, ConstVal::I64(_))
                | (ValType::F32, ConstVal::F32(_))
                | (ValType::F64, ConstVal::F64(_)) => {}
                _ => {
                    return Err(LowerError::module(format!(
                        "global {gidx} initializer type mismatch"
                    )));
                }
            }
            global_offsets.push(off);
            global_types.push(ty);
            global_inits.push(init_val);
            off += 8;
        }

        // Tables: 16 bytes each (ptr: Address, len: B64).
        let mut tables = Vec::with_capacity(module.tables.len());
        for _ in &module.tables {
            let ptr_off = off;
            let len_off = off + 8;
            off += 16;
            tables.push(TableLayout { ptr_off, len_off });
        }

        // Data segments: static Datum blobs + 1-byte dropped flags in ctx.
        let mut data = Vec::new();
        let mut data_datum_indices = Vec::with_capacity(module.data.len());
        let mut data_dropped_offsets = Vec::with_capacity(module.data.len());
        for seg in &module.data {
            if seg.bytes.is_empty() {
                data_datum_indices.push(None);
            } else {
                let didx = data.len();
                data.push(Datum::from(seg.bytes.clone()));
                data_datum_indices.push(Some(didx));
            }
            data_dropped_offsets.push(off);
            off += 1;
        }

        // Ensure ctx_bytes is a non-zero multiple of 8 when needs_ctx is true.
        let ctx_bytes = if needs_ctx {
            off.next_multiple_of(8).max(8)
        } else {
            0
        };

        Ok(Self {
            needs_ctx,
            ctx_bytes,
            memories,
            global_offsets,
            global_types,
            global_inits,
            tables,
            data_dropped_offsets,
            data_datum_indices,
            data,
            canon_type_id,
            funcs_by_canon_type,
            func_dispatch_slot,
        })
    }
}

fn eval_const_expr(expr: &[Instr], globals: &[ConstVal]) -> Result<ConstVal, LowerError> {
    let mut val: Option<ConstVal> = None;
    for instr in expr {
        match instr {
            Instr::End => break,
            Instr::I32Const(n) => val = Some(ConstVal::I32(*n as u32)),
            Instr::I64Const(n) => val = Some(ConstVal::I64(*n as u64)),
            Instr::F32Const(bits) => val = Some(ConstVal::F32(*bits)),
            Instr::F64Const(bits) => val = Some(ConstVal::F64(*bits)),
            Instr::RefFunc(idx) => val = Some(ConstVal::FuncRef(Some(*idx))),
            Instr::RefNull(_) => val = Some(ConstVal::FuncRef(None)),
            Instr::GlobalGet(gidx) => {
                let g = *globals.get(*gidx as usize).ok_or_else(|| {
                    LowerError::module(format!("const expr global.get {gidx} out of bounds"))
                })?;
                val = Some(g);
            }
            other => {
                return Err(LowerError::module(format!(
                    "unsupported instruction {other:?} in constant expression"
                )));
            }
        }
    }
    val.ok_or_else(|| LowerError::module("empty constant expression"))
}

fn eval_i32_offset(expr: &[Instr], globals: &[ConstVal]) -> Result<u64, LowerError> {
    match eval_const_expr(expr, globals)? {
        ConstVal::I32(n) => Ok(u64::from(n)),
        other => Err(LowerError::module(format!(
            "expected i32 offset in constant expression, got {other:?}"
        ))),
    }
}

/// Collects lazily synthesized runtime helper functions (memory grow/copy/fill/
/// init and `call_indirect` dispatchers) appended after defined Wasm functions.
struct ModuleHelpers<'a> {
    module: &'a WasmModule,
    layout: &'a ModuleLayout,
    base_fn_idx: usize,
    helpers: Vec<Function>,
    grow_helpers: HashMap<u32, usize>,
    copy_helpers: HashMap<(u32, u32), usize>,
    fill_helpers: HashMap<u32, usize>,
    mem_init_helpers: HashMap<(u32, u32), usize>,
    indirect_helpers: HashMap<(u32, u32), usize>,
}

impl<'a> ModuleHelpers<'a> {
    fn new(module: &'a WasmModule, layout: &'a ModuleLayout) -> Self {
        Self {
            module,
            layout,
            base_fn_idx: module.functions.len(),
            helpers: Vec::new(),
            grow_helpers: HashMap::new(),
            copy_helpers: HashMap::new(),
            fill_helpers: HashMap::new(),
            mem_init_helpers: HashMap::new(),
            indirect_helpers: HashMap::new(),
        }
    }

    fn push_helper(&mut self, f: Function) -> usize {
        let idx = self.base_fn_idx + self.helpers.len();
        self.helpers.push(f);
        idx
    }

    fn memory_grow_fn(&mut self, mem_idx: u32) -> Result<usize, LowerError> {
        if let Some(&idx) = self.grow_helpers.get(&mem_idx) {
            return Ok(idx);
        }
        let mem =
            *self.layout.memories.get(mem_idx as usize).ok_or_else(|| {
                LowerError::module(format!("memory index {mem_idx} out of bounds"))
            })?;
        let f = build_memory_grow_helper(mem, mem_idx);
        let idx = self.push_helper(f);
        self.grow_helpers.insert(mem_idx, idx);
        Ok(idx)
    }

    fn memory_copy_fn(&mut self, dst_mem: u32, src_mem: u32) -> Result<usize, LowerError> {
        if let Some(&idx) = self.copy_helpers.get(&(dst_mem, src_mem)) {
            return Ok(idx);
        }
        let dst =
            *self.layout.memories.get(dst_mem as usize).ok_or_else(|| {
                LowerError::module(format!("memory index {dst_mem} out of bounds"))
            })?;
        let src =
            *self.layout.memories.get(src_mem as usize).ok_or_else(|| {
                LowerError::module(format!("memory index {src_mem} out of bounds"))
            })?;
        let f = build_memory_copy_helper(dst, src, dst_mem == src_mem, dst_mem, src_mem);
        let idx = self.push_helper(f);
        self.copy_helpers.insert((dst_mem, src_mem), idx);
        Ok(idx)
    }

    fn memory_fill_fn(&mut self, mem_idx: u32) -> Result<usize, LowerError> {
        if let Some(&idx) = self.fill_helpers.get(&mem_idx) {
            return Ok(idx);
        }
        let mem =
            *self.layout.memories.get(mem_idx as usize).ok_or_else(|| {
                LowerError::module(format!("memory index {mem_idx} out of bounds"))
            })?;
        let f = build_memory_fill_helper(mem, mem_idx);
        let idx = self.push_helper(f);
        self.fill_helpers.insert(mem_idx, idx);
        Ok(idx)
    }

    fn memory_init_fn(&mut self, data_idx: u32, mem_idx: u32) -> Result<usize, LowerError> {
        if let Some(&idx) = self.mem_init_helpers.get(&(data_idx, mem_idx)) {
            return Ok(idx);
        }
        let mem =
            *self.layout.memories.get(mem_idx as usize).ok_or_else(|| {
                LowerError::module(format!("memory index {mem_idx} out of bounds"))
            })?;
        let seg =
            self.module.data.get(data_idx as usize).ok_or_else(|| {
                LowerError::module(format!("data segment {data_idx} out of bounds"))
            })?;
        let dropped_off = self.layout.data_dropped_offsets[data_idx as usize];
        let datum_idx = self.layout.data_datum_indices[data_idx as usize];
        let f = build_memory_init_helper(
            mem,
            dropped_off,
            datum_idx,
            seg.bytes.len() as u64,
            data_idx,
            mem_idx,
        );
        let idx = self.push_helper(f);
        self.mem_init_helpers.insert((data_idx, mem_idx), idx);
        Ok(idx)
    }

    fn call_indirect_fn(
        &mut self,
        table_idx: u32,
        type_idx: u32,
        fn_idx: usize,
    ) -> Result<usize, LowerError> {
        let canon_id = *self
            .layout
            .canon_type_id
            .get(type_idx as usize)
            .ok_or_else(|| {
                LowerError::func(fn_idx, format!("type index {type_idx} out of bounds"))
            })?;
        if let Some(&idx) = self.indirect_helpers.get(&(table_idx, canon_id)) {
            return Ok(idx);
        }
        let table = *self.layout.tables.get(table_idx as usize).ok_or_else(|| {
            LowerError::func(fn_idx, format!("table index {table_idx} out of bounds"))
        })?;
        let ft = &self.module.types[type_idx as usize];
        let param_types: Vec<Type> = ft
            .params
            .iter()
            .map(|&t| lower_val_type(t, fn_idx))
            .collect::<Result<Vec<_>, _>>()?;
        let result_types: Vec<Type> = ft
            .results
            .iter()
            .map(|&t| lower_val_type(t, fn_idx))
            .collect::<Result<Vec<_>, _>>()?;
        let candidates = &self.layout.funcs_by_canon_type[canon_id as usize];
        let f = build_call_indirect_helper(
            table,
            table_idx,
            canon_id,
            &param_types,
            &result_types,
            candidates,
        );
        let idx = self.push_helper(f);
        self.indirect_helpers.insert((table_idx, canon_id), idx);
        Ok(idx)
    }
}

/// Lowers every defined function in `module` into a `LoweredModule`.
pub fn lower_module(module: &WasmModule) -> Result<LoweredModule, LowerError> {
    if module.functions.len() != module.codes.len() {
        return Err(LowerError::module(format!(
            "function section length ({}) does not match code section length ({})",
            module.functions.len(),
            module.codes.len()
        )));
    }

    let layout = ModuleLayout::build(module)?;
    let num_imported_funcs = count_imported_funcs(module);
    let mut export_names: HashMap<usize, String> = HashMap::new();
    let mut exports = Vec::new();
    for exp in &module.exports {
        if exp.kind == ExportKind::Func {
            let idx = exp.index as usize;
            if idx >= num_imported_funcs {
                let def_idx = idx - num_imported_funcs;
                if def_idx < module.functions.len() {
                    export_names
                        .entry(def_idx)
                        .or_insert_with(|| exp.name.clone());
                    exports.push((exp.name.clone(), def_idx));
                }
            }
        }
    }

    let mut helpers = ModuleHelpers::new(module, &layout);
    let mut functions = Vec::with_capacity(module.functions.len());
    for def_idx in 0..module.functions.len() {
        let mut func = lower_function_with(module, def_idx, &layout, &mut helpers)?;
        let name = export_names
            .get(&def_idx)
            .cloned()
            .unwrap_or_else(|| format!("fn_{def_idx}"));
        func = func.named(name);
        functions.push(func);
    }

    // Append lazily synthesized runtime helpers.
    functions.extend(helpers.helpers);

    // Resolve `start` function if present.
    let mut start_fn = None;
    if let Some(start_idx) = module.start {
        let idx = start_idx as usize;
        if idx < num_imported_funcs {
            return Err(LowerError::module(
                "imported start function is not supported in core lowering",
            ));
        }
        let def_idx = idx - num_imported_funcs;
        let expected_params = usize::from(layout.needs_ctx);
        let valid = functions
            .get(def_idx)
            .is_some_and(|f| f.results.is_empty() && f.blocks[0].params.len() == expected_params);
        if !valid {
            return Err(LowerError::module(format!(
                "start function {start_idx} must have signature () -> ()"
            )));
        }
        start_fn = Some(def_idx);
    }

    // Build instance initializer when the module has state.
    let init_fn = if layout.needs_ctx {
        let init = build_instance_init(module, &layout, num_imported_funcs, start_fn)?;
        let idx = functions.len();
        functions.push(init);
        Some(idx)
    } else {
        None
    };

    let expected_entry_params = usize::from(layout.needs_ctx);
    let is_void_entry = |def_idx: usize, funcs: &[Function]| -> bool {
        funcs.get(def_idx).is_some_and(|f| {
            f.results.is_empty() && f.blocks[0].params.len() == expected_entry_params
        })
    };

    let mut entry = None;
    for candidate in ["main", "_start"] {
        if let Some((_, def_idx)) = exports.iter().find(|(n, _)| n == candidate)
            && is_void_entry(*def_idx, &functions)
        {
            entry = Some(*def_idx);
            break;
        }
    }
    if entry.is_none()
        && let Some(s) = start_fn
    {
        entry = Some(s);
    }

    Ok(LoweredModule {
        functions,
        data: layout.data,
        exports,
        entry,
        init_fn,
        start_fn,
    })
}

/// Lowers `module` directly into a `scalar::Program`.
pub fn lower_to_program(module: &WasmModule) -> Result<Program, LowerError> {
    Ok(lower_module(module)?.into_program())
}

/// Lowers a single defined function (`defined_idx` in `0..module.functions.len()`)
/// into a `scalar::Function`.
pub fn lower_function(module: &WasmModule, defined_idx: usize) -> Result<Function, LowerError> {
    let layout = ModuleLayout::build(module)?;
    let mut helpers = ModuleHelpers::new(module, &layout);
    lower_function_with(module, defined_idx, &layout, &mut helpers)
}

fn lower_function_with<'a>(
    module: &'a WasmModule,
    defined_idx: usize,
    layout: &'a ModuleLayout,
    helpers: &mut ModuleHelpers<'a>,
) -> Result<Function, LowerError> {
    let type_idx = *module
        .functions
        .get(defined_idx)
        .ok_or_else(|| LowerError::func(defined_idx, "defined function index out of bounds"))?
        as usize;
    let func_type = module.types.get(type_idx).ok_or_else(|| {
        LowerError::func(defined_idx, format!("type index {type_idx} out of bounds"))
    })?;
    let body = module
        .codes
        .get(defined_idx)
        .ok_or_else(|| LowerError::func(defined_idx, "missing function body in code section"))?;

    let num_imported_funcs = count_imported_funcs(module);
    let mut lowerer = FnLowerer::new(
        module,
        layout,
        helpers,
        defined_idx,
        num_imported_funcs,
        func_type,
        body,
    )?;
    lowerer.lower_body(body)?;
    Ok(lowerer.finish())
}

fn count_imported_funcs(module: &WasmModule) -> usize {
    module
        .imports
        .iter()
        .filter(|i| matches!(i.desc, ImportDesc::Func(_)))
        .count()
}

fn lower_val_type(vt: ValType, fn_idx: usize) -> Result<Type, LowerError> {
    match vt {
        ValType::I32 => Ok(Type::Int(Bits::B32)),
        ValType::I64 => Ok(Type::Int(Bits::B64)),
        ValType::F32 => Ok(Type::Float(FloatBits::F32)),
        ValType::F64 => Ok(Type::Float(FloatBits::F64)),
        ValType::FuncRef | ValType::ExternRef => Err(LowerError::func(
            fn_idx,
            format!("reference type {vt:?} is not supported in core lowering"),
        )),
    }
}

fn resolve_block_type(
    module: &WasmModule,
    bt: BlockType,
    fn_idx: usize,
) -> Result<(Vec<Type>, Vec<Type>), LowerError> {
    match bt {
        BlockType::Empty => Ok((Vec::new(), Vec::new())),
        BlockType::ValType(vt) => Ok((Vec::new(), vec![lower_val_type(vt, fn_idx)?])),
        BlockType::TypeIdx(idx) => {
            let ft = module.types.get(idx as usize).ok_or_else(|| {
                LowerError::func(fn_idx, format!("block type index {idx} out of bounds"))
            })?;
            let params = ft
                .params
                .iter()
                .map(|&t| lower_val_type(t, fn_idx))
                .collect::<Result<Vec<_>, _>>()?;
            let results = ft
                .results
                .iter()
                .map(|&t| lower_val_type(t, fn_idx))
                .collect::<Result<Vec<_>, _>>()?;
            Ok((params, results))
        }
    }
}

/// Pre-scans `body` to find, for each `Block`, `Loop`, or `If` instruction index,
/// the sorted list of local indices written (`local.set` / `local.tee`) anywhere
/// inside that structured block.
fn scan_mutated_locals(body: &[Instr]) -> HashMap<usize, Vec<u32>> {
    let mut result = HashMap::new();
    let mut stack: Vec<(usize, BTreeSet<u32>)> = Vec::new();
    for (idx, instr) in body.iter().enumerate() {
        match instr {
            Instr::Block(_) | Instr::Loop(_) | Instr::If(_) => {
                stack.push((idx, BTreeSet::new()));
            }
            Instr::LocalSet(l) | Instr::LocalTee(l) => {
                if let Some((_, set)) = stack.last_mut() {
                    set.insert(*l);
                }
            }
            Instr::End => {
                if let Some((start_idx, set)) = stack.pop() {
                    if let Some((_, parent)) = stack.last_mut() {
                        parent.extend(set.iter().copied());
                    }
                    result.insert(start_idx, set.into_iter().collect());
                }
            }
            _ => {}
        }
    }
    result
}

/// Lazily created merge block for `block` and `if` frames.
struct MergeBlock {
    block: usize,
    result_params: Vec<Value>,
    local_params: Vec<Value>,
}

enum FrameKind {
    Function,
    Block {
        merge: Option<MergeBlock>,
    },
    Loop {
        header: usize,
    },
    If {
        else_bb: usize,
        saw_else: bool,
        entry_params: Vec<Value>,
        merge: Option<MergeBlock>,
    },
    /// Nested structured block encountered while unreachable (polymorphic stack).
    Dead,
}

struct ControlFrame {
    kind: FrameKind,
    param_types: Vec<Type>,
    result_types: Vec<Type>,
    mutated_locals: Vec<u32>,
    entry_locals: Vec<Value>,
    stack_height: usize,
}

struct FnLowerer<'a, 'b> {
    module: &'a WasmModule,
    layout: &'a ModuleLayout,
    helpers: &'b mut ModuleHelpers<'a>,
    ctx: Option<Value>,
    fn_idx: usize,
    num_imported_funcs: usize,
    builder: Builder,
    current_bb: usize,
    return_block: Option<usize>,
    func_results: Vec<Type>,
    local_types: Vec<Type>,
    locals: Vec<Value>,
    stack: Vec<Value>,
    control: Vec<ControlFrame>,
    reachable: bool,
    mutated_by_instr: HashMap<usize, Vec<u32>>,
}

impl<'a, 'b> FnLowerer<'a, 'b> {
    fn new(
        module: &'a WasmModule,
        layout: &'a ModuleLayout,
        helpers: &'b mut ModuleHelpers<'a>,
        fn_idx: usize,
        num_imported_funcs: usize,
        func_type: &FuncType,
        body: &FuncBody,
    ) -> Result<Self, LowerError> {
        let param_types: Vec<Type> = func_type
            .params
            .iter()
            .map(|&t| lower_val_type(t, fn_idx))
            .collect::<Result<Vec<_>, _>>()?;
        let func_results: Vec<Type> = func_type
            .results
            .iter()
            .map(|&t| lower_val_type(t, fn_idx))
            .collect::<Result<Vec<_>, _>>()?;

        let mut builder = Builder::new();
        let ctx = if layout.needs_ctx {
            Some(builder.params(&[Type::Address])[0])
        } else {
            None
        };
        let param_vals = builder.params(&param_types);

        let mut local_types = param_types;
        let mut locals = param_vals;

        for decl in &body.locals {
            let ty = lower_val_type(decl.val_type, fn_idx)?;
            for _ in 0..decl.count {
                local_types.push(ty);
                let z = zero_of(&mut builder, ty);
                locals.push(z);
            }
        }

        let mutated_by_instr = scan_mutated_locals(&body.body);

        let entry_frame = ControlFrame {
            kind: FrameKind::Function,
            param_types: Vec::new(),
            result_types: func_results.clone(),
            mutated_locals: Vec::new(),
            entry_locals: locals.clone(),
            stack_height: 0,
        };

        Ok(Self {
            module,
            layout,
            helpers,
            ctx,
            fn_idx,
            num_imported_funcs,
            builder,
            current_bb: 0,
            return_block: None,
            func_results,
            local_types,
            locals,
            stack: Vec::new(),
            control: vec![entry_frame],
            reachable: true,
            mutated_by_instr,
        })
    }

    fn set_block(&mut self, bb: usize) {
        self.current_bb = bb;
        self.builder.at(bb);
    }

    fn ensure_return_block(&mut self) -> usize {
        if let Some(bb) = self.return_block {
            return bb;
        }
        let saved = self.current_bb;
        let (bb, params) = self.builder.block(&self.func_results);
        self.builder.at(bb);
        self.builder.ret(params);
        self.builder.at(saved);
        self.return_block = Some(bb);
        bb
    }

    fn finish(self) -> Function {
        self.builder.finish(&self.func_results)
    }

    fn err(&self, msg: impl Into<String>) -> LowerError {
        LowerError::func(self.fn_idx, msg)
    }

    fn pop(&mut self) -> Result<Value, LowerError> {
        self.stack
            .pop()
            .ok_or_else(|| self.err("value stack underflow"))
    }

    fn pop_typed(&mut self, expected: Type) -> Result<Value, LowerError> {
        let v = self.pop()?;
        let actual = self.builder.type_of(v);
        if actual != expected {
            return Err(self.err(format!(
                "type mismatch on value stack: expected {expected:?}, got {actual:?}"
            )));
        }
        Ok(v)
    }

    fn pop_n(&mut self, n: usize) -> Result<Vec<Value>, LowerError> {
        if self.stack.len() < n {
            return Err(self.err("value stack underflow"));
        }
        let split = self.stack.len() - n;
        Ok(self.stack.split_off(split))
    }

    fn peek_n(&self, n: usize) -> Result<Vec<Value>, LowerError> {
        if self.stack.len() < n {
            return Err(self.err("value stack underflow"));
        }
        Ok(self.stack[self.stack.len() - n..].to_vec())
    }

    fn emit_trap(&mut self) {
        let code = self.builder.int(Bits::B64, 1);
        self.builder.fail(code);
        let dummy: Vec<Value> = self
            .func_results
            .iter()
            .map(|&ty| zero_of(&mut self.builder, ty))
            .collect();
        self.builder.ret(dummy);
    }

    /// Emits a guarded trap: if `cond_trap` (a `B8` 0/1 value) is non-zero (1),
    /// branches to a fresh trap block; otherwise continues in a fresh `ok_bb`.
    fn trap_if(&mut self, cond_trap: Value) {
        let (ok_bb, _) = self.builder.block(&[]);
        let (trap_bb, _) = self.builder.block(&[]);
        self.builder
            .switch(cond_trap, vec![(ok_bb, Vec::new()), (trap_bb, Vec::new())]);
        self.set_block(trap_bb);
        self.emit_trap();
        self.set_block(ok_bb);
    }

    fn lower_body(&mut self, body: &FuncBody) -> Result<(), LowerError> {
        for (instr_idx, instr) in body.body.iter().enumerate() {
            if !self.reachable {
                self.lower_unreachable_instr(instr)?;
                continue;
            }
            self.lower_instr(instr_idx, instr)?;
        }
        if !self.control.is_empty() {
            return Err(self.err("unterminated control frame at end of function"));
        }
        Ok(())
    }

    fn lower_unreachable_instr(&mut self, instr: &Instr) -> Result<(), LowerError> {
        match instr {
            Instr::Block(_) | Instr::Loop(_) | Instr::If(_) => {
                self.control.push(ControlFrame {
                    kind: FrameKind::Dead,
                    param_types: Vec::new(),
                    result_types: Vec::new(),
                    mutated_locals: Vec::new(),
                    entry_locals: Vec::new(),
                    stack_height: 0,
                });
                Ok(())
            }
            Instr::Else => {
                let top = self
                    .control
                    .last()
                    .ok_or_else(|| self.err("`else` without matching `if`"))?;
                match top.kind {
                    FrameKind::Dead => Ok(()),
                    FrameKind::If { .. } => self.lower_else(),
                    _ => Err(self.err("`else` does not match an `if` frame")),
                }
            }
            Instr::End => {
                let is_dead = matches!(self.control.last().map(|f| &f.kind), Some(FrameKind::Dead));
                if is_dead {
                    self.control.pop();
                    Ok(())
                } else {
                    self.lower_end()
                }
            }
            _ => Ok(()),
        }
    }

    fn lower_instr(&mut self, instr_idx: usize, instr: &Instr) -> Result<(), LowerError> {
        match instr {
            Instr::Nop => Ok(()),
            Instr::Unreachable => {
                self.emit_trap();
                self.reachable = false;
                Ok(())
            }

            // ---- Structured control flow ----
            Instr::Block(bt) => {
                let (param_types, result_types) =
                    resolve_block_type(self.module, *bt, self.fn_idx)?;
                if self.stack.len() < param_types.len() {
                    return Err(self.err("value stack underflow entering block"));
                }
                let stack_height = self.stack.len() - param_types.len();
                let mutated_locals = self
                    .mutated_by_instr
                    .get(&instr_idx)
                    .cloned()
                    .unwrap_or_default();
                self.control.push(ControlFrame {
                    kind: FrameKind::Block { merge: None },
                    param_types,
                    result_types,
                    mutated_locals,
                    entry_locals: self.locals.clone(),
                    stack_height,
                });
                Ok(())
            }
            Instr::Loop(bt) => {
                let (param_types, result_types) =
                    resolve_block_type(self.module, *bt, self.fn_idx)?;
                let entry_params = self.pop_n(param_types.len())?;
                let stack_height = self.stack.len();
                let mutated_locals = self
                    .mutated_by_instr
                    .get(&instr_idx)
                    .cloned()
                    .unwrap_or_default();

                let mut header_param_types = param_types.clone();
                for &l in &mutated_locals {
                    header_param_types.push(self.local_types[l as usize]);
                }
                let (header, header_vals) = self.builder.block(&header_param_types);

                let mut jump_args = entry_params;
                for &l in &mutated_locals {
                    jump_args.push(self.locals[l as usize]);
                }
                self.builder.jump(header, jump_args);
                self.set_block(header);

                let (loop_params, loop_locals) = header_vals.split_at(param_types.len());
                self.stack.extend_from_slice(loop_params);
                for (&l, &v) in mutated_locals.iter().zip(loop_locals.iter()) {
                    self.locals[l as usize] = v;
                }

                self.control.push(ControlFrame {
                    kind: FrameKind::Loop { header },
                    param_types,
                    result_types,
                    mutated_locals,
                    entry_locals: self.locals.clone(),
                    stack_height,
                });
                Ok(())
            }
            Instr::If(bt) => {
                let cond = self.pop_typed(Type::Int(Bits::B32))?;
                let (param_types, result_types) =
                    resolve_block_type(self.module, *bt, self.fn_idx)?;
                if self.stack.len() < param_types.len() {
                    return Err(self.err("value stack underflow entering if"));
                }
                let stack_height = self.stack.len() - param_types.len();
                let entry_params = self.stack[stack_height..].to_vec();
                let mutated_locals = self
                    .mutated_by_instr
                    .get(&instr_idx)
                    .cloned()
                    .unwrap_or_default();

                let zero = self.builder.int(Bits::B32, 0);
                let is_zero = self.builder.compare(Compare::Equal, cond, zero);
                let (then_bb, _) = self.builder.block(&[]);
                let (else_bb, _) = self.builder.block(&[]);
                self.builder
                    .switch(is_zero, vec![(then_bb, Vec::new()), (else_bb, Vec::new())]);
                self.set_block(then_bb);

                self.control.push(ControlFrame {
                    kind: FrameKind::If {
                        else_bb,
                        saw_else: false,
                        entry_params,
                        merge: None,
                    },
                    param_types,
                    result_types,
                    mutated_locals,
                    entry_locals: self.locals.clone(),
                    stack_height,
                });
                Ok(())
            }
            Instr::Else => self.lower_else(),
            Instr::End => self.lower_end(),
            Instr::Br(depth) => {
                let arity = self.branch_arity(*depth)?;
                let vals = self.pop_n(arity)?;
                self.emit_branch_unconditional(*depth, vals)?;
                self.reachable = false;
                Ok(())
            }
            Instr::BrIf(depth) => {
                let cond = self.pop_typed(Type::Int(Bits::B32))?;
                let arity = self.branch_arity(*depth)?;
                let vals = self.peek_n(arity)?;
                let zero = self.builder.int(Bits::B32, 0);
                let is_zero = self.builder.compare(Compare::Equal, cond, zero);
                let (fallthrough_bb, _) = self.builder.block(&[]);
                let (taken_bb, taken_args) = self.branch_target(*depth, vals)?;
                self.builder.switch(
                    is_zero,
                    vec![(taken_bb, taken_args), (fallthrough_bb, Vec::new())],
                );
                self.set_block(fallthrough_bb);
                Ok(())
            }
            Instr::BrTable { targets, default } => {
                let idx = self.pop_typed(Type::Int(Bits::B32))?;
                let arity = self.branch_arity(*default)?;
                let vals = self.pop_n(arity)?;
                if targets.is_empty() {
                    self.emit_branch_unconditional(*default, vals)?;
                    self.reachable = false;
                    return Ok(());
                }
                let n = targets.len() as u64;
                let limit = self.builder.int(Bits::B32, n);
                let in_bounds = self.builder.compare(Compare::LessU, idx, limit);
                let clamped = self.builder.choose(in_bounds, idx, limit);

                let mut jumps = Vec::with_capacity(targets.len() + 1);
                for &depth in targets.iter().chain(std::iter::once(default)) {
                    let (target_bb, target_args) = self.branch_target(depth, vals.clone())?;
                    jumps.push((target_bb, target_args));
                }
                self.builder.switch(clamped, jumps);
                self.reachable = false;
                Ok(())
            }
            Instr::Return => {
                let vals = self.pop_n(self.func_results.len())?;
                self.builder.ret(vals);
                self.reachable = false;
                Ok(())
            }
            Instr::Call(func_idx) => {
                let fidx = *func_idx as usize;
                if fidx < self.num_imported_funcs {
                    return Err(self.err(format!(
                        "call to imported function {fidx} is not supported in core lowering"
                    )));
                }
                let def_idx = fidx - self.num_imported_funcs;
                let type_idx =
                    *self.module.functions.get(def_idx).ok_or_else(|| {
                        self.err(format!("call target function {fidx} out of bounds"))
                    })? as usize;
                let callee_type = self.module.types.get(type_idx).ok_or_else(|| {
                    self.err(format!("callee type index {type_idx} out of bounds"))
                })?;
                let popped = self.pop_n(callee_type.params.len())?;
                let mut args = Vec::with_capacity(popped.len() + usize::from(self.ctx.is_some()));
                if let Some(ctx) = self.ctx {
                    args.push(ctx);
                }
                args.extend(popped);
                let result_types: Vec<Type> = callee_type
                    .results
                    .iter()
                    .map(|&t| lower_val_type(t, self.fn_idx))
                    .collect::<Result<Vec<_>, _>>()?;
                let results = self.builder.call(def_idx, args, &result_types);
                self.stack.extend(results);
                Ok(())
            }
            Instr::CallIndirect {
                type_idx,
                table_idx,
            } => {
                let ctx = self.require_ctx("call_indirect")?;
                let elem_idx = self.pop_typed(Type::Int(Bits::B32))?;
                let callee_type = self.module.types.get(*type_idx as usize).ok_or_else(|| {
                    self.err(format!("call_indirect type index {type_idx} out of bounds"))
                })?;
                let popped = self.pop_n(callee_type.params.len())?;
                let result_types: Vec<Type> = callee_type
                    .results
                    .iter()
                    .map(|&t| lower_val_type(t, self.fn_idx))
                    .collect::<Result<Vec<_>, _>>()?;
                let helper_fn =
                    self.helpers
                        .call_indirect_fn(*table_idx, *type_idx, self.fn_idx)?;
                let mut args = Vec::with_capacity(popped.len() + 2);
                args.push(ctx);
                args.push(elem_idx);
                args.extend(popped);
                let results = self.builder.call(helper_fn, args, &result_types);
                self.stack.extend(results);
                Ok(())
            }

            // ---- Parametric ----
            Instr::Drop => {
                self.pop()?;
                Ok(())
            }
            Instr::Select => {
                let cond = self.pop_typed(Type::Int(Bits::B32))?;
                let val2 = self.pop()?;
                let val1 = self.pop()?;
                if self.builder.type_of(val1) != self.builder.type_of(val2) {
                    return Err(self.err("select operand type mismatch"));
                }
                let zero = self.builder.int(Bits::B32, 0);
                let is_zero = self.builder.compare(Compare::Equal, cond, zero);
                let res = self.builder.choose(is_zero, val2, val1);
                self.stack.push(res);
                Ok(())
            }
            Instr::SelectTyped(types) => {
                if types.len() != 1 {
                    return Err(self.err("typed select must specify exactly one type"));
                }
                let ty = lower_val_type(types[0], self.fn_idx)?;
                let cond = self.pop_typed(Type::Int(Bits::B32))?;
                let val2 = self.pop_typed(ty)?;
                let val1 = self.pop_typed(ty)?;
                let zero = self.builder.int(Bits::B32, 0);
                let is_zero = self.builder.compare(Compare::Equal, cond, zero);
                let res = self.builder.choose(is_zero, val2, val1);
                self.stack.push(res);
                Ok(())
            }

            // ---- Locals ----
            Instr::LocalGet(idx) => {
                let v = *self
                    .locals
                    .get(*idx as usize)
                    .ok_or_else(|| self.err(format!("local index {idx} out of bounds")))?;
                self.stack.push(v);
                Ok(())
            }
            Instr::LocalSet(idx) => {
                let expected = *self
                    .local_types
                    .get(*idx as usize)
                    .ok_or_else(|| self.err(format!("local index {idx} out of bounds")))?;
                let v = self.pop_typed(expected)?;
                self.locals[*idx as usize] = v;
                Ok(())
            }
            Instr::LocalTee(idx) => {
                let expected = *self
                    .local_types
                    .get(*idx as usize)
                    .ok_or_else(|| self.err(format!("local index {idx} out of bounds")))?;
                let v = self.pop_typed(expected)?;
                self.locals[*idx as usize] = v;
                self.stack.push(v);
                Ok(())
            }

            // ---- Constants ----
            Instr::I32Const(n) => {
                let v = self.builder.int(Bits::B32, u64::from(*n as u32));
                self.stack.push(v);
                Ok(())
            }
            Instr::I64Const(n) => {
                let v = self.builder.int(Bits::B64, *n as u64);
                self.stack.push(v);
                Ok(())
            }
            Instr::F32Const(bits) => {
                let v = self.builder.float(FloatBits::F32, u64::from(*bits));
                self.stack.push(v);
                Ok(())
            }
            Instr::F64Const(bits) => {
                let v = self.builder.float(FloatBits::F64, *bits);
                self.stack.push(v);
                Ok(())
            }

            // ---- Integer comparisons ----
            Instr::I32Eqz => self.lower_int_eqz(Bits::B32),
            Instr::I32Eq => self.lower_int_cmp(Bits::B32, IntCmp::Eq),
            Instr::I32Ne => self.lower_int_cmp(Bits::B32, IntCmp::Ne),
            Instr::I32LtS => self.lower_int_cmp(Bits::B32, IntCmp::LtS),
            Instr::I32LtU => self.lower_int_cmp(Bits::B32, IntCmp::LtU),
            Instr::I32GtS => self.lower_int_cmp(Bits::B32, IntCmp::GtS),
            Instr::I32GtU => self.lower_int_cmp(Bits::B32, IntCmp::GtU),
            Instr::I32LeS => self.lower_int_cmp(Bits::B32, IntCmp::LeS),
            Instr::I32LeU => self.lower_int_cmp(Bits::B32, IntCmp::LeU),
            Instr::I32GeS => self.lower_int_cmp(Bits::B32, IntCmp::GeS),
            Instr::I32GeU => self.lower_int_cmp(Bits::B32, IntCmp::GeU),

            Instr::I64Eqz => self.lower_int_eqz(Bits::B64),
            Instr::I64Eq => self.lower_int_cmp(Bits::B64, IntCmp::Eq),
            Instr::I64Ne => self.lower_int_cmp(Bits::B64, IntCmp::Ne),
            Instr::I64LtS => self.lower_int_cmp(Bits::B64, IntCmp::LtS),
            Instr::I64LtU => self.lower_int_cmp(Bits::B64, IntCmp::LtU),
            Instr::I64GtS => self.lower_int_cmp(Bits::B64, IntCmp::GtS),
            Instr::I64GtU => self.lower_int_cmp(Bits::B64, IntCmp::GtU),
            Instr::I64LeS => self.lower_int_cmp(Bits::B64, IntCmp::LeS),
            Instr::I64LeU => self.lower_int_cmp(Bits::B64, IntCmp::LeU),
            Instr::I64GeS => self.lower_int_cmp(Bits::B64, IntCmp::GeS),
            Instr::I64GeU => self.lower_int_cmp(Bits::B64, IntCmp::GeU),

            // ---- Float comparisons ----
            Instr::F32Eq => self.lower_float_cmp(FloatBits::F32, FloatCompare::Equal),
            Instr::F32Ne => self.lower_float_cmp(FloatBits::F32, FloatCompare::NotEqual),
            Instr::F32Lt => self.lower_float_cmp(FloatBits::F32, FloatCompare::Less),
            Instr::F32Gt => self.lower_float_cmp(FloatBits::F32, FloatCompare::Greater),
            Instr::F32Le => self.lower_float_cmp(FloatBits::F32, FloatCompare::LessEqual),
            Instr::F32Ge => self.lower_float_cmp(FloatBits::F32, FloatCompare::GreaterEqual),

            Instr::F64Eq => self.lower_float_cmp(FloatBits::F64, FloatCompare::Equal),
            Instr::F64Ne => self.lower_float_cmp(FloatBits::F64, FloatCompare::NotEqual),
            Instr::F64Lt => self.lower_float_cmp(FloatBits::F64, FloatCompare::Less),
            Instr::F64Gt => self.lower_float_cmp(FloatBits::F64, FloatCompare::Greater),
            Instr::F64Le => self.lower_float_cmp(FloatBits::F64, FloatCompare::LessEqual),
            Instr::F64Ge => self.lower_float_cmp(FloatBits::F64, FloatCompare::GreaterEqual),

            // ---- i32 arithmetic & bitwise ----
            Instr::I32Clz => self.lower_clz(Bits::B32),
            Instr::I32Ctz => self.lower_ctz(Bits::B32),
            Instr::I32Popcnt => self.lower_popcnt(Bits::B32),
            Instr::I32Add => self.lower_int_bin(Bits::B32, Binary::Add),
            Instr::I32Sub => self.lower_int_bin(Bits::B32, Binary::Sub),
            Instr::I32Mul => self.lower_int_bin(Bits::B32, Binary::Mul),
            Instr::I32DivS => self.lower_div_s(Bits::B32),
            Instr::I32DivU => self.lower_div_u(Bits::B32),
            Instr::I32RemS => self.lower_rem_s(Bits::B32),
            Instr::I32RemU => self.lower_rem_u(Bits::B32),
            Instr::I32And => self.lower_int_bin(Bits::B32, Binary::And),
            Instr::I32Or => self.lower_int_bin(Bits::B32, Binary::Or),
            Instr::I32Xor => self.lower_int_bin(Bits::B32, Binary::Xor),
            Instr::I32Shl => self.lower_shift(Bits::B32, Binary::ShiftLeft),
            Instr::I32ShrS => self.lower_shift(Bits::B32, Binary::ShiftRightS),
            Instr::I32ShrU => self.lower_shift(Bits::B32, Binary::ShiftRightU),
            Instr::I32Rotl => self.lower_rot(Bits::B32, true),
            Instr::I32Rotr => self.lower_rot(Bits::B32, false),

            // ---- i64 arithmetic & bitwise ----
            Instr::I64Clz => self.lower_clz(Bits::B64),
            Instr::I64Ctz => self.lower_ctz(Bits::B64),
            Instr::I64Popcnt => self.lower_popcnt(Bits::B64),
            Instr::I64Add => self.lower_int_bin(Bits::B64, Binary::Add),
            Instr::I64Sub => self.lower_int_bin(Bits::B64, Binary::Sub),
            Instr::I64Mul => self.lower_int_bin(Bits::B64, Binary::Mul),
            Instr::I64DivS => self.lower_div_s(Bits::B64),
            Instr::I64DivU => self.lower_div_u(Bits::B64),
            Instr::I64RemS => self.lower_rem_s(Bits::B64),
            Instr::I64RemU => self.lower_rem_u(Bits::B64),
            Instr::I64And => self.lower_int_bin(Bits::B64, Binary::And),
            Instr::I64Or => self.lower_int_bin(Bits::B64, Binary::Or),
            Instr::I64Xor => self.lower_int_bin(Bits::B64, Binary::Xor),
            Instr::I64Shl => self.lower_shift(Bits::B64, Binary::ShiftLeft),
            Instr::I64ShrS => self.lower_shift(Bits::B64, Binary::ShiftRightS),
            Instr::I64ShrU => self.lower_shift(Bits::B64, Binary::ShiftRightU),
            Instr::I64Rotl => self.lower_rot(Bits::B64, true),
            Instr::I64Rotr => self.lower_rot(Bits::B64, false),

            // ---- f32 arithmetic ----
            Instr::F32Abs => self.lower_float_abs(FloatBits::F32),
            Instr::F32Neg => self.lower_float_unary(FloatBits::F32, |b, v| b.float_negate(v)),
            Instr::F32Ceil => {
                self.lower_float_unary(FloatBits::F32, |b, v| b.float_round(Rounding::Ceil, v))
            }
            Instr::F32Floor => {
                self.lower_float_unary(FloatBits::F32, |b, v| b.float_round(Rounding::Floor, v))
            }
            Instr::F32Trunc => {
                self.lower_float_unary(FloatBits::F32, |b, v| b.float_round(Rounding::Trunc, v))
            }
            Instr::F32Nearest => {
                self.lower_float_unary(FloatBits::F32, |b, v| b.float_round(Rounding::Nearest, v))
            }
            Instr::F32Sqrt => self.lower_float_unary(FloatBits::F32, |b, v| b.float_sqrt(v)),
            Instr::F32Add => self.lower_float_bin(FloatBits::F32, FloatBinary::Add),
            Instr::F32Sub => self.lower_float_bin(FloatBits::F32, FloatBinary::Sub),
            Instr::F32Mul => self.lower_float_bin(FloatBits::F32, FloatBinary::Mul),
            Instr::F32Div => self.lower_float_bin(FloatBits::F32, FloatBinary::Div),
            Instr::F32Min => self.lower_float_minmax(FloatBits::F32, true),
            Instr::F32Max => self.lower_float_minmax(FloatBits::F32, false),
            Instr::F32Copysign => self.lower_float_copysign(FloatBits::F32),

            // ---- f64 arithmetic ----
            Instr::F64Abs => self.lower_float_abs(FloatBits::F64),
            Instr::F64Neg => self.lower_float_unary(FloatBits::F64, |b, v| b.float_negate(v)),
            Instr::F64Ceil => {
                self.lower_float_unary(FloatBits::F64, |b, v| b.float_round(Rounding::Ceil, v))
            }
            Instr::F64Floor => {
                self.lower_float_unary(FloatBits::F64, |b, v| b.float_round(Rounding::Floor, v))
            }
            Instr::F64Trunc => {
                self.lower_float_unary(FloatBits::F64, |b, v| b.float_round(Rounding::Trunc, v))
            }
            Instr::F64Nearest => {
                self.lower_float_unary(FloatBits::F64, |b, v| b.float_round(Rounding::Nearest, v))
            }
            Instr::F64Sqrt => self.lower_float_unary(FloatBits::F64, |b, v| b.float_sqrt(v)),
            Instr::F64Add => self.lower_float_bin(FloatBits::F64, FloatBinary::Add),
            Instr::F64Sub => self.lower_float_bin(FloatBits::F64, FloatBinary::Sub),
            Instr::F64Mul => self.lower_float_bin(FloatBits::F64, FloatBinary::Mul),
            Instr::F64Div => self.lower_float_bin(FloatBits::F64, FloatBinary::Div),
            Instr::F64Min => self.lower_float_minmax(FloatBits::F64, true),
            Instr::F64Max => self.lower_float_minmax(FloatBits::F64, false),
            Instr::F64Copysign => self.lower_float_copysign(FloatBits::F64),

            // ---- Conversions & reinterpretations ----
            Instr::I32WrapI64 => {
                let v = self.pop_typed(Type::Int(Bits::B64))?;
                let res = self.builder.narrow(v, Bits::B32);
                self.stack.push(res);
                Ok(())
            }
            Instr::I64ExtendI32S => {
                let v = self.pop_typed(Type::Int(Bits::B32))?;
                let res = self.builder.widen(true, v, Bits::B64);
                self.stack.push(res);
                Ok(())
            }
            Instr::I64ExtendI32U => {
                let v = self.pop_typed(Type::Int(Bits::B32))?;
                let res = self.builder.widen(false, v, Bits::B64);
                self.stack.push(res);
                Ok(())
            }
            Instr::I32Extend8S => {
                let v = self.pop_typed(Type::Int(Bits::B32))?;
                let low = self.builder.narrow(v, Bits::B8);
                let res = self.builder.widen(true, low, Bits::B32);
                self.stack.push(res);
                Ok(())
            }
            Instr::I32Extend16S => {
                let v = self.pop_typed(Type::Int(Bits::B32))?;
                let low = self.builder.narrow(v, Bits::B16);
                let res = self.builder.widen(true, low, Bits::B32);
                self.stack.push(res);
                Ok(())
            }
            Instr::I64Extend8S => {
                let v = self.pop_typed(Type::Int(Bits::B64))?;
                let low = self.builder.narrow(v, Bits::B8);
                let res = self.builder.widen(true, low, Bits::B64);
                self.stack.push(res);
                Ok(())
            }
            Instr::I64Extend16S => {
                let v = self.pop_typed(Type::Int(Bits::B64))?;
                let low = self.builder.narrow(v, Bits::B16);
                let res = self.builder.widen(true, low, Bits::B64);
                self.stack.push(res);
                Ok(())
            }
            Instr::I64Extend32S => {
                let v = self.pop_typed(Type::Int(Bits::B64))?;
                let low = self.builder.narrow(v, Bits::B32);
                let res = self.builder.widen(true, low, Bits::B64);
                self.stack.push(res);
                Ok(())
            }

            Instr::I32TruncF32S => self.lower_trunc_trapping(FloatBits::F32, Bits::B32, true),
            Instr::I32TruncF32U => self.lower_trunc_trapping(FloatBits::F32, Bits::B32, false),
            Instr::I32TruncF64S => self.lower_trunc_trapping(FloatBits::F64, Bits::B32, true),
            Instr::I32TruncF64U => self.lower_trunc_trapping(FloatBits::F64, Bits::B32, false),
            Instr::I64TruncF32S => self.lower_trunc_trapping(FloatBits::F32, Bits::B64, true),
            Instr::I64TruncF32U => self.lower_trunc_trapping(FloatBits::F32, Bits::B64, false),
            Instr::I64TruncF64S => self.lower_trunc_trapping(FloatBits::F64, Bits::B64, true),
            Instr::I64TruncF64U => self.lower_trunc_trapping(FloatBits::F64, Bits::B64, false),

            Instr::I32TruncSatF32S => self.lower_trunc_sat(FloatBits::F32, Bits::B32, true),
            Instr::I32TruncSatF32U => self.lower_trunc_sat(FloatBits::F32, Bits::B32, false),
            Instr::I32TruncSatF64S => self.lower_trunc_sat(FloatBits::F64, Bits::B32, true),
            Instr::I32TruncSatF64U => self.lower_trunc_sat(FloatBits::F64, Bits::B32, false),
            Instr::I64TruncSatF32S => self.lower_trunc_sat(FloatBits::F32, Bits::B64, true),
            Instr::I64TruncSatF32U => self.lower_trunc_sat(FloatBits::F32, Bits::B64, false),
            Instr::I64TruncSatF64S => self.lower_trunc_sat(FloatBits::F64, Bits::B64, true),
            Instr::I64TruncSatF64U => self.lower_trunc_sat(FloatBits::F64, Bits::B64, false),

            Instr::F32ConvertI32S => self.lower_convert(Bits::B32, FloatBits::F32, true),
            Instr::F32ConvertI32U => self.lower_convert(Bits::B32, FloatBits::F32, false),
            Instr::F32ConvertI64S => self.lower_convert(Bits::B64, FloatBits::F32, true),
            Instr::F32ConvertI64U => self.lower_convert(Bits::B64, FloatBits::F32, false),
            Instr::F64ConvertI32S => self.lower_convert(Bits::B32, FloatBits::F64, true),
            Instr::F64ConvertI32U => self.lower_convert(Bits::B32, FloatBits::F64, false),
            Instr::F64ConvertI64S => self.lower_convert(Bits::B64, FloatBits::F64, true),
            Instr::F64ConvertI64U => self.lower_convert(Bits::B64, FloatBits::F64, false),

            Instr::F32DemoteF64 => {
                let v = self.pop_typed(Type::Float(FloatBits::F64))?;
                let res = self.builder.float_resize(v, FloatBits::F32);
                self.stack.push(res);
                Ok(())
            }
            Instr::F64PromoteF32 => {
                let v = self.pop_typed(Type::Float(FloatBits::F32))?;
                let res = self.builder.float_resize(v, FloatBits::F64);
                self.stack.push(res);
                Ok(())
            }
            Instr::I32ReinterpretF32 => {
                let v = self.pop_typed(Type::Float(FloatBits::F32))?;
                let res = self.builder.float_bits(v);
                self.stack.push(res);
                Ok(())
            }
            Instr::I64ReinterpretF64 => {
                let v = self.pop_typed(Type::Float(FloatBits::F64))?;
                let res = self.builder.float_bits(v);
                self.stack.push(res);
                Ok(())
            }
            Instr::F32ReinterpretI32 => {
                let v = self.pop_typed(Type::Int(Bits::B32))?;
                let res = self.builder.float_from_bits(v);
                self.stack.push(res);
                Ok(())
            }
            Instr::F64ReinterpretI64 => {
                let v = self.pop_typed(Type::Int(Bits::B64))?;
                let res = self.builder.float_from_bits(v);
                self.stack.push(res);
                Ok(())
            }

            // ---- Globals ----
            Instr::GlobalGet(idx) => {
                let ctx = self.require_ctx("global.get")?;
                let gidx = *idx as usize;
                let offset = *self
                    .layout
                    .global_offsets
                    .get(gidx)
                    .ok_or_else(|| self.err(format!("global index {idx} out of bounds")))?;
                let ty = self.layout.global_types[gidx];
                let addr = self.ctx_field_addr(ctx, offset);
                let val = self.builder.load(ty, addr);
                self.stack.push(val);
                Ok(())
            }
            Instr::GlobalSet(idx) => {
                let ctx = self.require_ctx("global.set")?;
                let gidx = *idx as usize;
                let global = self
                    .module
                    .globals
                    .get(gidx)
                    .ok_or_else(|| self.err(format!("global index {idx} out of bounds")))?;
                if !global.ty.mutable {
                    return Err(self.err(format!("global {idx} is immutable")));
                }
                let ty = self.layout.global_types[gidx];
                let val = self.pop_typed(ty)?;
                let addr = self.ctx_field_addr(ctx, self.layout.global_offsets[gidx]);
                self.builder.store(addr, val);
                Ok(())
            }

            // ---- Tables ----
            Instr::TableSize(table_idx) => {
                let ctx = self.require_ctx("table.size")?;
                let table =
                    *self.layout.tables.get(*table_idx as usize).ok_or_else(|| {
                        self.err(format!("table index {table_idx} out of bounds"))
                    })?;
                let len_addr = self.ctx_field_addr(ctx, table.len_off);
                let len64 = self.builder.load(Type::Int(Bits::B64), len_addr);
                let len32 = self.builder.narrow(len64, Bits::B32);
                self.stack.push(len32);
                Ok(())
            }

            // ---- Linear memory loads ----
            Instr::I32Load(m) => self.lower_mem_load(*m, Type::Int(Bits::B32), None),
            Instr::I64Load(m) => self.lower_mem_load(*m, Type::Int(Bits::B64), None),
            Instr::F32Load(m) => self.lower_mem_load(*m, Type::Float(FloatBits::F32), None),
            Instr::F64Load(m) => self.lower_mem_load(*m, Type::Float(FloatBits::F64), None),
            Instr::I32Load8S(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B8), Some((true, Bits::B32)))
            }
            Instr::I32Load8U(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B8), Some((false, Bits::B32)))
            }
            Instr::I32Load16S(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B16), Some((true, Bits::B32)))
            }
            Instr::I32Load16U(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B16), Some((false, Bits::B32)))
            }
            Instr::I64Load8S(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B8), Some((true, Bits::B64)))
            }
            Instr::I64Load8U(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B8), Some((false, Bits::B64)))
            }
            Instr::I64Load16S(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B16), Some((true, Bits::B64)))
            }
            Instr::I64Load16U(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B16), Some((false, Bits::B64)))
            }
            Instr::I64Load32S(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B32), Some((true, Bits::B64)))
            }
            Instr::I64Load32U(m) => {
                self.lower_mem_load(*m, Type::Int(Bits::B32), Some((false, Bits::B64)))
            }

            // ---- Linear memory stores ----
            Instr::I32Store(m) => self.lower_mem_store(*m, Type::Int(Bits::B32), None),
            Instr::I64Store(m) => self.lower_mem_store(*m, Type::Int(Bits::B64), None),
            Instr::F32Store(m) => self.lower_mem_store(*m, Type::Float(FloatBits::F32), None),
            Instr::F64Store(m) => self.lower_mem_store(*m, Type::Float(FloatBits::F64), None),
            Instr::I32Store8(m) => self.lower_mem_store(*m, Type::Int(Bits::B32), Some(Bits::B8)),
            Instr::I32Store16(m) => self.lower_mem_store(*m, Type::Int(Bits::B32), Some(Bits::B16)),
            Instr::I64Store8(m) => self.lower_mem_store(*m, Type::Int(Bits::B64), Some(Bits::B8)),
            Instr::I64Store16(m) => self.lower_mem_store(*m, Type::Int(Bits::B64), Some(Bits::B16)),
            Instr::I64Store32(m) => self.lower_mem_store(*m, Type::Int(Bits::B64), Some(Bits::B32)),

            // ---- Linear memory management & bulk ops ----
            Instr::MemorySize(mem_idx) => {
                let ctx = self.require_ctx("memory.size")?;
                let mem = *self
                    .layout
                    .memories
                    .get(*mem_idx as usize)
                    .ok_or_else(|| self.err(format!("memory index {mem_idx} out of bounds")))?;
                let bytes_addr = self.ctx_field_addr(ctx, mem.bytes_off);
                let byte_len = self.builder.load(Type::Int(Bits::B64), bytes_addr);
                let shift = self.builder.int(Bits::B64, 16);
                let pages64 = self.builder.binary(Binary::ShiftRightU, byte_len, shift);
                let pages32 = self.builder.narrow(pages64, Bits::B32);
                self.stack.push(pages32);
                Ok(())
            }
            Instr::MemoryGrow(mem_idx) => {
                let ctx = self.require_ctx("memory.grow")?;
                let delta = self.pop_typed(Type::Int(Bits::B32))?;
                let helper = self.helpers.memory_grow_fn(*mem_idx)?;
                let res = self
                    .builder
                    .call(helper, vec![ctx, delta], &[Type::Int(Bits::B32)])[0];
                self.stack.push(res);
                Ok(())
            }
            Instr::MemoryCopy { dst_mem, src_mem } => {
                let ctx = self.require_ctx("memory.copy")?;
                let len = self.pop_typed(Type::Int(Bits::B32))?;
                let src = self.pop_typed(Type::Int(Bits::B32))?;
                let dst = self.pop_typed(Type::Int(Bits::B32))?;
                let helper = self.helpers.memory_copy_fn(*dst_mem, *src_mem)?;
                let _ = self.builder.call(helper, vec![ctx, dst, src, len], &[]);
                Ok(())
            }
            Instr::MemoryFill(mem_idx) => {
                let ctx = self.require_ctx("memory.fill")?;
                let len = self.pop_typed(Type::Int(Bits::B32))?;
                let val = self.pop_typed(Type::Int(Bits::B32))?;
                let dst = self.pop_typed(Type::Int(Bits::B32))?;
                let helper = self.helpers.memory_fill_fn(*mem_idx)?;
                let _ = self.builder.call(helper, vec![ctx, dst, val, len], &[]);
                Ok(())
            }
            Instr::MemoryInit { data_idx, mem_idx } => {
                let ctx = self.require_ctx("memory.init")?;
                let len = self.pop_typed(Type::Int(Bits::B32))?;
                let src = self.pop_typed(Type::Int(Bits::B32))?;
                let dst = self.pop_typed(Type::Int(Bits::B32))?;
                let helper = self.helpers.memory_init_fn(*data_idx, *mem_idx)?;
                let _ = self.builder.call(helper, vec![ctx, dst, src, len], &[]);
                Ok(())
            }
            Instr::DataDrop(data_idx) => {
                let ctx = self.require_ctx("data.drop")?;
                let dropped_off = *self
                    .layout
                    .data_dropped_offsets
                    .get(*data_idx as usize)
                    .ok_or_else(|| {
                        self.err(format!("data segment index {data_idx} out of bounds"))
                    })?;
                let addr = self.ctx_field_addr(ctx, dropped_off);
                let one = self.builder.int(Bits::B8, 1);
                self.builder.store(addr, one);
                Ok(())
            }

            other => Err(self.err(format!(
                "instruction {other:?} is not supported in core lowering"
            ))),
        }
    }

    // ---- Control flow helpers ----

    fn frame_index_for_depth(&self, depth: u32) -> Result<usize, LowerError> {
        let d = depth as usize;
        if d >= self.control.len() {
            return Err(self.err(format!("branch depth {depth} out of bounds")));
        }
        Ok(self.control.len() - 1 - d)
    }

    fn branch_arity(&self, depth: u32) -> Result<usize, LowerError> {
        let idx = self.frame_index_for_depth(depth)?;
        let frame = &self.control[idx];
        match frame.kind {
            FrameKind::Loop { .. } => Ok(frame.param_types.len()),
            FrameKind::Function | FrameKind::Block { .. } | FrameKind::If { .. } => {
                Ok(frame.result_types.len())
            }
            FrameKind::Dead => Err(self.err("cannot branch to dead control frame")),
        }
    }

    fn ensure_merge(
        frame: &mut ControlFrame,
        builder: &mut Builder,
        local_types: &[Type],
    ) -> usize {
        let merge_slot = match &mut frame.kind {
            FrameKind::Block { merge } | FrameKind::If { merge, .. } => merge,
            _ => unreachable!("ensure_merge called on non-block/if frame"),
        };
        if let Some(m) = merge_slot {
            return m.block;
        }
        let mut param_types = frame.result_types.clone();
        for &l in &frame.mutated_locals {
            param_types.push(local_types[l as usize]);
        }
        let (block, params) = builder.block(&param_types);
        let (res_params, loc_params) = params.split_at(frame.result_types.len());
        *merge_slot = Some(MergeBlock {
            block,
            result_params: res_params.to_vec(),
            local_params: loc_params.to_vec(),
        });
        block
    }

    fn branch_target(
        &mut self,
        depth: u32,
        mut vals: Vec<Value>,
    ) -> Result<(usize, Vec<Value>), LowerError> {
        let idx = self.frame_index_for_depth(depth)?;
        match self.control[idx].kind {
            FrameKind::Function => {
                let ret_bb = self.ensure_return_block();
                Ok((ret_bb, vals))
            }
            FrameKind::Loop { header } => {
                for &l in &self.control[idx].mutated_locals {
                    vals.push(self.locals[l as usize]);
                }
                Ok((header, vals))
            }
            FrameKind::Block { .. } | FrameKind::If { .. } => {
                let target_bb = Self::ensure_merge(
                    &mut self.control[idx],
                    &mut self.builder,
                    &self.local_types,
                );
                for &l in &self.control[idx].mutated_locals {
                    vals.push(self.locals[l as usize]);
                }
                Ok((target_bb, vals))
            }
            FrameKind::Dead => Err(self.err("cannot branch to dead control frame")),
        }
    }

    fn emit_branch_unconditional(
        &mut self,
        depth: u32,
        mut vals: Vec<Value>,
    ) -> Result<(), LowerError> {
        let idx = self.frame_index_for_depth(depth)?;
        match self.control[idx].kind {
            FrameKind::Function => {
                self.builder.ret(vals);
                Ok(())
            }
            FrameKind::Loop { header } => {
                for &l in &self.control[idx].mutated_locals {
                    vals.push(self.locals[l as usize]);
                }
                self.builder.jump(header, vals);
                Ok(())
            }
            FrameKind::Block { .. } | FrameKind::If { .. } => {
                let target_bb = Self::ensure_merge(
                    &mut self.control[idx],
                    &mut self.builder,
                    &self.local_types,
                );
                for &l in &self.control[idx].mutated_locals {
                    vals.push(self.locals[l as usize]);
                }
                self.builder.jump(target_bb, vals);
                Ok(())
            }
            FrameKind::Dead => Err(self.err("cannot branch to dead control frame")),
        }
    }

    fn lower_else(&mut self) -> Result<(), LowerError> {
        let fn_idx = self.fn_idx;
        let frame = self
            .control
            .last_mut()
            .ok_or_else(|| LowerError::func(fn_idx, "`else` without matching `if`"))?;
        let (else_bb, entry_params, entry_locals) = match &mut frame.kind {
            FrameKind::If {
                else_bb,
                saw_else,
                entry_params,
                ..
            } => {
                if *saw_else {
                    return Err(LowerError::func(fn_idx, "duplicate `else` in `if`"));
                }
                *saw_else = true;
                (*else_bb, entry_params.clone(), frame.entry_locals.clone())
            }
            _ => return Err(LowerError::func(fn_idx, "`else` does not match an `if`")),
        };

        if self.reachable {
            let arity = frame.result_types.len();
            if self.stack.len() < arity {
                return Err(LowerError::func(fn_idx, "value stack underflow at `else`"));
            }
            let split = self.stack.len() - arity;
            let mut vals = self.stack.split_off(split);
            let target_bb = Self::ensure_merge(frame, &mut self.builder, &self.local_types);
            for &l in &frame.mutated_locals {
                vals.push(self.locals[l as usize]);
            }
            self.builder.jump(target_bb, vals);
        }

        let stack_height = frame.stack_height;
        self.set_block(else_bb);
        self.stack.truncate(stack_height);
        self.stack.extend(entry_params);
        self.locals = entry_locals;
        self.reachable = true;
        Ok(())
    }

    fn lower_end(&mut self) -> Result<(), LowerError> {
        let mut frame = self
            .control
            .pop()
            .ok_or_else(|| self.err("unexpected `end`"))?;
        match frame.kind {
            FrameKind::Function => {
                if self.reachable {
                    let vals = self.pop_n(self.func_results.len())?;
                    self.builder.ret(vals);
                }
                Ok(())
            }
            FrameKind::Loop { .. } => {
                // Loop exits only by fallthrough; stack and locals are already
                // up to date if `self.reachable` is true.
                Ok(())
            }
            FrameKind::Block { .. } => {
                if self.reachable {
                    let mut vals = self.pop_n(frame.result_types.len())?;
                    let target_bb =
                        Self::ensure_merge(&mut frame, &mut self.builder, &self.local_types);
                    for &l in &frame.mutated_locals {
                        vals.push(self.locals[l as usize]);
                    }
                    self.builder.jump(target_bb, vals);
                }
                self.finish_merge(frame);
                Ok(())
            }
            FrameKind::If {
                else_bb,
                saw_else,
                ref entry_params,
                ..
            } => {
                let entry_params = entry_params.clone();
                if self.reachable {
                    let mut vals = self.pop_n(frame.result_types.len())?;
                    let target_bb =
                        Self::ensure_merge(&mut frame, &mut self.builder, &self.local_types);
                    for &l in &frame.mutated_locals {
                        vals.push(self.locals[l as usize]);
                    }
                    self.builder.jump(target_bb, vals);
                }
                if !saw_else {
                    // Synthesize the implicit empty `else` branch passing the
                    // `if` block's entry params and pre-`if` locals to merge.
                    let target_bb =
                        Self::ensure_merge(&mut frame, &mut self.builder, &self.local_types);
                    let mut vals = entry_params;
                    for &l in &frame.mutated_locals {
                        vals.push(frame.entry_locals[l as usize]);
                    }
                    self.set_block(else_bb);
                    self.builder.jump(target_bb, vals);
                }
                self.finish_merge(frame);
                Ok(())
            }
            FrameKind::Dead => Ok(()),
        }
    }

    fn finish_merge(&mut self, frame: ControlFrame) {
        let merge = match frame.kind {
            FrameKind::Block { merge } | FrameKind::If { merge, .. } => merge,
            _ => unreachable!(),
        };
        if let Some(m) = merge {
            self.set_block(m.block);
            self.stack.truncate(frame.stack_height);
            self.stack.extend(m.result_params);
            self.locals = frame.entry_locals;
            for (&l, &v) in frame.mutated_locals.iter().zip(m.local_params.iter()) {
                self.locals[l as usize] = v;
            }
            self.reachable = true;
        } else {
            self.reachable = false;
        }
    }

    // ---- Integer helpers ----

    fn lower_int_bin(&mut self, bits: Bits, op: Binary) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let b = self.pop_typed(ty)?;
        let a = self.pop_typed(ty)?;
        let res = self.builder.binary(op, a, b);
        self.stack.push(res);
        Ok(())
    }

    fn lower_shift(&mut self, bits: Bits, op: Binary) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let rhs = self.pop_typed(ty)?;
        let lhs = self.pop_typed(ty)?;
        let mask = self.builder.int(bits, u64::from(bits.count() - 1));
        let amount = self.builder.binary(Binary::And, rhs, mask);
        let res = self.builder.binary(op, lhs, amount);
        self.stack.push(res);
        Ok(())
    }

    fn lower_rot(&mut self, bits: Bits, left: bool) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let rhs = self.pop_typed(ty)?;
        let lhs = self.pop_typed(ty)?;
        let mask = self.builder.int(bits, u64::from(bits.count() - 1));
        let zero = self.builder.int(bits, 0);
        let k = self.builder.binary(Binary::And, rhs, mask);
        let neg_k_raw = self.builder.binary(Binary::Sub, zero, k);
        let neg_k = self.builder.binary(Binary::And, neg_k_raw, mask);
        let res = if left {
            let hi = self.builder.binary(Binary::ShiftLeft, lhs, k);
            let lo = self.builder.binary(Binary::ShiftRightU, lhs, neg_k);
            self.builder.binary(Binary::Or, hi, lo)
        } else {
            let lo = self.builder.binary(Binary::ShiftRightU, lhs, k);
            let hi = self.builder.binary(Binary::ShiftLeft, lhs, neg_k);
            self.builder.binary(Binary::Or, lo, hi)
        };
        self.stack.push(res);
        Ok(())
    }

    fn lower_div_u(&mut self, bits: Bits) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let rhs = self.pop_typed(ty)?;
        let lhs = self.pop_typed(ty)?;
        let zero = self.builder.int(bits, 0);
        let is_zero = self.builder.compare(Compare::Equal, rhs, zero);
        self.trap_if(is_zero);
        let res = self.builder.binary(Binary::DivU, lhs, rhs);
        self.stack.push(res);
        Ok(())
    }

    fn lower_rem_u(&mut self, bits: Bits) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let rhs = self.pop_typed(ty)?;
        let lhs = self.pop_typed(ty)?;
        let zero = self.builder.int(bits, 0);
        let is_zero = self.builder.compare(Compare::Equal, rhs, zero);
        self.trap_if(is_zero);
        let res = self.builder.binary(Binary::RemU, lhs, rhs);
        self.stack.push(res);
        Ok(())
    }

    fn lower_div_s(&mut self, bits: Bits) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let rhs = self.pop_typed(ty)?;
        let lhs = self.pop_typed(ty)?;
        let zero = self.builder.int(bits, 0);
        let is_zero = self.builder.compare(Compare::Equal, rhs, zero);
        let (min_val, neg_one) = match bits {
            Bits::B32 => (0x8000_0000u64, 0xFFFF_FFFFu64),
            Bits::B64 => (0x8000_0000_0000_0000u64, 0xFFFF_FFFF_FFFF_FFFFu64),
            _ => unreachable!(),
        };
        let min_c = self.builder.int(bits, min_val);
        let neg1_c = self.builder.int(bits, neg_one);
        let is_min = self.builder.compare(Compare::Equal, lhs, min_c);
        let is_neg1 = self.builder.compare(Compare::Equal, rhs, neg1_c);
        let is_overflow = self.builder.binary(Binary::And, is_min, is_neg1);
        let bad = self.builder.binary(Binary::Or, is_zero, is_overflow);
        self.trap_if(bad);
        let res = self.builder.binary(Binary::DivS, lhs, rhs);
        self.stack.push(res);
        Ok(())
    }

    fn lower_rem_s(&mut self, bits: Bits) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let rhs = self.pop_typed(ty)?;
        let lhs = self.pop_typed(ty)?;
        let zero = self.builder.int(bits, 0);
        let is_zero = self.builder.compare(Compare::Equal, rhs, zero);
        self.trap_if(is_zero);

        // In WebAssembly, `rem_s(x, -1)` is always 0 (never traps, even for
        // `INT_MIN`), whereas `scalar::Binary::RemS` forbids `(INT_MIN, -1)`.
        let neg_one = match bits {
            Bits::B32 => 0xFFFF_FFFFu64,
            Bits::B64 => 0xFFFF_FFFF_FFFF_FFFFu64,
            _ => unreachable!(),
        };
        let neg1_c = self.builder.int(bits, neg_one);
        let is_neg1 = self.builder.compare(Compare::Equal, rhs, neg1_c);
        let (normal_bb, _) = self.builder.block(&[]);
        let (join_bb, join_params) = self.builder.block(&[ty]);
        self.builder.switch(
            is_neg1,
            vec![(normal_bb, Vec::new()), (join_bb, vec![zero])],
        );
        self.set_block(normal_bb);
        let rem = self.builder.binary(Binary::RemS, lhs, rhs);
        self.builder.jump(join_bb, vec![rem]);
        self.set_block(join_bb);
        self.stack.push(join_params[0]);
        Ok(())
    }

    fn lower_clz(&mut self, bits: Bits) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let orig = self.pop_typed(ty)?;
        let zero = self.builder.int(bits, 0);
        let mut x = orig;
        let mut n = zero;
        let steps: &[(u64, u64)] = match bits {
            Bits::B32 => &[(16, 16), (24, 8), (28, 4), (30, 2), (31, 1)],
            Bits::B64 => &[(32, 32), (48, 16), (56, 8), (60, 4), (62, 2), (63, 1)],
            _ => unreachable!(),
        };
        for &(shift_amt, add_amt) in steps {
            let s = self.builder.int(bits, shift_amt);
            let hi = self.builder.binary(Binary::ShiftRightU, x, s);
            let is_z = self.builder.compare(Compare::Equal, hi, zero);
            let add_c = self.builder.int(bits, add_amt);
            let n_plus = self.builder.binary(Binary::Add, n, add_c);
            n = self.builder.choose(is_z, n_plus, n);
            if add_amt > 1 {
                let x_sh = self.builder.binary(Binary::ShiftLeft, x, add_c);
                x = self.builder.choose(is_z, x_sh, x);
            }
        }
        let orig_is_zero = self.builder.compare(Compare::Equal, orig, zero);
        let width_c = self.builder.int(bits, u64::from(bits.count()));
        let res = self.builder.choose(orig_is_zero, width_c, n);
        self.stack.push(res);
        Ok(())
    }

    fn lower_ctz(&mut self, bits: Bits) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let orig = self.pop_typed(ty)?;
        let zero = self.builder.int(bits, 0);
        let mut x = orig;
        let mut n = zero;
        let steps: &[(u64, u64)] = match bits {
            Bits::B32 => &[
                (0x0000_FFFF, 16),
                (0x0000_00FF, 8),
                (0x0000_000F, 4),
                (0x0000_0003, 2),
                (0x0000_0001, 1),
            ],
            Bits::B64 => &[
                (0x0000_0000_FFFF_FFFF, 32),
                (0x0000_0000_0000_FFFF, 16),
                (0x0000_0000_0000_00FF, 8),
                (0x0000_0000_0000_000F, 4),
                (0x0000_0000_0000_0003, 2),
                (0x0000_0000_0000_0001, 1),
            ],
            _ => unreachable!(),
        };
        for &(mask_val, add_amt) in steps {
            let m = self.builder.int(bits, mask_val);
            let lo = self.builder.binary(Binary::And, x, m);
            let is_z = self.builder.compare(Compare::Equal, lo, zero);
            let add_c = self.builder.int(bits, add_amt);
            let n_plus = self.builder.binary(Binary::Add, n, add_c);
            n = self.builder.choose(is_z, n_plus, n);
            if add_amt > 1 {
                let x_sh = self.builder.binary(Binary::ShiftRightU, x, add_c);
                x = self.builder.choose(is_z, x_sh, x);
            }
        }
        let orig_is_zero = self.builder.compare(Compare::Equal, orig, zero);
        let width_c = self.builder.int(bits, u64::from(bits.count()));
        let res = self.builder.choose(orig_is_zero, width_c, n);
        self.stack.push(res);
        Ok(())
    }

    fn lower_popcnt(&mut self, bits: Bits) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let x0 = self.pop_typed(ty)?;
        let (m1, m2, m4, mul, final_shift) = match bits {
            Bits::B32 => (
                0x5555_5555u64,
                0x3333_3333u64,
                0x0F0F_0F0Fu64,
                0x0101_0101u64,
                24u64,
            ),
            Bits::B64 => (
                0x5555_5555_5555_5555u64,
                0x3333_3333_3333_3333u64,
                0x0F0F_0F0F_0F0F_0F0Fu64,
                0x0101_0101_0101_0101u64,
                56u64,
            ),
            _ => unreachable!(),
        };
        let c1 = self.builder.int(bits, 1);
        let c2 = self.builder.int(bits, 2);
        let c4 = self.builder.int(bits, 4);
        let cm1 = self.builder.int(bits, m1);
        let cm2 = self.builder.int(bits, m2);
        let cm4 = self.builder.int(bits, m4);
        let cmul = self.builder.int(bits, mul);
        let csh = self.builder.int(bits, final_shift);

        let s1 = self.builder.binary(Binary::ShiftRightU, x0, c1);
        let a1 = self.builder.binary(Binary::And, s1, cm1);
        let x1 = self.builder.binary(Binary::Sub, x0, a1);

        let x1_lo = self.builder.binary(Binary::And, x1, cm2);
        let s2 = self.builder.binary(Binary::ShiftRightU, x1, c2);
        let x1_hi = self.builder.binary(Binary::And, s2, cm2);
        let x2 = self.builder.binary(Binary::Add, x1_lo, x1_hi);

        let s4 = self.builder.binary(Binary::ShiftRightU, x2, c4);
        let sum4 = self.builder.binary(Binary::Add, x2, s4);
        let x3 = self.builder.binary(Binary::And, sum4, cm4);

        let prod = self.builder.binary(Binary::Mul, x3, cmul);
        let res = self.builder.binary(Binary::ShiftRightU, prod, csh);
        self.stack.push(res);
        Ok(())
    }

    fn lower_int_eqz(&mut self, bits: Bits) -> Result<(), LowerError> {
        let a = self.pop_typed(Type::Int(bits))?;
        let zero = self.builder.int(bits, 0);
        let c = self.builder.compare(Compare::Equal, a, zero);
        let res = self.builder.widen(false, c, Bits::B32);
        self.stack.push(res);
        Ok(())
    }

    fn lower_int_cmp(&mut self, bits: Bits, cmp: IntCmp) -> Result<(), LowerError> {
        let ty = Type::Int(bits);
        let b = self.pop_typed(ty)?;
        let a = self.pop_typed(ty)?;
        let raw = match cmp {
            IntCmp::Eq => self.builder.compare(Compare::Equal, a, b),
            IntCmp::Ne => {
                let eq = self.builder.compare(Compare::Equal, a, b);
                let one = self.builder.int(Bits::B8, 1);
                self.builder.binary(Binary::Xor, eq, one)
            }
            IntCmp::LtS => self.builder.compare(Compare::LessS, a, b),
            IntCmp::LtU => self.builder.compare(Compare::LessU, a, b),
            IntCmp::GtS => self.builder.compare(Compare::LessS, b, a),
            IntCmp::GtU => self.builder.compare(Compare::LessU, b, a),
            IntCmp::LeS => {
                let gt = self.builder.compare(Compare::LessS, b, a);
                let one = self.builder.int(Bits::B8, 1);
                self.builder.binary(Binary::Xor, gt, one)
            }
            IntCmp::LeU => {
                let gt = self.builder.compare(Compare::LessU, b, a);
                let one = self.builder.int(Bits::B8, 1);
                self.builder.binary(Binary::Xor, gt, one)
            }
            IntCmp::GeS => {
                let lt = self.builder.compare(Compare::LessS, a, b);
                let one = self.builder.int(Bits::B8, 1);
                self.builder.binary(Binary::Xor, lt, one)
            }
            IntCmp::GeU => {
                let lt = self.builder.compare(Compare::LessU, a, b);
                let one = self.builder.int(Bits::B8, 1);
                self.builder.binary(Binary::Xor, lt, one)
            }
        };
        let res = self.builder.widen(false, raw, Bits::B32);
        self.stack.push(res);
        Ok(())
    }

    // ---- Float helpers ----

    fn lower_float_unary(
        &mut self,
        bits: FloatBits,
        f: impl FnOnce(&mut Builder, Value) -> Value,
    ) -> Result<(), LowerError> {
        let a = self.pop_typed(Type::Float(bits))?;
        let res = f(&mut self.builder, a);
        self.stack.push(res);
        Ok(())
    }

    fn lower_float_bin(&mut self, bits: FloatBits, op: FloatBinary) -> Result<(), LowerError> {
        let ty = Type::Float(bits);
        let b = self.pop_typed(ty)?;
        let a = self.pop_typed(ty)?;
        let res = self.builder.float_binary(op, a, b);
        self.stack.push(res);
        Ok(())
    }

    fn lower_float_cmp(&mut self, bits: FloatBits, op: FloatCompare) -> Result<(), LowerError> {
        let ty = Type::Float(bits);
        let b = self.pop_typed(ty)?;
        let a = self.pop_typed(ty)?;
        let c = self.builder.float_compare(op, a, b);
        let res = self.builder.widen(false, c, Bits::B32);
        self.stack.push(res);
        Ok(())
    }

    fn lower_float_abs(&mut self, bits: FloatBits) -> Result<(), LowerError> {
        let a = self.pop_typed(Type::Float(bits))?;
        let (int_bits, mag_mask) = match bits {
            FloatBits::F32 => (Bits::B32, 0x7FFF_FFFFu64),
            FloatBits::F64 => (Bits::B64, 0x7FFF_FFFF_FFFF_FFFFu64),
        };
        let raw = self.builder.float_bits(a);
        let mask = self.builder.int(int_bits, mag_mask);
        let cleared = self.builder.binary(Binary::And, raw, mask);
        let res = self.builder.float_from_bits(cleared);
        self.stack.push(res);
        Ok(())
    }

    fn lower_float_copysign(&mut self, bits: FloatBits) -> Result<(), LowerError> {
        let ty = Type::Float(bits);
        let b = self.pop_typed(ty)?;
        let a = self.pop_typed(ty)?;
        let (int_bits, mag_mask, sign_mask) = match bits {
            FloatBits::F32 => (Bits::B32, 0x7FFF_FFFFu64, 0x8000_0000u64),
            FloatBits::F64 => (
                Bits::B64,
                0x7FFF_FFFF_FFFF_FFFFu64,
                0x8000_0000_0000_0000u64,
            ),
        };
        let ab = self.builder.float_bits(a);
        let bb = self.builder.float_bits(b);
        let mag_m = self.builder.int(int_bits, mag_mask);
        let sgn_m = self.builder.int(int_bits, sign_mask);
        let mag = self.builder.binary(Binary::And, ab, mag_m);
        let sgn = self.builder.binary(Binary::And, bb, sgn_m);
        let combined = self.builder.binary(Binary::Or, mag, sgn);
        let res = self.builder.float_from_bits(combined);
        self.stack.push(res);
        Ok(())
    }

    fn lower_float_minmax(&mut self, bits: FloatBits, is_min: bool) -> Result<(), LowerError> {
        let ty = Type::Float(bits);
        let b = self.pop_typed(ty)?;
        let a = self.pop_typed(ty)?;
        let a_nan = self.builder.float_compare(FloatCompare::NotEqual, a, a);
        let b_nan = self.builder.float_compare(FloatCompare::NotEqual, b, b);
        let any_nan = self.builder.binary(Binary::Or, a_nan, b_nan);

        let a_lt_b = self.builder.float_compare(FloatCompare::Less, a, b);
        let b_lt_a = self.builder.float_compare(FloatCompare::Less, b, a);

        // When a == b (only differs on +0.0 vs -0.0):
        // min(-0.0, +0.0) = -0.0 (bitwise OR of sign bits)
        // max(-0.0, +0.0) = +0.0 (bitwise AND of sign bits)
        let ab = self.builder.float_bits(a);
        let bb = self.builder.float_bits(b);
        let eq_bits = self
            .builder
            .binary(if is_min { Binary::Or } else { Binary::And }, ab, bb);
        let eq_val = self.builder.float_from_bits(eq_bits);

        let non_nan = if is_min {
            let b_or_eq = self.builder.choose(b_lt_a, b, eq_val);
            self.builder.choose(a_lt_b, a, b_or_eq)
        } else {
            let a_or_eq = self.builder.choose(b_lt_a, a, eq_val);
            self.builder.choose(a_lt_b, b, a_or_eq)
        };

        let canon_nan_bits = match bits {
            FloatBits::F32 => 0x7FC0_0000u64,
            FloatBits::F64 => 0x7FF8_0000_0000_0000u64,
        };
        let canon_nan = self.builder.float(bits, canon_nan_bits);
        let res = self.builder.choose(any_nan, canon_nan, non_nan);
        self.stack.push(res);
        Ok(())
    }

    fn lower_trunc_sat(
        &mut self,
        from: FloatBits,
        to: Bits,
        signed: bool,
    ) -> Result<(), LowerError> {
        let v = self.pop_typed(Type::Float(from))?;
        let res = self.builder.int_from_float(signed, v, to);
        self.stack.push(res);
        Ok(())
    }

    fn lower_trunc_trapping(
        &mut self,
        from: FloatBits,
        to: Bits,
        signed: bool,
    ) -> Result<(), LowerError> {
        let v = self.pop_typed(Type::Float(from))?;
        // Exact WebAssembly non-trapping range checks (NaN fails both
        // comparisons and traps).
        let (lo_bits, lo_strict, hi_bits): (u64, bool, u64) = match (from, to, signed) {
            (FloatBits::F32, Bits::B32, true) => (
                u64::from((-2147483648.0f32).to_bits()),
                false,
                u64::from((2147483648.0f32).to_bits()),
            ),
            (FloatBits::F32, Bits::B32, false) => (
                u64::from((-1.0f32).to_bits()),
                true,
                u64::from((4294967296.0f32).to_bits()),
            ),
            (FloatBits::F64, Bits::B32, true) => (
                (-2147483649.0f64).to_bits(),
                true,
                (2147483648.0f64).to_bits(),
            ),
            (FloatBits::F64, Bits::B32, false) => {
                ((-1.0f64).to_bits(), true, (4294967296.0f64).to_bits())
            }
            (FloatBits::F32, Bits::B64, true) => (
                u64::from((-9223372036854775808.0f32).to_bits()),
                false,
                u64::from((9223372036854775808.0f32).to_bits()),
            ),
            (FloatBits::F32, Bits::B64, false) => (
                u64::from((-1.0f32).to_bits()),
                true,
                u64::from((18446744073709551616.0f32).to_bits()),
            ),
            (FloatBits::F64, Bits::B64, true) => (
                (-9223372036854775808.0f64).to_bits(),
                false,
                (9223372036854775808.0f64).to_bits(),
            ),
            (FloatBits::F64, Bits::B64, false) => (
                (-1.0f64).to_bits(),
                true,
                (18446744073709551616.0f64).to_bits(),
            ),
            _ => unreachable!(),
        };

        let lo_c = self.builder.float(from, lo_bits);
        let hi_c = self.builder.float(from, hi_bits);
        let lo_cmp = if lo_strict {
            FloatCompare::Greater
        } else {
            FloatCompare::GreaterEqual
        };
        let ge_lo = self.builder.float_compare(lo_cmp, v, lo_c);
        let lt_hi = self.builder.float_compare(FloatCompare::Less, v, hi_c);
        let in_range = self.builder.binary(Binary::And, ge_lo, lt_hi);
        let one = self.builder.int(Bits::B8, 1);
        let out_of_range = self.builder.binary(Binary::Xor, in_range, one);
        self.trap_if(out_of_range);

        let res = self.builder.int_from_float(signed, v, to);
        self.stack.push(res);
        Ok(())
    }

    fn lower_convert(&mut self, from: Bits, to: FloatBits, signed: bool) -> Result<(), LowerError> {
        let v = self.pop_typed(Type::Int(from))?;
        let res = self.builder.float_from_int(signed, v, to);
        self.stack.push(res);
        Ok(())
    }

    // ---- Instance context & linear memory helpers ----

    fn require_ctx(&self, op_name: &str) -> Result<Value, LowerError> {
        self.ctx.ok_or_else(|| {
            self.err(format!(
                "`{op_name}` requires module instance state (memory, global, or table)"
            ))
        })
    }

    fn ctx_field_addr(&mut self, ctx: Value, offset: u64) -> Value {
        if offset == 0 {
            ctx
        } else {
            let off = self.builder.int(Bits::B64, offset);
            self.builder.binary(Binary::Add, ctx, off)
        }
    }

    /// Computes a bounds-checked host address for a linear memory access of
    /// `access_size` bytes at `(addr as u64) + (memarg.offset as u64)`.
    /// Traps if `ea + access_size > current_byte_len` (64-bit arithmetic, so
    /// 32-bit address wraparound can never bypass bounds checks).
    fn checked_mem_ptr(
        &mut self,
        memarg: MemArg,
        access_size: u64,
        addr: Value,
    ) -> Result<Value, LowerError> {
        let ctx = self.require_ctx("memory access")?;
        let mem = *self
            .layout
            .memories
            .first()
            .ok_or_else(|| self.err("memory access without a declared memory"))?;

        let addr64 = self.builder.widen(false, addr, Bits::B64);
        let ea = if memarg.offset == 0 {
            addr64
        } else {
            let off = self.builder.int(Bits::B64, u64::from(memarg.offset));
            self.builder.binary(Binary::Add, addr64, off)
        };
        let sz = self.builder.int(Bits::B64, access_size);
        let end = self.builder.binary(Binary::Add, ea, sz);

        let bytes_addr = self.ctx_field_addr(ctx, mem.bytes_off);
        let mem_bytes = self.builder.load(Type::Int(Bits::B64), bytes_addr);
        let oob = self.builder.compare(Compare::LessU, mem_bytes, end);
        self.trap_if(oob);

        let base_addr = self.ctx_field_addr(ctx, mem.base_off);
        let mem_base = self.builder.load(Type::Address, base_addr);
        Ok(self.builder.binary(Binary::Add, mem_base, ea))
    }

    fn lower_mem_load(
        &mut self,
        memarg: MemArg,
        load_ty: Type,
        widen: Option<(bool, Bits)>,
    ) -> Result<(), LowerError> {
        let addr = self.pop_typed(Type::Int(Bits::B32))?;
        let host_ptr = self.checked_mem_ptr(memarg, load_ty.bytes(), addr)?;
        let raw = self.builder.load(load_ty, host_ptr);
        let val = match widen {
            Some((signed, to)) => self.builder.widen(signed, raw, to),
            None => raw,
        };
        self.stack.push(val);
        Ok(())
    }

    fn lower_mem_store(
        &mut self,
        memarg: MemArg,
        val_ty: Type,
        narrow_to: Option<Bits>,
    ) -> Result<(), LowerError> {
        let val = self.pop_typed(val_ty)?;
        let addr = self.pop_typed(Type::Int(Bits::B32))?;
        let store_val = match narrow_to {
            Some(bits) => self.builder.narrow(val, bits),
            None => val,
        };
        let store_ty = self.builder.type_of(store_val);
        let host_ptr = self.checked_mem_ptr(memarg, store_ty.bytes(), addr)?;
        self.builder.store(host_ptr, store_val);
        Ok(())
    }
}

// ---- Standalone runtime helper builders ----

fn helper_field_addr(b: &mut Builder, base: Value, offset: u64) -> Value {
    if offset == 0 {
        base
    } else {
        let off = b.int(Bits::B64, offset);
        b.binary(Binary::Add, base, off)
    }
}

fn emit_helper_trap(b: &mut Builder, results: &[Type]) {
    let code = b.int(Bits::B64, 1);
    b.fail(code);
    let dummy: Vec<Value> = results.iter().map(|&ty| zero_of(b, ty)).collect();
    b.ret(dummy);
}

fn emit_helper_trap_if(b: &mut Builder, cond_trap: Value, results: &[Type]) {
    let (ok_bb, _) = b.block(&[]);
    let (trap_bb, _) = b.block(&[]);
    b.switch(cond_trap, vec![(ok_bb, Vec::new()), (trap_bb, Vec::new())]);
    b.at(trap_bb);
    emit_helper_trap(b, results);
    b.at(ok_bb);
}

/// Emits a byte-by-byte forward copy loop: `for i in 0..len { dst[i] = src[i]; }`.
fn emit_copy_forward(b: &mut Builder, dst: Value, src: Value, len: Value) {
    let zero = b.int(Bits::B64, 0);
    let (hdr, hdr_params) = b.block(&[Type::Int(Bits::B64)]);
    let (body, _) = b.block(&[]);
    let (done, _) = b.block(&[]);
    b.jump(hdr, vec![zero]);

    b.at(hdr);
    let i = hdr_params[0];
    let cont = b.compare(Compare::LessU, i, len);
    b.switch(cont, vec![(done, Vec::new()), (body, Vec::new())]);

    b.at(body);
    let src_p = b.binary(Binary::Add, src, i);
    let byte = b.load(Type::Int(Bits::B8), src_p);
    let dst_p = b.binary(Binary::Add, dst, i);
    b.store(dst_p, byte);
    let one = b.int(Bits::B64, 1);
    let next = b.binary(Binary::Add, i, one);
    b.jump(hdr, vec![next]);

    b.at(done);
}

/// Emits a byte-by-byte backward copy loop for overlapping forward moves:
/// `for i in (0..len).rev() { dst[i] = src[i]; }`.
fn emit_copy_backward(b: &mut Builder, dst: Value, src: Value, len: Value) {
    let (hdr, hdr_params) = b.block(&[Type::Int(Bits::B64)]);
    let (body, _) = b.block(&[]);
    let (done, _) = b.block(&[]);
    b.jump(hdr, vec![len]);

    b.at(hdr);
    let rem = hdr_params[0];
    let zero = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, rem, zero);
    b.switch(is_zero, vec![(body, Vec::new()), (done, Vec::new())]);

    b.at(body);
    let one = b.int(Bits::B64, 1);
    let idx = b.binary(Binary::Sub, rem, one);
    let src_p = b.binary(Binary::Add, src, idx);
    let byte = b.load(Type::Int(Bits::B8), src_p);
    let dst_p = b.binary(Binary::Add, dst, idx);
    b.store(dst_p, byte);
    b.jump(hdr, vec![idx]);

    b.at(done);
}

/// Emits an 8-byte word forward copy loop (`len` must be a multiple of 8).
fn emit_copy_words(b: &mut Builder, dst: Value, src: Value, len: Value) {
    let zero = b.int(Bits::B64, 0);
    let (hdr, hdr_params) = b.block(&[Type::Int(Bits::B64)]);
    let (body, _) = b.block(&[]);
    let (done, _) = b.block(&[]);
    b.jump(hdr, vec![zero]);

    b.at(hdr);
    let i = hdr_params[0];
    let cont = b.compare(Compare::LessU, i, len);
    b.switch(cont, vec![(done, Vec::new()), (body, Vec::new())]);

    b.at(body);
    let src_p = b.binary(Binary::Add, src, i);
    let word = b.load(Type::Int(Bits::B64), src_p);
    let dst_p = b.binary(Binary::Add, dst, i);
    b.store(dst_p, word);
    let eight = b.int(Bits::B64, 8);
    let next = b.binary(Binary::Add, i, eight);
    b.jump(hdr, vec![next]);

    b.at(done);
}

fn build_instance_init(
    module: &WasmModule,
    layout: &ModuleLayout,
    num_imported_funcs: usize,
    start_fn: Option<usize>,
) -> Result<Function, LowerError> {
    let mut b = Builder::new();
    let results = [Type::Address];
    let ctx_sz = b.int(Bits::B64, layout.ctx_bytes);
    let ctx = b.allocate(ctx_sz);

    // 1. Initialize linear memories.
    for (mem_idx, (limits, mem)) in module
        .memories
        .iter()
        .zip(layout.memories.iter())
        .enumerate()
    {
        let max_pages = limits
            .max
            .map_or(WASM_MAX_PAGES, |m| u64::from(m).min(WASM_MAX_PAGES));
        let min_pages = u64::from(limits.min);
        if min_pages > max_pages {
            return Err(LowerError::module(format!(
                "memory {mem_idx} min pages ({min_pages}) exceeds max pages ({max_pages})"
            )));
        }
        let init_bytes = min_pages * WASM_PAGE_BYTES;
        let base = if init_bytes > 0 {
            let sz = b.int(Bits::B64, init_bytes);
            b.allocate(sz)
        } else {
            b.null()
        };
        let base_addr = helper_field_addr(&mut b, ctx, mem.base_off);
        b.store(base_addr, base);
        let bytes_addr = helper_field_addr(&mut b, ctx, mem.bytes_off);
        let init_bytes_v = b.int(Bits::B64, init_bytes);
        b.store(bytes_addr, init_bytes_v);
        let max_addr = helper_field_addr(&mut b, ctx, mem.max_pages_off);
        let max_v = b.int(Bits::B64, max_pages);
        b.store(max_addr, max_v);
    }

    // 2. Initialize globals from constant expressions.
    for (gidx, &init_val) in layout.global_inits.iter().enumerate() {
        let v = match init_val {
            ConstVal::I32(n) => b.int(Bits::B32, u64::from(n)),
            ConstVal::I64(n) => b.int(Bits::B64, n),
            ConstVal::F32(bits) => b.float(FloatBits::F32, u64::from(bits)),
            ConstVal::F64(bits) => b.float(FloatBits::F64, bits),
            ConstVal::FuncRef(_) => {
                return Err(LowerError::module(format!(
                    "funcref global {gidx} is not supported in core lowering"
                )));
            }
        };
        let addr = helper_field_addr(&mut b, ctx, layout.global_offsets[gidx]);
        b.store(addr, v);
    }

    // 3. Initialize tables (Allocate zero-initializes all slots to 0 = null).
    for (table_ty, tbl) in module.tables.iter().zip(layout.tables.iter()) {
        let min_elems = u64::from(table_ty.limits.min);
        let ptr = if min_elems > 0 {
            let sz = b.int(Bits::B64, min_elems * 8);
            b.allocate(sz)
        } else {
            b.null()
        };
        let ptr_addr = helper_field_addr(&mut b, ctx, tbl.ptr_off);
        b.store(ptr_addr, ptr);
        let len_addr = helper_field_addr(&mut b, ctx, tbl.len_off);
        let len_v = b.int(Bits::B64, min_elems);
        b.store(len_addr, len_v);
    }

    // 4. Populate active data segments (with bounds checks) and mark active
    //    segments dropped per bulk-memory spec.
    for (didx, seg) in module.data.iter().enumerate() {
        if let DataMode::Active { mem_idx, offset } = &seg.mode {
            let mem = *layout.memories.get(*mem_idx as usize).ok_or_else(|| {
                LowerError::module(format!(
                    "active data segment {didx} references missing memory {mem_idx}"
                ))
            })?;
            let off = eval_i32_offset(offset, &layout.global_inits)?;
            let seg_len = seg.bytes.len() as u64;
            let end = off.checked_add(seg_len).ok_or_else(|| {
                LowerError::module(format!("active data segment {didx} offset overflow"))
            })?;

            let bytes_addr = helper_field_addr(&mut b, ctx, mem.bytes_off);
            let mem_bytes = b.load(Type::Int(Bits::B64), bytes_addr);
            let end_v = b.int(Bits::B64, end);
            let oob = b.compare(Compare::LessU, mem_bytes, end_v);
            emit_helper_trap_if(&mut b, oob, &results);

            if let Some(datum_idx) = layout.data_datum_indices[didx] {
                let base_addr = helper_field_addr(&mut b, ctx, mem.base_off);
                let mem_base = b.load(Type::Address, base_addr);
                let off_v = b.int(Bits::B64, off);
                let dst = b.binary(Binary::Add, mem_base, off_v);
                let src = b.emit(Op::Constant(Constant::Data(datum_idx)), &[Type::Address])[0];
                let len_v = b.int(Bits::B64, seg_len);
                emit_copy_forward(&mut b, dst, src, len_v);
            }

            let dropped_addr = helper_field_addr(&mut b, ctx, layout.data_dropped_offsets[didx]);
            let one = b.int(Bits::B8, 1);
            b.store(dropped_addr, one);
        }
    }

    // 5. Populate active element segments (with bounds checks).
    for (eidx, elem) in module.elements.iter().enumerate() {
        if let ElemMode::Active { table_idx, offset } = &elem.mode {
            let tbl = *layout.tables.get(*table_idx as usize).ok_or_else(|| {
                LowerError::module(format!(
                    "active element segment {eidx} references missing table {table_idx}"
                ))
            })?;
            let off = eval_i32_offset(offset, &layout.global_inits)?;

            let mut resolved: Vec<Option<(u32, u32)>> = Vec::new();
            match &elem.items {
                ElemItems::FuncIndices(indices) => {
                    for &fidx in indices {
                        let fidx_u = fidx as usize;
                        if fidx_u < num_imported_funcs {
                            return Err(LowerError::module(format!(
                                "element segment {eidx} references imported function {fidx}"
                            )));
                        }
                        let def_idx = fidx_u - num_imported_funcs;
                        let &(slot, cid) =
                            layout.func_dispatch_slot.get(def_idx).ok_or_else(|| {
                                LowerError::module(format!(
                                    "element segment {eidx} function index {fidx} out of bounds"
                                ))
                            })?;
                        resolved.push(Some((slot + 1, cid)));
                    }
                }
                ElemItems::Exprs(exprs) => {
                    for expr in exprs {
                        match eval_const_expr(expr, &layout.global_inits)? {
                            ConstVal::FuncRef(Some(fidx)) => {
                                let fidx_u = fidx as usize;
                                if fidx_u < num_imported_funcs {
                                    return Err(LowerError::module(format!(
                                        "element segment {eidx} references imported function {fidx}"
                                    )));
                                }
                                let def_idx = fidx_u - num_imported_funcs;
                                let &(slot, cid) =
                                    layout.func_dispatch_slot.get(def_idx).ok_or_else(|| {
                                        LowerError::module(format!(
                                            "element segment {eidx} function index {fidx} out of bounds"
                                        ))
                                    })?;
                                resolved.push(Some((slot + 1, cid)));
                            }
                            ConstVal::FuncRef(None) => resolved.push(None),
                            other => {
                                return Err(LowerError::module(format!(
                                    "element segment {eidx} expected funcref, got {other:?}"
                                )));
                            }
                        }
                    }
                }
            }

            let end = off.checked_add(resolved.len() as u64).ok_or_else(|| {
                LowerError::module(format!("active element segment {eidx} offset overflow"))
            })?;
            let len_addr = helper_field_addr(&mut b, ctx, tbl.len_off);
            let table_len = b.load(Type::Int(Bits::B64), len_addr);
            let end_v = b.int(Bits::B64, end);
            let oob = b.compare(Compare::LessU, table_len, end_v);
            emit_helper_trap_if(&mut b, oob, &results);

            if !resolved.is_empty() {
                let ptr_addr = helper_field_addr(&mut b, ctx, tbl.ptr_off);
                let table_ptr = b.load(Type::Address, ptr_addr);
                for (k, entry) in resolved.into_iter().enumerate() {
                    let byte_off = (off + k as u64) * 8;
                    let slot_addr = helper_field_addr(&mut b, table_ptr, byte_off);
                    let (slot_p1, cid) = entry.unwrap_or((0, 0));
                    let v0 = b.int(Bits::B32, u64::from(slot_p1));
                    let v1 = b.int(Bits::B32, u64::from(cid));
                    b.store(slot_addr, v0);
                    let cid_addr = helper_field_addr(&mut b, slot_addr, 4);
                    b.store(cid_addr, v1);
                }
            }
        }
    }

    // 6. Execute `start` function if present.
    if let Some(s) = start_fn {
        let _ = b.call(s, vec![ctx], &[]);
    }

    b.ret(vec![ctx]);
    Ok(b.finish(&results).named("<instance_init>"))
}

fn build_memory_grow_helper(mem: MemLayout, mem_idx: u32) -> Function {
    let mut b = Builder::new();
    let params = b.params(&[Type::Address, Type::Int(Bits::B32)]);
    let ctx = params[0];
    let delta = params[1];

    let bytes_addr = helper_field_addr(&mut b, ctx, mem.bytes_off);
    let old_bytes = b.load(Type::Int(Bits::B64), bytes_addr);
    let shift = b.int(Bits::B64, 16);
    let old_pages = b.binary(Binary::ShiftRightU, old_bytes, shift);
    let old_pages_32 = b.narrow(old_pages, Bits::B32);

    // delta == 0: fast path returns current page count without allocating.
    let delta64 = b.widen(false, delta, Bits::B64);
    let zero64 = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, delta64, zero64);
    let (check_max_bb, _) = b.block(&[]);
    let (ret_old_bb, _) = b.block(&[]);
    b.switch(
        is_zero,
        vec![(check_max_bb, Vec::new()), (ret_old_bb, Vec::new())],
    );

    b.at(ret_old_bb);
    b.ret(vec![old_pages_32]);

    b.at(check_max_bb);
    let new_pages = b.binary(Binary::Add, old_pages, delta64);
    let max_addr = helper_field_addr(&mut b, ctx, mem.max_pages_off);
    let max_pages = b.load(Type::Int(Bits::B64), max_addr);
    let exceeds = b.compare(Compare::LessU, max_pages, new_pages);
    let (grow_bb, _) = b.block(&[]);
    let (fail_bb, _) = b.block(&[]);
    b.switch(exceeds, vec![(grow_bb, Vec::new()), (fail_bb, Vec::new())]);

    b.at(fail_bb);
    let neg1 = b.int(Bits::B32, 0xFFFF_FFFF);
    b.ret(vec![neg1]);

    b.at(grow_bb);
    let new_bytes = b.binary(Binary::ShiftLeft, new_pages, shift);
    let new_base = b.allocate(new_bytes);

    let base_addr = helper_field_addr(&mut b, ctx, mem.base_off);
    let old_base = b.load(Type::Address, base_addr);

    // Copy existing pages and deallocate old buffer if old_bytes > 0.
    let has_old = b.compare(Compare::LessU, zero64, old_bytes);
    let (copy_bb, _) = b.block(&[]);
    let (commit_bb, _) = b.block(&[]);
    b.switch(
        has_old,
        vec![(commit_bb, Vec::new()), (copy_bb, Vec::new())],
    );

    b.at(copy_bb);
    emit_copy_words(&mut b, new_base, old_base, old_bytes);
    b.deallocate(old_base, old_bytes);
    b.jump(commit_bb, Vec::new());

    b.at(commit_bb);
    b.store(base_addr, new_base);
    b.store(bytes_addr, new_bytes);
    b.ret(vec![old_pages_32]);

    b.finish(&[Type::Int(Bits::B32)])
        .named(format!("<memory_grow_{mem_idx}>"))
}

fn build_memory_copy_helper(
    dst_mem: MemLayout,
    src_mem: MemLayout,
    same_mem: bool,
    dst_idx: u32,
    src_idx: u32,
) -> Function {
    let mut b = Builder::new();
    let params = b.params(&[
        Type::Address,
        Type::Int(Bits::B32),
        Type::Int(Bits::B32),
        Type::Int(Bits::B32),
    ]);
    let ctx = params[0];
    let dst = params[1];
    let src = params[2];
    let len = params[3];

    let dst64 = b.widen(false, dst, Bits::B64);
    let src64 = b.widen(false, src, Bits::B64);
    let len64 = b.widen(false, len, Bits::B64);
    let dst_end = b.binary(Binary::Add, dst64, len64);
    let src_end = b.binary(Binary::Add, src64, len64);

    let dst_bytes_addr = helper_field_addr(&mut b, ctx, dst_mem.bytes_off);
    let dst_bytes = b.load(Type::Int(Bits::B64), dst_bytes_addr);
    let src_bytes = if same_mem {
        dst_bytes
    } else {
        let src_bytes_addr = helper_field_addr(&mut b, ctx, src_mem.bytes_off);
        b.load(Type::Int(Bits::B64), src_bytes_addr)
    };

    let dst_oob = b.compare(Compare::LessU, dst_bytes, dst_end);
    let src_oob = b.compare(Compare::LessU, src_bytes, src_end);
    let oob = b.binary(Binary::Or, dst_oob, src_oob);
    emit_helper_trap_if(&mut b, oob, &[]);

    let zero64 = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, len64, zero64);
    let (work_bb, _) = b.block(&[]);
    let (ret_bb, _) = b.block(&[]);
    b.switch(is_zero, vec![(work_bb, Vec::new()), (ret_bb, Vec::new())]);

    b.at(work_bb);
    let dst_base_addr = helper_field_addr(&mut b, ctx, dst_mem.base_off);
    let dst_base = b.load(Type::Address, dst_base_addr);
    let src_base = if same_mem {
        dst_base
    } else {
        let src_base_addr = helper_field_addr(&mut b, ctx, src_mem.base_off);
        b.load(Type::Address, src_base_addr)
    };
    let dst_ptr = b.binary(Binary::Add, dst_base, dst64);
    let src_ptr = b.binary(Binary::Add, src_base, src64);

    if same_mem {
        // Overlapping check: if src < dst, copy backwards (memmove semantics).
        let copy_back = b.compare(Compare::LessU, src64, dst64);
        let (fwd_bb, _) = b.block(&[]);
        let (bwd_bb, _) = b.block(&[]);
        b.switch(copy_back, vec![(fwd_bb, Vec::new()), (bwd_bb, Vec::new())]);

        b.at(fwd_bb);
        emit_copy_forward(&mut b, dst_ptr, src_ptr, len64);
        b.jump(ret_bb, Vec::new());

        b.at(bwd_bb);
        emit_copy_backward(&mut b, dst_ptr, src_ptr, len64);
        b.jump(ret_bb, Vec::new());
    } else {
        emit_copy_forward(&mut b, dst_ptr, src_ptr, len64);
        b.jump(ret_bb, Vec::new());
    }

    b.at(ret_bb);
    b.ret(Vec::new());
    b.finish(&[])
        .named(format!("<memory_copy_{dst_idx}_{src_idx}>"))
}

fn build_memory_fill_helper(mem: MemLayout, mem_idx: u32) -> Function {
    let mut b = Builder::new();
    let params = b.params(&[
        Type::Address,
        Type::Int(Bits::B32),
        Type::Int(Bits::B32),
        Type::Int(Bits::B32),
    ]);
    let ctx = params[0];
    let dst = params[1];
    let val = params[2];
    let len = params[3];

    let dst64 = b.widen(false, dst, Bits::B64);
    let len64 = b.widen(false, len, Bits::B64);
    let dst_end = b.binary(Binary::Add, dst64, len64);

    let bytes_addr = helper_field_addr(&mut b, ctx, mem.bytes_off);
    let mem_bytes = b.load(Type::Int(Bits::B64), bytes_addr);
    let oob = b.compare(Compare::LessU, mem_bytes, dst_end);
    emit_helper_trap_if(&mut b, oob, &[]);

    let base_addr = helper_field_addr(&mut b, ctx, mem.base_off);
    let mem_base = b.load(Type::Address, base_addr);
    let dst_ptr = b.binary(Binary::Add, mem_base, dst64);
    let byte = b.narrow(val, Bits::B8);

    let zero = b.int(Bits::B64, 0);
    let (hdr, hdr_params) = b.block(&[Type::Int(Bits::B64)]);
    let (body, _) = b.block(&[]);
    let (done, _) = b.block(&[]);
    b.jump(hdr, vec![zero]);

    b.at(hdr);
    let i = hdr_params[0];
    let cont = b.compare(Compare::LessU, i, len64);
    b.switch(cont, vec![(done, Vec::new()), (body, Vec::new())]);

    b.at(body);
    let p = b.binary(Binary::Add, dst_ptr, i);
    b.store(p, byte);
    let one = b.int(Bits::B64, 1);
    let next = b.binary(Binary::Add, i, one);
    b.jump(hdr, vec![next]);

    b.at(done);
    b.ret(Vec::new());
    b.finish(&[]).named(format!("<memory_fill_{mem_idx}>"))
}

fn build_memory_init_helper(
    mem: MemLayout,
    dropped_off: u64,
    datum_idx: Option<usize>,
    seg_len: u64,
    data_idx: u32,
    mem_idx: u32,
) -> Function {
    let mut b = Builder::new();
    let params = b.params(&[
        Type::Address,
        Type::Int(Bits::B32),
        Type::Int(Bits::B32),
        Type::Int(Bits::B32),
    ]);
    let ctx = params[0];
    let dst = params[1];
    let src = params[2];
    let len = params[3];

    let dst64 = b.widen(false, dst, Bits::B64);
    let src64 = b.widen(false, src, Bits::B64);
    let len64 = b.widen(false, len, Bits::B64);
    let dst_end = b.binary(Binary::Add, dst64, len64);
    let src_end = b.binary(Binary::Add, src64, len64);

    let dropped_addr = helper_field_addr(&mut b, ctx, dropped_off);
    let dropped = b.load(Type::Int(Bits::B8), dropped_addr);
    let zero64 = b.int(Bits::B64, 0);
    let full_len = b.int(Bits::B64, seg_len);
    let eff_len = b.choose(dropped, zero64, full_len);

    let bytes_addr = helper_field_addr(&mut b, ctx, mem.bytes_off);
    let mem_bytes = b.load(Type::Int(Bits::B64), bytes_addr);

    let dst_oob = b.compare(Compare::LessU, mem_bytes, dst_end);
    let src_oob = b.compare(Compare::LessU, eff_len, src_end);
    let oob = b.binary(Binary::Or, dst_oob, src_oob);
    emit_helper_trap_if(&mut b, oob, &[]);

    if let Some(didx) = datum_idx {
        let is_zero = b.compare(Compare::Equal, len64, zero64);
        let (copy_bb, _) = b.block(&[]);
        let (ret_bb, _) = b.block(&[]);
        b.switch(is_zero, vec![(copy_bb, Vec::new()), (ret_bb, Vec::new())]);

        b.at(copy_bb);
        let base_addr = helper_field_addr(&mut b, ctx, mem.base_off);
        let mem_base = b.load(Type::Address, base_addr);
        let dst_ptr = b.binary(Binary::Add, mem_base, dst64);
        let seg_base = b.emit(Op::Constant(Constant::Data(didx)), &[Type::Address])[0];
        let src_ptr = b.binary(Binary::Add, seg_base, src64);
        emit_copy_forward(&mut b, dst_ptr, src_ptr, len64);
        b.jump(ret_bb, Vec::new());

        b.at(ret_bb);
    }

    b.ret(Vec::new());
    b.finish(&[])
        .named(format!("<memory_init_{data_idx}_{mem_idx}>"))
}

fn build_call_indirect_helper(
    table: TableLayout,
    table_idx: u32,
    canon_id: u32,
    param_types: &[Type],
    result_types: &[Type],
    candidates: &[usize],
) -> Function {
    let mut b = Builder::new();
    let mut all_params = Vec::with_capacity(param_types.len() + 2);
    all_params.push(Type::Address);
    all_params.push(Type::Int(Bits::B32));
    all_params.extend_from_slice(param_types);
    let param_vals = b.params(&all_params);
    let ctx = param_vals[0];
    let elem_idx = param_vals[1];
    let user_args = &param_vals[2..];

    // 1. Bounds check table index.
    let idx64 = b.widen(false, elem_idx, Bits::B64);
    let len_addr = helper_field_addr(&mut b, ctx, table.len_off);
    let table_len = b.load(Type::Int(Bits::B64), len_addr);
    let in_bounds = b.compare(Compare::LessU, idx64, table_len);
    let one8 = b.int(Bits::B8, 1);
    let oob = b.binary(Binary::Xor, in_bounds, one8);
    emit_helper_trap_if(&mut b, oob, result_types);

    // 2. Load (slot_plus_1, canon_type_id) from table[elem_idx].
    let ptr_addr = helper_field_addr(&mut b, ctx, table.ptr_off);
    let table_ptr = b.load(Type::Address, ptr_addr);
    let three = b.int(Bits::B64, 3);
    let byte_off = b.binary(Binary::ShiftLeft, idx64, three);
    let entry_addr = b.binary(Binary::Add, table_ptr, byte_off);
    let slot_plus_1 = b.load(Type::Int(Bits::B32), entry_addr);
    let cid_addr = helper_field_addr(&mut b, entry_addr, 4);
    let actual_cid = b.load(Type::Int(Bits::B32), cid_addr);

    // 3. Trap on uninitialized (null) slot.
    let zero32 = b.int(Bits::B32, 0);
    let is_null = b.compare(Compare::Equal, slot_plus_1, zero32);
    emit_helper_trap_if(&mut b, is_null, result_types);

    // 4. Trap on signature/type mismatch (structural equivalence via canon_id).
    let expected_cid = b.int(Bits::B32, u64::from(canon_id));
    let type_ok = b.compare(Compare::Equal, actual_cid, expected_cid);
    let mismatch = b.binary(Binary::Xor, type_ok, one8);
    emit_helper_trap_if(&mut b, mismatch, result_types);

    // 5. Dispatch to target function.
    if candidates.is_empty() {
        emit_helper_trap(&mut b, result_types);
    } else if candidates.len() == 1 {
        let mut call_args = Vec::with_capacity(user_args.len() + 1);
        call_args.push(ctx);
        call_args.extend_from_slice(user_args);
        let res = b.call(candidates[0], call_args, result_types);
        b.ret(res);
    } else {
        let one32 = b.int(Bits::B32, 1);
        let slot = b.binary(Binary::Sub, slot_plus_1, one32);
        let mut arm_bbs = Vec::with_capacity(candidates.len());
        let mut jumps = Vec::with_capacity(candidates.len());
        for _ in candidates {
            let (bb, _) = b.block(&[]);
            arm_bbs.push(bb);
            jumps.push((bb, Vec::new()));
        }
        b.switch(slot, jumps);
        for (&cand_fn, bb) in candidates.iter().zip(arm_bbs) {
            b.at(bb);
            let mut call_args = Vec::with_capacity(user_args.len() + 1);
            call_args.push(ctx);
            call_args.extend_from_slice(user_args);
            let res = b.call(cand_fn, call_args, result_types);
            b.ret(res);
        }
    }

    b.finish(result_types)
        .named(format!("<call_indirect_t{table_idx}_s{canon_id}>"))
}

#[derive(Clone, Copy)]
enum IntCmp {
    Eq,
    Ne,
    LtS,
    LtU,
    GtS,
    GtU,
    LeS,
    LeU,
    GeS,
    GeU,
}

fn zero_of(builder: &mut Builder, ty: Type) -> Value {
    match ty {
        Type::Int(bits) => builder.int(bits, 0),
        Type::Float(bits) => builder.float(bits, 0),
        Type::Address => builder.null(),
        Type::Vector(lane) => builder.vector(lane, 0),
    }
}
