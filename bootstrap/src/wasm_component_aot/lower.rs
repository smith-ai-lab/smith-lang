//! Lowering decoded WebAssembly Components and Canonical ABI boundaries onto
//! AOT-compiled `scalar::Program` IR.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use crate::scalar::{
    self, Binary, Bits, Builder, Compare, Constant, Datum, Function, Op, Program, Type, Value,
};
use crate::wasm_decode::{ElemItems, ElemMode, ExportKind, FuncType, ImportDesc, Instr, ValType};
use crate::wasm_lower::{
    self, EmbedExport, EmbedImport, EmbedKind, EmbedOptions, EmbeddableProgram, HostImportContext,
    HostImports, HostMemLayout, LowerError, LoweredModule, SMITH_AOT_ERR_TRAP, SMITH_AOT_OK,
    sanitize_c_ident,
};

use super::abi::{
    CabiEmitCtx, ComponentValue, ResolvedFuncType, ResolvedType, decode_wire_value,
    emit_memcpy_loop, emit_trap_if, record_layout, valtype_to_scalar,
};
use super::decode::{
    AliasTarget, Canon, CanonOptions, ComponentEvent, ComponentInstanceExpr, ComponentTypeDef,
    ComponentValType, CoreInstanceExpr, CoreSort, ExternDesc, InstanceDecl, PrimValType, Sort,
    TypeBound, WasmComponent,
};

/// Error returned when lowering a decoded WebAssembly Component to `scalar::Program`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentLowerError {
    pub message: String,
}

impl ComponentLowerError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ComponentLowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "component lowering error: {}", self.message)
    }
}

impl std::error::Error for ComponentLowerError {}

impl From<LowerError> for ComponentLowerError {
    fn from(e: LowerError) -> Self {
        Self::new(e.to_string())
    }
}

/// Context passed to a custom [`ComponentHostBuilder`].
#[derive(Clone, Debug)]
pub struct ComponentHostContext {
    /// Core module host import context (`needs_ctx`, `memory0`, `extra_ctx_off`).
    pub core: HostImportContext,
    /// Scalar function index of `cabi_realloc` in the importing core module, if
    /// specified in `canon lower` options and residing in the same instance.
    pub realloc_fn: Option<usize>,
    /// Fully resolved Component Model signature of the imported function.
    pub func_type: ResolvedFuncType,
    /// Core Wasm signature of the lowered import.
    pub core_sig: FuncType,
}

/// Custom component-level host import callback.
pub type ComponentHostBuilder =
    Box<dyn Fn(&ComponentHostContext) -> Result<Function, ComponentLowerError>>;

/// Registry of component-level host imports that augment or override built-in
/// Smith / WASI / GPU host imports.
#[derive(Default)]
pub struct ComponentHostImports {
    /// Keyed by `(interface_name, func_name)` where `interface_name` is `""` for
    /// top-level imported functions.
    custom: HashMap<(String, String), ComponentHostBuilder>,
}

impl ComponentHostImports {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a custom host import for `(interface_name, func_name)`.
    /// Use `""` for `interface_name` for top-level (non-interface) function imports.
    pub fn register<F>(
        &mut self,
        interface: impl Into<String>,
        func: impl Into<String>,
        builder: F,
    ) -> &mut Self
    where
        F: Fn(&ComponentHostContext) -> Result<Function, ComponentLowerError> + 'static,
    {
        self.custom
            .insert((interface.into(), func.into()), Box::new(builder));
        self
    }

    fn get(&self, interface: &str, func: &str) -> Option<&ComponentHostBuilder> {
        self.custom.get(&(interface.to_string(), func.to_string()))
    }
}

/// Metadata for one exported Component Model function in a [`LoweredComponent`].
#[derive(Clone, Debug)]
pub struct LoweredComponentExport {
    pub name: String,
    pub func_type: ResolvedFuncType,
    /// Index of the underlying lowered core function in `program.functions`.
    pub core_func_idx: usize,
    /// Whether `core_func_idx` takes its core instance's `ctx: Address` as param 0.
    pub takes_ctx: bool,
    /// Core instance index (in `LoweredComponent::init_fns`) owning this export.
    pub owner_instance: usize,
    /// Linear memory 0 layout for this export's Canonical ABI `memory` option.
    pub memory0: Option<HostMemLayout>,
    /// Scalar function index of `cabi_realloc` in `program.functions`, if any.
    pub realloc_fn: Option<usize>,
    /// Scalar function index of `post-return` in `program.functions`, if any.
    pub post_return_fn: Option<usize>,
}

/// Metadata for one imported Component Model function in a [`LoweredComponent`].
#[derive(Clone, Debug)]
pub struct LoweredComponentImport {
    pub interface: Option<String>,
    pub name: String,
    pub func_type: ResolvedFuncType,
}

/// Result of lowering a WebAssembly Component into a `scalar::Program`.
#[derive(Clone, Debug)]
pub struct LoweredComponent {
    /// Complete well-formed `scalar::Program` ready for `scalar::passes` and
    /// `Target::emit` on all native targets.
    pub program: Program,
    /// Exported component functions with full Canonical ABI metadata.
    pub exports: Vec<LoweredComponentExport>,
    /// Imported component functions discovered in the component.
    pub imports: Vec<LoweredComponentImport>,
    /// Ordered instance initializers (`(core_inst_idx, init_fn, cross_slots)`),
    /// where `cross_slots` maps `(dep_core_inst_idx, byte_off_in_this_ctx)` for
    /// wiring multi-core-module contexts.
    init_plan: Vec<InstanceInitStep>,
}

#[derive(Clone, Debug)]
struct InstanceInitStep {
    core_inst_idx: usize,
    init_fn: Option<usize>,
    /// `(dependency_core_inst_idx, byte_offset_in_this_inst_ctx)`
    dep_ctx_slots: Vec<(usize, u64)>,
}

impl LoweredComponent {
    /// Looks up an exported component function by its WIT/component export name.
    pub fn export(&self, name: &str) -> Option<&LoweredComponentExport> {
        self.exports.iter().find(|e| e.name == name)
    }

    /// Consumes this lowered component and returns its `scalar::Program`.
    pub fn into_program(self) -> Program {
        self.program
    }

    /// Builds a standalone well-formed `scalar::Program` that initializes the
    /// component, lowers `args` via the Canonical ABI (using `cabi_realloc` as
    /// needed), invokes exported function `export_name`, lifts and wire-encodes
    /// the result to stdout, and invokes `post-return` if present.
    ///
    /// The returned `Program` can be executed in-process via [`scalar::run`] or
    /// AOT-compiled to a native executable via `scalar::passes` + `Target::emit`,
    /// and its stdout decoded with [`decode_wire_value`].
    pub fn build_export_driver(
        &self,
        export_name: &str,
        args: &[ComponentValue],
    ) -> Result<Program, ComponentLowerError> {
        let exp = self.export(export_name).ok_or_else(|| {
            ComponentLowerError::new(format!(
                "component has no exported function `{export_name}`"
            ))
        })?;
        if args.len() != exp.func_type.params.len() {
            return Err(ComponentLowerError::new(format!(
                "export `{export_name}` expects {} arguments, got {}",
                exp.func_type.params.len(),
                args.len()
            )));
        }

        let mut functions = self.program.functions.clone();
        let mut data = self.program.data.clone();
        let mut b = Builder::new();

        // 1. Initialize all active core instances in topological order and wire
        //    any cross-instance context slots.
        let mut ctx_map: HashMap<usize, Value> = HashMap::new();
        for step in &self.init_plan {
            if let Some(init_fn) = step.init_fn {
                let ctx = b.call(init_fn, Vec::new(), &[Type::Address])[0];
                for &(dep_inst, off) in &step.dep_ctx_slots {
                    if let Some(&dep_ctx) = ctx_map.get(&dep_inst) {
                        let off_v = b.int(Bits::B64, off);
                        let slot_addr = b.binary(Binary::Add, ctx, off_v);
                        b.store(slot_addr, dep_ctx);
                    }
                }
                ctx_map.insert(step.core_inst_idx, ctx);
            }
        }

        let owner_ctx = ctx_map.get(&exp.owner_instance).copied();
        let mut abi_ctx = CabiEmitCtx {
            ctx_val: owner_ctx,
            memory0: exp.memory0,
            realloc_fn: exp.realloc_fn,
            data: &mut data,
        };

        // 2. Lower arguments according to Canonical ABI (flat or spilled record).
        let mut call_args: Vec<Value> = Vec::new();
        if exp.takes_ctx {
            let ctx = owner_ctx.ok_or_else(|| {
                ComponentLowerError::new(format!(
                    "export `{export_name}` expects instance context, but none was initialized"
                ))
            })?;
            call_args.push(ctx);
        }

        if exp.func_type.params_indirect() {
            // Spill all params into a single Canonical ABI record allocated via cabi_realloc.
            let param_types: Vec<&ResolvedType> =
                exp.func_type.params.iter().map(|(_, t)| t).collect();
            let (offsets, total_size, align) = record_layout(param_types);
            let params_ptr = abi_ctx
                .emit_realloc(&mut b, align, total_size)
                .map_err(ComponentLowerError::new)?;
            let total_v = b.int(Bits::B32, u64::from(total_size));
            abi_ctx
                .emit_checked_host_ptr(&mut b, params_ptr, total_v)
                .map_err(ComponentLowerError::new)?;
            for (((_, pty), pval), off) in exp.func_type.params.iter().zip(args.iter()).zip(offsets)
            {
                let off_v = b.int(Bits::B32, u64::from(off));
                let fptr = b.binary(Binary::Add, params_ptr, off_v);
                abi_ctx
                    .emit_store_to_guest_mem(&mut b, pty, pval, fptr)
                    .map_err(ComponentLowerError::new)?;
            }
            call_args.push(params_ptr);
        } else {
            for ((_, pty), pval) in exp.func_type.params.iter().zip(args.iter()) {
                let flat = abi_ctx
                    .emit_lower_to_flat(&mut b, pty, pval)
                    .map_err(ComponentLowerError::new)?;
                call_args.extend(flat);
            }
        }

        // 3. Call the lowered core function.
        let (_, core_results) = exp.func_type.core_lift_signature();
        let scalar_results: Vec<Type> = core_results
            .iter()
            .map(|&vt| valtype_to_scalar(vt))
            .collect();
        let ret_vals = b.call(exp.core_func_idx, call_args, &scalar_results);

        // 4. Lift & wire-encode the result to stdout, then invoke post-return if present.
        if let Some(res_ty) = &exp.func_type.result {
            if exp.func_type.result_indirect() {
                let retptr = ret_vals[0];
                abi_ctx
                    .emit_serialize_mem_result(&mut b, res_ty, retptr)
                    .map_err(ComponentLowerError::new)?;
                if let Some(pr_fn) = exp.post_return_fn {
                    let mut pr_args = Vec::new();
                    if exp.takes_ctx
                        && let Some(ctx) = owner_ctx
                    {
                        pr_args.push(ctx);
                    }
                    pr_args.push(retptr);
                    let _ = b.call(pr_fn, pr_args, &[]);
                }
            } else if !ret_vals.is_empty() {
                abi_ctx
                    .emit_serialize_flat_result(&mut b, res_ty, ret_vals[0])
                    .map_err(ComponentLowerError::new)?;
                if let Some(pr_fn) = exp.post_return_fn {
                    let mut pr_args = Vec::new();
                    if exp.takes_ctx
                        && let Some(ctx) = owner_ctx
                    {
                        pr_args.push(ctx);
                    }
                    pr_args.extend(ret_vals);
                    let _ = b.call(pr_fn, pr_args, &[]);
                }
            }
        }

        b.ret(Vec::new());
        let driver = b.finish(&[]).named(format!("<cabi_driver_{export_name}>"));
        let main = functions.len();
        functions.push(driver);

        Ok(Program {
            data,
            functions,
            main,
        })
    }

    /// Invokes exported component function `export_name` in-process using
    /// `scalar::run`, returning `Ok(Some(val))` for value-returning exports,
    /// `Ok(None)` for void exports, or `Err` on trap / type mismatch.
    pub fn invoke_eval(
        &self,
        export_name: &str,
        args: &[ComponentValue],
    ) -> Result<Option<ComponentValue>, ComponentLowerError> {
        let exp = self.export(export_name).ok_or_else(|| {
            ComponentLowerError::new(format!(
                "component has no exported function `{export_name}`"
            ))
        })?;
        let driver = self.build_export_driver(export_name, args)?;
        let outcome = scalar::run(&driver);
        if outcome.status != 0 {
            return Err(ComponentLowerError::new(format!(
                "component export `{export_name}` trapped with status {}",
                outcome.status
            )));
        }
        match &exp.func_type.result {
            None => Ok(None),
            Some(res_ty) => {
                let val =
                    decode_wire_value(&outcome.stdout, res_ty).map_err(ComponentLowerError::new)?;
                Ok(Some(val))
            }
        }
    }
}

// ============================================================================
// Component Graph Resolution
// ============================================================================

#[derive(Clone, Debug)]
enum TypeSlot {
    Def(ComponentTypeDef),
    Resource(u32),
    Eq(u32),
}

#[derive(Clone, Debug)]
enum CompInstSlot {
    Imported { name: String, type_idx: u32 },
    FromExports(HashMap<String, (Sort, u32)>),
    Nested,
}

#[derive(Clone, Debug)]
enum CompFuncSlot {
    Imported {
        interface: Option<String>,
        name: String,
        func_type: ResolvedFuncType,
    },
    CanonLift {
        core_func_idx: u32,
        opts: CanonOptions,
        func_type: ResolvedFuncType,
    },
}

#[derive(Clone, Debug)]
enum CoreInstSlot {
    Instantiate {
        module_idx: u32,
        args: Vec<(String, u32)>,
    },
    FromExports(HashMap<String, (CoreSort, u32)>),
}

#[derive(Clone, Debug)]
enum CoreFuncSlot {
    CoreExport {
        core_inst_idx: u32,
        name: String,
    },
    CanonLower {
        comp_func_idx: u32,
        opts: CanonOptions,
    },
    ResourceNew {
        resource_id: u32,
    },
    ResourceDrop {
        resource_id: u32,
    },
    ResourceRep {
        resource_id: u32,
    },
}

#[derive(Clone, Debug)]
struct CoreExportRef {
    core_inst_idx: u32,
    name: String,
}

struct ResolvedGraph<'a> {
    comp: &'a WasmComponent,
    types: Vec<TypeSlot>,
    comp_instances: Vec<CompInstSlot>,
    comp_funcs: Vec<CompFuncSlot>,
    core_instances: Vec<CoreInstSlot>,
    core_funcs: Vec<CoreFuncSlot>,
    core_tables: Vec<CoreExportRef>,
    core_memories: Vec<CoreExportRef>,
    /// Trampoline table slot resolutions: `(shim_core_inst, stub_export_name) -> target_core_func_idx`.
    trampoline_targets: HashMap<(u32, String), u32>,
    /// Core instances that are pure trampoline shims or fixups and should not be lowered.
    trampoline_instances: HashSet<u32>,
}

impl<'a> ResolvedGraph<'a> {
    fn build(comp: &'a WasmComponent) -> Result<Self, ComponentLowerError> {
        let mut g = Self {
            comp,
            types: Vec::new(),
            comp_instances: Vec::new(),
            comp_funcs: Vec::new(),
            core_instances: Vec::new(),
            core_funcs: Vec::new(),
            core_tables: Vec::new(),
            core_memories: Vec::new(),
            trampoline_targets: HashMap::new(),
            trampoline_instances: HashSet::new(),
        };
        let mut next_resource_id = 0u32;

        for &ev in &comp.events {
            match ev {
                ComponentEvent::CoreModule(_)
                | ComponentEvent::CoreType(_)
                | ComponentEvent::NestedComponent(_)
                | ComponentEvent::Start => {}
                ComponentEvent::Type(i) => {
                    let td = &comp.types[i];
                    if matches!(td, ComponentTypeDef::Resource) {
                        g.types.push(TypeSlot::Resource(next_resource_id));
                        next_resource_id += 1;
                    } else {
                        g.types.push(TypeSlot::Def(td.clone()));
                    }
                }
                ComponentEvent::CoreInstance(i) => match &comp.core_instances[i] {
                    CoreInstanceExpr::Instantiate { module_idx, args } => {
                        g.core_instances.push(CoreInstSlot::Instantiate {
                            module_idx: *module_idx,
                            args: args.clone(),
                        });
                    }
                    CoreInstanceExpr::FromExports(exps) => {
                        let mut map = HashMap::new();
                        for (name, sort, idx) in exps {
                            map.insert(name.clone(), (*sort, *idx));
                        }
                        g.core_instances.push(CoreInstSlot::FromExports(map));
                    }
                },
                ComponentEvent::Instance(i) => match &comp.instances[i] {
                    ComponentInstanceExpr::Instantiate { .. } => {
                        g.comp_instances.push(CompInstSlot::Nested);
                    }
                    ComponentInstanceExpr::FromExports(exps) => {
                        let mut map = HashMap::new();
                        for (name, sort, idx) in exps {
                            map.insert(name.clone(), (*sort, *idx));
                        }
                        g.comp_instances.push(CompInstSlot::FromExports(map));
                    }
                },
                ComponentEvent::Import(i) => {
                    let imp = &comp.imports[i];
                    match imp.desc {
                        ExternDesc::Instance(type_idx) => {
                            g.comp_instances.push(CompInstSlot::Imported {
                                name: imp.name.clone(),
                                type_idx,
                            });
                        }
                        ExternDesc::Func(type_idx) => {
                            let ft = g.resolve_func_type(type_idx)?;
                            g.comp_funcs.push(CompFuncSlot::Imported {
                                interface: None,
                                name: imp.name.clone(),
                                func_type: ft,
                            });
                        }
                        ExternDesc::Type(TypeBound::SubResource) => {
                            g.types.push(TypeSlot::Resource(next_resource_id));
                            next_resource_id += 1;
                        }
                        ExternDesc::Type(TypeBound::Eq(t)) => {
                            g.types.push(TypeSlot::Eq(t));
                        }
                        ExternDesc::CoreModule(_)
                        | ExternDesc::Value(_)
                        | ExternDesc::Component(_) => {}
                    }
                }
                ComponentEvent::Alias(i) => {
                    let alias = &comp.aliases[i];
                    match (alias.sort, &alias.target) {
                        (
                            Sort::Core(CoreSort::Func),
                            AliasTarget::CoreExport { instance_idx, name },
                        ) => {
                            g.core_funcs.push(CoreFuncSlot::CoreExport {
                                core_inst_idx: *instance_idx,
                                name: name.clone(),
                            });
                        }
                        (
                            Sort::Core(CoreSort::Table),
                            AliasTarget::CoreExport { instance_idx, name },
                        ) => {
                            g.core_tables.push(CoreExportRef {
                                core_inst_idx: *instance_idx,
                                name: name.clone(),
                            });
                        }
                        (
                            Sort::Core(CoreSort::Memory),
                            AliasTarget::CoreExport { instance_idx, name },
                        ) => {
                            g.core_memories.push(CoreExportRef {
                                core_inst_idx: *instance_idx,
                                name: name.clone(),
                            });
                        }
                        (Sort::Func, AliasTarget::Export { instance_idx, name }) => {
                            let (iface, ft) =
                                g.resolve_instance_exported_func(*instance_idx, name)?;
                            g.comp_funcs.push(CompFuncSlot::Imported {
                                interface: Some(iface),
                                name: name.clone(),
                                func_type: ft,
                            });
                        }
                        (Sort::Type, AliasTarget::Export { instance_idx, name }) => {
                            let slot = g.resolve_instance_exported_type(
                                *instance_idx,
                                name,
                                &mut next_resource_id,
                            )?;
                            g.types.push(slot);
                        }
                        (Sort::Type, AliasTarget::Outer { idx, .. }) => {
                            g.types.push(TypeSlot::Eq(*idx));
                        }
                        (Sort::Instance, AliasTarget::Export { .. }) => {
                            g.comp_instances.push(CompInstSlot::Nested);
                        }
                        _ => {}
                    }
                }
                ComponentEvent::Canon(i) => match &comp.canons[i] {
                    Canon::Lift {
                        core_func_idx,
                        opts,
                        type_idx,
                    } => {
                        let parsed = CanonOptions::from_opts(opts)
                            .map_err(|e| ComponentLowerError::new(e.to_string()))?;
                        let ft = g.resolve_func_type(*type_idx)?;
                        g.comp_funcs.push(CompFuncSlot::CanonLift {
                            core_func_idx: *core_func_idx,
                            opts: parsed,
                            func_type: ft,
                        });
                    }
                    Canon::Lower { func_idx, opts } => {
                        let parsed = CanonOptions::from_opts(opts)
                            .map_err(|e| ComponentLowerError::new(e.to_string()))?;
                        g.core_funcs.push(CoreFuncSlot::CanonLower {
                            comp_func_idx: *func_idx,
                            opts: parsed,
                        });
                    }
                    Canon::ResourceNew { type_idx } => {
                        let rid = g.resolve_resource_id(*type_idx)?;
                        g.core_funcs
                            .push(CoreFuncSlot::ResourceNew { resource_id: rid });
                    }
                    Canon::ResourceDrop { type_idx } => {
                        let rid = g.resolve_resource_id(*type_idx)?;
                        g.core_funcs
                            .push(CoreFuncSlot::ResourceDrop { resource_id: rid });
                    }
                    Canon::ResourceRep { type_idx } => {
                        let rid = g.resolve_resource_id(*type_idx)?;
                        g.core_funcs
                            .push(CoreFuncSlot::ResourceRep { resource_id: rid });
                    }
                },
                ComponentEvent::Export(i) => {
                    let exp = &comp.exports[i];
                    // Exports also append to their sort's index space.
                    match exp.sort {
                        Sort::Func => {
                            let existing = g.comp_funcs[exp.idx as usize].clone();
                            g.comp_funcs.push(existing);
                        }
                        Sort::Type => {
                            g.types.push(TypeSlot::Eq(exp.idx));
                        }
                        Sort::Instance => {
                            let existing = g.comp_instances[exp.idx as usize].clone();
                            g.comp_instances.push(existing);
                        }
                        Sort::Core(CoreSort::Func) => {
                            let existing = g.core_funcs[exp.idx as usize].clone();
                            g.core_funcs.push(existing);
                        }
                        Sort::Core(CoreSort::Table) => {
                            let existing = g.core_tables[exp.idx as usize].clone();
                            g.core_tables.push(existing);
                        }
                        Sort::Core(CoreSort::Memory) => {
                            let existing = g.core_memories[exp.idx as usize].clone();
                            g.core_memories.push(existing);
                        }
                        Sort::Core(CoreSort::Instance) => {
                            let existing = g.core_instances[exp.idx as usize].clone();
                            g.core_instances.push(existing);
                        }
                        _ => {}
                    }
                }
            }
        }

        g.detect_trampolines();
        Ok(g)
    }

    fn resolve_resource_id(&self, mut type_idx: u32) -> Result<u32, ComponentLowerError> {
        for _ in 0..32 {
            match self.types.get(type_idx as usize) {
                Some(TypeSlot::Resource(id)) => return Ok(*id),
                Some(TypeSlot::Eq(next)) => type_idx = *next,
                _ => {
                    return Ok(type_idx);
                }
            }
        }
        Err(ComponentLowerError::new(
            "cyclic type alias in resource type",
        ))
    }

    fn resolve_valtype(&self, vt: ComponentValType) -> Result<ResolvedType, ComponentLowerError> {
        match vt {
            ComponentValType::Primitive(p) => Ok(prim_to_resolved(p)),
            ComponentValType::TypeIdx(idx) => self.resolve_type_idx(idx, 0),
        }
    }

    fn resolve_type_idx(
        &self,
        idx: u32,
        depth: usize,
    ) -> Result<ResolvedType, ComponentLowerError> {
        if depth > 32 {
            return Err(ComponentLowerError::new("cyclic component type definition"));
        }
        let slot = self.types.get(idx as usize).ok_or_else(|| {
            ComponentLowerError::new(format!("component type index {idx} out of bounds"))
        })?;
        match slot {
            TypeSlot::Eq(target) => self.resolve_type_idx(*target, depth + 1),
            TypeSlot::Resource(id) => Ok(ResolvedType::Own(*id)),
            TypeSlot::Def(td) => match td {
                ComponentTypeDef::Primitive(p) => Ok(prim_to_resolved(*p)),
                ComponentTypeDef::Record(fields) => {
                    let mut out = Vec::with_capacity(fields.len());
                    for (name, fvt) in fields {
                        out.push((name.clone(), self.resolve_valtype_depth(*fvt, depth + 1)?));
                    }
                    Ok(ResolvedType::Record(out))
                }
                ComponentTypeDef::Variant(cases) => {
                    let mut out = Vec::with_capacity(cases.len());
                    for c in cases {
                        let ty = match c.ty {
                            Some(vt) => Some(self.resolve_valtype_depth(vt, depth + 1)?),
                            None => None,
                        };
                        out.push((c.name.clone(), ty));
                    }
                    Ok(ResolvedType::Variant(out))
                }
                ComponentTypeDef::List(elem) => Ok(ResolvedType::List(Box::new(
                    self.resolve_valtype_depth(*elem, depth + 1)?,
                ))),
                ComponentTypeDef::Tuple(elems) => {
                    let mut out = Vec::with_capacity(elems.len());
                    for &vt in elems {
                        out.push(self.resolve_valtype_depth(vt, depth + 1)?);
                    }
                    Ok(ResolvedType::Tuple(out))
                }
                ComponentTypeDef::Flags(labels) => Ok(ResolvedType::Flags(labels.clone())),
                ComponentTypeDef::Enum(labels) => Ok(ResolvedType::Enum(labels.clone())),
                ComponentTypeDef::Option(inner) => Ok(ResolvedType::Option(Box::new(
                    self.resolve_valtype_depth(*inner, depth + 1)?,
                ))),
                ComponentTypeDef::Result { ok, err } => {
                    let ok_r = match ok {
                        Some(vt) => Some(Box::new(self.resolve_valtype_depth(*vt, depth + 1)?)),
                        None => None,
                    };
                    let err_r = match err {
                        Some(vt) => Some(Box::new(self.resolve_valtype_depth(*vt, depth + 1)?)),
                        None => None,
                    };
                    Ok(ResolvedType::Result {
                        ok: ok_r,
                        err: err_r,
                    })
                }
                ComponentTypeDef::Own(r) => Ok(ResolvedType::Own(self.resolve_resource_id(*r)?)),
                ComponentTypeDef::Borrow(r) => {
                    Ok(ResolvedType::Borrow(self.resolve_resource_id(*r)?))
                }
                other => Err(ComponentLowerError::new(format!(
                    "expected value type at index {idx}, found {other:?}"
                ))),
            },
        }
    }

    fn resolve_valtype_depth(
        &self,
        vt: ComponentValType,
        depth: usize,
    ) -> Result<ResolvedType, ComponentLowerError> {
        match vt {
            ComponentValType::Primitive(p) => Ok(prim_to_resolved(p)),
            ComponentValType::TypeIdx(idx) => self.resolve_type_idx(idx, depth),
        }
    }

    fn resolve_func_type(
        &self,
        mut type_idx: u32,
    ) -> Result<ResolvedFuncType, ComponentLowerError> {
        for _ in 0..32 {
            match self.types.get(type_idx as usize) {
                Some(TypeSlot::Eq(next)) => type_idx = *next,
                Some(TypeSlot::Def(ComponentTypeDef::Func(ft))) => {
                    let mut params = Vec::with_capacity(ft.params.len());
                    for (name, vt) in &ft.params {
                        params.push((name.clone(), self.resolve_valtype(*vt)?));
                    }
                    let result = match ft.results.single() {
                        Some(vt) => Some(self.resolve_valtype(vt)?),
                        None => None,
                    };
                    return Ok(ResolvedFuncType { params, result });
                }
                other => {
                    return Err(ComponentLowerError::new(format!(
                        "expected func type at index {type_idx}, found {other:?}"
                    )));
                }
            }
        }
        Err(ComponentLowerError::new("cyclic func type alias"))
    }

    fn resolve_instance_exported_func(
        &self,
        inst_idx: u32,
        export_name: &str,
    ) -> Result<(String, ResolvedFuncType), ComponentLowerError> {
        match self.comp_instances.get(inst_idx as usize) {
            Some(CompInstSlot::Imported { name, type_idx }) => {
                let decls = self.get_instance_decls(*type_idx)?;
                let ft = resolve_func_from_instance_decls(decls, export_name)?;
                Ok((name.clone(), ft))
            }
            Some(CompInstSlot::FromExports(map)) => {
                if let Some(&(Sort::Func, fidx)) = map.get(export_name) {
                    match &self.comp_funcs[fidx as usize] {
                        CompFuncSlot::Imported {
                            interface,
                            name,
                            func_type,
                        } => Ok((
                            interface.clone().unwrap_or_else(|| name.clone()),
                            func_type.clone(),
                        )),
                        CompFuncSlot::CanonLift { func_type, .. } => {
                            Ok((export_name.to_string(), func_type.clone()))
                        }
                    }
                } else {
                    Err(ComponentLowerError::new(format!(
                        "instance {inst_idx} has no exported func `{export_name}`"
                    )))
                }
            }
            _ => Err(ComponentLowerError::new(format!(
                "cannot resolve exported func `{export_name}` on instance {inst_idx}"
            ))),
        }
    }

    fn resolve_instance_exported_type(
        &self,
        inst_idx: u32,
        export_name: &str,
        next_resource_id: &mut u32,
    ) -> Result<TypeSlot, ComponentLowerError> {
        if let Some(CompInstSlot::Imported { type_idx, .. }) =
            self.comp_instances.get(inst_idx as usize)
        {
            let decls = self.get_instance_decls(*type_idx)?;
            for d in decls {
                if let InstanceDecl::Export { name, desc } = d
                    && name == export_name
                    && let ExternDesc::Type(TypeBound::SubResource) = desc
                {
                    let id = *next_resource_id;
                    *next_resource_id += 1;
                    return Ok(TypeSlot::Resource(id));
                }
            }
        }
        let id = *next_resource_id;
        *next_resource_id += 1;
        Ok(TypeSlot::Resource(id))
    }

    fn get_instance_decls(
        &self,
        mut type_idx: u32,
    ) -> Result<&[InstanceDecl], ComponentLowerError> {
        for _ in 0..32 {
            match self.types.get(type_idx as usize) {
                Some(TypeSlot::Eq(next)) => type_idx = *next,
                Some(TypeSlot::Def(ComponentTypeDef::Instance(decls))) => return Ok(decls),
                other => {
                    return Err(ComponentLowerError::new(format!(
                        "expected instance type at index {type_idx}, found {other:?}"
                    )));
                }
            }
        }
        Err(ComponentLowerError::new("cyclic instance type alias"))
    }

    /// Detects the Component Model 3-module indirect-table trampoline
    /// (`shim_mod` exporting table + stub funcs, `fixup_mod` importing table +
    /// lowered funcs and populating via active elem segment) and maps each shim
    /// stub directly to its target core function.
    fn detect_trampolines(&mut self) {
        // 1. Scan all core instances for fixup modules that import a table and
        //    populate it with imported funcs via an active elem segment.
        let mut table_slots: HashMap<(u32, String), HashMap<u32, u32>> = HashMap::new();
        let mut fixup_insts: Vec<u32> = Vec::new();
        let mut shim_insts: HashSet<u32> = HashSet::new();

        for (inst_idx, slot) in self.core_instances.iter().enumerate() {
            let CoreInstSlot::Instantiate { module_idx, args } = slot else {
                continue;
            };
            let core_mod = &self.comp.core_modules[*module_idx as usize];
            if !core_mod.functions.is_empty() || core_mod.elements.is_empty() {
                continue;
            }
            // Collect imported tables and imported funcs of this fixup module.
            let mut imp_tables: Vec<(u32, String)> = Vec::new();
            let mut imp_funcs: Vec<u32> = Vec::new();
            for imp in &core_mod.imports {
                let Some((_, bag_inst)) = args.iter().find(|(n, _)| n == &imp.module) else {
                    continue;
                };
                let Some(CoreInstSlot::FromExports(bag)) =
                    self.core_instances.get(*bag_inst as usize)
                else {
                    continue;
                };
                match imp.desc {
                    ImportDesc::Table(_) => {
                        if let Some(&(CoreSort::Table, tbl_idx)) = bag.get(&imp.name)
                            && let Some(tref) = self.core_tables.get(tbl_idx as usize)
                        {
                            imp_tables.push((tref.core_inst_idx, tref.name.clone()));
                        }
                    }
                    ImportDesc::Func(_) => {
                        if let Some(&(CoreSort::Func, fn_idx)) = bag.get(&imp.name) {
                            imp_funcs.push(fn_idx);
                        }
                    }
                    _ => {}
                }
            }
            if imp_tables.is_empty() {
                continue;
            }
            let mut populated_any = false;
            for elem in &core_mod.elements {
                let ElemMode::Active { table_idx, offset } = &elem.mode else {
                    continue;
                };
                let Some(target_tbl) = imp_tables.get(*table_idx as usize) else {
                    continue;
                };
                let base_off = match offset.as_slice() {
                    [Instr::I32Const(n)] | [Instr::I32Const(n), Instr::End] => *n as u32,
                    _ => continue,
                };
                if let ElemItems::FuncIndices(fidxs) = &elem.items {
                    let slots = table_slots.entry(target_tbl.clone()).or_default();
                    for (k, &fidx) in fidxs.iter().enumerate() {
                        if let Some(&core_fn) = imp_funcs.get(fidx as usize) {
                            slots.insert(base_off + k as u32, core_fn);
                            populated_any = true;
                        }
                    }
                }
            }
            if populated_any {
                fixup_insts.push(inst_idx as u32);
                for (shim_inst, _) in &imp_tables {
                    shim_insts.insert(*shim_inst);
                }
            }
        }

        // 2. For each shim instance whose table was populated by a fixup,
        //    resolve every exported stub function `[local.get ..., i32.const slot, call_indirect]`
        //    to its target core function in `table_slots`.
        for &shim_inst in &shim_insts {
            let Some(CoreInstSlot::Instantiate { module_idx, .. }) =
                self.core_instances.get(shim_inst as usize)
            else {
                continue;
            };
            let core_mod = &self.comp.core_modules[*module_idx as usize];
            let tbl_export_name = core_mod
                .exports
                .iter()
                .find(|e| e.kind == ExportKind::Table && e.index == 0)
                .map(|e| e.name.clone());
            let Some(tbl_name) = tbl_export_name else {
                continue;
            };
            let Some(slots) = table_slots.get(&(shim_inst, tbl_name)) else {
                continue;
            };

            let mut all_stubs = true;
            for exp in &core_mod.exports {
                if exp.kind != ExportKind::Func {
                    continue;
                }
                let def_idx = exp.index as usize;
                let Some(body) = core_mod.codes.get(def_idx) else {
                    all_stubs = false;
                    continue;
                };
                if let Some(slot_idx) = extract_trampoline_stub_slot(&body.body)
                    && let Some(&target_core_fn) = slots.get(&slot_idx)
                {
                    self.trampoline_targets
                        .insert((shim_inst, exp.name.clone()), target_core_fn);
                } else {
                    all_stubs = false;
                }
            }
            if all_stubs {
                self.trampoline_instances.insert(shim_inst);
            }
        }
        for f in fixup_insts {
            self.trampoline_instances.insert(f);
        }
    }

    /// Resolves a core function index through any trampoline stub indirection.
    fn resolve_core_func(&self, mut idx: u32) -> u32 {
        for _ in 0..8 {
            match self.core_funcs.get(idx as usize) {
                Some(CoreFuncSlot::CoreExport {
                    core_inst_idx,
                    name,
                }) => {
                    if let Some(&target) =
                        self.trampoline_targets.get(&(*core_inst_idx, name.clone()))
                    {
                        idx = target;
                        continue;
                    }
                    return idx;
                }
                _ => return idx,
            }
        }
        idx
    }

    /// Resolves a core module's `(import_module, import_field)` argument to its
    /// underlying core function index (after trampoline collapse).
    fn resolve_core_import_func(
        &self,
        args: &[(String, u32)],
        imp_mod: &str,
        imp_name: &str,
    ) -> Option<u32> {
        let (_, arg_inst) = args.iter().find(|(n, _)| n == imp_mod)?;
        match self.core_instances.get(*arg_inst as usize)? {
            CoreInstSlot::FromExports(bag) => {
                let &(CoreSort::Func, fn_idx) = bag.get(imp_name)? else {
                    return None;
                };
                Some(self.resolve_core_func(fn_idx))
            }
            CoreInstSlot::Instantiate { .. } => None,
        }
    }

    /// Resolves a core module's `(import_module, import_field)` when the arg is
    /// a direct instantiated core instance (not an inline export bag).
    fn resolve_direct_inst_import(&self, args: &[(String, u32)], imp_mod: &str) -> Option<u32> {
        let (_, arg_inst) = args.iter().find(|(n, _)| n == imp_mod)?;
        matches!(
            self.core_instances.get(*arg_inst as usize)?,
            CoreInstSlot::Instantiate { .. }
        )
        .then_some(*arg_inst)
    }
}

fn extract_trampoline_stub_slot(instrs: &[Instr]) -> Option<u32> {
    // Pattern: [LocalGet(0), ..., LocalGet(k-1), I32Const(slot), CallIndirect { table_idx: 0, .. }]
    // (possibly followed by trailing End)
    let trimmed = match instrs.last() {
        Some(Instr::End) => &instrs[..instrs.len() - 1],
        _ => instrs,
    };
    if trimmed.len() < 2 {
        return None;
    }
    let last = &trimmed[trimmed.len() - 1];
    let prev = &trimmed[trimmed.len() - 2];
    if !matches!(last, Instr::CallIndirect { table_idx: 0, .. }) {
        return None;
    }
    let Instr::I32Const(slot) = prev else {
        return None;
    };
    for (i, ins) in trimmed[..trimmed.len() - 2].iter().enumerate() {
        if !matches!(ins, Instr::LocalGet(n) if *n == i as u32) {
            return None;
        }
    }
    Some(*slot as u32)
}

fn prim_to_resolved(p: PrimValType) -> ResolvedType {
    match p {
        PrimValType::Bool => ResolvedType::Bool,
        PrimValType::S8 => ResolvedType::S8,
        PrimValType::U8 => ResolvedType::U8,
        PrimValType::S16 => ResolvedType::S16,
        PrimValType::U16 => ResolvedType::U16,
        PrimValType::S32 => ResolvedType::S32,
        PrimValType::U32 => ResolvedType::U32,
        PrimValType::S64 => ResolvedType::S64,
        PrimValType::U64 => ResolvedType::U64,
        PrimValType::F32 => ResolvedType::F32,
        PrimValType::F64 => ResolvedType::F64,
        PrimValType::Char => ResolvedType::Char,
        PrimValType::String => ResolvedType::String,
    }
}

fn resolve_func_from_instance_decls(
    decls: &[InstanceDecl],
    export_name: &str,
) -> Result<ResolvedFuncType, ComponentLowerError> {
    let mut local_types: Vec<ComponentTypeDef> = Vec::new();
    for d in decls {
        match d {
            InstanceDecl::CoreType(_) => {}
            InstanceDecl::Type(td) => local_types.push(td.clone()),
            InstanceDecl::Alias(a) => {
                if a.sort == Sort::Type {
                    local_types.push(ComponentTypeDef::Resource);
                }
            }
            InstanceDecl::Export { name, desc } => {
                if let ExternDesc::Type(_) = desc {
                    local_types.push(ComponentTypeDef::Resource);
                }
                if name == export_name
                    && let ExternDesc::Func(ft_idx) = desc
                {
                    let Some(ComponentTypeDef::Func(ft)) = local_types.get(*ft_idx as usize) else {
                        return Err(ComponentLowerError::new(format!(
                            "instance export `{export_name}` func type {ft_idx} not found"
                        )));
                    };
                    let mut params = Vec::with_capacity(ft.params.len());
                    for (pn, pvt) in &ft.params {
                        params.push((pn.clone(), resolve_local_vt(*pvt, &local_types, 0)?));
                    }
                    let result = match ft.results.single() {
                        Some(rvt) => Some(resolve_local_vt(rvt, &local_types, 0)?),
                        None => None,
                    };
                    return Ok(ResolvedFuncType { params, result });
                }
            }
        }
    }
    Err(ComponentLowerError::new(format!(
        "exported function `{export_name}` not found in instance type"
    )))
}

fn resolve_local_vt(
    vt: ComponentValType,
    local_types: &[ComponentTypeDef],
    depth: usize,
) -> Result<ResolvedType, ComponentLowerError> {
    if depth > 32 {
        return Err(ComponentLowerError::new("cyclic local instance type"));
    }
    match vt {
        ComponentValType::Primitive(p) => Ok(prim_to_resolved(p)),
        ComponentValType::TypeIdx(idx) => {
            let td = local_types.get(idx as usize).ok_or_else(|| {
                ComponentLowerError::new(format!("local type index {idx} out of bounds"))
            })?;
            match td {
                ComponentTypeDef::Primitive(p) => Ok(prim_to_resolved(*p)),
                ComponentTypeDef::Record(fields) => {
                    let mut out = Vec::with_capacity(fields.len());
                    for (n, fvt) in fields {
                        out.push((n.clone(), resolve_local_vt(*fvt, local_types, depth + 1)?));
                    }
                    Ok(ResolvedType::Record(out))
                }
                ComponentTypeDef::Variant(cases) => {
                    let mut out = Vec::with_capacity(cases.len());
                    for c in cases {
                        let ty = match c.ty {
                            Some(v) => Some(resolve_local_vt(v, local_types, depth + 1)?),
                            None => None,
                        };
                        out.push((c.name.clone(), ty));
                    }
                    Ok(ResolvedType::Variant(out))
                }
                ComponentTypeDef::List(elem) => Ok(ResolvedType::List(Box::new(resolve_local_vt(
                    *elem,
                    local_types,
                    depth + 1,
                )?))),
                ComponentTypeDef::Tuple(elems) => {
                    let mut out = Vec::with_capacity(elems.len());
                    for &e in elems {
                        out.push(resolve_local_vt(e, local_types, depth + 1)?);
                    }
                    Ok(ResolvedType::Tuple(out))
                }
                ComponentTypeDef::Flags(labels) => Ok(ResolvedType::Flags(labels.clone())),
                ComponentTypeDef::Enum(labels) => Ok(ResolvedType::Enum(labels.clone())),
                ComponentTypeDef::Option(inner) => Ok(ResolvedType::Option(Box::new(
                    resolve_local_vt(*inner, local_types, depth + 1)?,
                ))),
                ComponentTypeDef::Result { ok, err } => {
                    let ok_r = match ok {
                        Some(v) => Some(Box::new(resolve_local_vt(*v, local_types, depth + 1)?)),
                        None => None,
                    };
                    let err_r = match err {
                        Some(v) => Some(Box::new(resolve_local_vt(*v, local_types, depth + 1)?)),
                        None => None,
                    };
                    Ok(ResolvedType::Result {
                        ok: ok_r,
                        err: err_r,
                    })
                }
                ComponentTypeDef::Own(r) => Ok(ResolvedType::Own(*r)),
                ComponentTypeDef::Borrow(r) => Ok(ResolvedType::Borrow(*r)),
                ComponentTypeDef::Resource => Ok(ResolvedType::Own(idx)),
                other => Err(ComponentLowerError::new(format!(
                    "expected value type in instance decl, got {other:?}"
                ))),
            }
        }
    }
}

// ============================================================================
// Component Lowering to `scalar::Program`
// ============================================================================

/// Lowers a decoded [`WasmComponent`] to a [`LoweredComponent`] using default
/// built-in host imports.
pub fn lower_component(comp: &WasmComponent) -> Result<LoweredComponent, ComponentLowerError> {
    lower_component_with_hosts(comp, &ComponentHostImports::default())
}

/// Lowers a decoded [`WasmComponent`] to a [`LoweredComponent`] using `hosts`
/// (falling back to built-in Smith / WASI / GPU host imports).
pub fn lower_component_with_hosts(
    comp: &WasmComponent,
    hosts: &ComponentHostImports,
) -> Result<LoweredComponent, ComponentLowerError> {
    let graph = ResolvedGraph::build(comp)?;

    // Collect all active instantiated core instances (excluding collapsed
    // trampoline shims and fixups), in instantiation order.
    let active_core_insts: Vec<usize> = graph
        .core_instances
        .iter()
        .enumerate()
        .filter_map(|(i, slot)| {
            if matches!(slot, CoreInstSlot::Instantiate { .. })
                && !graph.trampoline_instances.contains(&(i as u32))
            {
                Some(i)
            } else {
                None
            }
        })
        .collect();

    if active_core_insts.is_empty() {
        // Empty component with no core instances: emit a trivial valid program.
        let mut b = Builder::new();
        b.ret(Vec::new());
        let entry = b.finish(&[]).named("<component_entry>");
        return Ok(LoweredComponent {
            program: Program {
                data: Vec::new(),
                functions: vec![entry],
                main: 0,
            },
            exports: Vec::new(),
            imports: Vec::new(),
            init_plan: Vec::new(),
        });
    }

    // Track already-lowered core instances as we merge them into the combined program.
    struct MergedInstance {
        exports: HashMap<String, usize>,
        takes_ctx: bool,
        memory0: Option<HostMemLayout>,
    }

    let mut combined_functions: Vec<Function> = Vec::new();
    let mut combined_data: Vec<Datum> = Vec::new();
    let mut merged: HashMap<usize, MergedInstance> = HashMap::new();
    let mut init_plan: Vec<InstanceInitStep> = Vec::new();

    for &core_inst_idx in &active_core_insts {
        let CoreInstSlot::Instantiate { module_idx, args } = &graph.core_instances[core_inst_idx]
        else {
            unreachable!()
        };
        let core_mod = &comp.core_modules[*module_idx as usize];
        let num_imported_funcs = core_mod
            .imports
            .iter()
            .filter(|imp| matches!(imp.desc, ImportDesc::Func(_)))
            .count();

        // Pre-scan imports of this core module to determine:
        //  - whether it needs a resource handle table in `extra_ctx` (24 bytes)
        //  - which stateful dependency core instances it calls (8 bytes each in `extra_ctx`)
        let mut uses_resources = false;
        let mut dep_insts: Vec<usize> = Vec::new();

        for imp in &core_mod.imports {
            if !matches!(imp.desc, ImportDesc::Func(_)) {
                continue;
            }
            if let Some(resolved_cf) = graph.resolve_core_import_func(args, &imp.module, &imp.name)
            {
                match &graph.core_funcs[resolved_cf as usize] {
                    CoreFuncSlot::ResourceNew { .. }
                    | CoreFuncSlot::ResourceDrop { .. }
                    | CoreFuncSlot::ResourceRep { .. } => {
                        uses_resources = true;
                    }
                    CoreFuncSlot::CoreExport {
                        core_inst_idx: target_inst,
                        ..
                    } => {
                        let t = *target_inst as usize;
                        if t != core_inst_idx
                            && let Some(m) = merged.get(&t)
                            && m.takes_ctx
                            && !dep_insts.contains(&t)
                        {
                            dep_insts.push(t);
                        }
                    }
                    CoreFuncSlot::CanonLower { .. } => {}
                }
            } else if let Some(target_inst) = graph.resolve_direct_inst_import(args, &imp.module) {
                let t = target_inst as usize;
                if t != core_inst_idx
                    && let Some(m) = merged.get(&t)
                    && m.takes_ctx
                    && !dep_insts.contains(&t)
                {
                    dep_insts.push(t);
                }
            }
        }

        let res_table_bytes: u64 = if uses_resources { 24 } else { 0 };
        let dep_slots_bytes: u64 = (dep_insts.len() as u64) * 8;
        let total_extra_bytes = res_table_bytes + dep_slots_bytes;

        let mut core_hosts = HostImports::new();
        if total_extra_bytes > 0 {
            core_hosts.with_extra_ctx_bytes(total_extra_bytes);
        }

        // Helper to find `cabi_realloc`'s local scalar function index inside `core_mod`.
        let local_defined_export_idx = |name: &str| -> Option<usize> {
            core_mod.exports.iter().find_map(|e| {
                if e.kind == ExportKind::Func && e.name == name {
                    let idx = e.index as usize;
                    (idx >= num_imported_funcs).then_some(idx - num_imported_funcs)
                } else {
                    None
                }
            })
        };

        let func_base = combined_functions.len();

        // Wire every function import of `core_mod`.
        for imp in &core_mod.imports {
            if !matches!(imp.desc, ImportDesc::Func(_)) {
                continue;
            }
            if let Some(resolved_cf) = graph.resolve_core_import_func(args, &imp.module, &imp.name)
            {
                match &graph.core_funcs[resolved_cf as usize] {
                    CoreFuncSlot::ResourceNew { resource_id } => {
                        let rid = *resource_id;
                        core_hosts.register(
                            imp.module.clone(),
                            imp.name.clone(),
                            move |hctx, ft| build_resource_new_shim(hctx, ft, rid),
                        );
                    }
                    CoreFuncSlot::ResourceRep { resource_id } => {
                        let rid = *resource_id;
                        core_hosts.register(
                            imp.module.clone(),
                            imp.name.clone(),
                            move |hctx, ft| build_resource_rep_shim(hctx, ft, rid),
                        );
                    }
                    CoreFuncSlot::ResourceDrop { resource_id } => {
                        let rid = *resource_id;
                        core_hosts.register(
                            imp.module.clone(),
                            imp.name.clone(),
                            move |hctx, ft| build_resource_drop_shim(hctx, ft, rid),
                        );
                    }
                    CoreFuncSlot::CoreExport {
                        core_inst_idx: target_inst,
                        name: target_export,
                    } => {
                        let t = *target_inst as usize;
                        let target_merged = merged.get(&t).ok_or_else(|| {
                            ComponentLowerError::new(format!(
                                "core instance {core_inst_idx} imports `{}.{}` from unlowered core instance {t}",
                                imp.module, imp.name
                            ))
                        })?;
                        let target_scalar_fn =
                            *target_merged.exports.get(target_export).ok_or_else(|| {
                                ComponentLowerError::new(format!(
                                    "core instance {t} does not export function `{target_export}`"
                                ))
                            })?;
                        let target_takes_ctx = target_merged.takes_ctx;
                        let dep_slot_rel = dep_insts
                            .iter()
                            .position(|&d| d == t)
                            .map(|pos| res_table_bytes + (pos as u64) * 8);
                        // Notice: target_scalar_fn is already in combined_functions
                        // space (< func_base), so we record it using a negative/offset
                        // encoding or adjust after lowering! Wait: remap_function adds
                        // `func_base` to every `Op::Call` inside this module. So to call
                        // a pre-existing `target_scalar_fn < func_base`, we track
                        // `external_call_shims` and fix up the call target after merging!
                        // Even cleaner: we encode the forwarding shim directly in
                        // `cross_calls` below! Let's use a sentinel in `Op::Call`? No!
                        // We can just build the shim normally with a placeholder index
                        // `usize::MAX - target_scalar_fn` and resolve it in `remap_function`!
                        let sentinel = usize::MAX - target_scalar_fn;
                        core_hosts.register(
                            imp.module.clone(),
                            imp.name.clone(),
                            move |hctx, ft| {
                                build_cross_instance_shim(
                                    hctx,
                                    ft,
                                    sentinel,
                                    target_takes_ctx,
                                    dep_slot_rel,
                                    None,
                                )
                            },
                        );
                    }
                    CoreFuncSlot::CanonLower {
                        comp_func_idx,
                        opts,
                    } => {
                        let comp_fn = &graph.comp_funcs[*comp_func_idx as usize];
                        match comp_fn {
                            CompFuncSlot::Imported {
                                interface,
                                name,
                                func_type,
                            } => {
                                let iface_key = interface.as_deref().unwrap_or("");
                                // Check custom component host registry first!
                                if hosts.get(iface_key, name).is_some()
                                    || hosts.get(&imp.module, &imp.name).is_some()
                                {
                                    let realloc_local = opts.realloc.and_then(|rf| {
                                        let rf = graph.resolve_core_func(rf);
                                        if let Some(CoreFuncSlot::CoreExport {
                                            core_inst_idx: ri,
                                            name: rname,
                                        }) = graph.core_funcs.get(rf as usize)
                                            && *ri as usize == core_inst_idx
                                        {
                                            local_defined_export_idx(rname)
                                        } else {
                                            None
                                        }
                                    });
                                    let builder_ref = hosts
                                        .get(iface_key, name)
                                        .or_else(|| hosts.get(&imp.module, &imp.name))
                                        .unwrap();
                                    let ft_clone = func_type.clone();
                                    // Evaluate custom builder inside HostImports::register via
                                    // raw pointer? No unsafe! Instead, pre-check needs_ctx /
                                    // memory0 or build during a small closure? Wait: `hosts` is
                                    // `&ComponentHostImports` (borrowed), while `HostImports::register`
                                    // requires `'static`. So we can resolve the `ComponentHostContext`
                                    // right here from `core_mod` + `total_extra_bytes`, call
                                    // `builder_ref(&comp_ctx)` NOW, and move the resulting `Function`
                                    // into `core_hosts.register`!
                                    let preview_hctx = wasm_lower::preview_host_context(
                                        core_mod,
                                        total_extra_bytes,
                                    );
                                    let imp_type_idx = match imp.desc {
                                        ImportDesc::Func(ti) => ti,
                                        _ => unreachable!(),
                                    };
                                    let core_sig = core_mod
                                        .types
                                        .get(imp_type_idx as usize)
                                        .cloned()
                                        .ok_or_else(|| {
                                            ComponentLowerError::new(
                                                "import type index out of bounds",
                                            )
                                        })?;
                                    let cctx = ComponentHostContext {
                                        core: preview_hctx,
                                        realloc_fn: realloc_local,
                                        func_type: ft_clone,
                                        core_sig,
                                    };
                                    let built_fn = builder_ref(&cctx)?;
                                    core_hosts.register(
                                        imp.module.clone(),
                                        imp.name.clone(),
                                        move |_, _| Ok(built_fn.clone()),
                                    );
                                }
                                // Otherwise: let `wasm_lower`'s built-in host import table handle
                                // `console.*`, `entropy.*`, `fetch.*`, `sql.*`, `telemetry.*`,
                                // `wasi_snapshot_preview1.*`, `gpu.*`, `env.*`, `smith.*`!
                            }
                            CompFuncSlot::CanonLift {
                                core_func_idx: lifted_cf,
                                ..
                            } => {
                                // Intra-component call: canon lower of a canon lift!
                                let target_cf = graph.resolve_core_func(*lifted_cf);
                                if let Some(CoreFuncSlot::CoreExport {
                                    core_inst_idx: target_inst,
                                    name: target_export,
                                }) = graph.core_funcs.get(target_cf as usize)
                                {
                                    let t = *target_inst as usize;
                                    if let Some(target_merged) = merged.get(&t)
                                        && let Some(&target_scalar_fn) =
                                            target_merged.exports.get(target_export)
                                    {
                                        let sentinel = usize::MAX - target_scalar_fn;
                                        let target_takes_ctx = target_merged.takes_ctx;
                                        let dep_slot_rel = dep_insts
                                            .iter()
                                            .position(|&d| d == t)
                                            .map(|pos| res_table_bytes + (pos as u64) * 8);
                                        core_hosts.register(
                                            imp.module.clone(),
                                            imp.name.clone(),
                                            move |hctx, ft| {
                                                build_cross_instance_shim(
                                                    hctx,
                                                    ft,
                                                    sentinel,
                                                    target_takes_ctx,
                                                    dep_slot_rel,
                                                    None,
                                                )
                                            },
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            } else if let Some(target_inst) = graph.resolve_direct_inst_import(args, &imp.module) {
                let t = target_inst as usize;
                let target_merged = merged.get(&t).ok_or_else(|| {
                    ComponentLowerError::new(format!(
                        "core instance {core_inst_idx} imports `{}.{}` from unlowered core instance {t}",
                        imp.module, imp.name
                    ))
                })?;
                let target_scalar_fn = *target_merged.exports.get(&imp.name).ok_or_else(|| {
                    ComponentLowerError::new(format!(
                        "core instance {t} does not export function `{}`",
                        imp.name
                    ))
                })?;
                let sentinel = usize::MAX - target_scalar_fn;
                let target_takes_ctx = target_merged.takes_ctx;
                let dep_slot_rel = dep_insts
                    .iter()
                    .position(|&d| d == t)
                    .map(|pos| res_table_bytes + (pos as u64) * 8);
                core_hosts.register(imp.module.clone(), imp.name.clone(), move |hctx, ft| {
                    build_cross_instance_shim(
                        hctx,
                        ft,
                        sentinel,
                        target_takes_ctx,
                        dep_slot_rel,
                        None,
                    )
                });
            }
        }

        // Lower this core module via `wasm_lower::lower_module_with_hosts`!
        let mut lowered: LoweredModule =
            wasm_lower::lower_module_with_hosts(core_mod, &core_hosts)?;
        let data_base = combined_data.len();
        for f in &mut lowered.functions {
            remap_function(f, func_base, data_base);
        }
        let exports_map: HashMap<String, usize> = lowered
            .exports
            .iter()
            .map(|(n, idx)| (n.clone(), func_base + *idx))
            .collect();
        let init_fn = lowered.init_fn.map(|idx| func_base + idx);
        let takes_ctx = lowered.takes_ctx();
        let memory0 = lowered.memory0;
        let dep_ctx_slots: Vec<(usize, u64)> = if let Some(extra_off) = lowered.extra_ctx_off {
            dep_insts
                .iter()
                .enumerate()
                .map(|(pos, &dep)| (dep, extra_off + res_table_bytes + (pos as u64) * 8))
                .collect()
        } else {
            Vec::new()
        };

        combined_functions.extend(lowered.functions);
        combined_data.extend(lowered.data);
        merged.insert(
            core_inst_idx,
            MergedInstance {
                exports: exports_map,
                takes_ctx,
                memory0,
            },
        );
        init_plan.push(InstanceInitStep {
            core_inst_idx,
            init_fn,
            dep_ctx_slots,
        });
    }

    // Collect component imports metadata.
    let mut lowered_imports = Vec::new();
    for cf in &graph.comp_funcs {
        if let CompFuncSlot::Imported {
            interface,
            name,
            func_type,
        } = cf
        {
            lowered_imports.push(LoweredComponentImport {
                interface: interface.clone(),
                name: name.clone(),
                func_type: func_type.clone(),
            });
        }
    }

    // Helper to resolve a core func index to `(owner_core_inst, scalar_func_idx)`.
    let resolve_scalar_core_fn = |cf_idx: u32| -> Option<(usize, usize)> {
        let cf = graph.resolve_core_func(cf_idx);
        let CoreFuncSlot::CoreExport {
            core_inst_idx,
            name,
        } = graph.core_funcs.get(cf as usize)?
        else {
            return None;
        };
        let inst = *core_inst_idx as usize;
        let m = merged.get(&inst)?;
        let &sidx = m.exports.get(name)?;
        Some((inst, sidx))
    };

    // Collect component exports metadata.
    let mut lowered_exports = Vec::new();
    for exp in &comp.exports {
        if exp.sort != Sort::Func {
            continue;
        }
        let Some(CompFuncSlot::CanonLift {
            core_func_idx,
            opts,
            func_type,
        }) = graph.comp_funcs.get(exp.idx as usize)
        else {
            continue;
        };
        let (owner_instance, scalar_fn_idx) =
            resolve_scalar_core_fn(*core_func_idx).ok_or_else(|| {
                ComponentLowerError::new(format!(
                    "component export `{}` references unresolved core function {}",
                    exp.name, core_func_idx
                ))
            })?;
        let owner = &merged[&owner_instance];
        let memory0 = match opts.memory {
            Some(m_idx) => graph
                .core_memories
                .get(m_idx as usize)
                .and_then(|mref| merged.get(&(mref.core_inst_idx as usize)))
                .and_then(|m| m.memory0),
            None => owner.memory0,
        };
        let realloc_fn = opts
            .realloc
            .and_then(|r_idx| resolve_scalar_core_fn(r_idx).map(|(_, s)| s))
            .or_else(|| owner.exports.get("cabi_realloc").copied());
        let post_return_fn = opts
            .post_return
            .and_then(|p_idx| resolve_scalar_core_fn(p_idx).map(|(_, s)| s));

        lowered_exports.push(LoweredComponentExport {
            name: exp.name.clone(),
            func_type: func_type.clone(),
            core_func_idx: scalar_fn_idx,
            takes_ctx: owner.takes_ctx,
            owner_instance,
            memory0,
            realloc_fn,
            post_return_fn,
        });
    }

    // Build `<component_entry>` as `Program::main`: initializes all active core
    // instances in order, wires cross-instance ctx pointers, and calls the
    // void `main` / `run` / `_start` component export if present.
    let mut b = Builder::new();
    let mut ctx_map: HashMap<usize, Value> = HashMap::new();
    for step in &init_plan {
        if let Some(init_fn) = step.init_fn {
            let ctx = b.call(init_fn, Vec::new(), &[Type::Address])[0];
            for &(dep_inst, off) in &step.dep_ctx_slots {
                if let Some(&dep_ctx) = ctx_map.get(&dep_inst) {
                    let off_v = b.int(Bits::B64, off);
                    let slot_addr = b.binary(Binary::Add, ctx, off_v);
                    b.store(slot_addr, dep_ctx);
                }
            }
            ctx_map.insert(step.core_inst_idx, ctx);
        }
    }

    let void_entry = ["main", "run", "_start"].iter().find_map(|&cand| {
        lowered_exports.iter().find(|e| {
            e.name == cand && e.func_type.params.is_empty() && e.func_type.result.is_none()
        })
    });
    if let Some(entry_exp) = void_entry {
        let mut call_args = Vec::new();
        if entry_exp.takes_ctx
            && let Some(&ctx) = ctx_map.get(&entry_exp.owner_instance)
        {
            call_args.push(ctx);
        }
        let _ = b.call(entry_exp.core_func_idx, call_args, &[]);
    }
    b.ret(Vec::new());
    let entry_fn = b.finish(&[]).named("<component_entry>");
    let main = combined_functions.len();
    combined_functions.push(entry_fn);

    let _ = BTreeMap::<usize, usize>::new(); // keep import clean if unused

    Ok(LoweredComponent {
        program: Program {
            data: combined_data,
            functions: combined_functions,
            main,
        },
        exports: lowered_exports,
        imports: lowered_imports,
        init_plan,
    })
}

fn lower_err(msg: impl Into<String>) -> LowerError {
    LowerError::Error {
        function: None,
        message: msg.into(),
    }
}

/// Remaps function call targets and static datum indices when merging a
/// `LoweredModule` into the combined component `Program`.
fn remap_function(func: &mut Function, func_base: usize, data_base: usize) {
    for block in &mut func.blocks {
        for instr in &mut block.instructions {
            match &mut instr.op {
                Op::Call { function, .. } => {
                    if *function > usize::MAX / 2 {
                        // Sentinel encoding a pre-existing target in combined_functions.
                        *function = usize::MAX - *function;
                    } else {
                        *function += func_base;
                    }
                }
                Op::Constant(Constant::Data(d)) => {
                    *d += data_base;
                }
                _ => {}
            }
        }
    }
}

// ============================================================================
// Cross-Instance Forwarding & Resource Handle Table Shims
// ============================================================================

fn build_cross_instance_shim(
    hctx: &HostImportContext,
    ft: &FuncType,
    target_sentinel: usize,
    target_takes_ctx: bool,
    dep_slot_rel: Option<u64>,
    target_trap_off: Option<u64>,
) -> Result<Function, LowerError> {
    let mut param_types = Vec::new();
    if hctx.needs_ctx {
        param_types.push(Type::Address);
    }
    for &p in &ft.params {
        param_types.push(valtype_to_scalar(p));
    }
    let result_types: Vec<Type> = ft.results.iter().map(|&r| valtype_to_scalar(r)).collect();

    let mut b = Builder::new();
    let params = b.params(&param_types);
    let mut call_args = Vec::new();
    let mut target_ctx_val = None;
    if target_takes_ctx {
        let ctx = params[0];
        let base_extra = hctx
            .extra_ctx_off
            .ok_or_else(|| lower_err("cross-instance call missing extra_ctx_off"))?;
        let rel =
            dep_slot_rel.ok_or_else(|| lower_err("cross-instance call missing dep_slot_rel"))?;
        let off_v = b.int(Bits::B64, base_extra + rel);
        let slot_addr = b.binary(Binary::Add, ctx, off_v);
        let target_ctx = b.load(Type::Address, slot_addr);
        if let (Some(_), Some(t_trap_off)) = (hctx.trap_code_off, target_trap_off) {
            let zero64 = b.int(Bits::B64, 0);
            let t_trap_addr = wasm_lower::helper_field_addr(&mut b, target_ctx, t_trap_off);
            b.store(t_trap_addr, zero64);
        }
        target_ctx_val = Some(target_ctx);
        call_args.push(target_ctx);
    }
    let arg_start = usize::from(hctx.needs_ctx);
    call_args.extend_from_slice(&params[arg_start..]);
    let res = b.call(target_sentinel, call_args, &result_types);

    if let (Some(caller_trap_off), Some(t_trap_off), Some(target_ctx)) =
        (hctx.trap_code_off, target_trap_off, target_ctx_val)
    {
        let t_trap_addr = wasm_lower::helper_field_addr(&mut b, target_ctx, t_trap_off);
        let code = b.load(Type::Int(Bits::B64), t_trap_addr);
        let zero64 = b.int(Bits::B64, 0);
        let is_ok = b.compare(Compare::Equal, code, zero64);
        let (trap_bb, _) = b.block(&[]);
        let (done_bb, _) = b.block(&[]);
        b.switch(is_ok, vec![(trap_bb, Vec::new()), (done_bb, Vec::new())]);
        b.at(trap_bb);
        let c_trap_addr = wasm_lower::helper_field_addr(&mut b, params[0], caller_trap_off);
        b.store(c_trap_addr, code);
        b.jump(done_bb, Vec::new());
        b.at(done_bb);
    }

    b.ret(res);
    Ok(b.finish(&result_types).named("cross_instance_shim"))
}

/// Resource handle table layout at `ctx + extra_ctx_off` (24 bytes):
/// - `+0`: `entries_ptr: Address` (points to array of 16-byte entries)
/// - `+8`: `len: i64` (number of allocated handles; handles are 1-based `1..=len`)
/// - `+16`: `cap: i64` (capacity in entries)
///
/// Each entry (16 bytes):
/// - `+0`: `rep: i32`
/// - `+4`: `type_id: i32`
/// - `+8`: `alive: i32` (`1` = live, `0` = dropped)
/// - `+12`: padding
fn build_resource_new_shim(
    hctx: &HostImportContext,
    ft: &FuncType,
    resource_id: u32,
) -> Result<Function, LowerError> {
    if ft.params != [ValType::I32] || ft.results != [ValType::I32] {
        return Err(lower_err(
            "canon resource.new must have signature (i32) -> (i32)",
        ));
    }
    let res_off = hctx
        .extra_ctx_off
        .ok_or_else(|| lower_err("resource.new missing resource table in ctx"))?;
    let mut b = Builder::new();
    let params = b.params(&[Type::Address, Type::Int(Bits::B32)]);
    let ctx = params[0];
    let rep = params[1];

    let off0 = b.int(Bits::B64, res_off);
    let ptr_field = b.binary(Binary::Add, ctx, off0);
    let off8 = b.int(Bits::B64, res_off + 8);
    let len_field = b.binary(Binary::Add, ctx, off8);
    let off16 = b.int(Bits::B64, res_off + 16);
    let cap_field = b.binary(Binary::Add, ctx, off16);

    let cur_ptr = b.load(Type::Address, ptr_field);
    let cur_len = b.load(Type::Int(Bits::B64), len_field);
    let cur_cap = b.load(Type::Int(Bits::B64), cap_field);

    let (grow_blk, _) = b.block(&[]);
    let (write_blk, write_params) = b.block(&[Type::Address]);

    let need_grow = b.compare(Compare::Equal, cur_len, cur_cap);
    b.switch(
        need_grow,
        vec![(write_blk, vec![cur_ptr]), (grow_blk, vec![])],
    );

    b.at(grow_blk);
    let zero64 = b.int(Bits::B64, 0);
    let is_empty = b.compare(Compare::Equal, cur_cap, zero64);
    let init_cap = b.int(Bits::B64, 16);
    let doubled = b.binary(Binary::Add, cur_cap, cur_cap);
    let new_cap = b.choose(is_empty, init_cap, doubled);
    let entry_sz = b.int(Bits::B64, 16);
    let new_bytes = b.binary(Binary::Mul, new_cap, entry_sz);
    let new_ptr = b.allocate(new_bytes);
    let old_bytes = b.binary(Binary::Mul, cur_len, entry_sz);
    emit_memcpy_loop(&mut b, new_ptr, cur_ptr, old_bytes);
    b.store(ptr_field, new_ptr);
    b.store(cap_field, new_cap);
    b.jump(write_blk, vec![new_ptr]);

    b.at(write_blk);
    let entries_ptr = write_params[0];
    let sz16 = b.int(Bits::B64, 16);
    let entry_off = b.binary(Binary::Mul, cur_len, sz16);
    let entry_addr = b.binary(Binary::Add, entries_ptr, entry_off);
    b.store(entry_addr, rep);
    let four = b.int(Bits::B64, 4);
    let type_addr = b.binary(Binary::Add, entry_addr, four);
    let rid_v = b.int(Bits::B32, u64::from(resource_id));
    b.store(type_addr, rid_v);
    let eight = b.int(Bits::B64, 8);
    let alive_addr = b.binary(Binary::Add, entry_addr, eight);
    let one32 = b.int(Bits::B32, 1);
    b.store(alive_addr, one32);

    let one64 = b.int(Bits::B64, 1);
    let new_len = b.binary(Binary::Add, cur_len, one64);
    b.store(len_field, new_len);
    let handle = b.narrow(new_len, Bits::B32);
    b.ret(vec![handle]);
    Ok(b.finish(&[Type::Int(Bits::B32)])
        .named("canon_resource_new"))
}

fn build_resource_rep_shim(
    hctx: &HostImportContext,
    ft: &FuncType,
    resource_id: u32,
) -> Result<Function, LowerError> {
    if ft.params != [ValType::I32] || ft.results != [ValType::I32] {
        return Err(lower_err(
            "canon resource.rep must have signature (i32) -> (i32)",
        ));
    }
    let res_off = hctx
        .extra_ctx_off
        .ok_or_else(|| lower_err("resource.rep missing resource table in ctx"))?;
    let mut b = Builder::new();
    let params = b.params(&[Type::Address, Type::Int(Bits::B32)]);
    let ctx = params[0];
    let handle = params[1];

    let results = [Type::Int(Bits::B32)];
    let entry_addr =
        emit_checked_resource_entry(&mut b, ctx, res_off, handle, resource_id, &results);
    let rep = b.load(Type::Int(Bits::B32), entry_addr);
    b.ret(vec![rep]);
    Ok(b.finish(&results).named("canon_resource_rep"))
}

fn build_resource_drop_shim(
    hctx: &HostImportContext,
    ft: &FuncType,
    resource_id: u32,
) -> Result<Function, LowerError> {
    if ft.params != [ValType::I32] || !ft.results.is_empty() {
        return Err(lower_err(
            "canon resource.drop must have signature (i32) -> ()",
        ));
    }
    let res_off = hctx
        .extra_ctx_off
        .ok_or_else(|| lower_err("resource.drop missing resource table in ctx"))?;
    let mut b = Builder::new();
    let params = b.params(&[Type::Address, Type::Int(Bits::B32)]);
    let ctx = params[0];
    let handle = params[1];

    let entry_addr = emit_checked_resource_entry(&mut b, ctx, res_off, handle, resource_id, &[]);
    let eight = b.int(Bits::B64, 8);
    let alive_addr = b.binary(Binary::Add, entry_addr, eight);
    let zero32 = b.int(Bits::B32, 0);
    b.store(alive_addr, zero32);
    b.ret(Vec::new());
    Ok(b.finish(&[]).named("canon_resource_drop"))
}

/// Validates that `handle` is in `1..=len`, is live (`alive == 1`), and has
/// matching `type_id == resource_id`, trapping on any violation. Returns the
/// host address of the 16-byte entry.
fn emit_checked_resource_entry(
    b: &mut Builder,
    ctx: Value,
    res_off: u64,
    handle: Value,
    resource_id: u32,
    results: &[Type],
) -> Value {
    let off0 = b.int(Bits::B64, res_off);
    let ptr_field = b.binary(Binary::Add, ctx, off0);
    let off8 = b.int(Bits::B64, res_off + 8);
    let len_field = b.binary(Binary::Add, ctx, off8);

    let zero32 = b.int(Bits::B32, 0);
    let is_zero = b.compare(Compare::Equal, handle, zero32);
    emit_trap_if(b, is_zero, results);

    let handle64 = b.widen(false, handle, Bits::B64);
    let cur_len = b.load(Type::Int(Bits::B64), len_field);
    let oob = b.compare(Compare::LessU, cur_len, handle64);
    emit_trap_if(b, oob, results);

    let entries_ptr = b.load(Type::Address, ptr_field);
    let one64 = b.int(Bits::B64, 1);
    let idx = b.binary(Binary::Sub, handle64, one64);
    let sz16 = b.int(Bits::B64, 16);
    let entry_off = b.binary(Binary::Mul, idx, sz16);
    let entry_addr = b.binary(Binary::Add, entries_ptr, entry_off);

    let eight = b.int(Bits::B64, 8);
    let alive_addr = b.binary(Binary::Add, entry_addr, eight);
    let alive = b.load(Type::Int(Bits::B32), alive_addr);
    let is_dead = b.compare(Compare::Equal, alive, zero32);
    emit_trap_if(b, is_dead, results);

    let four = b.int(Bits::B64, 4);
    let type_addr = b.binary(Binary::Add, entry_addr, four);
    let tid = b.load(Type::Int(Bits::B32), type_addr);
    let expected = b.int(Bits::B32, u64::from(resource_id));
    let same_ty = b.compare(Compare::Equal, tid, expected);
    let zero8 = b.int(Bits::B8, 0);
    let wrong_ty = b.compare(Compare::Equal, same_ty, zero8);
    emit_trap_if(b, wrong_ty, results);

    entry_addr
}

/// Lowers a decoded [`WasmComponent`] in embeddable mode for static library
/// emission (`--emit staticlib`).
///
/// Component-level imports route through the C callback vtable
/// (`<prefix>_hosts`) + per-call `void* user_ctx`, intra-component wires and
/// resource intrinsics stay in-process, and every component export (plus
/// `cabi_realloc` when exported by the primary core module) is exposed as a
/// C-ABI `<prefix>_call_<export>` wrapper alongside `<prefix>_memory_data` /
/// `<prefix>_memory_len`.
pub fn lower_component_embeddable(
    comp: &WasmComponent,
    opts: &EmbedOptions,
) -> Result<EmbeddableProgram, ComponentLowerError> {
    let prefix = sanitize_c_ident(&opts.prefix);
    let graph = ResolvedGraph::build(comp)?;

    let active_core_insts: Vec<usize> = graph
        .core_instances
        .iter()
        .enumerate()
        .filter_map(|(i, slot)| {
            if matches!(slot, CoreInstSlot::Instantiate { .. })
                && !graph.trampoline_instances.contains(&(i as u32))
            {
                Some(i)
            } else {
                None
            }
        })
        .collect();

    if active_core_insts.is_empty() {
        return Err(ComponentLowerError::new(
            "component contains no instantiated core modules",
        ));
    }

    // 1. Pre-scan all active core instances to assign unified global vtable
    //    slots for every external component/core host import.
    let mut global_host_slots: HashMap<(String, String), usize> = HashMap::new();
    let mut used_fields: HashMap<String, usize> = HashMap::new();
    let mut embed_imports: Vec<EmbedImport> = Vec::new();
    let mut per_inst_vtable_maps: HashMap<usize, HashMap<(String, String), usize>> = HashMap::new();

    for &core_inst_idx in &active_core_insts {
        let CoreInstSlot::Instantiate { module_idx, args } = &graph.core_instances[core_inst_idx]
        else {
            unreachable!()
        };
        let core_mod = &comp.core_modules[*module_idx as usize];
        let mut inst_map: HashMap<(String, String), usize> = HashMap::new();

        for imp in &core_mod.imports {
            let ImportDesc::Func(type_idx) = imp.desc else {
                continue;
            };
            let core_ft = core_mod.types.get(type_idx as usize).ok_or_else(|| {
                ComponentLowerError::new(format!(
                    "core import `{}.{}` type index {type_idx} out of bounds",
                    imp.module, imp.name
                ))
            })?;

            let host_key: Option<(String, String)> = if let Some(resolved_cf) =
                graph.resolve_core_import_func(args, &imp.module, &imp.name)
            {
                match &graph.core_funcs[resolved_cf as usize] {
                    CoreFuncSlot::CanonLower { comp_func_idx, .. } => {
                        match &graph.comp_funcs[*comp_func_idx as usize] {
                            CompFuncSlot::Imported {
                                interface, name, ..
                            } => Some((interface.clone().unwrap_or_default(), name.clone())),
                            CompFuncSlot::CanonLift { .. } => None,
                        }
                    }
                    CoreFuncSlot::ResourceNew { .. }
                    | CoreFuncSlot::ResourceRep { .. }
                    | CoreFuncSlot::ResourceDrop { .. }
                    | CoreFuncSlot::CoreExport { .. } => None,
                }
            } else if graph
                .resolve_direct_inst_import(args, &imp.module)
                .is_some()
            {
                None
            } else {
                Some((imp.module.clone(), imp.name.clone()))
            };

            if let Some((disp_mod, disp_name)) = host_key {
                let slot = if let Some(&existing) =
                    global_host_slots.get(&(disp_mod.clone(), disp_name.clone()))
                {
                    existing
                } else {
                    let s = embed_imports.len();
                    let base_field = if disp_mod.is_empty() {
                        sanitize_c_ident(&disp_name)
                    } else {
                        format!(
                            "{}_{}",
                            sanitize_c_ident(&disp_mod),
                            sanitize_c_ident(&disp_name)
                        )
                    };
                    let count = used_fields.entry(base_field.clone()).or_insert(0);
                    *count += 1;
                    let c_field = if *count == 1 {
                        base_field
                    } else {
                        format!("{base_field}_{count}")
                    };
                    global_host_slots.insert((disp_mod.clone(), disp_name.clone()), s);
                    embed_imports.push(EmbedImport {
                        wasm_module: disp_mod,
                        wasm_name: disp_name,
                        c_field,
                        slot: s,
                        params: core_ft.params.clone(),
                        results: core_ft.results.clone(),
                    });
                    s
                };
                inst_map.insert((imp.module.clone(), imp.name.clone()), slot);
            }
        }
        per_inst_vtable_maps.insert(core_inst_idx, inst_map);
    }

    // 2. Lower each active core instance in embeddable mode and merge into a
    //    single combined scalar::Program.
    struct MergedEmbedInst {
        core_inst_idx: usize,
        exports: HashMap<String, (usize, FuncType)>,
        init_fn: usize,
        free_fn: usize,
        trap_code_off: u64,
        user_ctx_off: u64,
        inst_self_off: u64,
        sandbox_ptr_off: u64,
        sandbox_inline_off: u64,
        memory0: Option<HostMemLayout>,
        dep_ctx_slots: Vec<(usize, u64)>,
    }

    let mut combined_functions: Vec<Function> = Vec::new();
    let mut combined_data: Vec<Datum> = Vec::new();
    let mut merged_list: Vec<MergedEmbedInst> = Vec::with_capacity(active_core_insts.len());
    let mut merged_pos: HashMap<usize, usize> = HashMap::new();

    for &core_inst_idx in &active_core_insts {
        let CoreInstSlot::Instantiate { module_idx, args } = &graph.core_instances[core_inst_idx]
        else {
            unreachable!()
        };
        let core_mod = &comp.core_modules[*module_idx as usize];

        let mut uses_resources = false;
        let mut dep_insts: Vec<usize> = Vec::new();
        for imp in &core_mod.imports {
            if !matches!(imp.desc, ImportDesc::Func(_)) {
                continue;
            }
            if let Some(resolved_cf) = graph.resolve_core_import_func(args, &imp.module, &imp.name)
            {
                match &graph.core_funcs[resolved_cf as usize] {
                    CoreFuncSlot::ResourceNew { .. }
                    | CoreFuncSlot::ResourceDrop { .. }
                    | CoreFuncSlot::ResourceRep { .. } => {
                        uses_resources = true;
                    }
                    CoreFuncSlot::CoreExport {
                        core_inst_idx: target_inst,
                        ..
                    } => {
                        let t = *target_inst as usize;
                        if t != core_inst_idx
                            && merged_pos.contains_key(&t)
                            && !dep_insts.contains(&t)
                        {
                            dep_insts.push(t);
                        }
                    }
                    CoreFuncSlot::CanonLower { comp_func_idx, .. } => {
                        if let CompFuncSlot::CanonLift {
                            core_func_idx: lifted_cf,
                            ..
                        } = &graph.comp_funcs[*comp_func_idx as usize]
                        {
                            let target_cf = graph.resolve_core_func(*lifted_cf);
                            if let Some(CoreFuncSlot::CoreExport {
                                core_inst_idx: target_inst,
                                ..
                            }) = graph.core_funcs.get(target_cf as usize)
                            {
                                let t = *target_inst as usize;
                                if t != core_inst_idx
                                    && merged_pos.contains_key(&t)
                                    && !dep_insts.contains(&t)
                                {
                                    dep_insts.push(t);
                                }
                            }
                        }
                    }
                }
            } else if let Some(target_inst) = graph.resolve_direct_inst_import(args, &imp.module) {
                let t = target_inst as usize;
                if t != core_inst_idx && merged_pos.contains_key(&t) && !dep_insts.contains(&t) {
                    dep_insts.push(t);
                }
            }
        }

        let res_table_bytes: u64 = if uses_resources { 24 } else { 0 };
        let dep_slots_bytes: u64 = (dep_insts.len() as u64) * 8;
        let total_extra_bytes = res_table_bytes + dep_slots_bytes;

        let mut core_hosts = HostImports::new();
        if total_extra_bytes > 0 {
            core_hosts.with_extra_ctx_bytes(total_extra_bytes);
        }

        // Wire internal component shims (resources & cross-instance calls);
        // leave external host imports unregistered so `wasm_lower` lowers them
        // to the C callback vtable!
        for imp in &core_mod.imports {
            if !matches!(imp.desc, ImportDesc::Func(_)) {
                continue;
            }
            if let Some(resolved_cf) = graph.resolve_core_import_func(args, &imp.module, &imp.name)
            {
                match &graph.core_funcs[resolved_cf as usize] {
                    CoreFuncSlot::ResourceNew { resource_id } => {
                        let rid = *resource_id;
                        core_hosts.register(
                            imp.module.clone(),
                            imp.name.clone(),
                            move |hctx, ft| build_resource_new_shim(hctx, ft, rid),
                        );
                    }
                    CoreFuncSlot::ResourceRep { resource_id } => {
                        let rid = *resource_id;
                        core_hosts.register(
                            imp.module.clone(),
                            imp.name.clone(),
                            move |hctx, ft| build_resource_rep_shim(hctx, ft, rid),
                        );
                    }
                    CoreFuncSlot::ResourceDrop { resource_id } => {
                        let rid = *resource_id;
                        core_hosts.register(
                            imp.module.clone(),
                            imp.name.clone(),
                            move |hctx, ft| build_resource_drop_shim(hctx, ft, rid),
                        );
                    }
                    CoreFuncSlot::CoreExport {
                        core_inst_idx: target_inst,
                        name: target_export,
                    } => {
                        let t = *target_inst as usize;
                        let target_pos = *merged_pos.get(&t).ok_or_else(|| {
                            ComponentLowerError::new(format!(
                                "core instance {core_inst_idx} imports `{}.{}` from unlowered core instance {t}",
                                imp.module, imp.name
                            ))
                        })?;
                        let &(target_scalar_fn, _) = merged_list[target_pos]
                            .exports
                            .get(target_export)
                            .ok_or_else(|| {
                                ComponentLowerError::new(format!(
                                    "core instance {t} does not export function `{target_export}`"
                                ))
                            })?;
                        let target_trap_off = Some(merged_list[target_pos].trap_code_off);
                        let dep_slot_rel = dep_insts
                            .iter()
                            .position(|&d| d == t)
                            .map(|pos| res_table_bytes + (pos as u64) * 8);
                        let sentinel = usize::MAX - target_scalar_fn;
                        core_hosts.register(
                            imp.module.clone(),
                            imp.name.clone(),
                            move |hctx, ft| {
                                build_cross_instance_shim(
                                    hctx,
                                    ft,
                                    sentinel,
                                    true,
                                    dep_slot_rel,
                                    target_trap_off,
                                )
                            },
                        );
                    }
                    CoreFuncSlot::CanonLower { comp_func_idx, .. } => {
                        if let CompFuncSlot::CanonLift {
                            core_func_idx: lifted_cf,
                            ..
                        } = &graph.comp_funcs[*comp_func_idx as usize]
                        {
                            let target_cf = graph.resolve_core_func(*lifted_cf);
                            if let Some(CoreFuncSlot::CoreExport {
                                core_inst_idx: target_inst,
                                name: target_export,
                            }) = graph.core_funcs.get(target_cf as usize)
                            {
                                let t = *target_inst as usize;
                                if let Some(&target_pos) = merged_pos.get(&t)
                                    && let Some(&(target_scalar_fn, _)) =
                                        merged_list[target_pos].exports.get(target_export)
                                {
                                    let target_trap_off =
                                        Some(merged_list[target_pos].trap_code_off);
                                    let dep_slot_rel = dep_insts
                                        .iter()
                                        .position(|&d| d == t)
                                        .map(|pos| res_table_bytes + (pos as u64) * 8);
                                    let sentinel = usize::MAX - target_scalar_fn;
                                    core_hosts.register(
                                        imp.module.clone(),
                                        imp.name.clone(),
                                        move |hctx, ft| {
                                            build_cross_instance_shim(
                                                hctx,
                                                ft,
                                                sentinel,
                                                true,
                                                dep_slot_rel,
                                                target_trap_off,
                                            )
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            } else if let Some(target_inst) = graph.resolve_direct_inst_import(args, &imp.module) {
                let t = target_inst as usize;
                let target_pos = *merged_pos.get(&t).ok_or_else(|| {
                    ComponentLowerError::new(format!(
                        "core instance {core_inst_idx} imports `{}.{}` from unlowered core instance {t}",
                        imp.module, imp.name
                    ))
                })?;
                let &(target_scalar_fn, _) = merged_list[target_pos]
                    .exports
                    .get(&imp.name)
                    .ok_or_else(|| {
                        ComponentLowerError::new(format!(
                            "core instance {t} does not export function `{}`",
                            imp.name
                        ))
                    })?;
                let target_trap_off = Some(merged_list[target_pos].trap_code_off);
                let dep_slot_rel = dep_insts
                    .iter()
                    .position(|&d| d == t)
                    .map(|pos| res_table_bytes + (pos as u64) * 8);
                let sentinel = usize::MAX - target_scalar_fn;
                core_hosts.register(imp.module.clone(), imp.name.clone(), move |hctx, ft| {
                    build_cross_instance_shim(
                        hctx,
                        ft,
                        sentinel,
                        true,
                        dep_slot_rel,
                        target_trap_off,
                    )
                });
            }
        }

        let func_base = combined_functions.len();
        let data_base = combined_data.len();
        let inst_vtable = &per_inst_vtable_maps[&core_inst_idx];
        let mut core = wasm_lower::lower_core_module_embeddable(
            core_mod,
            &core_hosts,
            Some(inst_vtable),
            &prefix,
        )?;
        for f in &mut core.lowered.functions {
            remap_function(f, func_base, data_base);
        }

        // Map export names to (remapped_scalar_idx, core FuncType).
        let num_imp_funcs = core_mod
            .imports
            .iter()
            .filter(|i| matches!(i.desc, ImportDesc::Func(_)))
            .count();
        let imp_type_indices: Vec<u32> = core_mod
            .imports
            .iter()
            .filter_map(|i| match i.desc {
                ImportDesc::Func(ti) => Some(ti),
                _ => None,
            })
            .collect();
        let mut exports_map: HashMap<String, (usize, FuncType)> = HashMap::new();
        for exp in &core_mod.exports {
            if exp.kind != ExportKind::Func {
                continue;
            }
            let fidx = exp.index as usize;
            let (local_scalar, type_idx) = if fidx < num_imp_funcs {
                (core_mod.functions.len() + fidx, imp_type_indices[fidx])
            } else {
                let def_idx = fidx - num_imp_funcs;
                (def_idx, core_mod.functions[def_idx])
            };
            if let Some(ft) = core_mod.types.get(type_idx as usize) {
                exports_map.insert(exp.name.clone(), (func_base + local_scalar, ft.clone()));
            }
        }

        let init_fn = func_base
            + core
                .lowered
                .init_fn
                .expect("embeddable core module always has init_fn");
        let free_fn = func_base + core.free_fn;
        let dep_ctx_slots: Vec<(usize, u64)> = if let Some(extra_off) = core.lowered.extra_ctx_off {
            dep_insts
                .iter()
                .enumerate()
                .map(|(pos, &dep)| (dep, extra_off + res_table_bytes + (pos as u64) * 8))
                .collect()
        } else {
            Vec::new()
        };

        combined_functions.extend(core.lowered.functions);
        combined_data.extend(core.lowered.data);
        let pos = merged_list.len();
        merged_pos.insert(core_inst_idx, pos);
        merged_list.push(MergedEmbedInst {
            core_inst_idx,
            exports: exports_map,
            init_fn,
            free_fn,
            trap_code_off: core.trap_code_off,
            user_ctx_off: core.user_ctx_off,
            inst_self_off: core.inst_self_off,
            sandbox_ptr_off: core.sandbox_ptr_off,
            sandbox_inline_off: core.sandbox_inline_off,
            memory0: core.lowered.memory0,
            dep_ctx_slots,
        });
    }

    // 3. Emit C-ABI lifecycle, context, memory, and sandbox wrappers.
    let single_instance = merged_list.len() == 1;
    let (
        new_fn,
        new_with_hosts_fn,
        new_with_config_fn,
        free_fn,
        last_error_fn,
        set_user_ctx_fn,
        get_user_ctx_fn,
        memory_data_fn,
        memory_len_fn,
        set_fuel_fn,
        clear_fuel_fn,
        remaining_fuel_fn,
        set_max_memory_pages_fn,
    ) = if single_instance {
        let m = &merged_list[0];
        let new_with_config_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_new_with_config(
            m.init_fn,
            m.free_fn,
            m.trap_code_off,
            &prefix,
        ));
        let new_with_hosts_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_new_with_hosts(
            new_with_config_fn,
            &prefix,
        ));
        let new_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_new(new_with_hosts_fn, &prefix));
        let last_error_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_last_error(m.trap_code_off, &prefix));
        let set_user_ctx_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_set_user_ctx(
            m.user_ctx_off,
            &prefix,
        ));
        let get_user_ctx_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_get_user_ctx(
            m.user_ctx_off,
            &prefix,
        ));
        let memory_data_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_memory_data(m.memory0, &prefix));
        let memory_len_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_memory_len(m.memory0, &prefix));
        let set_fuel_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_set_fuel(
            m.sandbox_inline_off,
            &prefix,
        ));
        let clear_fuel_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_clear_fuel(
            m.sandbox_inline_off,
            &prefix,
        ));
        let remaining_fuel_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_remaining_fuel(
            m.sandbox_inline_off,
            &prefix,
        ));
        let set_max_memory_pages_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_set_max_memory_pages(
            m.sandbox_inline_off,
            &prefix,
        ));
        (
            new_fn,
            new_with_hosts_fn,
            new_with_config_fn,
            m.free_fn,
            last_error_fn,
            set_user_ctx_fn,
            get_user_ctx_fn,
            memory_data_fn,
            memory_len_fn,
            set_fuel_fn,
            clear_fuel_fn,
            remaining_fuel_fn,
            set_max_memory_pages_fn,
        )
    } else {
        // Multi-instance component context:
        //   off 0:  last_trap_code: B64
        //   off 8:  user_ctx: Address
        //   off 16: shared SandboxState (fuel_enabled: B64, fuel: B64, max_memory_pages: B64)
        //   off 40 + i*8: child_ctx[i]: Address
        let n = merged_list.len();
        let comp_ctx_bytes = COMP_CHILD_BASE + (n as u64) * 8;

        // `<prefix>_free(comp_ctx)`
        let free_fn = combined_functions.len();
        {
            let mut b = Builder::new();
            let cctx = b.params(&[Type::Address])[0];
            let is_null = wasm_lower::emit_addr_is_null(&mut b, cctx);
            let (work_bb, _) = b.block(&[]);
            let (done_bb, _) = b.block(&[]);
            b.switch(is_null, vec![(work_bb, Vec::new()), (done_bb, Vec::new())]);
            b.at(work_bb);
            for (i, m) in merged_list.iter().enumerate() {
                let slot =
                    wasm_lower::helper_field_addr(&mut b, cctx, COMP_CHILD_BASE + (i as u64) * 8);
                let child = b.load(Type::Address, slot);
                let _ = b.call(m.free_fn, vec![child], &[]);
            }
            let sz = b.int(Bits::B64, comp_ctx_bytes);
            b.deallocate(cctx, sz);
            b.jump(done_bb, Vec::new());
            b.at(done_bb);
            b.ret(Vec::new());
            combined_functions.push(b.finish(&[]).named(format!("{prefix}_free")));
        }

        // `<prefix>_new_with_config(hosts, user_ctx, config) -> comp_ctx`
        let new_with_config_fn = combined_functions.len();
        {
            let mut b = Builder::new();
            let params = b.params(&[Type::Address, Type::Address, Type::Address]);
            let hosts_ptr = params[0];
            let user_ctx = params[1];
            let config_ptr = params[2];
            let sz = b.int(Bits::B64, comp_ctx_bytes);
            let cctx = b.allocate(sz);
            let zero64 = b.int(Bits::B64, 0);
            b.store(cctx, zero64);
            let uctx_slot = wasm_lower::helper_field_addr(&mut b, cctx, 8);
            b.store(uctx_slot, user_ctx);
            let comp_sandbox = wasm_lower::helper_field_addr(&mut b, cctx, COMP_SANDBOX_OFF);
            wasm_lower::emit_load_config_into_sandbox(&mut b, config_ptr, comp_sandbox);
            let init_null = b.null();
            for i in 0..n {
                let child_slot =
                    wasm_lower::helper_field_addr(&mut b, cctx, COMP_CHILD_BASE + (i as u64) * 8);
                b.store(child_slot, init_null);
            }

            // Stack-allocated `<prefix>_config` passed to each child's `init_fn`
            // so remaining fuel carries across child `start` functions.
            let local_cfg = b.emit(Op::Frame { bytes: 16 }, &[Type::Address])[0];
            let comp_en = b.load(Type::Int(Bits::B64), comp_sandbox);
            let comp_en8 = b.narrow(comp_en, Bits::B8);
            let comp_max_addr = wasm_lower::helper_field_addr(&mut b, comp_sandbox, 16);
            let comp_max64 = b.load(Type::Int(Bits::B64), comp_max_addr);
            let comp_max32 = b.narrow(comp_max64, Bits::B32);
            let cfg_max_addr = wasm_lower::helper_field_addr(&mut b, local_cfg, 8);
            b.store(cfg_max_addr, comp_max32);
            let cfg_en_addr = wasm_lower::helper_field_addr(&mut b, local_cfg, 12);
            b.store(cfg_en_addr, comp_en8);
            let comp_fuel_addr = wasm_lower::helper_field_addr(&mut b, comp_sandbox, 8);

            let (fail_bb, _) = b.block(&[]);
            let mut child_vals: HashMap<usize, Value> = HashMap::new();
            for (i, m) in merged_list.iter().enumerate() {
                let cur_fuel = b.load(Type::Int(Bits::B64), comp_fuel_addr);
                b.store(local_cfg, cur_fuel);
                let child = b.call(
                    m.init_fn,
                    vec![hosts_ptr, user_ctx, local_cfg],
                    &[Type::Address],
                )[0];
                let child_slot =
                    wasm_lower::helper_field_addr(&mut b, cctx, COMP_CHILD_BASE + (i as u64) * 8);
                b.store(child_slot, child);
                // Sync remaining fuel back into shared component sandbox and
                // point child's `sandbox_ptr` to `cctx + COMP_SANDBOX_OFF`.
                let child_fuel_addr =
                    wasm_lower::helper_field_addr(&mut b, child, m.sandbox_inline_off + 8);
                let after_fuel = b.load(Type::Int(Bits::B64), child_fuel_addr);
                b.store(comp_fuel_addr, after_fuel);
                let child_sptr_addr =
                    wasm_lower::helper_field_addr(&mut b, child, m.sandbox_ptr_off);
                b.store(child_sptr_addr, comp_sandbox);
                // Point child's `inst_self` to the outer `comp_ctx`.
                let self_addr = wasm_lower::helper_field_addr(&mut b, child, m.inst_self_off);
                b.store(self_addr, cctx);
                // Wire cross-instance dependency slots.
                for &(dep_inst, dep_off) in &m.dep_ctx_slots {
                    if let Some(&dep_val) = child_vals.get(&dep_inst) {
                        let slot = wasm_lower::helper_field_addr(&mut b, child, dep_off);
                        b.store(slot, dep_val);
                    }
                }
                child_vals.insert(m.core_inst_idx, child);
                // Check if child init/start trapped.
                let trap_addr = wasm_lower::helper_field_addr(&mut b, child, m.trap_code_off);
                let code = b.load(Type::Int(Bits::B64), trap_addr);
                let ok = b.compare(Compare::Equal, code, zero64);
                let (next_bb, _) = b.block(&[]);
                b.switch(ok, vec![(fail_bb, Vec::new()), (next_bb, Vec::new())]);
                b.at(next_bb);
            }
            b.ret(vec![cctx]);

            b.at(fail_bb);
            let _ = b.call(free_fn, vec![cctx], &[]);
            let null = b.null();
            b.ret(vec![null]);
            combined_functions.push(
                b.finish(&[Type::Address])
                    .named(format!("{prefix}_new_with_config")),
            );
        }

        let new_with_hosts_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_new_with_hosts(
            new_with_config_fn,
            &prefix,
        ));

        let new_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_new(new_with_hosts_fn, &prefix));

        let last_error_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_last_error(0, &prefix));

        // `<prefix>_set_user_ctx(comp_ctx, user_ctx)` updates comp_ctx and every child.
        let set_user_ctx_fn = combined_functions.len();
        {
            let mut b = Builder::new();
            let params = b.params(&[Type::Address, Type::Address]);
            let cctx = params[0];
            let user_ctx = params[1];
            let is_null = wasm_lower::emit_addr_is_null(&mut b, cctx);
            let (set_bb, _) = b.block(&[]);
            let (done_bb, _) = b.block(&[]);
            b.switch(is_null, vec![(set_bb, Vec::new()), (done_bb, Vec::new())]);
            b.at(set_bb);
            let uctx_slot = wasm_lower::helper_field_addr(&mut b, cctx, 8);
            b.store(uctx_slot, user_ctx);
            for (i, m) in merged_list.iter().enumerate() {
                let child_slot =
                    wasm_lower::helper_field_addr(&mut b, cctx, COMP_CHILD_BASE + (i as u64) * 8);
                let child = b.load(Type::Address, child_slot);
                let dst = wasm_lower::helper_field_addr(&mut b, child, m.user_ctx_off);
                b.store(dst, user_ctx);
            }
            b.jump(done_bb, Vec::new());
            b.at(done_bb);
            b.ret(Vec::new());
            combined_functions.push(b.finish(&[]).named(format!("{prefix}_set_user_ctx")));
        }

        let get_user_ctx_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_get_user_ctx(8, &prefix));

        let primary_mem = merged_list
            .iter()
            .enumerate()
            .find_map(|(i, m)| m.memory0.map(|mem| (i, mem)));
        let memory_data_fn = combined_functions.len();
        {
            let mut b = Builder::new();
            let cctx = b.params(&[Type::Address])[0];
            if let Some((i, mem)) = primary_mem {
                let is_null = wasm_lower::emit_addr_is_null(&mut b, cctx);
                let (ok_bb, _) = b.block(&[]);
                let (null_bb, _) = b.block(&[]);
                b.switch(is_null, vec![(ok_bb, Vec::new()), (null_bb, Vec::new())]);
                b.at(null_bb);
                let null = b.null();
                b.ret(vec![null]);
                b.at(ok_bb);
                let child_slot =
                    wasm_lower::helper_field_addr(&mut b, cctx, COMP_CHILD_BASE + (i as u64) * 8);
                let child = b.load(Type::Address, child_slot);
                let base_addr = wasm_lower::helper_field_addr(&mut b, child, mem.base_off);
                let base = b.load(Type::Address, base_addr);
                b.ret(vec![base]);
            } else {
                let null = b.null();
                b.ret(vec![null]);
            }
            combined_functions.push(
                b.finish(&[Type::Address])
                    .named(format!("{prefix}_memory_data")),
            );
        }
        let memory_len_fn = combined_functions.len();
        {
            let mut b = Builder::new();
            let cctx = b.params(&[Type::Address])[0];
            if let Some((i, mem)) = primary_mem {
                let is_null = wasm_lower::emit_addr_is_null(&mut b, cctx);
                let (ok_bb, _) = b.block(&[]);
                let (null_bb, _) = b.block(&[]);
                b.switch(is_null, vec![(ok_bb, Vec::new()), (null_bb, Vec::new())]);
                b.at(null_bb);
                let zero = b.int(Bits::B64, 0);
                b.ret(vec![zero]);
                b.at(ok_bb);
                let child_slot =
                    wasm_lower::helper_field_addr(&mut b, cctx, COMP_CHILD_BASE + (i as u64) * 8);
                let child = b.load(Type::Address, child_slot);
                let bytes_addr = wasm_lower::helper_field_addr(&mut b, child, mem.bytes_off);
                let len = b.load(Type::Int(Bits::B64), bytes_addr);
                b.ret(vec![len]);
            } else {
                let zero = b.int(Bits::B64, 0);
                b.ret(vec![zero]);
            }
            combined_functions.push(
                b.finish(&[Type::Int(Bits::B64)])
                    .named(format!("{prefix}_memory_len")),
            );
        }

        let set_fuel_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_set_fuel(COMP_SANDBOX_OFF, &prefix));
        let clear_fuel_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_clear_fuel(
            COMP_SANDBOX_OFF,
            &prefix,
        ));
        let remaining_fuel_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_remaining_fuel(
            COMP_SANDBOX_OFF,
            &prefix,
        ));
        let set_max_memory_pages_fn = combined_functions.len();
        combined_functions.push(wasm_lower::build_embed_set_max_memory_pages(
            COMP_SANDBOX_OFF,
            &prefix,
        ));

        (
            new_fn,
            new_with_hosts_fn,
            new_with_config_fn,
            free_fn,
            last_error_fn,
            set_user_ctx_fn,
            get_user_ctx_fn,
            memory_data_fn,
            memory_len_fn,
            set_fuel_fn,
            clear_fuel_fn,
            remaining_fuel_fn,
            set_max_memory_pages_fn,
        )
    };

    // 4. Emit C-ABI export wrappers for every component export (plus
    //    `cabi_realloc` from the primary core instance when present).
    let mut used_c_names: HashMap<String, usize> = HashMap::new();
    let mut embed_exports: Vec<EmbedExport> = Vec::new();
    let mut has_cabi_realloc = false;

    let mut add_export = |wasm_name: String,
                          owner_pos: usize,
                          scalar_fn_idx: usize,
                          ft: &FuncType|
     -> Result<(), ComponentLowerError> {
        let base_c = format!("{prefix}_call_{}", sanitize_c_ident(&wasm_name));
        let count = used_c_names.entry(base_c.clone()).or_insert(0);
        *count += 1;
        let c_name = if *count == 1 {
            base_c
        } else {
            format!("{base_c}_{count}")
        };
        let wrapper = if single_instance {
            wasm_lower::build_embed_export_wrapper(
                scalar_fn_idx,
                ft,
                merged_list[0].trap_code_off,
                &c_name,
            )?
        } else {
            build_component_multi_export_wrapper(
                scalar_fn_idx,
                ft,
                owner_pos,
                merged_list[owner_pos].trap_code_off,
                &c_name,
            )?
        };
        let wrapper_idx = combined_functions.len();
        combined_functions.push(wrapper);
        embed_exports.push(EmbedExport {
            wasm_name,
            c_name,
            func_index: wrapper_idx,
            params: ft.params.clone(),
            results: ft.results.clone(),
        });
        Ok(())
    };

    for exp in &comp.exports {
        if exp.sort != Sort::Func {
            continue;
        }
        let Some(CompFuncSlot::CanonLift { core_func_idx, .. }) =
            graph.comp_funcs.get(exp.idx as usize)
        else {
            continue;
        };
        let cf = graph.resolve_core_func(*core_func_idx);
        let Some(CoreFuncSlot::CoreExport {
            core_inst_idx,
            name,
        }) = graph.core_funcs.get(cf as usize)
        else {
            return Err(ComponentLowerError::new(format!(
                "component export `{}` references unresolved core function {core_func_idx}",
                exp.name
            )));
        };
        let inst = *core_inst_idx as usize;
        let owner_pos = *merged_pos.get(&inst).ok_or_else(|| {
            ComponentLowerError::new(format!(
                "component export `{}` references unlowered core instance {inst}",
                exp.name
            ))
        })?;
        let (scalar_fn_idx, ft) = merged_list[owner_pos]
            .exports
            .get(name)
            .cloned()
            .ok_or_else(|| {
                ComponentLowerError::new(format!(
                    "core instance {inst} does not export `{name}` for component export `{}`",
                    exp.name
                ))
            })?;
        if exp.name == "cabi_realloc" {
            has_cabi_realloc = true;
        }
        add_export(exp.name.clone(), owner_pos, scalar_fn_idx, &ft)?;
    }

    if !has_cabi_realloc {
        for (pos, m) in merged_list.iter().enumerate() {
            if let Some((scalar_fn_idx, ft)) = m.exports.get("cabi_realloc").cloned() {
                add_export("cabi_realloc".to_string(), pos, scalar_fn_idx, &ft)?;
                break;
            }
        }
    }

    // Add dummy void `main` for `scalar::Program` invariants.
    let main_fn = combined_functions.len();
    let mut mb = Builder::new();
    mb.ret(Vec::new());
    combined_functions.push(mb.finish(&[]).named("<embed_component_dummy_main>"));

    Ok(EmbeddableProgram {
        program: Program {
            data: combined_data,
            functions: combined_functions,
            main: main_fn,
        },
        kind: EmbedKind::Component,
        prefix,
        new_fn,
        new_with_hosts_fn,
        new_with_config_fn,
        free_fn,
        last_error_fn,
        set_user_ctx_fn,
        get_user_ctx_fn,
        memory_data_fn,
        memory_len_fn,
        set_fuel_fn,
        clear_fuel_fn,
        remaining_fuel_fn,
        set_max_memory_pages_fn,
        imports: embed_imports,
        exports: embed_exports,
    })
}

/// Byte offset of the shared 24-byte `SandboxState` inside a multi-instance
/// component context (`cctx`).
const COMP_SANDBOX_OFF: u64 = 16;
/// Byte offset of the first `child_ctx[0]` pointer inside a multi-instance
/// component context (`cctx`).
const COMP_CHILD_BASE: u64 = 40;

fn build_component_multi_export_wrapper(
    callee_idx: usize,
    ft: &FuncType,
    owner_pos: usize,
    owner_trap_off: u64,
    c_name: &str,
) -> Result<Function, ComponentLowerError> {
    let mut param_types = Vec::with_capacity(1 + ft.params.len() + ft.results.len());
    param_types.push(Type::Address);
    for &p in &ft.params {
        param_types.push(valtype_to_scalar(p));
    }
    let mut result_types = Vec::with_capacity(ft.results.len());
    for &r in &ft.results {
        result_types.push(valtype_to_scalar(r));
        param_types.push(Type::Address);
    }

    let mut b = Builder::new();
    let all_params = b.params(&param_types);
    let cctx = all_params[0];
    let wasm_args = &all_params[1..1 + ft.params.len()];
    let out_ptrs = &all_params[1 + ft.params.len()..];

    let is_null = wasm_lower::emit_addr_is_null(&mut b, cctx);
    let (run_bb, _) = b.block(&[]);
    let (null_bb, _) = b.block(&[]);
    b.switch(is_null, vec![(run_bb, Vec::new()), (null_bb, Vec::new())]);

    b.at(null_bb);
    let err_null = b.int(Bits::B32, SMITH_AOT_ERR_TRAP as u64);
    b.ret(vec![err_null]);

    b.at(run_bb);
    let zero64 = b.int(Bits::B64, 0);
    b.store(cctx, zero64);
    let child_slot =
        wasm_lower::helper_field_addr(&mut b, cctx, COMP_CHILD_BASE + (owner_pos as u64) * 8);
    let owner_ctx = b.load(Type::Address, child_slot);
    let owner_trap_addr = wasm_lower::helper_field_addr(&mut b, owner_ctx, owner_trap_off);
    b.store(owner_trap_addr, zero64);

    let mut call_args = Vec::with_capacity(1 + wasm_args.len());
    call_args.push(owner_ctx);
    call_args.extend_from_slice(wasm_args);
    let call_results = b.call(callee_idx, call_args, &result_types);

    let code64 = b.load(Type::Int(Bits::B64), owner_trap_addr);
    b.store(cctx, code64);
    let is_ok = b.compare(Compare::Equal, code64, zero64);
    let (trapped_bb, _) = b.block(&[]);
    let (ok_bb, _) = b.block(&[]);
    b.switch(is_ok, vec![(trapped_bb, Vec::new()), (ok_bb, Vec::new())]);

    b.at(trapped_bb);
    let code32 = b.narrow(code64, Bits::B32);
    b.ret(vec![code32]);

    b.at(ok_bb);
    for (&res_val, &out_ptr) in call_results.iter().zip(out_ptrs.iter()) {
        let out_null = wasm_lower::emit_addr_is_null(&mut b, out_ptr);
        let (store_bb, _) = b.block(&[]);
        let (next_bb, _) = b.block(&[]);
        b.switch(
            out_null,
            vec![(store_bb, Vec::new()), (next_bb, Vec::new())],
        );
        b.at(store_bb);
        b.store(out_ptr, res_val);
        b.jump(next_bb, Vec::new());
        b.at(next_bb);
    }
    let ok32 = b.int(Bits::B32, SMITH_AOT_OK as u64);
    b.ret(vec![ok32]);

    Ok(b.finish(&[Type::Int(Bits::B32)]).named(c_name.to_string()))
}
