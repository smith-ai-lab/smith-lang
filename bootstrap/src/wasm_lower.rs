//! Lowering from decoded core WebAssembly (`wasm_decode::WasmModule`) to
//! Smith's typed SSA scalar IR (`scalar::Program` / `scalar::Function`).
//!
//! Covers core WebAssembly numeric operations (`i32`, `i64`, `f32`, `f64`),
//! sign-extension and saturating/trapping float-to-int conversions, parametric
//! operations (`drop`, `select`), SSA-versioned locals (`local.get`,
//! `local.set`, `local.tee`), direct function `call` (including recursion and
//! multi-value returns), `nop`, `unreachable`, and structured control flow
//! (`block`, `loop`, `if`/`else`, `br`, `br_if`, `br_table`, `return`)
//! including multi-value blocks and polymorphic unreachable stacks.

use std::collections::{BTreeSet, HashMap};
use std::fmt;

use crate::scalar::{
    Binary, Bits, Builder, Compare, FloatBinary, FloatBits, FloatCompare, Function, Program,
    Rounding, Type, Value,
};
use crate::wasm_decode::{
    BlockType, ExportKind, FuncBody, FuncType, ImportDesc, Instr, ValType, WasmModule,
};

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
    /// Lowered scalar functions in the order of `WasmModule::functions`.
    pub functions: Vec<Function>,
    /// Exported defined functions as `(export_name, index_in_functions)`.
    pub exports: Vec<(String, usize)>,
    /// Entry function index (`start`, or exported `main` / `_start` with
    /// signature `() -> ()`), if present.
    pub entry: Option<usize>,
}

impl LoweredModule {
    /// Looks up the index in `self.functions` for an exported function name.
    pub fn export_index(&self, name: &str) -> Option<usize> {
        self.exports
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, idx)| *idx)
    }

    /// Converts this lowered module into a well-formed `scalar::Program`.
    ///
    /// If the module has a `() -> ()` entry function (`start`, or exported
    /// `main` / `_start`), it is used as `Program::main`. Otherwise, a trivial
    /// empty `main` function is appended so `scalar::check` succeeds and any
    /// lowered function can be invoked via `scalar::call`.
    pub fn into_program(mut self) -> Program {
        let main = match self.entry {
            Some(idx) => idx,
            None => {
                let mut b = Builder::new();
                b.ret(Vec::new());
                let f = b.finish(&[]).named("<entry>");
                let idx = self.functions.len();
                self.functions.push(f);
                idx
            }
        };
        Program {
            data: Vec::new(),
            functions: self.functions,
            main,
        }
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

    let mut functions = Vec::with_capacity(module.functions.len());
    for def_idx in 0..module.functions.len() {
        let mut func = lower_function(module, def_idx)?;
        let name = export_names
            .get(&def_idx)
            .cloned()
            .unwrap_or_else(|| format!("fn_{def_idx}"));
        func = func.named(name);
        functions.push(func);
    }

    let is_void_entry = |def_idx: usize, funcs: &[Function]| -> bool {
        funcs
            .get(def_idx)
            .is_some_and(|f| f.results.is_empty() && f.blocks[0].params.is_empty())
    };

    let mut entry = None;
    if let Some(start_idx) = module.start {
        let idx = start_idx as usize;
        if idx >= num_imported_funcs {
            let def_idx = idx - num_imported_funcs;
            if is_void_entry(def_idx, &functions) {
                entry = Some(def_idx);
            }
        }
    }
    if entry.is_none() {
        for candidate in ["main", "_start"] {
            if let Some((_, def_idx)) = exports.iter().find(|(n, _)| n == candidate)
                && is_void_entry(*def_idx, &functions)
            {
                entry = Some(*def_idx);
                break;
            }
        }
    }

    Ok(LoweredModule {
        functions,
        exports,
        entry,
    })
}

/// Lowers `module` directly into a `scalar::Program`.
pub fn lower_to_program(module: &WasmModule) -> Result<Program, LowerError> {
    Ok(lower_module(module)?.into_program())
}

/// Lowers a single defined function (`defined_idx` in `0..module.functions.len()`)
/// into a `scalar::Function`.
pub fn lower_function(module: &WasmModule, defined_idx: usize) -> Result<Function, LowerError> {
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
    let mut lowerer = FnLowerer::new(module, defined_idx, num_imported_funcs, func_type, body)?;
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
            format!("reference type {vt:?} is not supported in core numeric lowering"),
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

struct FnLowerer<'a> {
    module: &'a WasmModule,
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

impl<'a> FnLowerer<'a> {
    fn new(
        module: &'a WasmModule,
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
                let args = self.pop_n(callee_type.params.len())?;
                let result_types: Vec<Type> = callee_type
                    .results
                    .iter()
                    .map(|&t| lower_val_type(t, self.fn_idx))
                    .collect::<Result<Vec<_>, _>>()?;
                let results = self.builder.call(def_idx, args, &result_types);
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

            other => Err(self.err(format!(
                "instruction {other:?} is not supported in core numeric lowering"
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
