//! Lowers what `main` reaches to the scalar form, from the checked program,
//! where every value's type is known.
//!
//! Every value is its Smith type's scalars, in order: a text is an address
//! and a length, a struct and a tuple are their parts one after another,
//! and an enum is the number of its case in one byte and then places that
//! its cases share by type. For each scalar type the enum has as many
//! places of that type as the case that needs the most of them, and the
//! k-th scalar of a type of a case's parts, which are split into scalars in
//! the order written, goes to the k-th place of that type. The types are
//! taken in the order they first appear among the cases' scalars, cases in
//! order. A place that the case a value holds does not use holds the zero of
//! its type, and nothing reads it.
//!
//! A number is one scalar of its type's size: 8, 16, 32, or 64 bits, with no
//! sign, since whether it is signed is in the operation that reads it. A
//! struct, a tuple, or an enum with a number in it follows the rules above,
//! the number being one more scalar type when an enum's places are counted.
//!
//! Text built at run time, a number written as its digits, and a comparison
//! of two texts are calls of the functions of `scalar::runtime`, which a
//! program holds only when it reaches them.

use std::rc::Rc;

use super::*;
use crate::scalar as form;
use crate::scalar::runtime::{self, Runtime};

mod comptime;
mod for_arrays;
mod frames;
mod functions_calls_and_lambdas;
mod lists_and_text;
mod loops;
mod match_and_patterns;
pub(super) mod numbers_and_operators;
mod structs_tuples_and_enums;
mod top_values;
mod traits;
mod window;

use super::lists_and_text::as_list;
use super::ownership::{Site, held_name, rest_name};
use functions_calls_and_lambdas::{can_stop, has_return};
use lists_and_text::indexed;
use numbers_and_operators::{bits_of, signed};
use structs_tuples_and_enums::BoxedStructLayout;

const BYTE: form::Type = form::Type::Int(form::Bits::B8);
/// What a text is.
const TEXT: [form::Type; 2] = [form::Type::Address, form::Type::Int(form::Bits::B64)];

/// A name for the map of an executable, which is one word.
fn spaceless(name: String) -> String {
    name.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The program that `start` runs, in the scalar form, along with any
/// compile-time warnings found during memory/arena lowering.
pub(super) fn lower(
    typed: &Typed,
    start: Instance,
) -> Result<(form::Program, Vec<Error>), Vec<Error>> {
    let allow_boxed_arrays = matches!(
        start.template,
        Template::Free(f) if typed.defs.signatures[f].effects.iter().any(Effect::is_alloc)
    );
    lower_with_boxed_diagnosed(typed, start, true, allow_boxed_arrays)
}

/// Flattens a GPU compute kernel or graphics shader function into a standalone
/// scalar IR body with all non-intrinsic helper calls inlined (converting tail
/// recursion to loops first), rewrites `<exp>`/`<ln>`/`<sin>`/`<cos>` runtime
/// calls into native GPU math intrinsic sentinels, removes unused data-table
/// constants, and fuses float multiply-add operations.
fn finalize_gpu_function(body: &mut form::Function, functions: &[form::Function]) {
    let has_call = body.blocks.iter().any(|b| {
        b.instructions
            .iter()
            .any(|inst| matches!(inst.op, form::Op::Call { .. }))
    });
    if has_call {
        let mut all_fns: Vec<form::Function> = functions
            .iter()
            .map(|f| {
                let mut copy = f.clone();
                if matches!(copy.name.as_str(), "<exp>" | "<ln>" | "<sin>" | "<cos>") {
                    copy.cold = true;
                }
                copy
            })
            .collect();
        let main_idx = all_fns.len();
        all_fns.push(body.clone());
        let mini = form::Program {
            data: Vec::new(),
            functions: all_fns,
            main: main_idx,
        };
        let tailed = crate::scalar::tail(mini);
        let inlined = crate::scalar::inline_all_except_cold(tailed);
        let mut inlined_body = inlined.functions[inlined.main].clone();
        for blk in &mut inlined_body.blocks {
            for inst in &mut blk.instructions {
                if let form::Op::Call { function, args } = &mut inst.op
                    && let Some(callee) = inlined.functions.get(*function)
                {
                    match callee.name.as_str() {
                        "<exp>" => {
                            *function = crate::target::spirv::GPU_INTRINSIC_EXP;
                            args.truncate(1);
                        }
                        "<ln>" => {
                            *function = crate::target::spirv::GPU_INTRINSIC_LN;
                            args.truncate(1);
                        }
                        "<sin>" => {
                            *function = crate::target::spirv::GPU_INTRINSIC_SIN;
                        }
                        "<cos>" => {
                            *function = crate::target::spirv::GPU_INTRINSIC_COS;
                        }
                        _ => {}
                    }
                }
            }
        }
        *body = inlined_body;
    }
    // Eliminate single-predecessor / single-value block parameters (such as
    // `Type::Address` parameters introduced by `inline_all_except_cold` when
    // inlining helpers that take boxed arrays), drop dead instructions and
    // unused `Constant::Data`/`Constant::Null` placeholders, and join
    // single-predecessor `Jump` blocks before SPIR-V and MSL codegen.
    crate::scalar::simplify_gpu_function(body);
    let fused = crate::scalar::fuse(&form::Program {
        data: Vec::new(),
        functions: vec![body.clone()],
        main: 0,
    });
    *body = fused.functions.into_iter().next().expect("shader body");
}

/// Extracts GPU compute kernels (`for` comprehensions and reductions inside
/// `with device(gpu)`, `std.gpu.run`, or `std.gpu.run_f16`) and GPU graphics
/// pipelines (`std.gpu.pipeline`) reachable from `start`.
pub(super) fn lower_gpu_kernels(
    typed: &Typed,
    start: Instance,
) -> Result<
    (
        Vec<crate::target::spirv::KernelSpec>,
        Vec<crate::target::spirv::GraphicsPipelineSpec>,
    ),
    Vec<Error>,
> {
    let allow_boxed_arrays = matches!(
        start.template,
        Template::Free(f) if typed.defs.signatures[f].effects.iter().any(Effect::is_alloc)
    );
    let mut lowering = Lowering::new(typed, false, allow_boxed_arrays);
    lowering.emit_swizzle_op = true;
    lowering.gpu_kernels = Some(Vec::new());
    lowering.gpu_graphics_pipelines = Some(Vec::new());
    lowering.add(Body::Copy(start));
    let mut functions = Vec::new();
    while functions.len() < lowering.bodies.len() {
        let body = lowering.bodies[functions.len()].clone();
        functions.push(match body {
            Body::ComptimeRoot => unreachable!("only used in comptime mini-programs"),
            Body::Copy(instance) => lowering.function(&instance),
            Body::DeviceCopy(instance, f16_mode) => {
                lowering.in_device += 1;
                if f16_mode {
                    lowering.in_f16_device += 1;
                }
                let f = lowering.function(&instance);
                if f16_mode {
                    lowering.in_f16_device -= 1;
                }
                lowering.in_device -= 1;
                f
            }
            Body::Under(instance, ids) => lowering.function_under(&instance, &ids),
            Body::Runtime(kind) => runtime::build(kind, &mut |k| lowering.place(Body::Runtime(k))),
            Body::Lambda(k) => lowering.lambda_function(k),
            Body::Starter(k) => lowering.starter_function(k),
            Body::PollAny => frames::poll_any_stub(&[]),
            Body::Detach(ty, asked) => lowering.detach_function(&ty, asked),
            Body::DrawnAt(ty) => lowering.drawn_at(&ty),
            Body::Prebuilt(f) => f,
        });
    }
    let raw_kernels = lowering.gpu_kernels.take().unwrap_or_default();
    let mut kernels = Vec::with_capacity(raw_kernels.len());
    for (mut spec, pos) in raw_kernels {
        finalize_gpu_function(&mut spec.body, &functions);
        if let Err(msg) = crate::target::spirv::emit_kernel(&spec) {
            lowering.errors.push(Error::new(
                pos,
                format!("cannot compile GPU kernel to SPIR-V: {msg}"),
            ));
        }
        if let Err(msg) = crate::target::msl::emit_kernel(&spec) {
            lowering.errors.push(Error::new(
                pos,
                format!("cannot compile GPU kernel to MSL: {msg}"),
            ));
        }
        kernels.push(spec);
    }
    let mut pipelines = lowering.gpu_graphics_pipelines.take().unwrap_or_default();
    for spec in &mut pipelines {
        finalize_gpu_function(&mut spec.vertex_body, &functions);
        finalize_gpu_function(&mut spec.fragment_body, &functions);
    }
    if !lowering.errors.is_empty() {
        return Err(lowering.errors);
    }
    Ok((kernels, pipelines))
}

/// Converts a checked Smith `Ty` to a WebAssembly Component Model `WitType`.
fn ty_to_wit(
    defs: &Defs<'_>,
    ty: &Ty,
    pos: Pos,
) -> Result<crate::target::wasm_component::WitType, Error> {
    let mut visiting = Vec::new();
    ty_to_wit_inner(defs, ty, pos, &mut visiting)
}

fn ty_to_wit_inner(
    defs: &Defs<'_>,
    ty: &Ty,
    pos: Pos,
    visiting: &mut Vec<Def>,
) -> Result<crate::target::wasm_component::WitType, Error> {
    use crate::target::wasm_component::{WitType, to_kebab_case};
    match ty {
        Ty::Int(int_ty) => {
            if int_ty.wide() {
                return Err(Error::new(
                    pos,
                    format!(
                        "integer type `{}` exceeds 64 bits and is not supported at a WebAssembly Component WIT boundary",
                        int_ty.name()
                    ),
                ));
            }
            let bits = bits_of(*int_ty);
            let is_signed = int_ty.signed();
            let base = match (bits, is_signed) {
                (form::Bits::B8, false) => WitType::U8,
                (form::Bits::B8, true) => WitType::S8,
                (form::Bits::B16, false) => WitType::U16,
                (form::Bits::B16, true) => WitType::S16,
                (form::Bits::B32, false) => WitType::U32,
                (form::Bits::B32, true) => WitType::S32,
                (form::Bits::B64, false) => WitType::U64,
                (form::Bits::B64, true) => WitType::S64,
            };
            if int_ty.is_size() {
                Ok(base)
            } else {
                let (min, max) = int_ty.bounds();
                Ok(WitType::Range {
                    base: Box::new(base),
                    min,
                    max,
                })
            }
        }
        Ty::Float(f) => Ok(match float_bits(*f) {
            form::FloatBits::F32 => WitType::F32,
            form::FloatBits::F64 => WitType::F64,
        }),
        Ty::Text => Ok(WitType::String),
        Ty::List(items) => {
            let elem = ty_to_wit_inner(defs, &items[0], pos, visiting)?;
            Ok(WitType::List(Box::new(elem)))
        }
        Ty::Struct(s, args) => {
            let def = Def::Struct(*s);
            let sdef = &defs.file.structs[*s];
            if visiting.contains(&def) {
                return Err(Error::new(
                    pos,
                    format!(
                        "recursive struct `{}` is not supported at a WebAssembly Component WIT boundary",
                        written_name(&sdef.name)
                    ),
                ));
            }
            visiting.push(def);
            // Linear / opaque single-field handle structs (e.g. `std.sql.Tx { id: Nat }`
            // with `without Copy` / `without Discard`) map cleanly to their underlying
            // scalar integer handle (`u64`, etc.) across the Canonical ABI boundary.
            let is_linear = defs.withouts.iter().any(|&(_, d)| d == def);
            if is_linear && defs.fields[*s].len() == 1 {
                let sub = defs.fields[*s][0].subst(args);
                let inner = ty_to_wit_inner(defs, &sub, pos, visiting);
                visiting.pop();
                let inner = inner?;
                if matches!(
                    inner,
                    WitType::U8
                        | WitType::S8
                        | WitType::U16
                        | WitType::S16
                        | WitType::U32
                        | WitType::S32
                        | WitType::U64
                        | WitType::S64
                        | WitType::Range { .. }
                ) {
                    return Ok(inner);
                }
                let fname = sdef
                    .fields
                    .first()
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| "field_0".to_string());
                return Ok(WitType::Record {
                    name: to_kebab_case(written_name(&sdef.name)),
                    fields: vec![(fname, inner)],
                });
            }
            let mut fields = Vec::with_capacity(defs.fields[*s].len());
            for (i, fty) in defs.fields[*s].iter().enumerate() {
                let sub = fty.subst(args);
                let wty = match ty_to_wit_inner(defs, &sub, pos, visiting) {
                    Ok(w) => w,
                    Err(e) => {
                        visiting.pop();
                        return Err(e);
                    }
                };
                let fname = sdef
                    .fields
                    .get(i)
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| format!("field_{i}"));
                fields.push((fname, wty));
            }
            visiting.pop();
            Ok(WitType::Record {
                name: to_kebab_case(written_name(&sdef.name)),
                fields,
            })
        }
        Ty::Enum(e, args) => {
            let edef = &defs.file.enums[*e];
            if of_prelude(edef.pos) {
                if edef.name == "bool" {
                    return Ok(WitType::Bool);
                }
                if edef.name == "Option" && args.len() == 1 {
                    return Ok(WitType::Option(Box::new(ty_to_wit_inner(
                        defs, &args[0], pos, visiting,
                    )?)));
                }
                if edef.name == "Result" && args.len() == 2 {
                    let ok = if args[0] == Ty::Nothing {
                        None
                    } else {
                        Some(Box::new(ty_to_wit_inner(defs, &args[0], pos, visiting)?))
                    };
                    let err = if args[1] == Ty::Nothing {
                        None
                    } else {
                        Some(Box::new(ty_to_wit_inner(defs, &args[1], pos, visiting)?))
                    };
                    return Ok(WitType::Result { ok, err });
                }
            }
            let def = Def::Enum(*e);
            if visiting.contains(&def) {
                return Err(Error::new(
                    pos,
                    format!(
                        "recursive enum `{}` is not supported at a WebAssembly Component WIT boundary",
                        written_name(&edef.name)
                    ),
                ));
            }
            visiting.push(def);
            let mut cases = Vec::with_capacity(defs.cases[*e].len());
            for (i, cty) in defs.cases[*e].iter().enumerate() {
                let wty = match cty {
                    Some(t) => {
                        let sub = t.subst(args);
                        if sub == Ty::Nothing {
                            None
                        } else {
                            match ty_to_wit_inner(defs, &sub, pos, visiting) {
                                Ok(w) => Some(w),
                                Err(e) => {
                                    visiting.pop();
                                    return Err(e);
                                }
                            }
                        }
                    }
                    None => None,
                };
                let cname = edef
                    .cases
                    .get(i)
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| format!("case_{i}"));
                cases.push((cname, wty));
            }
            visiting.pop();
            Ok(WitType::Variant {
                name: to_kebab_case(written_name(&edef.name)),
                cases,
            })
        }
        other => Err(Error::new(
            pos,
            format!("type `{other:?}` is not supported at a WebAssembly Component WIT boundary"),
        )),
    }
}

/// Lowers all component entrypoints and their unhandled algebraic effects into
/// a `scalar::Program` plus its `ComponentSpec` for `--target wasm_component`.
pub(super) fn lower_component(
    typed: &Typed,
    entrypoints: &[usize],
) -> Result<
    (
        form::Program,
        crate::target::wasm_component::ComponentSpec,
        Vec<Error>,
    ),
    Vec<Error>,
> {
    use crate::target::wasm_component::{ComponentSpec, WitFunc, WitInterface, to_kebab_case};

    let defs = typed.defs;
    let allow_boxed_arrays = entrypoints
        .iter()
        .any(|&f| defs.signatures[f].effects.iter().any(Effect::is_alloc));
    let mut lowering = Lowering::new(typed, false, allow_boxed_arrays);
    lowering.component_imports = Some(ComponentImportCollector::default());
    fn collect_boundary_structs(
        defs: &Defs,
        ty: &Ty,
        out: &mut HashSet<usize>,
        visiting: &mut Vec<Def>,
    ) {
        match ty {
            Ty::Struct(s, args) => {
                out.insert(*s);
                let def = Def::Struct(*s);
                if !visiting.contains(&def) {
                    visiting.push(def);
                    for f in &defs.fields[*s] {
                        collect_boundary_structs(defs, &f.subst(args), out, visiting);
                    }
                    visiting.pop();
                }
            }
            Ty::Enum(e, args) => {
                let def = Def::Enum(*e);
                if !visiting.contains(&def) {
                    visiting.push(def);
                    for c in defs.cases[*e].iter().flatten() {
                        collect_boundary_structs(defs, &c.subst(args), out, visiting);
                    }
                    visiting.pop();
                }
            }
            Ty::Tuple(items)
            | Ty::List(items)
            | Ty::Slice(items)
            | Ty::Array(items, _)
            | Ty::Matrix(items, _)
            | Ty::DynArray(items, _) => {
                for t in items {
                    collect_boundary_structs(defs, t, out, visiting);
                }
            }
            Ty::Unit(inner, _) => collect_boundary_structs(defs, inner, out, visiting),
            _ => {}
        }
    }
    let mut visiting = Vec::new();
    for &f in entrypoints {
        let sig = &defs.signatures[f];
        for (_, pty) in &sig.params {
            collect_boundary_structs(
                defs,
                pty,
                &mut lowering.component_boundary_structs,
                &mut visiting,
            );
        }
        collect_boundary_structs(
            defs,
            &sig.gives,
            &mut lowering.component_boundary_structs,
            &mut visiting,
        );
    }
    for f in 0..defs.file.functions.len() {
        if defs.is_operation(f) && defs.provided(f).is_none() {
            let sig = &defs.signatures[f];
            for (_, pty) in &sig.params {
                collect_boundary_structs(
                    defs,
                    pty,
                    &mut lowering.component_boundary_structs,
                    &mut visiting,
                );
            }
            collect_boundary_structs(
                defs,
                &sig.gives,
                &mut lowering.component_boundary_structs,
                &mut visiting,
            );
        }
    }

    let mut exports = Vec::with_capacity(entrypoints.len());
    let mut errors = Vec::new();
    let mut main_fn_idx: Option<usize> = None;

    for &f in entrypoints {
        let fdef = &defs.file.functions[f];
        let sig = &defs.signatures[f];
        let mut params = Vec::with_capacity(fdef.params.len());
        for (i, p) in fdef.params.iter().enumerate() {
            match ty_to_wit(defs, &sig.params[i].1, p.pos) {
                Ok(wty) => params.push((to_kebab_case(&p.name), wty)),
                Err(e) => errors.push(e),
            }
        }
        let result = if sig.gives == Ty::Nothing {
            None
        } else {
            match ty_to_wit(defs, &sig.gives, fdef.pos) {
                Ok(wty) => Some(wty),
                Err(e) => {
                    errors.push(e);
                    None
                }
            }
        };
        let instance = Instance {
            template: Template::Free(f),
            args: Vec::new(),
        };
        let core_idx = lowering.place(Body::Copy(instance));
        let smith_name = written_name(&fdef.name).to_string();
        if smith_name == "main" && params.is_empty() && result.is_none() {
            main_fn_idx = Some(core_idx);
        }
        exports.push(WitFunc {
            wit_name: to_kebab_case(&smith_name),
            smith_name,
            params,
            result,
            index: core_idx,
        });
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut functions = Vec::new();
    let mut unbounded_loops: Vec<Vec<form::handler::UnboundedLoop>> = Vec::new();
    while functions.len() < lowering.bodies.len() {
        let body = lowering.bodies[functions.len()].clone();
        functions.push(match body {
            Body::ComptimeRoot => unreachable!("only used in comptime mini-programs"),
            Body::Copy(instance) => lowering.function(&instance),
            Body::DeviceCopy(instance, f16_mode) => {
                lowering.in_device += 1;
                if f16_mode {
                    lowering.in_f16_device += 1;
                }
                let f = lowering.function(&instance);
                if f16_mode {
                    lowering.in_f16_device -= 1;
                }
                lowering.in_device -= 1;
                f
            }
            Body::Under(instance, ids) => lowering.function_under(&instance, &ids),
            Body::Runtime(kind) => runtime::build(kind, &mut |k| lowering.place(Body::Runtime(k))),
            Body::Lambda(k) => lowering.lambda_function(k),
            Body::Starter(k) => lowering.starter_function(k),
            Body::PollAny => frames::poll_any_stub(&[]),
            Body::Detach(ty, asking) => lowering.detach_function(&ty, asking),
            Body::DrawnAt(ty) => lowering.drawn_at(&ty),
            Body::Prebuilt(f) => f,
        });
        unbounded_loops.push(std::mem::take(&mut lowering.current_unbounded_loops));
    }
    if let Some(at) = lowering.poll_any {
        functions[at] = frames::poll_any_stub(&lowering.through.clone().unwrap_or_default());
    }
    if !lowering.errors.is_empty() {
        return Err(lowering.errors);
    }

    let main = match main_fn_idx {
        Some(idx) => idx,
        None => {
            let idx = functions.len();
            let mut b = form::Builder::new();
            b.ret(Vec::new());
            functions.push(b.finish(&[]).named("<component_main>"));
            unbounded_loops.push(Vec::new());
            idx
        }
    };

    let program = form::Program {
        data: lowering.data,
        functions,
        main,
    };
    let frames = form::Frames {
        poll_any: lowering.poll_any,
        starters: lowering.starters,
        through: lowering.through.clone().unwrap_or_default(),
    };
    let floats = (program.functions.iter())
        .any(|f| f.types.iter().any(|t| matches!(t, form::Type::Float(_))));
    let before_tail: Vec<usize> = program.functions.iter().map(|f| f.blocks.len()).collect();
    let program = form::tail(if floats {
        form::fuse(&program)
    } else {
        program
    });
    for (k, uls) in unbounded_loops.iter_mut().enumerate() {
        if k < program.functions.len() && program.functions[k].blocks.len() == before_tail[k] + 1 {
            for ul in uls.iter_mut() {
                ul.header += 1;
            }
        }
    }
    let after_tail: Vec<usize> = program.functions.iter().map(|f| f.blocks.len()).collect();
    let collector = lowering.component_imports.take().unwrap_or_default();
    let single_main = collector.entries.is_empty()
        && exports.len() == 1
        && exports[0].smith_name == "main"
        && exports[0].params.is_empty()
        && exports[0].result.is_none();
    let (program, loop_warnings) = match form::suspend_frames(form::recur(program), &frames) {
        Ok(suspended) if single_main => {
            for (k, uls) in unbounded_loops.iter_mut().enumerate() {
                if k < suspended.program.functions.len()
                    && suspended.program.functions[k].blocks.len() != after_tail[k]
                {
                    uls.clear();
                }
            }
            let roots: Vec<(usize, u64)> = (suspended.tasks.iter())
                .filter_map(|t| t.stack_at.map(|at| (t.poll, at)))
                .collect();
            let (installed, warnings) =
                form::handler::install_tasks_diagnosed(suspended.program, &roots, &unbounded_loops);
            exports[0].index = installed.main;
            (installed, warnings)
        }
        Ok(suspended) => (suspended.program, Vec::new()),
        Err(message) => return Err(vec![Error::new(Pos { line: 1, col: 1 }, message)]),
    };

    // Group collected component imports by effect index into WIT interfaces.
    let mut iface_order: Vec<usize> = Vec::new();
    let mut iface_funcs: Map<usize, Vec<WitFunc>> = Map::default();
    for (eff_idx, wf) in collector.entries {
        if !iface_funcs.contains_key(&eff_idx) {
            iface_order.push(eff_idx);
        }
        iface_funcs.entry(eff_idx).or_default().push(wf);
    }
    let imports: Vec<WitInterface> = iface_order
        .into_iter()
        .map(|eff_idx| {
            let smith_name = written_name(&defs.file.effects[eff_idx].name).to_string();
            WitInterface {
                wit_name: to_kebab_case(&smith_name),
                smith_name,
                funcs: iface_funcs.remove(&eff_idx).unwrap_or_default(),
            }
        })
        .collect();

    let builtin_imports = crate::target::wasm::imports(&program);
    let spec = ComponentSpec {
        package: "smith:app".to_string(),
        world: "app".to_string(),
        imports,
        builtin_imports,
        exports,
        export_start_as_main: false,
    };
    Ok((program, spec, loop_warnings))
}

impl<'a> Lowering<'a> {
    /// Lowers a call to an unhandled user-defined effect operation into
    /// `Op::System { call: System::ComponentImport(id), args }` and records
    /// its WIT signature in `self.component_imports`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn component_import_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        f: usize,
        effect: usize,
        instance: Instance,
        gives: Ty,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        use crate::target::wasm_component::{WitFunc, to_kebab_case};

        let defs = self.typed.defs;
        let params = defs.params(instance.template);
        let mut arg_groups: Vec<Option<Vec<form::Value>>> = vec![None; params.len()];
        for (arg, at) in call.args.iter().zip(
            params_of(&params, defs.by_position(instance.template), &call.args).expect("checked"),
        ) {
            arg_groups[at] = Some(self.passed(out, &arg.value, &params[at].1, env));
        }
        for (at, default) in defs.left_out(call) {
            arg_groups[at] = Some(self.passed(out, default, &params[at].1, &[]));
        }
        let flat_args: Vec<form::Value> = arg_groups
            .into_iter()
            .flat_map(|g| g.expect("given"))
            .collect();

        let import_id = {
            let collector = self
                .component_imports
                .as_mut()
                .expect("component_imports active");
            if let Some(&id) = collector.seen.get(&(effect, f)) {
                id
            } else {
                let id = collector.entries.len() as u32;
                let fdef = &defs.file.functions[f];
                let mut wit_params = Vec::with_capacity(params.len());
                for (i, (_, pty)) in params.iter().enumerate() {
                    let pname = fdef
                        .params
                        .get(i)
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| format!("arg_{i}"));
                    match ty_to_wit(defs, pty, fdef.pos) {
                        Ok(wty) => wit_params.push((to_kebab_case(&pname), wty)),
                        Err(e) => self.errors.push(e),
                    }
                }
                let wit_result = if gives == Ty::Nothing {
                    None
                } else {
                    match ty_to_wit(defs, &gives, fdef.pos) {
                        Ok(wty) => Some(wty),
                        Err(e) => {
                            self.errors.push(e);
                            None
                        }
                    }
                };
                let smith_name = written_name(&fdef.name).to_string();
                collector.seen.insert((effect, f), id);
                collector.entries.push((
                    effect,
                    WitFunc {
                        wit_name: to_kebab_case(&smith_name),
                        smith_name,
                        params: wit_params,
                        result: wit_result,
                        index: id as usize,
                    },
                ));
                id
            }
        };

        let result_types = if gives == Ty::Nothing {
            Vec::new()
        } else {
            self.scalars(&gives)
        };
        let results = out.emit(
            form::Op::System {
                call: form::System::ComponentImport(import_id),
                args: flat_args,
            },
            result_types,
        );
        (gives, results)
    }
}

fn lower_with_boxed(
    typed: &Typed,
    start: Instance,
    tasks: bool,
    allow_boxed_arrays: bool,
) -> Result<form::Program, Vec<Error>> {
    lower_with_boxed_diagnosed(typed, start, tasks, allow_boxed_arrays).map(|(p, _)| p)
}

fn lower_with_boxed_diagnosed(
    typed: &Typed,
    start: Instance,
    tasks: bool,
    allow_boxed_arrays: bool,
) -> Result<(form::Program, Vec<Error>), Vec<Error>> {
    // A `main` that takes the words it was started with is called by the
    // runtime's `Start`, which the system's start-up code calls.
    let takes = !typed.defs.view(start.template).params.is_empty();
    let mut lowering = Lowering::new(typed, false, allow_boxed_arrays);
    lowering.add(Body::Copy(start));
    if takes {
        lowering.add(Body::Runtime(Runtime::Start { main: 0 }));
    }
    let mut functions = Vec::new();
    let mut unbounded_loops: Vec<Vec<form::handler::UnboundedLoop>> = Vec::new();
    while functions.len() < lowering.bodies.len() {
        let body = lowering.bodies[functions.len()].clone();
        functions.push(match body {
            Body::ComptimeRoot => unreachable!("only used in comptime mini-programs"),
            Body::Copy(instance) => lowering.function(&instance),
            Body::DeviceCopy(instance, f16_mode) => {
                lowering.in_device += 1;
                if f16_mode {
                    lowering.in_f16_device += 1;
                }
                let f = lowering.function(&instance);
                if f16_mode {
                    lowering.in_f16_device -= 1;
                }
                lowering.in_device -= 1;
                f
            }
            Body::Under(instance, ids) => lowering.function_under(&instance, &ids),
            Body::Runtime(kind) => runtime::build(kind, &mut |k| lowering.place(Body::Runtime(k))),
            Body::Lambda(k) => lowering.lambda_function(k),
            Body::Starter(k) => lowering.starter_function(k),
            // Its types are those of the scheduler's state, which a program
            // that is lowered later may be the first to name.
            Body::PollAny => frames::poll_any_stub(&[]),
            Body::Detach(ty, asked) => lowering.detach_function(&ty, asked),
            Body::DrawnAt(ty) => lowering.drawn_at(&ty),
            Body::Prebuilt(f) => f,
        });
        unbounded_loops.push(std::mem::take(&mut lowering.current_unbounded_loops));
    }
    if let Some(at) = lowering.poll_any {
        functions[at] = frames::poll_any_stub(&lowering.through.clone().unwrap_or_default());
    }
    if !lowering.pending_compute_blobs.is_empty() {
        let mut seen_kernels: HashMap<(Vec<u8>, Vec<u8>), (u32, usize)> = HashMap::new();
        let mut datum_remap: HashMap<usize, (u32, usize)> = HashMap::new();
        for (datum_idx, kernel_id, mut spec, pos) in
            std::mem::take(&mut lowering.pending_compute_blobs)
        {
            finalize_gpu_function(&mut spec.body, &functions);
            let spirv_blob =
                match crate::target::gpu_runtime::encode_kernel_blob(kernel_id, &spec, false) {
                    Ok(b) => b,
                    Err(msg) => {
                        lowering.errors.push(Error::new(
                            pos,
                            format!("cannot compile GPU kernel to SPIR-V: {msg}"),
                        ));
                        Vec::new()
                    }
                };
            let msl_blob =
                match crate::target::gpu_runtime::encode_kernel_blob(kernel_id, &spec, true) {
                    Ok(b) => b,
                    Err(msg) => {
                        lowering.errors.push(Error::new(
                            pos,
                            format!("cannot compile GPU kernel to MSL: {msg}"),
                        ));
                        Vec::new()
                    }
                };
            // Deduplicate identical compiled kernels (keyed on SPIR-V's
            // binding/dispatch/local header + full MSL blob after kernel_id)
            // so repeated shapes/ops differing only in SPIR-V `OpName` debug
            // strings share one embedded shader blob and one GPU pipeline.
            if spirv_blob.len() >= 40 && msl_blob.len() > 8 {
                let key = (spirv_blob[8..40].to_vec(), msl_blob[8..].to_vec());
                if let Some(&(canon_kid, canon_datum)) = seen_kernels.get(&key) {
                    datum_remap.insert(datum_idx, (canon_kid, canon_datum));
                    continue;
                }
                seen_kernels.insert(key, (kernel_id, datum_idx));
            }
            let mut combined = Vec::with_capacity(8 + spirv_blob.len() + msl_blob.len());
            combined.extend_from_slice(&(spirv_blob.len() as u32).to_le_bytes());
            combined.extend_from_slice(&(msl_blob.len() as u32).to_le_bytes());
            combined.extend_from_slice(&spirv_blob);
            combined.extend_from_slice(&msl_blob);
            lowering.data[datum_idx] = form::Datum::from(combined);
        }
        if !datum_remap.is_empty()
            && let Some(disp_fn) = functions.iter().position(|f| f.name == "<gpu_dispatch>")
        {
            for func in &mut functions {
                let mut data_consts: HashMap<form::Value, usize> = HashMap::new();
                for blk in &func.blocks {
                    for ins in &blk.instructions {
                        if let form::Op::Constant(form::Constant::Data(d)) = ins.op
                            && let Some(&r) = ins.results.first()
                        {
                            data_consts.insert(r, d);
                        }
                    }
                }
                for blk in &mut func.blocks {
                    let has_remap = blk.instructions.iter().any(|ins| {
                        matches!(
                            &ins.op,
                            form::Op::Call { function, args }
                                if *function == disp_fn
                                    && args.len() >= 2
                                    && data_consts
                                        .get(&args[1])
                                        .is_some_and(|d| datum_remap.contains_key(d))
                        )
                    });
                    if !has_remap {
                        continue;
                    }
                    let old_ins = std::mem::take(&mut blk.instructions);
                    let mut new_ins = Vec::with_capacity(old_ins.len() + 8);
                    for mut ins in old_ins {
                        if let form::Op::Call {
                            function,
                            ref mut args,
                        } = ins.op
                            && function == disp_fn
                            && args.len() >= 2
                            && let Some(&old_d) = data_consts.get(&args[1])
                            && let Some(&(canon_kid, canon_d)) = datum_remap.get(&old_d)
                        {
                            let kid_val = form::Value(func.types.len());
                            func.types.push(form::Type::Int(form::Bits::B32));
                            new_ins.push(form::Instruction {
                                results: vec![kid_val],
                                op: form::Op::Constant(form::Constant::Int(u64::from(canon_kid))),
                                at: ins.at,
                            });
                            let blob_val = form::Value(func.types.len());
                            func.types.push(form::Type::Address);
                            new_ins.push(form::Instruction {
                                results: vec![blob_val],
                                op: form::Op::Constant(form::Constant::Data(canon_d)),
                                at: ins.at,
                            });
                            args[0] = kid_val;
                            args[1] = blob_val;
                        }
                        new_ins.push(ins);
                    }
                    blk.instructions = new_ins;
                }
            }
        }
    }
    if !lowering.errors.is_empty() {
        return Err(lowering.errors);
    }
    if !lowering.pending_graphics_blobs.is_empty() {
        for (datum_idx, mut spec) in lowering.pending_graphics_blobs {
            finalize_gpu_function(&mut spec.vertex_body, &functions);
            finalize_gpu_function(&mut spec.fragment_body, &functions);
            let spirv_blob =
                crate::target::window_runtime::encode_graphics_pipeline_blob(&spec, false)
                    .unwrap_or_default();
            let msl_blob =
                crate::target::window_runtime::encode_graphics_pipeline_blob(&spec, true)
                    .unwrap_or_default();
            let mut combined = Vec::with_capacity(8 + spirv_blob.len() + msl_blob.len());
            combined.extend_from_slice(&(spirv_blob.len() as u32).to_le_bytes());
            combined.extend_from_slice(&(msl_blob.len() as u32).to_le_bytes());
            combined.extend_from_slice(&spirv_blob);
            combined.extend_from_slice(&msl_blob);
            lowering.data[datum_idx] = form::Datum::from(combined);
        }
    }
    // A function that calls itself as the last thing it does is a loop, and one
    // that calls itself otherwise has a stack of its own, before the stacks of
    // `alloc` are passed, so that the stack is asked for as any memory is.
    // A product of floats that one sum or difference reads is fused with it
    // as the program is made, before any pass, as the rules of floats say.
    let program = form::Program {
        data: lowering.data,
        functions,
        main: usize::from(takes),
    };
    let frames = form::Frames {
        poll_any: lowering.poll_any,
        starters: lowering.starters,
        through: lowering.through.clone().unwrap_or_default(),
    };
    let floats = (program.functions.iter())
        .any(|f| f.types.iter().any(|t| matches!(t, form::Type::Float(_))));
    let before_tail: Vec<usize> = program.functions.iter().map(|f| f.blocks.len()).collect();
    let program = form::tail(if floats {
        form::fuse(&program)
    } else {
        program
    });
    for (k, uls) in unbounded_loops.iter_mut().enumerate() {
        if k < program.functions.len() && program.functions[k].blocks.len() == before_tail[k] + 1 {
            for ul in uls.iter_mut() {
                ul.header += 1;
            }
        }
    }
    let after_tail: Vec<usize> = program.functions.iter().map(|f| f.blocks.len()).collect();
    // A function that waits is a state machine, and a lambda made a frame is one
    // whether it waits or not, once the functions that call themselves have a
    // stack of their own.
    match form::suspend_frames(form::recur(program), &frames) {
        Ok(suspended) if !tasks => Ok((suspended.program, Vec::new())),
        Ok(suspended) => {
            for (k, uls) in unbounded_loops.iter_mut().enumerate() {
                if k < suspended.program.functions.len()
                    && suspended.program.functions[k].blocks.len() != after_tail[k]
                {
                    uls.clear();
                }
            }
            let roots: Vec<(usize, u64)> = (suspended.tasks.iter())
                .filter_map(|t| t.stack_at.map(|at| (t.poll, at)))
                .collect();
            Ok(form::handler::install_tasks_diagnosed(
                suspended.program,
                &roots,
                &unbounded_loops,
            ))
        }
        Err(message) => Err(vec![Error::new(Pos { line: 1, col: 1 }, message)]),
    }
}

/// A function of the program: a copy of one the source defines, or one the
/// program needs at run time, which the scalar form holds once.
#[derive(Clone, PartialEq)]
enum Body {
    ComptimeRoot,
    Copy(Instance),
    /// A GPU-device-specialized copy of a function called inside `with device(gpu)`,
    /// `std.gpu.run`, or `std.gpu.run_f16` (the `bool` indicates `f16` storage mode).
    DeviceCopy(Instance, bool),
    /// A copy of a function that carries an effect a handler answers, for the
    /// handlers it runs under.
    Under(Instance, Vec<HandlerId>),
    Runtime(Runtime),
    /// The function a lambda made a frame of becomes, by its place among the
    /// lambdas that were: it takes the names it reads and gives what it gives.
    Lambda(usize),
    /// The function that makes the frame of that lambda, which `suspend` writes.
    Starter(usize),
    /// The function that polls any frame, which `suspend` writes.
    PollAny,
    /// The function that detaches each child a value of the type holds, which
    /// the compiler writes for the type as it writes `<eq[T]>`.
    Detach(Ty, bool),
    /// The `Random` given to the type, drawn from a key at a depth of cases of
    /// enums, which the compiler writes for a type whose draw is bounded by it.
    DrawnAt(Ty),
    /// A pre-constructed scalar helper function (such as a parallel CPU loop worker).
    Prebuilt(form::Function),
}

type LayoutCache = RefCell<Map<(usize, Vec<Ty>, bool), Rc<structs_tuples_and_enums::Layout>>>;

struct Lowering<'a> {
    typed: &'a Typed<'a>,
    /// The functions, each at its place in the program, in the order they
    /// are first called.
    bodies: Vec<Body>,
    /// The place of each copy among `bodies`, so that a copy is found by
    /// its hash and not by a walk of all that are placed.
    copies: Map<Instance, usize>,
    /// The place of each GPU-device-specialized copy among `bodies`.
    device_copies: Map<(Instance, bool), usize>,
    /// Memoized enum layouts keyed by `(enum_idx, type_args)`.
    layouts: LayoutCache,
    /// The same for the copies built for the handlers they run under.
    unders: Map<(Instance, Vec<HandlerId>), usize>,
    /// The number of each handler, by where it is installed and the handlers in
    /// force there.
    handler_ids: Map<(usize, Vec<HandlerId>), HandlerId>,
    /// What each choice of handlers a copy runs under is made of.
    contexts: Map<Vec<HandlerId>, Vec<(HandlerId, Rc<HandlerDef<'a>>)>>,
    /// The lambdas that were made frames, which are each a function of its own.
    lambdas: Vec<Rc<frames::LambdaDef<'a>>>,
    /// The function that makes the frame of each, and the function it is of.
    starters: Vec<form::Starter>,
    /// The function that polls any frame, when the program polls one.
    poll_any: Option<usize>,
    /// Whether each function, by its place, polls a frame, itself or by a
    /// function it calls.
    polling: HashMap<usize, bool>,
    /// Whether the value being lowered is the one a name is defined as, which a
    /// call of `__frame` may be, and the lambda it made a frame of when it was.
    defining_frame: bool,
    /// What the call that gives the function a call calls gave, as in `chosen()(x)`,
    /// or what the struct that holds it is, as in `shop.pricing.discount(x)`.
    through_values: Option<(Ty, Vec<form::Value>)>,
    made_frame: Option<usize>,
    /// The function that detaches the children a value of each type holds, by
    /// its place among the program's functions.
    detaches: Vec<(Ty, bool, usize)>,
    /// The place of the function that draws a value of each type at a depth.
    drawn_ats: Vec<(Ty, usize)>,
    /// Whether a child that is dropped is asked to end, as it is where a task that
    /// is asked to end leaves, and not only detached.
    asking: bool,
    /// Whether a value that is dropped has the handles it holds ended, and not
    /// the children, which is so only where a task that was asked to end leaves.
    closing: bool,
    /// The types of the state of the scheduler that polls the frames, once a
    /// program polls one under a handler that holds state.
    through: Option<Vec<form::Type>>,
    /// Whether `through` was found where a scheduler is in force.
    through_scheduled: bool,
    /// What is not built yet and a program uses.
    errors: Vec<Error>,
    /// What each value at the top level that the program reads was worked out
    /// to be.
    worked: Map<Instance, top_values::Fixed>,
    /// The place of each function of the runtime, which are few: a kind of
    /// them has no hash, as it is defined where the runtime is.
    runtimes: Vec<(Runtime, usize)>,
    data: Vec<form::Datum>,
    /// Where the two tables of the text of a float are in the data, once a
    /// program asks for one.
    float_tables: Option<(usize, usize)>,
    /// The place among the data of the table that `exp` reads, once it is made.
    exp_table: Option<usize>,
    ln_table: Option<usize>,
    /// The number of the name of the file of each module, once it is asked for.
    files: Map<usize, u32>,
    /// True while building a mini-program for compile-time evaluation.
    in_comptime: bool,
    /// The baked constants produced by the most recent compile-time evaluation,
    /// tagged with `addr(expr)` so `Stmt::Define` only caches them when the
    /// initializer expression itself (and not a sub-expression) was evaluated.
    last_comptime_fixed: Option<(usize, top_values::Fixed)>,
    /// Nesting depth inside `with device(gpu)`, `std.gpu.run`, or `std.gpu.run_f16`.
    in_device: usize,
    /// Nesting depth inside `std.gpu.run_f16` (`f16` storage with `f32` accumulation).
    in_f16_device: usize,
    /// When `Some`, collects extracted GPU compute kernel specifications with source positions.
    gpu_kernels: Option<Vec<(crate::target::spirv::KernelSpec, Pos)>>,
    /// Deferred compute kernel specs whose SPIR-V/MSL blobs are encoded into
    /// `self.data[datum_idx]` once all helper functions have been lowered and
    /// can be inlined into the kernel bodies.
    pending_compute_blobs: Vec<(usize, u32, crate::target::spirv::KernelSpec, Pos)>,
    /// When `Some`, collects extracted GPU graphics pipeline specifications.
    gpu_graphics_pipelines: Option<Vec<crate::target::spirv::GraphicsPipelineSpec>>,
    /// Deferred graphics pipeline specs whose SPIR-V/MSL blobs are encoded into
    /// `self.data[datum_idx]` once all helper functions have been lowered and
    /// can be inlined into the vertex/fragment shader bodies.
    pending_graphics_blobs: Vec<(usize, crate::target::spirv::GraphicsPipelineSpec)>,
    /// Whether vector swizzles emit `Op::Swizzle` (for GPU shaders/kernels) rather
    /// than direct scalar component selection (for CPU).
    emit_swizzle_op: bool,
    /// Address of a `for` expression already captured by an enclosing reduction.
    skip_for_addr: Option<usize>,
    /// True while lowering the body of an extracted GPU compute kernel, so
    /// nested `sum(for k { ... })` / `mean(for k { ... })` contractions lower
    /// directly to scalar accumulator loops without stack frames.
    in_gpu_kernel: bool,
    /// Monotonic kernel ID counter for embedded GPU compute kernels.
    next_gpu_kernel_id: u32,
    /// Address of the specific `Expr::For` allowed to keep its output resident
    /// in device memory (`OUT_RESIDENT`) inside `std.gpu.run`.
    resident_for_addr: Option<usize>,
    /// Address of a block's final `Stmt::Expr` allowed to transfer a loop-exit
    /// conditional owner (`to_free != handle`) out of its exiting block scope.
    resident_block_ret_addr: Option<usize>,
    /// Address of the RHS expression of an immutable `Stmt::Define` inside a
    /// GPU device scope, so `std.gpu.read` only takes the borrowed-handle fast
    /// path when directly bound to an immutable name.
    gpu_read_bind_addr: Option<usize>,
    /// Resident GPU buffer handle produced by the most recent `OUT_RESIDENT`
    /// `for` expression.
    last_gpu_handle: Option<form::Value>,
    /// Whether `last_gpu_handle` stores `ElementType::F16` (2-byte half) elements.
    last_gpu_handle_is_f16: bool,
    /// Whether `last_gpu_handle` is borrowed from a persistent `std.gpu.Buffer`
    /// via `std.gpu.read` and must not be freed on block exit or `gpu.run` exit.
    last_gpu_handle_borrowed: bool,
    /// Optional explicit owner handle to free on scope exit when `last_gpu_handle`
    /// is transferred out of a block (defaults to `last_gpu_handle` when not borrowed).
    last_gpu_handle_owner: Option<form::Value>,
    /// Resident GPU buffer handles allocated inside the current `std.gpu.run`
    /// scope that should be freed on exit if not retained as the new buffer.
    gpu_run_temp_handles: Vec<form::Value>,
    /// Pre-allocated GPU workspace `(ws_handle, static_byte_offset, planned_bytes)`
    /// target for the current `OUT_WORKSPACE` intermediate `for` expression inside `std.gpu.run`.
    gpu_workspace_target: Option<(form::Value, u64, u64)>,
    /// Static byte offset inside the GPU workspace buffer for `last_gpu_handle`
    /// (0 for standalone resident buffers).
    last_gpu_offset: u64,
    /// Nesting depth inside `std.gpu.run` / `std.gpu.run_f16` body lowering,
    /// where `gpu_run_call` itself manages resident handle lifetimes.
    in_gpu_run: usize,
    /// Active GPU helper function indices currently being inlined by
    /// `in_place_gpu_helper`, guarding against direct and mutual recursion.
    inlining_gpu_helpers: HashSet<usize>,
    /// Whether large fixed-size arrays/matrices may be heap-boxed as a single
    /// `Type::Address`. Enabled only when the entry point carries `<Alloc>` so
    /// no-`<Alloc>` programs and freestanding bare-metal targets never emit
    /// hidden `System::Allocate` calls for fixed-size arrays.
    allow_boxed_arrays: bool,
    /// When `Some`, collects unhandled user-defined algebraic effects as WIT
    /// imports for `--target wasm_component`.
    component_imports: Option<ComponentImportCollector>,
    /// Unbounded `loop { ... }` metadata collected while lowering the current
    /// scalar function, drained after each function finishes.
    current_unbounded_loops: Vec<form::handler::UnboundedLoop>,
    /// Struct definitions appearing directly in WebAssembly Component WIT
    /// entrypoint signatures, which stay unboxed for canonical ABI lowering.
    component_boundary_structs: HashSet<usize>,
    /// Cached decision of whether a non-cyclic `Ty::Struct` exceeds
    /// `BOXED_STRUCT_MAX_UNBOXED` and is heap-boxed as a single `Type::Address`.
    boxed_struct_cache: RefCell<Map<Ty, bool>>,
    /// Cached scalar counts for `size(ty)` (when not inside a GPU kernel).
    size_cache: RefCell<Map<Ty, usize>>,
    /// Cached node memory layout and per-field scalar ranges for boxed structs.
    boxed_struct_layouts: RefCell<Map<Ty, Rc<BoxedStructLayout>>>,
    /// Cached static default byte templates `(datum_id, baked_fields)` in
    /// `Program::data` for boxed structs with constant default fields.
    default_templates: Map<Ty, (usize, Vec<bool>)>,
}

/// Collects unhandled user-defined effect operations encountered while lowering
/// a WebAssembly Component, mapping each `(effect_idx, fn_idx)` to a unique
/// `System::ComponentImport(id)` index.
#[derive(Default)]
struct ComponentImportCollector {
    /// `(effect_idx, fn_idx) -> import_id`
    seen: Map<(usize, usize), u32>,
    /// Ordered list of `(effect_idx, WitFunc)` entries.
    entries: Vec<(usize, crate::target::wasm_component::WitFunc)>,
}

impl<'a> Lowering<'a> {
    fn new(typed: &'a Typed<'a>, in_comptime: bool, allow_boxed_arrays: bool) -> Self {
        Lowering {
            typed,
            bodies: Vec::new(),
            copies: Map::default(),
            device_copies: Map::default(),
            layouts: RefCell::new(Map::default()),
            runtimes: Vec::new(),
            float_tables: None,
            exp_table: None,
            ln_table: None,
            data: Vec::new(),
            files: Map::default(),
            unders: Map::default(),
            handler_ids: Map::default(),
            contexts: Map::default(),
            lambdas: Vec::new(),
            starters: Vec::new(),
            poll_any: None,
            polling: HashMap::new(),
            detaches: Vec::new(),
            drawn_ats: Vec::new(),
            asking: false,
            closing: false,
            defining_frame: false,
            through_values: None,
            made_frame: None,
            through: None,
            through_scheduled: false,
            errors: Vec::new(),
            worked: Map::default(),
            in_comptime,
            last_comptime_fixed: None,
            in_device: 0,
            in_f16_device: 0,
            gpu_kernels: None,
            pending_compute_blobs: Vec::new(),
            gpu_graphics_pipelines: None,
            pending_graphics_blobs: Vec::new(),
            emit_swizzle_op: false,
            skip_for_addr: None,
            in_gpu_kernel: false,
            next_gpu_kernel_id: 0,
            resident_for_addr: None,
            resident_block_ret_addr: None,
            gpu_read_bind_addr: None,
            last_gpu_handle: None,
            last_gpu_handle_is_f16: false,
            last_gpu_handle_borrowed: false,
            last_gpu_handle_owner: None,
            gpu_run_temp_handles: Vec::new(),
            gpu_workspace_target: None,
            last_gpu_offset: 0,
            in_gpu_run: 0,
            inlining_gpu_helpers: HashSet::new(),
            allow_boxed_arrays,
            component_imports: None,
            current_unbounded_loops: Vec::new(),
            component_boundary_structs: HashSet::new(),
            boxed_struct_cache: RefCell::new(Map::default()),
            size_cache: RefCell::new(Map::default()),
            boxed_struct_layouts: RefCell::new(Map::default()),
            default_templates: Map::default(),
        }
    }
}

/// A function being lowered.
/// The remaining elements (`index + 1 .. len`) of an active `loop x in take xs`,
/// which cold exit paths (`break`, `return`, cancellation) drop or close.
#[derive(Clone)]
struct TakeRest {
    name: String,
    elem: Ty,
    ptr: form::Value,
    len: form::Value,
    room: form::Value,
    index: form::Value,
    stride: u64,
}

struct Out<'a> {
    /// The names defined so far in the function, which is the first frame,
    /// and in each function lowered in place inside it, one frame each.
    frames: Vec<Vec<Bound<'a>>>,
    /// The frame of the code being lowered.
    at: usize,
    types: Vec<form::Type>,
    blocks: Vec<form::Block>,
    /// The block being filled.
    current: usize,
    /// The `loop`s being lowered, the innermost last.
    loops: Vec<Round>,
    /// Active `loop x in xs` loops whose `Iterate::each` propagates `.stop`
    /// directly without local cleanup, so `break` jumps straight to loop exit
    /// and `return` jumps straight to the enclosing `Returns`.
    direct_each: Vec<DirectEach>,
    /// Active `loop x in take xs` loops whose remaining elements may need to
    /// be dropped or closed on `break`, `return`, or cancellation.
    take_rest: Vec<TakeRest>,
    /// The functions and lambdas being lowered, the innermost last, each
    /// with the blocks that leave it by a `return`, and the values they give.
    returns: Vec<Returns>,
    /// The calls being lowered, innermost last, by address, which say where the
    /// exit after a call that may suspend drops what the function owns.
    sites: Vec<usize>,
    /// The blocks that follow a `return`, which nothing reaches.
    dead: Vec<usize>,
    /// How many exits for a task that is asked to end have been written.
    exits: usize,
    /// The place in the source of what is being lowered, which each
    /// instruction made holds.
    place: form::Place,
    /// The number of the name of the function the code being lowered is written
    /// in, and of the name of its file's module, for the places made.
    written: u32,
    /// The handlers in force at the code being lowered, the innermost last.
    handlers: Vec<Handler<'a>>,
    /// The names that stand for the frame of a block, with the lambda each was
    /// made of: a block that assigns a name of its function gives it back when the
    /// frame is read.
    roots: Vec<(String, usize)>,
    /// The names that the function being lowered gives back after what it gives,
    /// which a `return` gives back as they are where it leaves.
    give_back: Vec<Slot>,
    /// The handlers whose operation is being lowered in place, the innermost
    /// last, which are not in force while it is: what they are made of, and
    /// where each of their frames is.
    operating: Vec<Operating<'a>>,
    /// The regions of handlers' state made in the blocks being lowered, which the
    /// block that made each gives back where it ends, the innermost last.
    regions: Vec<MadeRegion>,
    /// The names of each function lowered in place whose array is read or
    /// assigned at an index, by the number of the function's name.
    homed: HashMap<u32, HashSet<String>>,
    /// Resident GPU buffer handles (`u64`) for local array bindings inside
    /// `with device(gpu)` and `std.gpu.run`.
    gpu_handles: HashMap<String, form::Value>,
    /// Compile-time static byte offsets inside a planned GPU workspace buffer
    /// for local array bindings (absent or 0 for standalone resident buffers).
    gpu_offsets: HashMap<String, u64>,
    /// Local array bindings whose resident GPU buffer handle holds `f16` (2 bytes/elem) storage.
    gpu_f16_handles: HashSet<String>,
    /// Owned cleanup handle (`u64`, possibly conditionally zeroed) pushed to
    /// `gpu_handle_scopes` for each owned resident binding.
    gpu_handle_owners: HashMap<String, form::Value>,
    /// Cached CPU-materialized values for resident GPU bindings already
    /// downloaded in the current dominating control-flow scope.
    gpu_downloaded: HashMap<String, Vec<form::Value>>,
    /// Active loop-carried GPU-resident `mut` variables: `name -> (handle, owns_u8)`.
    loop_gpu_carried: HashMap<String, (form::Value, form::Value)>,
    /// Aliases of active `loop_gpu_carried` variables (`alias_name -> root_carried_name`)
    /// so transitive aliases and block-return escapes cannot outlive a loop mutation.
    loop_gpu_aliases: HashMap<String, String>,
    /// Stack of resident GPU buffer handles allocated in each active block
    /// scope inside `with device(gpu)` to be freed on block exit, `break`, or `return`.
    gpu_handle_scopes: Vec<Vec<form::Value>>,
    /// Pure elementwise `for` and `map` producers skipped at their definition
    /// site and fused directly into their single consumer (`for`, `map`, `sum`,
    /// or `mean`) on both CPU and `device(gpu)`.
    fused_producers: HashMap<String, FusedProducer<'a>>,
    /// Values computed for fused elementwise producers at the current element
    /// index inside a consumer loop or GPU kernel.
    fused_scalars: HashMap<String, (Ty, Vec<form::Value>)>,
    /// Direct buffer homes for captured struct/tuple field arrays inside GPU kernels.
    field_homes: HashMap<(String, Vec<String>), Home>,
    /// Deferred temporary drops scoped to each enclosing statement, so a
    /// temporary list passed to a lending call or operator stays alive until
    /// after the statement finishes using it. The optional `B8` flag guards
    /// drops for mixed-ownership `if`/`match` joins (drop only when non-zero).
    temp_drops: Vec<Vec<TempDrop>>,
    /// Propagated `B8` owned flag from a nested mixed-ownership `match`/`if`.
    last_mixed_flag: Option<form::Value>,
}

/// A deferred temporary drop: `(type, scalar_values, optional_b8_guard)`.
type TempDrop = (Ty, Vec<form::Value>, Option<form::Value>);

/// The kind of pure elementwise array producer deferred for fusion.
#[derive(Clone)]
enum FusedProducerKind<'a> {
    For(&'a crate::parser::For),
    Map {
        call: &'a crate::parser::Call,
        fn_arg: &'a crate::parser::Expr,
        arr_arg: &'a crate::parser::Expr,
    },
}

/// A pure elementwise `for` or `map` binding deferred so its computation is
/// fused directly into its single consumer (`for`, `map`, `sum`, or `mean`)
/// with zero intermediate buffer allocation.
#[derive(Clone)]
struct FusedProducer<'a> {
    kind: FusedProducerKind<'a>,
    ty: Ty,
    env: Vec<Ty>,
}

/// A handler's number: one for each place a call of an effect's name is
/// lowered, under the handlers in force there.
type HandlerId = u32;

/// A name that the functions of a handler use, and what it stands for where the
/// handler is installed.
#[derive(Clone)]
struct Captured<'a> {
    name: String,
    ty: Ty,
    /// Whether a function of the handler assigns it.
    assigned: bool,
    /// The scalars it is, when it holds a value.
    scalars: Vec<form::Type>,
    /// The function it holds, when it holds one.
    func: Option<Func<'a>>,
    /// For the region of a handler's state, how many handlers that have a region
    /// are outside the handler.
    depth: usize,
}

/// What a handler is made of: the effect it handles, the function that
/// answers each of its operations, and, for each frame of the function being
/// lowered that those functions are written in or reach, the names of it that
/// they use. A copy of a function that runs under the handler is given the
/// values of those names, and nothing else of the frames.
struct HandlerDef<'a> {
    effect: usize,
    operations: Vec<Func<'a>>,
    frames: Vec<(usize, Vec<Captured<'a>>)>,
}

/// A handler in force: its number, the effect it handles, the function that
/// answers each operation in the order the effect lists them, and how many
/// handlers were in force outside it, which are those its own functions run
/// under. `def` is made when a copy first needs it, and `frames` says where
/// each of its frames is in the function being lowered, or is empty where they
/// are the ones it was installed in.
struct Handler<'a> {
    id: HandlerId,
    effect: usize,
    operations: Vec<Func<'a>>,
    def: Option<Rc<HandlerDef<'a>>>,
    frames: Vec<usize>,
    below: usize,
}

/// The region of the state of a handler, made where the handler was installed.
struct MadeRegion {
    /// The handler it is the region of.
    handler: HandlerId,
    /// The frame of the function the handler's operations are written in, where
    /// the name of the region is bound.
    frame: usize,
    /// The SSA value produced by `RegionNew` for this region (never reassigned,
    /// even if threaded through handler-state call returns).
    address: form::Value,
    /// Whether an operation of the handler gave out memory that its state holds,
    /// which the region is then moved with and not given back.
    escapes: bool,
    /// The outermost handler whose state may keep memory that this state holds,
    /// because it was given to code that may store it there, with how many
    /// handlers that have a region are outside it. The region is then moved into
    /// that handler's region where its block ends, and lives as long as it does.
    into: Option<(HandlerId, usize)>,
}

/// The name of the hidden state that stands for the region of a handler's state,
/// the frame that the memory its operations store in the state is built in.
const REGION: &str = "<region>";

/// A handler whose operation is being lowered in place.
struct Operating<'a> {
    def: Rc<HandlerDef<'a>>,
    frames: Vec<usize>,
}

/// A name of a frame whose value a copy gives back, because a function of a
/// handler it runs under assigns it, with the scalars it is.
#[derive(Clone)]
struct Slot {
    frame: usize,
    name: String,
    types: Vec<form::Type>,
}

/// What a call of a copy takes besides its arguments, and what it gives back
/// besides its results.
struct Prepared {
    function: usize,
    /// The names the functions of its handlers use, by frame and place in it,
    /// whose values it takes after its own arguments. They are read when the
    /// call is made, since an argument may change them.
    reads: Vec<(usize, usize)>,
    /// The names it gives back after its own results.
    slots: Vec<Slot>,
    /// Whether the call may suspend the task, so that the task may be asked to
    /// end while it is in it.
    suspends: bool,
    /// Where the outermost of the handlers the copy runs under whose state has a
    /// region is among the handlers in force, when one is, since what the copy is
    /// given may be kept in that state.
    keeper: Option<usize>,
}

/// A `loop` being lowered: the names its body assigns, which each round
/// carries to the next, and the blocks that leave it, each with the values
/// of those names there. `body` is set for the block of a `loop` over a
/// value, which is lowered as the function `each` is given, and a `break` of
/// which answers `.stop`.
struct Round {
    carried: Vec<(usize, usize)>,
    leaving: Vec<(usize, Vec<form::Value>)>,
    body: bool,
    /// When set, index into `Out::direct_each` for a direct-exit `loop x in xs`.
    direct_each: Option<usize>,
    /// Depth of `Out::temp_drops` when entering this loop, so `break` only drops
    /// deferred temporaries created inside the loop.
    temp_depth: usize,
    /// Depth of `Out::gpu_handle_scopes` when entering this loop, so `break`
    /// frees resident GPU handles allocated inside the loop.
    gpu_scope_depth: usize,
}

/// A `loop` over a value whose `Iterate::each` propagates `.stop` directly
/// with no cleanup of its own: `break` jumps straight to `breaks`, and
/// `return` jumps straight to `out.returns[return_target]`.
struct DirectEach {
    loop_addr: usize,
    limits: Vec<usize>,
    breaks: Vec<Leaving>,
    return_target: usize,
    in_body: bool,
    temp_depth: usize,
    gpu_scope_depth: usize,
}

/// A function or a lambda being lowered, with the type it gives, how many
/// names each frame held that outlive it, and the blocks that leave it by a
/// `return`. `kept` is set for the block of a `loop` over a value.
struct Returns {
    gives: Ty,
    limits: Vec<usize>,
    ends: Vec<Leaving>,
    kept: Option<Kept>,
    /// The address of the `loop` whose block this is.
    of: Option<usize>,
    /// Depth of `Out::temp_drops` when entering this return target, so `return`
    /// only drops deferred temporaries created inside this function or lambda.
    temp_depth: usize,
    /// Depth of `Out::gpu_handle_scopes` when entering this return target.
    gpu_scope_depth: usize,
}

/// A block that leaves a function or a lambda early: what it gives, and the
/// values of the names that outlive it, by frame and place.
struct Leaving {
    block: usize,
    args: Vec<form::Value>,
    names: Vec<Vec<Vec<form::Value>>>,
}

/// Where the block of a `loop` over a value keeps what a `return` in it
/// gives: whether one ran, and the value, as places in the frame of the
/// function the `loop` is written in. The function gives the value once
/// `each` is over.
#[derive(Clone, Copy)]
struct Kept {
    frame: usize,
    ran: usize,
    value: usize,
}

/// What a body that is lowered to give values is: the statements of a
/// function or a lambda, or the block of a `loop` over a value.
#[derive(Clone, Copy)]
enum Code<'a> {
    Stmts(&'a [Stmt]),
    /// The block of a `loop` over a value, which gives a `Flow` unless it
    /// cannot answer `.stop` and nothing reads the `Flow`.
    Each(&'a Loop, bool),
}

/// A name being lowered: what it gives, the values it stands for, and the
/// function it holds, if it holds one.
#[derive(Clone)]
struct Bound<'a> {
    name: String,
    ty: Ty,
    values: Vec<form::Value>,
    func: Option<Func<'a>>,
    /// Where an array that is read or assigned at an index that is not known
    /// when the program is built is kept, in bytes of the function's frame. The
    /// name then stands for no values.
    home: Option<Home>,
    /// Compile-time value or initializer expression for immutable local bindings.
    comptime: Option<comptime::Binding<'a>>,
}

/// What a `loop` that builds the array of a `for` keeps of each round: the
/// bytes it writes the elements to, the type of an element, and each index
/// with its size.
type Keep<'k> = (&'k Home, &'k Ty, &'k [(&'k str, u64)]);

/// The bytes of the frame an array is kept in, laid out as the elements of a
/// list are.
#[derive(Clone)]
struct Home {
    frame: form::Value,
    /// The scalars of an element, with their places, and how many bytes an
    /// element takes.
    scalars: Vec<(form::Type, u64)>,
    stride: u64,
    size: u64,
}

/// The function a name holds.
#[derive(Clone)]
enum Func<'a> {
    /// A lambda, the frame it is written in, and the types that stand for
    /// the type parameters of the definition it is written in.
    Lambda(&'a Lambda, usize, Vec<Ty>),
    /// A copy of a function with a name.
    Named(Instance),
    /// The block of a `loop` over a value, the frame it is written in, and
    /// the types that stand for the type parameters of the definition it is
    /// written in: the function `each` is given.
    Each(&'a Loop, usize, Vec<Ty>),
}

/// The names of the statements, and of what they hold, that an array is read or
/// assigned through at an index that is not a number written out, which are
/// the ones whose array is kept in the frame.
fn indexed_names(body: &[Stmt], into: &mut HashSet<String>) {
    for stmt in body {
        match stmt {
            Stmt::Define { value, .. } | Stmt::Destructure { value, .. } => indexed_in(value, into),
            Stmt::Assign {
                name,
                fields,
                at,
                value,
                ..
            } => {
                if let Some(at) = at {
                    if fields.is_empty() && !matches!(at.1, Expr::Number { .. }) {
                        into.insert(name.clone());
                    }
                    indexed_in(&at.1, into);
                }
                indexed_in(value, into);
            }
            Stmt::Expr(value) => indexed_in(value, into),
        }
    }
}

fn indexed_in(e: &Expr, into: &mut HashSet<String>) {
    match e {
        Expr::Index { of, index, .. } => {
            if let (Expr::Name { name, .. }, false) =
                (&**of, matches!(**index, Expr::Number { .. }))
            {
                into.insert(name.clone());
            }
            indexed_in(of, into);
            indexed_in(index, into);
        }
        Expr::Call(call) => call.args.iter().for_each(|a| indexed_in(&a.value, into)),
        Expr::Field { of, .. } => indexed_in(of, into),
        Expr::Arith { left, right, .. } => {
            indexed_in(left, into);
            indexed_in(right, into);
        }
        Expr::Case {
            payload: Some(p), ..
        } => indexed_in(p, into),
        Expr::Match(m) => {
            indexed_in(&m.of, into);
            m.arms.iter().for_each(|a| indexed_names(&a.body, into));
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            items.iter().for_each(|i| indexed_in(i, into))
        }
        Expr::Slice { of, from, to, .. } => {
            indexed_in(of, into);
            for end in [from, to].into_iter().flatten() {
                indexed_in(end, into);
            }
        }
        Expr::Lambda(l) => indexed_names(&l.body, into),
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                indexed_in(&r.from, into);
                indexed_in(&r.to, into);
            }
            if let Some(o) = &l.over {
                indexed_in(&o.value, into);
            }
            indexed_names(&l.body, into);
        }
        Expr::For(f) => indexed_names(&f.round.body, into),
        Expr::Interp { parts, .. } => {
            for part in parts {
                if let Part::Expr(e) = part {
                    indexed_in(e, into);
                }
            }
        }
        Expr::Return { value: Some(v), .. } => indexed_in(v, into),
        _ => {}
    }
}

impl<'a> Out<'a> {
    fn new() -> Self {
        let mut out = Out {
            frames: vec![Vec::new()],
            at: 0,
            types: Vec::new(),
            blocks: Vec::new(),
            current: 0,
            loops: Vec::new(),
            direct_each: Vec::new(),
            take_rest: Vec::new(),
            returns: Vec::new(),
            sites: Vec::new(),
            dead: Vec::new(),
            exits: 0,
            place: form::Place::NONE,
            written: 0,
            handlers: Vec::new(),
            operating: Vec::new(),
            regions: Vec::new(),
            give_back: Vec::new(),
            roots: Vec::new(),
            homed: HashMap::new(),
            gpu_handles: HashMap::new(),
            gpu_offsets: HashMap::new(),
            gpu_f16_handles: HashSet::new(),
            gpu_handle_owners: HashMap::new(),
            gpu_downloaded: HashMap::new(),
            loop_gpu_carried: HashMap::new(),
            loop_gpu_aliases: HashMap::new(),
            gpu_handle_scopes: Vec::new(),
            fused_producers: HashMap::new(),
            fused_scalars: HashMap::new(),
            field_homes: HashMap::new(),
            temp_drops: Vec::new(),
            last_mixed_flag: None,
        };
        out.new_block();
        out
    }

    fn names(&self) -> &Vec<Bound<'a>> {
        &self.frames[self.at]
    }

    fn names_mut(&mut self) -> &mut Vec<Bound<'a>> {
        &mut self.frames[self.at]
    }

    /// The place of a name among those of the frame being lowered.
    fn find(&self, name: &str) -> Option<usize> {
        self.names().iter().rposition(|l| l.name == name)
    }

    /// Defines a name that stands for values.
    fn define(&mut self, name: &str, ty: Ty, values: Vec<form::Value>) {
        let kept = ty
            .elements()
            .is_some_and(|(_, n)| n > 0 && values.len() >= n as usize)
            && self
                .homed
                .get(&self.written)
                .is_some_and(|s| s.contains(name));
        let (values, home) = if kept {
            let (_, n) = ty.elements().expect("an array");
            let k = values.len() / n as usize;
            let kinds: Vec<form::Type> = values[..k].iter().map(|v| self.types[v.0]).collect();
            let (places, stride) = form::element(&kinds);
            let frame = self.emit(
                form::Op::Frame { bytes: n * stride },
                vec![form::Type::Address],
            )[0];
            let home = Home {
                frame,
                scalars: kinds.into_iter().zip(places).collect(),
                stride,
                size: n,
            };
            self.store_array(&home, &values);
            (Vec::new(), Some(home))
        } else {
            (values, None)
        };
        self.names_mut().push(Bound {
            name: name.to_string(),
            ty,
            values,
            func: None,
            home,
            comptime: None,
        });
    }

    /// The address `by` bytes on from `at`.
    fn moved(&mut self, at: form::Value, by: u64) -> form::Value {
        match by {
            0 => at,
            _ => {
                let by = self.int(form::Bits::B64, i128::from(by));
                self.binary(form::Binary::Add, at, by)
            }
        }
    }

    /// Writes the scalars of an array to its home.
    fn store_array(&mut self, home: &Home, values: &[form::Value]) {
        for (k, element) in values.chunks(home.scalars.len()).enumerate() {
            for (value, (ty, place)) in element.iter().zip(&home.scalars) {
                let address = self.moved(home.frame, k as u64 * home.stride + place);
                self.emit(
                    form::Op::Store {
                        ty: *ty,
                        address,
                        value: *value,
                    },
                    Vec::new(),
                );
            }
        }
    }

    /// Reads the scalars of an array from its home.
    fn load_array(&mut self, home: &Home) -> Vec<form::Value> {
        let mut all = Vec::new();
        for k in 0..home.size {
            for (ty, place) in &home.scalars {
                let address = self.moved(home.frame, k * home.stride + place);
                all.push(self.emit(form::Op::Load { ty: *ty, address }, vec![*ty])[0]);
            }
        }
        all
    }

    /// The values the name at `at` stands for. A boxed array captured by a
    /// GPU kernel stores its `Type::Address` buffer base in `values` alongside
    /// `home` (used for direct element indexing), so non-empty `values` take
    /// precedence over loading every element from `home`.
    fn read(&mut self, at: usize) -> Vec<form::Value> {
        if !self.names()[at].values.is_empty() {
            return self.names()[at].values.clone();
        }
        match self.names()[at].home.clone() {
            Some(home) => self.load_array(&home),
            None => Vec::new(),
        }
    }

    /// Makes the name at `at` stand for the values, which are written to its
    /// home when it has one.
    fn assign(&mut self, at: usize, values: Vec<form::Value>) {
        match self.names()[at].home.clone() {
            Some(home) => self.store_array(&home, &values),
            None => self.names_mut()[at].values = values,
        }
    }

    fn new_block(&mut self) -> usize {
        self.blocks.push(form::Block {
            params: Vec::new(),
            instructions: Vec::new(),
            end: form::End::Return(Vec::new()),
        });
        self.blocks.len() - 1
    }

    fn fresh(&mut self, ty: form::Type) -> form::Value {
        self.types.push(ty);
        form::Value(self.types.len() - 1)
    }

    /// Adds an instruction to the block being filled, and gives its results.
    fn emit(&mut self, op: form::Op, results: Vec<form::Type>) -> Vec<form::Value> {
        crate::work::step(1);
        let results: Vec<form::Value> = results.into_iter().map(|t| self.fresh(t)).collect();
        self.blocks[self.current]
            .instructions
            .push(form::Instruction {
                results: results.clone(),
                op,
                at: self.place,
            });
        results
    }

    fn constant(&mut self, constant: form::Constant, ty: form::Type) -> form::Value {
        self.emit(form::Op::Constant(constant), vec![ty])[0]
    }

    /// A constant integer of the size, which stands for the number, as its
    /// bits in two's complement when it is negative.
    fn int(&mut self, bits: form::Bits, number: i128) -> form::Value {
        let mask = if bits == form::Bits::B64 {
            u64::MAX
        } else {
            (1 << bits.count()) - 1
        };
        let n = number as u64 & mask;
        self.constant(form::Constant::Int(n), form::Type::Int(bits))
    }

    /// A float of the size whose bits are `n`.
    fn float(&mut self, bits: form::FloatBits, n: u64) -> form::Value {
        self.constant(form::Constant::Float(n), form::Type::Float(bits))
    }

    fn float_binary(
        &mut self,
        op: form::FloatBinary,
        a: form::Value,
        b: form::Value,
    ) -> form::Value {
        let ty = self.types[a.0];
        self.emit(form::Op::FloatBinary { op, a, b }, vec![ty])[0]
    }

    fn float_sqrt(&mut self, value: form::Value) -> form::Value {
        let ty = self.types[value.0];
        self.emit(form::Op::FloatSqrt(value), vec![ty])[0]
    }

    fn float_round(&mut self, mode: form::Rounding, value: form::Value) -> form::Value {
        let ty = self.types[value.0];
        self.emit(form::Op::FloatRound { mode, value }, vec![ty])[0]
    }

    fn float_negate(&mut self, value: form::Value) -> form::Value {
        let ty = self.types[value.0];
        self.emit(form::Op::FloatNegate(value), vec![ty])[0]
    }

    /// Whether `a` and `b` stand in the relation, as `bool`, by what floats
    /// say: a float that is not a number is none of them, but is not equal.
    fn float_compare(
        &mut self,
        op: form::FloatCompare,
        a: form::Value,
        b: form::Value,
    ) -> form::Value {
        let ty = form::Type::Int(form::Bits::B8);
        self.emit(form::Op::FloatCompare { op, a, b }, vec![ty])[0]
    }

    /// Whether the float `x` is not a number, as `x != x`.
    fn float_is_nan(&mut self, x: form::Value) -> form::Value {
        self.float_compare(form::FloatCompare::NotEqual, x, x)
    }

    /// `1 / x`, which tells `0.0` from `-0.0`, as one is an infinity and the
    /// other the negative of it.
    fn float_inverse(&mut self, x: form::Value) -> form::Value {
        let form::Type::Float(bits) = self.types[x.0] else {
            unreachable!("a float")
        };
        let one = match bits {
            form::FloatBits::F32 => 0x3f80_0000,
            form::FloatBits::F64 => 0x3ff0_0000_0000_0000,
        };
        let one = self.float(bits, one);
        self.float_binary(form::FloatBinary::Div, one, x)
    }

    /// Whether the floats `a` and `b` are the same value, as `==` says of
    /// floats: a float that is not a number equals itself, and `0.0` and
    /// `-0.0` are two values. It is worked out from `==` and `!=` of the
    /// floats alone, so that no target's choice of the bits of a float that is
    /// not a number is seen.
    fn float_equal(&mut self, a: form::Value, b: form::Value) -> form::Value {
        use form::Binary::{And, Or};
        let same = self.float_compare(form::FloatCompare::Equal, a, b);
        // Where they are equal, they are one value unless they are zeros of two
        // signs, whose inverses are two infinities.
        let (ia, ib) = (self.float_inverse(a), self.float_inverse(b));
        let inverses = self.float_compare(form::FloatCompare::Equal, ia, ib);
        let (na, nb) = (self.float_is_nan(a), self.float_is_nan(b));
        let both_nan = self.binary(And, na, nb);
        let value = self.binary(And, same, inverses);
        self.binary(Or, value, both_nan)
    }

    /// Whether the float `a` is below `b`, as `<` says of floats: `-0.0` is
    /// below `0.0`, and a float that is not a number is above every other.
    fn float_less(&mut self, a: form::Value, b: form::Value) -> form::Value {
        use form::Binary::{And, Or, Xor};
        let one = self.int(form::Bits::B8, 1);
        let below = self.float_compare(form::FloatCompare::Less, a, b);
        let same = self.float_compare(form::FloatCompare::Equal, a, b);
        let (ia, ib) = (self.float_inverse(a), self.float_inverse(b));
        let inverse_below = self.float_compare(form::FloatCompare::Less, ia, ib);
        let zeros = self.binary(And, same, inverse_below);
        let (na, nb) = (self.float_is_nan(a), self.float_is_nan(b));
        let a_number = self.binary(Xor, na, one);
        let number_before_nan = self.binary(And, a_number, nb);
        let value = self.binary(Or, below, zeros);
        self.binary(Or, value, number_before_nan)
    }

    fn float_from_int(
        &mut self,
        signed: bool,
        value: form::Value,
        to: form::FloatBits,
    ) -> form::Value {
        self.emit(
            form::Op::FloatFromInt { signed, value },
            vec![form::Type::Float(to)],
        )[0]
    }

    /// The number `op` gives of `a` and `b` with the bits that do not fit left
    /// off, and whether it did not fit, as a `bool`.
    fn overflows(
        &mut self,
        op: form::Binary,
        signed: bool,
        a: form::Value,
        b: form::Value,
    ) -> (form::Value, form::Value) {
        let ty = self.types[a.0];
        let results = self.emit(
            form::Op::Overflows { op, signed, a, b },
            vec![ty, form::Type::Int(form::Bits::B8)],
        );
        (results[0], results[1])
    }

    fn binary(&mut self, op: form::Binary, a: form::Value, b: form::Value) -> form::Value {
        let ty = self.types[a.0];
        self.emit(
            form::Op::Binary {
                op,
                a,
                b,
                secret: false,
            },
            vec![ty],
        )[0]
    }

    fn secret_binary(&mut self, op: form::Binary, a: form::Value, b: form::Value) -> form::Value {
        let ty = self.types[a.0];
        self.emit(
            form::Op::Binary {
                op,
                a,
                b,
                secret: true,
            },
            vec![ty],
        )[0]
    }

    /// Whether `a` and `b` stand in the relation, as a `bool`: 1 if they do
    /// and 0 if they do not, which are the numbers of its cases.
    fn compare(&mut self, op: form::Compare, a: form::Value, b: form::Value) -> form::Value {
        let ty = form::Type::Int(form::Bits::B8);
        self.emit(
            form::Op::Compare {
                op,
                a,
                b,
                secret: false,
            },
            vec![ty],
        )[0]
    }

    fn secret_compare(&mut self, op: form::Compare, a: form::Value, b: form::Value) -> form::Value {
        let ty = form::Type::Int(form::Bits::B8);
        self.emit(
            form::Op::Compare {
                op,
                a,
                b,
                secret: true,
            },
            vec![ty],
        )[0]
    }

    fn widen(&mut self, signed: bool, value: form::Value) -> form::Value {
        let ty = form::Type::Int(form::Bits::B64);
        self.emit(form::Op::Widen { signed, value }, vec![ty])[0]
    }

    /// The value with the size `to`, which stands for the same number when
    /// it fits, read as signed or as unsigned, and keeps the low bits when
    /// it does not. It is the value itself when the size is the same.
    fn resize(&mut self, signed: bool, value: form::Value, to: form::Bits) -> form::Value {
        let form::Type::Int(from) = self.types[value.0] else {
            unreachable!("a whole number")
        };
        match to.count().cmp(&from.count()) {
            std::cmp::Ordering::Less => self.narrow(value, to),
            std::cmp::Ordering::Equal => value,
            std::cmp::Ordering::Greater => {
                let ty = form::Type::Int(to);
                self.emit(form::Op::Widen { signed, value }, vec![ty])[0]
            }
        }
    }

    fn narrow(&mut self, value: form::Value, to: form::Bits) -> form::Value {
        self.emit(form::Op::Narrow(value), vec![form::Type::Int(to)])[0]
    }

    fn choose(
        &mut self,
        on: form::Value,
        then: form::Value,
        otherwise: form::Value,
    ) -> form::Value {
        let ty = self.types[then.0];
        let op = form::Op::Choose {
            on,
            then,
            otherwise,
            secret: false,
        };
        self.emit(op, vec![ty])[0]
    }

    fn secret_choose(
        &mut self,
        on: form::Value,
        then: form::Value,
        otherwise: form::Value,
    ) -> form::Value {
        let ty = self.types[then.0];
        let op = form::Op::Choose {
            on,
            then,
            otherwise,
            secret: true,
        };
        self.emit(op, vec![ty])[0]
    }

    /// The value that fills a place nothing reads.
    fn zero(&mut self, ty: form::Type) -> form::Value {
        match ty {
            form::Type::Address => self.constant(form::Constant::Null, ty),
            form::Type::Int(_) => self.constant(form::Constant::Int(0), ty),
            form::Type::Float(_) => self.constant(form::Constant::Float(0), ty),
            form::Type::Vector(_) => self.constant(form::Constant::vector(0), ty),
        }
    }

    /// New parameters of the first block, for a function's parameter.
    fn params(&mut self, types: &[form::Type]) -> Vec<form::Value> {
        let values: Vec<form::Value> = types.iter().map(|t| self.fresh(*t)).collect();
        self.blocks[0].params.extend(values.iter().copied());
        values
    }

    /// Ends the block being filled by choosing between new blocks, one for
    /// each case of the integer `on`, and gives them.
    fn switch(&mut self, on: form::Value, cases: usize) -> Vec<usize> {
        let blocks: Vec<usize> = (0..cases).map(|_| self.new_block()).collect();
        let jumps = blocks
            .iter()
            .map(|&block| form::Jump {
                block,
                args: Vec::new(),
            })
            .collect();
        self.blocks[self.current].end = form::End::Switch { on, jumps };
        blocks
    }

    /// Ends the block being filled by choosing between blocks that are made,
    /// the one at the place of the integer `on`.
    fn switch_to(&mut self, on: form::Value, blocks: Vec<usize>) {
        let jumps = blocks
            .into_iter()
            .map(|block| form::Jump {
                block,
                args: Vec::new(),
            })
            .collect();
        self.blocks[self.current].end = form::End::Switch { on, jumps };
    }

    /// Makes a block where the blocks that end each of `ends`, which give it
    /// values, meet, and gives its parameters. It is then the block being
    /// filled.
    fn join(
        &mut self,
        types: &[form::Type],
        ends: Vec<(usize, Vec<form::Value>)>,
    ) -> Vec<form::Value> {
        let join = self.new_block();
        let params: Vec<form::Value> = types.iter().map(|t| self.fresh(*t)).collect();
        self.blocks[join].params = params.clone();
        for (block, args) in ends {
            self.blocks[block].end = form::End::Jump(form::Jump { block: join, args });
        }
        self.current = join;
        params
    }
}

impl<'a> Lowering<'a> {
    /// The types of the scalars a value of the type is lowered to: an
    /// address and a length for each text, those of each part for a struct
    /// and each element for a tuple, for an enum the number of its case and
    /// its places, and none for a function, whose calls are lowered in
    /// place.
    fn scalars(&self, ty: &Ty) -> Vec<form::Type> {
        let mut all = Vec::new();
        self.scalars_into(ty, &mut |t| all.push(t));
        all
    }

    /// Gives each scalar of the type to `put`, in order.
    fn scalars_into(&self, ty: &Ty, put: &mut dyn FnMut(form::Type)) {
        if self.boxed(ty) {
            put(form::Type::Address);
            return;
        }
        self.unboxed_into(ty, put);
    }

    /// Gives each scalar of the type to `put`, in order, as a value of it
    /// that is not kept in a node is lowered to.
    fn unboxed_into(&self, ty: &Ty, put: &mut dyn FnMut(form::Type)) {
        self.unboxed_into_mode(ty, false, put);
    }

    /// Gives each scalar of `ty` to `put`, keeping fixed-size arrays/matrices
    /// unboxed when `in_secret` is true so `Secret[[N]T]` never heap-allocates.
    fn unboxed_into_mode(&self, ty: &Ty, in_secret: bool, put: &mut dyn FnMut(form::Type)) {
        let defs = self.typed.defs;
        if defs.is_proof_ty(ty) {
            return;
        }
        let recurse = |t: &Ty, put: &mut dyn FnMut(form::Type)| {
            if in_secret {
                if self.is_cyclic_boxed(t) {
                    put(form::Type::Address);
                } else {
                    self.unboxed_into_mode(t, true, put);
                }
            } else {
                self.scalars_into(t, put);
            }
        };
        match ty {
            Ty::Text | Ty::Slice(_) => {
                put(form::Type::Address);
                put(form::Type::Int(form::Bits::B64));
            }
            Ty::List(_) => {
                put(form::Type::Address);
                put(form::Type::Int(form::Bits::B64));
                put(form::Type::Int(form::Bits::B64));
            }
            // A range of more than 64 bits is two words, the low one first.
            Ty::Int(t) if t.wide() => {
                put(form::Type::Int(form::Bits::B64));
                put(form::Type::Int(form::Bits::B64));
            }
            Ty::Int(t) => put(form::Type::Int(bits_of(*t))),
            Ty::Float(f) => put(form::Type::Float(float_bits(*f))),
            Ty::Unit(inner, _) => recurse(inner, put),
            Ty::Struct(s, args) => {
                let secret_field = in_secret || defs.secret == Some(*s);
                for f in &defs.fields[*s] {
                    let ft = f.subst(args);
                    if secret_field {
                        if self.is_cyclic_boxed(&ft) {
                            put(form::Type::Address);
                        } else {
                            self.unboxed_into_mode(&ft, true, put);
                        }
                    } else {
                        self.scalars_into(&ft, put);
                    }
                }
            }
            Ty::Tuple(items) => {
                for t in items {
                    recurse(t, put);
                }
            }
            Ty::Array(..) | Ty::Matrix(..) => {
                if !in_secret && self.is_boxed_array(ty) {
                    put(form::Type::Address);
                } else {
                    let (item, n) = ty.elements().expect("an array");
                    for _ in 0..n {
                        recurse(item, put);
                    }
                }
            }
            Ty::DynArray(..) => {
                put(form::Type::Address);
            }
            Ty::Enum(e, args) => {
                put(form::Type::Int(form::Bits::B8));
                for &place in &self.layout_mode(*e, args, in_secret).places {
                    put(place);
                }
            }
            Ty::Param(_)
            | Ty::Fn(_)
            | Ty::Named(_)
            | Ty::Nothing
            | Ty::Proof
            | Ty::Unknown
            | Ty::Flex(_) => {}
        }
    }

    /// Maximum element count kept unboxed as individual SSA scalars for
    /// matrices and float arrays.
    pub(super) const BOXED_TENSOR_MAX_UNBOXED: u64 = 16;

    /// Maximum element count kept unboxed as individual SSA scalars for 1D
    /// non-float arrays (so zero-alloc crypto like SHA-256 `[64]u32` and
    /// `[128]Byte` stays on the stack with no allocator calls).
    pub(super) const BOXED_ARRAY_MAX_UNBOXED: u64 = 128;

    /// Maximum scalar count kept unboxed as individual SSA values for a
    /// non-cyclic struct when `allow_boxed_arrays` is enabled. Larger structs
    /// (such as `std.style.VariantStyle` and `Style`) that do not hold boxed
    /// arrays are kept in a region node addressed by a single `Type::Address`.
    pub(super) const BOXED_STRUCT_MAX_UNBOXED: usize = 128;

    /// Whether `ty` is a large fixed-size array or matrix represented as a
    /// single `Type::Address` pointer in the scalar form.
    pub(super) fn is_boxed_array(&self, ty: &Ty) -> bool {
        if !self.allow_boxed_arrays {
            return false;
        }
        let Some((elem, n)) = ty.elements() else {
            return false;
        };
        let threshold = match ty {
            Ty::Matrix(..) => Self::BOXED_TENSOR_MAX_UNBOXED,
            Ty::Array(..) if matches!(elem, Ty::Float(_)) => Self::BOXED_TENSOR_MAX_UNBOXED,
            _ => Self::BOXED_ARRAY_MAX_UNBOXED,
        };
        n > threshold && !self.contains_secret(elem) && self.size(elem) > 0
    }

    /// Whether `ty` contains any boxed fixed-size array or matrix (ignoring
    /// large-struct boxing). Used to keep structs that wrap boxed arrays
    /// unboxed so loop carry-rings and GPU buffer tracking see each array
    /// pointer directly.
    pub(super) fn contains_boxed_array_only(&self, ty: &Ty) -> bool {
        self.contains_boxed_array_only_inner(ty, &mut Vec::new())
    }

    fn contains_boxed_array_only_inner(&self, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
        if self.is_boxed_array(ty) {
            return true;
        }
        if self.is_cyclic_boxed(ty) {
            return false;
        }
        let defs = self.typed.defs;
        match ty {
            Ty::Array(..) | Ty::Matrix(..) => ty
                .elements()
                .is_some_and(|(elem, n)| n > 0 && self.contains_boxed_array_only_inner(elem, seen)),
            Ty::Tuple(items) => items
                .iter()
                .any(|item| self.contains_boxed_array_only_inner(item, seen)),
            Ty::Struct(s, _) if defs.secret == Some(*s) => false,
            Ty::Struct(s, args) => {
                if seen.contains(ty) {
                    return false;
                }
                seen.push(ty.clone());
                let found = defs.fields[*s]
                    .iter()
                    .any(|f| self.contains_boxed_array_only_inner(&f.subst(args), seen));
                seen.pop();
                found
            }
            Ty::Enum(e, args) => {
                if seen.contains(ty) {
                    return false;
                }
                seen.push(ty.clone());
                let found = defs.cases[*e]
                    .iter()
                    .flatten()
                    .any(|c| self.contains_boxed_array_only_inner(&c.subst(args), seen));
                seen.pop();
                found
            }
            _ => false,
        }
    }

    /// Whether `ty` is or contains `std.secret.Secret`.
    pub(super) fn contains_secret(&self, ty: &Ty) -> bool {
        self.contains_secret_inner(ty, &mut Vec::new())
    }

    fn contains_secret_inner(&self, ty: &Ty, seen_enums: &mut Vec<usize>) -> bool {
        let defs = self.typed.defs;
        match ty {
            Ty::Struct(s, _) if defs.secret == Some(*s) => true,
            Ty::Struct(s, args) => defs.fields[*s]
                .iter()
                .any(|f| self.contains_secret_inner(&f.subst(args), seen_enums)),
            Ty::Enum(e, args) => {
                if seen_enums.contains(e) {
                    return false;
                }
                seen_enums.push(*e);
                let found = defs.cases[*e]
                    .iter()
                    .flatten()
                    .any(|c| self.contains_secret_inner(&c.subst(args), seen_enums));
                seen_enums.pop();
                found
            }
            Ty::Tuple(items) | Ty::Array(items, _) | Ty::Matrix(items, _) => items
                .iter()
                .any(|t| self.contains_secret_inner(t, seen_enums)),
            _ => false,
        }
    }

    /// Whether `ty` contains any boxed fixed-size array, matrix, or large
    /// boxed struct that must be unboxed when wrapped in `Secret[...]` (and
    /// re-boxed on `reveal`).
    fn contains_boxed_array(&self, ty: &Ty) -> bool {
        self.contains_boxed_array_inner(ty, &mut Vec::new())
    }

    fn contains_boxed_array_inner(&self, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
        if self.is_boxed_array(ty) || self.is_large_boxed_struct(ty) {
            return true;
        }
        if self.is_cyclic_boxed(ty) {
            return false;
        }
        let defs = self.typed.defs;
        match ty {
            Ty::Array(..) | Ty::Matrix(..) => ty
                .elements()
                .is_some_and(|(elem, n)| n > 0 && self.contains_boxed_array_inner(elem, seen)),
            Ty::Tuple(items) => items
                .iter()
                .any(|item| self.contains_boxed_array_inner(item, seen)),
            Ty::Struct(s, _) if defs.secret == Some(*s) => false,
            Ty::Struct(s, args) => {
                if seen.contains(ty) {
                    return false;
                }
                seen.push(ty.clone());
                let found = defs.fields[*s]
                    .iter()
                    .any(|f| self.contains_boxed_array_inner(&f.subst(args), seen));
                seen.pop();
                found
            }
            Ty::Enum(e, args) => {
                if seen.contains(ty) {
                    return false;
                }
                seen.push(ty.clone());
                let found = defs.cases[*e]
                    .iter()
                    .flatten()
                    .any(|c| self.contains_boxed_array_inner(&c.subst(args), seen));
                seen.pop();
                found
            }
            _ => false,
        }
    }

    /// The scalar types `ty` lowers to when kept unboxed inside `Secret[...]`.
    pub(super) fn unboxed_secret_scalars(&self, ty: &Ty) -> Vec<form::Type> {
        let mut all = Vec::new();
        if self.is_cyclic_boxed(ty) {
            all.push(form::Type::Address);
        } else {
            self.unboxed_into_mode(ty, true, &mut |t| all.push(t));
        }
        all
    }

    /// How many scalars `ty` lowers to when kept unboxed inside `Secret[...]`.
    pub(super) fn unboxed_secret_size(&self, ty: &Ty) -> usize {
        let mut n = 0;
        if self.is_cyclic_boxed(ty) {
            1
        } else {
            self.unboxed_into_mode(ty, true, &mut |_| n += 1);
            n
        }
    }

    /// Loads any boxed arrays or large boxed structs inside `values` (of type
    /// `ty`) into unboxed scalars so `Secret[ty]` never keeps secret data on
    /// the heap.
    pub(super) fn unbox_for_secret(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: Vec<form::Value>,
    ) -> Vec<form::Value> {
        let defs = self.typed.defs;
        match ty {
            Ty::Array(..) | Ty::Matrix(..) if self.is_boxed_array(ty) => {
                let (elem, n) = ty.elements().expect("array");
                let kinds = self.scalars(elem);
                let (places, stride) = form::element(&kinds);
                let layout: Vec<(form::Type, u64)> = kinds.into_iter().zip(places).collect();
                let ptr = values[0];
                let mut unboxed = Vec::new();
                for i in 0..n {
                    let addr = out.moved(ptr, i * stride);
                    let elem_vals = self.load(out, addr, &layout);
                    unboxed.extend(self.unbox_for_secret(out, elem, elem_vals));
                }
                unboxed
            }
            Ty::Array(..) | Ty::Matrix(..) => {
                let (elem, n) = ty.elements().expect("array");
                let step = self.size(elem);
                let mut unboxed = Vec::new();
                for i in 0..(n as usize) {
                    let slice = values[i * step..(i + 1) * step].to_vec();
                    unboxed.extend(self.unbox_for_secret(out, elem, slice));
                }
                unboxed
            }
            Ty::Tuple(items) => {
                let mut at = 0;
                let mut unboxed = Vec::new();
                for item in items {
                    let n = self.size(item);
                    unboxed.extend(self.unbox_for_secret(out, item, values[at..at + n].to_vec()));
                    at += n;
                }
                unboxed
            }
            Ty::Struct(s, args) if defs.secret != Some(*s) && !defs.boxed[*s] => {
                let values = self.open(out, ty, &values);
                let mut at = 0;
                let mut unboxed = Vec::new();
                for f in &defs.fields[*s] {
                    let ft = f.subst(args);
                    let n = self.size(&ft);
                    unboxed.extend(self.unbox_for_secret(out, &ft, values[at..at + n].to_vec()));
                    at += n;
                }
                unboxed
            }
            Ty::Enum(e, args) if !self.boxed(ty) => {
                let normal_layout = self.layout(*e, args);
                let secret_layout = self.layout_mode(*e, args, true);
                let needs_convert = normal_layout.places != secret_layout.places
                    || defs.cases[*e]
                        .iter()
                        .flatten()
                        .any(|c| self.contains_boxed_array(&c.subst(args)));
                if !needs_convert {
                    return values;
                }
                let tag = values[0];
                let held = &values[1..];
                let mut out_types = Vec::with_capacity(1 + secret_layout.places.len());
                out_types.push(form::Type::Int(form::Bits::B8));
                out_types.extend_from_slice(&secret_layout.places);
                let arms = out.switch(tag, defs.cases[*e].len());
                let mut ends = Vec::with_capacity(arms.len());
                for (k, arm_blk) in arms.into_iter().enumerate() {
                    out.current = arm_blk;
                    let mut places: Vec<form::Value> =
                        secret_layout.places.iter().map(|&t| out.zero(t)).collect();
                    if let Some(payload) = &defs.cases[*e][k] {
                        let sub = payload.subst(args);
                        let normal_vals: Vec<form::Value> =
                            normal_layout.cases[k].iter().map(|&p| held[p]).collect();
                        let unboxed_vals = self.unbox_for_secret(out, &sub, normal_vals);
                        for (&p, v) in secret_layout.cases[k].iter().zip(unboxed_vals) {
                            places[p] = v;
                        }
                    }
                    let mut arm_res = Vec::with_capacity(1 + places.len());
                    arm_res.push(tag);
                    arm_res.extend(places);
                    ends.push((out.current, arm_res));
                }
                out.join(&out_types, ends)
            }
            _ => values,
        }
    }

    /// Boxes any arrays or large structs inside unboxed `values` (from
    /// `Secret[ty]`) back into `ty`'s normal representation (e.g. for `reveal`).
    pub(super) fn box_from_secret(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: Vec<form::Value>,
    ) -> Vec<form::Value> {
        let defs = self.typed.defs;
        match ty {
            Ty::Array(..) | Ty::Matrix(..) if self.is_boxed_array(ty) => {
                let (elem, n) = ty.elements().expect("array");
                let unboxed_step = self.unboxed_secret_size(elem);
                let (ptr, layout, stride) = self.alloc_boxed_array(out, elem, n);
                for i in 0..(n as usize) {
                    let slice = values[i * unboxed_step..(i + 1) * unboxed_step].to_vec();
                    let boxed_elem = self.box_from_secret(out, elem, slice);
                    let addr = out.moved(ptr, i as u64 * stride);
                    for (val, (sty, place)) in boxed_elem.into_iter().zip(&layout) {
                        let to = out.moved(addr, *place);
                        out.emit(
                            form::Op::Store {
                                ty: *sty,
                                address: to,
                                value: val,
                            },
                            Vec::new(),
                        );
                    }
                }
                vec![ptr]
            }
            Ty::Array(..) | Ty::Matrix(..) => {
                let (elem, n) = ty.elements().expect("array");
                let step = self.unboxed_secret_size(elem);
                let mut boxed = Vec::new();
                for i in 0..(n as usize) {
                    let slice = values[i * step..(i + 1) * step].to_vec();
                    boxed.extend(self.box_from_secret(out, elem, slice));
                }
                boxed
            }
            Ty::Tuple(items) => {
                let mut at = 0;
                let mut boxed = Vec::new();
                for item in items {
                    let n = self.unboxed_secret_size(item);
                    boxed.extend(self.box_from_secret(out, item, values[at..at + n].to_vec()));
                    at += n;
                }
                boxed
            }
            Ty::Struct(s, args) if defs.secret != Some(*s) && !defs.boxed[*s] => {
                let mut at = 0;
                let mut boxed = Vec::new();
                for f in &defs.fields[*s] {
                    let ft = f.subst(args);
                    let n = self.unboxed_secret_size(&ft);
                    boxed.extend(self.box_from_secret(out, &ft, values[at..at + n].to_vec()));
                    at += n;
                }
                self.close(out, ty, boxed)
            }
            Ty::Enum(e, args) if !self.boxed(ty) => {
                let normal_layout = self.layout(*e, args);
                let secret_layout = self.layout_mode(*e, args, true);
                let needs_convert = normal_layout.places != secret_layout.places
                    || defs.cases[*e]
                        .iter()
                        .flatten()
                        .any(|c| self.contains_boxed_array(&c.subst(args)));
                if !needs_convert {
                    return values;
                }
                let tag = values[0];
                let held = &values[1..];
                let mut out_types = Vec::with_capacity(1 + normal_layout.places.len());
                out_types.push(form::Type::Int(form::Bits::B8));
                out_types.extend_from_slice(&normal_layout.places);
                let arms = out.switch(tag, defs.cases[*e].len());
                let mut ends = Vec::with_capacity(arms.len());
                for (k, arm_blk) in arms.into_iter().enumerate() {
                    out.current = arm_blk;
                    let mut places: Vec<form::Value> =
                        normal_layout.places.iter().map(|&t| out.zero(t)).collect();
                    if let Some(payload) = &defs.cases[*e][k] {
                        let sub = payload.subst(args);
                        let secret_vals: Vec<form::Value> =
                            secret_layout.cases[k].iter().map(|&p| held[p]).collect();
                        let boxed_vals = self.box_from_secret(out, &sub, secret_vals);
                        for (&p, v) in normal_layout.cases[k].iter().zip(boxed_vals) {
                            places[p] = v;
                        }
                    }
                    let mut arm_res = Vec::with_capacity(1 + places.len());
                    arm_res.push(tag);
                    arm_res.extend(places);
                    ends.push((out.current, arm_res));
                }
                out.join(&out_types, ends)
            }
            _ => values,
        }
    }

    /// Allocates region memory for a boxed array of `n` elements of type `elem`
    /// and returns `(ptr, element_scalars_with_offsets, stride)`.
    pub(super) fn alloc_boxed_array(
        &self,
        out: &mut Out<'a>,
        elem: &Ty,
        n: u64,
    ) -> (form::Value, Vec<(form::Type, u64)>, u64) {
        let kinds = self.scalars(elem);
        let (places, stride) = form::element(&kinds);
        let bytes = out.int(form::Bits::B64, i128::from((n * stride).max(1)));
        let ptr = out.emit(
            form::Op::System {
                call: form::System::Allocate,
                args: vec![bytes],
            },
            vec![form::Type::Address],
        )[0];
        (ptr, kinds.into_iter().zip(places).collect(), stride)
    }

    /// Zero-extends an integer scalar value to `B64` if narrower than 64 bits.
    pub(super) fn dyn_to_b64(&self, out: &mut Out<'a>, val: form::Value) -> form::Value {
        match out.types[val.0] {
            form::Type::Int(form::Bits::B64) => val,
            form::Type::Int(_) => out.emit(
                form::Op::Widen {
                    value: val,
                    signed: false,
                },
                vec![form::Type::Int(form::Bits::B64)],
            )[0],
            _ => val,
        }
    }

    /// Evaluates a `DynDim` to a `B64` integer scalar in the current function.
    pub(super) fn dyn_dim_value(&mut self, out: &mut Out<'a>, dim: &DynDim) -> form::Value {
        match dim {
            DynDim::Const(n) => out.int(form::Bits::B64, i128::from(*n)),
            DynDim::Var(name) => {
                let mut parts = name.split('.');
                let root = parts.next().expect("non-empty dim name");
                let at = out.find(root).expect("runtime dimension binding in scope");
                let mut cur_ty = out.names()[at].ty.clone();
                let mut cur_vals = out.names()[at].values.clone();
                for field in parts {
                    let opened = self.open(out, &cur_ty, &cur_vals);
                    let Ty::Struct(s, args) = cur_ty else {
                        unreachable!("checked struct field dimension `{name}`")
                    };
                    let defs = self.typed.defs;
                    let mut offset = 0;
                    let mut found = None;
                    for (f, ft) in defs.file.structs[s].fields.iter().zip(&defs.fields[s]) {
                        let ft = ft.subst(&args);
                        let sz = self.size(&ft);
                        if f.name == field {
                            found = Some((ft, opened[offset..offset + sz].to_vec()));
                            break;
                        }
                        offset += sz;
                    }
                    let (next_ty, next_vals) =
                        found.expect("checked struct field in runtime dimension path");
                    cur_ty = next_ty;
                    cur_vals = next_vals;
                }
                self.dyn_to_b64(out, cur_vals[0])
            }
        }
    }

    /// Coerces an unboxed static `Ty::Array` / `Ty::Matrix` value into a
    /// region-allocated `Address` pointer when stored into a `Ty::DynArray`
    /// field or target.
    pub(super) fn coerce_to_dyn_array(
        &mut self,
        out: &mut Out<'a>,
        arg_ty: &Ty,
        vals: Vec<form::Value>,
        target_ty: &Ty,
    ) -> Vec<form::Value> {
        if !matches!(target_ty, Ty::DynArray(..)) {
            return vals;
        }
        if matches!(arg_ty, Ty::DynArray(..)) || self.is_boxed_array(arg_ty) {
            return vals;
        }
        let Some((elem, n)) = arg_ty.elements() else {
            return vals;
        };
        let (ptr, layout, stride) = self.alloc_boxed_array(out, elem, n);
        if n > 0 {
            self.store_subarray(out, ptr, (&layout, stride), n, (arg_ty, &vals));
        }
        vec![ptr]
    }

    /// Computes the total element count (product of all dimensions) of a
    /// `Ty::DynArray` as a `B64` integer scalar.
    pub(super) fn dyn_total_elems(&mut self, out: &mut Out<'a>, dims: &[DynDim]) -> form::Value {
        let mut iter = dims.iter();
        let Some(first) = iter.next() else {
            return out.int(form::Bits::B64, 1);
        };
        let mut total = self.dyn_dim_value(out, first);
        for d in iter {
            let v = self.dyn_dim_value(out, d);
            total = out.binary(form::Binary::Mul, total, v);
        }
        total
    }

    /// Allocates region memory for a runtime-dimensioned array of `dims`
    /// elements of type `elem`, returning `(ptr, total_elems, scalars, stride)`.
    pub(super) fn alloc_dyn_array(
        &mut self,
        out: &mut Out<'a>,
        elem: &Ty,
        dims: &[DynDim],
    ) -> (form::Value, form::Value, Vec<(form::Type, u64)>, u64) {
        let kinds = self.scalars(elem);
        let (places, stride) = form::element(&kinds);
        let total = self.dyn_total_elems(out, dims);
        let stride_val = out.int(form::Bits::B64, i128::from(stride));
        let bytes = out.binary(form::Binary::Mul, total, stride_val);
        // Add 8 bytes so a 0-element runtime array never requests 0 bytes.
        let pad = out.int(form::Bits::B64, 8);
        let alloc_bytes = out.binary(form::Binary::Add, bytes, pad);
        let ptr = out.emit(
            form::Op::System {
                call: form::System::Allocate,
                args: vec![alloc_bytes],
            },
            vec![form::Type::Address],
        )[0];
        (ptr, total, kinds.into_iter().zip(places).collect(), stride)
    }

    /// Computes the byte address of `ptr[index]` for a `Ty::DynArray` with
    /// element byte stride `stride` and dimensions `dims` in row-major order.
    pub(super) fn dyn_element_address(
        &mut self,
        out: &mut Out<'a>,
        ptr: form::Value,
        stride: u64,
        dims: &[DynDim],
        index: &'a Expr,
        env: &[Ty],
    ) -> form::Value {
        let at: Vec<&'a Expr> = match index {
            Expr::Tuple { items, .. } => items.iter().collect(),
            one => vec![one],
        };
        let mut flat = {
            let (_, vals) = self.expr(out, at[0], env);
            self.dyn_to_b64(out, vals[0])
        };
        for (k, e) in at.iter().enumerate().skip(1) {
            let d = self.dyn_dim_value(out, &dims[k]);
            let (_, vals) = self.expr(out, e, env);
            let idx = self.dyn_to_b64(out, vals[0]);
            let scaled = out.binary(form::Binary::Mul, flat, d);
            flat = out.binary(form::Binary::Add, scaled, idx);
        }
        for d in &dims[at.len()..] {
            let dv = self.dyn_dim_value(out, d);
            flat = out.binary(form::Binary::Mul, flat, dv);
        }
        let stride_val = out.int(form::Bits::B64, i128::from(stride));
        let offset = out.binary(form::Binary::Mul, flat, stride_val);
        out.binary(form::Binary::Add, ptr, offset)
    }

    /// How many scalars a value of the type is lowered to.
    fn size(&self, ty: &Ty) -> usize {
        if !self.in_gpu_kernel
            && let Some(&cached) = self.size_cache.borrow().get(ty)
        {
            return cached;
        }
        let mut n = 0;
        self.scalars_into(ty, &mut |_| n += 1);
        if !self.in_gpu_kernel {
            self.size_cache.borrow_mut().insert(ty.clone(), n);
        }
        n
    }

    /// The place of a copy in the program, which it takes if it has none.
    fn place(&mut self, body: Body) -> usize {
        let body = if self.in_device > 0 && !self.in_gpu_kernel && !self.in_comptime {
            match body {
                Body::Copy(instance) => Body::DeviceCopy(instance, self.in_f16_device > 0),
                other => other,
            }
        } else {
            body
        };
        let found = match &body {
            Body::Copy(instance) => self.copies.get(instance).copied(),
            Body::DeviceCopy(instance, f16_mode) => self
                .device_copies
                .get(&(instance.clone(), *f16_mode))
                .copied(),
            Body::Under(instance, ids) => {
                self.unders.get(&(instance.clone(), ids.clone())).copied()
            }
            Body::Runtime(kind) => (self.runtimes.iter())
                .find(|(k, _)| k == kind)
                .map(|&(_, at)| at),
            Body::PollAny => self.poll_any,
            Body::Detach(ty, asked) => (self.detaches.iter())
                .find(|(t, a, _)| t == ty && a == asked)
                .map(|&(_, _, at)| at),
            Body::DrawnAt(ty) => (self.drawn_ats.iter())
                .find(|(t, _)| t == ty)
                .map(|&(_, at)| at),
            Body::ComptimeRoot | Body::Lambda(_) | Body::Starter(_) | Body::Prebuilt(_) => None,
        };
        found.unwrap_or_else(|| self.add(body))
    }

    /// Puts a body at the end of the program's functions.
    fn add(&mut self, body: Body) -> usize {
        let at = self.bodies.len();
        match &body {
            Body::Copy(instance) => {
                self.copies.insert(instance.clone(), at);
            }
            Body::DeviceCopy(instance, f16_mode) => {
                self.device_copies.insert((instance.clone(), *f16_mode), at);
            }
            Body::Under(instance, ids) => {
                self.unders.insert((instance.clone(), ids.clone()), at);
            }
            Body::Runtime(kind) => self.runtimes.push((kind.clone(), at)),
            Body::PollAny => self.poll_any = Some(at),
            Body::Detach(ty, asked) => self.detaches.push((ty.clone(), *asked, at)),
            Body::DrawnAt(ty) => self.drawn_ats.push((ty.clone(), at)),
            Body::ComptimeRoot | Body::Lambda(_) | Body::Starter(_) | Body::Prebuilt(_) => {}
        }
        self.bodies.push(body);
        at
    }

    /// Calls the function of the runtime, which gives the values it gives.
    fn call_runtime(
        &mut self,
        out: &mut Out<'a>,
        kind: Runtime,
        args: Vec<form::Value>,
        results: Vec<form::Type>,
    ) -> Vec<form::Value> {
        let function = self.place(Body::Runtime(kind));
        out.emit(form::Op::Call { function, args }, results)
    }

    /// What a given implementation is, as the map of an executable names it.
    fn given_name(&self, k: usize, fi: usize) -> &'static str {
        let defs = self.typed.defs;
        if k == defs.bounded {
            ["min_value", "max_value"][fi]
        } else if k == defs.function {
            ["function_name", "function_about", "function_call"][fi]
        } else if defs.serialize == Some(k) {
            "serialize"
        } else if defs.deserialize == Some(k) {
            "deserialize"
        } else if defs.describe == Some(k) {
            "describe"
        } else if defs.from_text == Some(k) {
            "from_text"
        } else if k == defs.convert() {
            "convert"
        } else if k == defs.fmt {
            "fmt"
        } else if k == defs.repr {
            "repr"
        } else if k == defs.ord() {
            "ord"
        } else if k == defs.hash() {
            "hash"
        } else {
            "eq"
        }
    }

    /// `true` or `false`.
    fn truth(&self, out: &mut Out<'a>, value: bool) -> form::Value {
        let defs = self.typed.defs;
        let name = if value { "true" } else { "false" };
        let case = defs.case_of(defs.boolean, name).expect("a case");
        out.constant(
            form::Constant::Int(case as u64),
            form::Type::Int(form::Bits::B8),
        )
    }

    /// The values of the names that outlive a body, `limits` of each frame.
    fn names_now(&self, out: &Out<'a>, limits: &[usize]) -> Vec<Vec<Vec<form::Value>>> {
        (limits.iter().enumerate())
            .map(|(f, &n)| {
                out.frames[f][..n]
                    .iter()
                    .map(|b| b.values.clone())
                    .collect()
            })
            .collect()
    }

    /// Whether no part of a value of the type is a child.
    fn holds_none(&self, ty: &Ty) -> bool {
        !self.holds_child(ty, &mut Vec::new())
    }

    fn holds_child(&self, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
        let defs = self.typed.defs;
        let parts: Vec<Ty> = match ty {
            Ty::List(_) => return true,
            Ty::Struct(s, _)
                if Some(*s) == defs.task
                    || Some(*s) == defs.gpu_buffer
                    || Some(*s) == defs.gpu_half_buffer
                    || Some(*s) == defs.gpu_mesh =>
            {
                return true;
            }
            Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
            Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
                .map(|t| t.subst(args))
                .collect(),
            Ty::Tuple(items) | Ty::Array(items, _) | Ty::Matrix(items, _) | Ty::Slice(items) => {
                items.clone()
            }
            _ => return false,
        };
        // A type that holds itself holds a child where its other parts do.
        if seen.contains(ty) {
            return false;
        }
        seen.push(ty.clone());
        let any = parts.iter().any(|t| self.holds_child(t, seen));
        seen.pop();
        any
    }

    /// Whether a value of the type holds a handle of `net`, or a file of `fs`.
    fn holds_handle(&self, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
        let defs = self.typed.defs;
        let parts: Vec<Ty> = match ty {
            Ty::Struct(s, _) if defs.handles.iter().any(|(h, _)| h == s) => return true,
            Ty::Struct(s, _) if defs.files.iter().any(|(h, _)| h == s) => return true,
            Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
            Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
                .map(|t| t.subst(args))
                .collect(),
            Ty::Tuple(items)
            | Ty::Array(items, _)
            | Ty::Matrix(items, _)
            | Ty::List(items)
            | Ty::Slice(items) => items.clone(),
            _ => return false,
        };
        if seen.contains(ty) {
            return false;
        }
        seen.push(ty.clone());
        let any = parts.iter().any(|t| self.holds_handle(t, seen));
        seen.pop();
        any
    }

    /// Ends each handle of `Net`, and each file of `Fs`, that a value holds, through
    /// the handler in force, where a task that was asked to end leaves.
    fn close_value(&mut self, out: &mut Out<'a>, ty: &Ty, values: &[form::Value]) {
        let defs = self.typed.defs;
        let values = &self.open(out, ty, values)[..];
        if !self.holds_handle(ty, &mut Vec::new()) {
            return;
        }
        let parts: Vec<Ty> = match ty {
            Ty::Struct(s, _) if let Some((_, end)) = defs.handles.iter().find(|(h, _)| h == s) => {
                self.end_handle(out, "Net", end, ty, values);
                return;
            }
            Ty::Struct(s, _) if let Some((_, end)) = defs.files.iter().find(|(h, _)| h == s) => {
                self.end_handle(out, "Fs", end, ty, values);
                return;
            }
            Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
            Ty::Tuple(items) => items.clone(),
            Ty::Array(..) | Ty::Matrix(..) => {
                let (item, n) = ty.elements().expect("an array");
                if self.is_boxed_array(ty) {
                    let len = out.int(form::Bits::B64, i128::from(n));
                    self.close_elements(out, item, &[values[0], len]);
                    return;
                }
                vec![item.clone(); n as usize]
            }
            Ty::List(of) | Ty::Slice(of) => {
                self.close_elements(out, &of[0], values);
                return;
            }
            Ty::Enum(e, args) => {
                let layout = self.layout(*e, args);
                let holds: Vec<Option<Ty>> = (defs.cases[*e].iter())
                    .map(|t| t.as_ref().map(|t| t.subst(args)))
                    .collect();
                let on = out.switch(values[0], holds.len());
                let mut ends = Vec::new();
                for (k, held) in holds.iter().enumerate() {
                    out.current = on[k];
                    if let Some(held) = held {
                        let payload: Vec<form::Value> =
                            layout.cases[k].iter().map(|&p| values[1 + p]).collect();
                        self.close_value(out, held, &payload);
                    }
                    ends.push((out.current, Vec::new()));
                }
                out.join(&[], ends);
                return;
            }
            _ => return,
        };
        let mut at = 0;
        for part in &parts {
            let size = self.size(part);
            self.close_value(out, part, &values[at..at + size]);
            at += size;
        }
    }

    /// Drops what the checker found dropped at the site.
    fn drop_at(&mut self, out: &mut Out<'a>, site: Site) {
        let Some(items) = self.typed.drops.at.get(&site) else {
            return;
        };
        for item in items {
            if let Some(rest) = out.take_rest.iter().find(|r| r.name == item.name).cloned() {
                let handles = self.asking && self.holds_handle(&rest.elem, &mut Vec::new());
                if !self.holds_none(&rest.elem) || handles {
                    let one = out.int(form::Bits::B64, 1);
                    let next = out.binary(form::Binary::Add, rest.index, one);
                    let remaining = out.binary(form::Binary::Sub, rest.len, next);
                    let stride = out.int(form::Bits::B64, i128::from(rest.stride));
                    let offset = out.binary(form::Binary::Mul, next, stride);
                    let start = out.binary(form::Binary::Add, rest.ptr, offset);
                    let slice_ty = Ty::Slice(vec![rest.elem]);
                    let values = vec![start, remaining];
                    self.drop_value(out, &slice_ty, &values);
                    if handles {
                        self.closing = true;
                        self.close_value(out, &slice_ty, &values);
                        self.closing = false;
                    }
                }
                self.free_list_buffer(out, rest.ptr, rest.room, rest.stride);
                continue;
            }
            let Some(at) = out.find(&item.name) else {
                continue;
            };
            let bound = &out.names()[at];
            let handles = self.asking && self.holds_handle(&bound.ty, &mut Vec::new());
            if bound.home.is_some() || (self.holds_none(&bound.ty) && !handles) {
                continue;
            }
            let (ty, values) = (bound.ty.clone(), bound.values.clone());
            let Some((ty, values)) = self.part_values(out, &ty, &values, &item.part) else {
                continue;
            };
            self.drop_except(out, &ty, &values, &item.except);
            if handles {
                self.closing = true;
                self.drop_except(out, &ty, &values, &item.except);
                self.closing = false;
            }
        }
    }

    /// The type and the values of the part of a value of the type that the
    /// fields name, read from the node of each part on the way that is kept in
    /// one.
    fn part_values(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: &[form::Value],
        fields: &[String],
    ) -> Option<(Ty, Vec<form::Value>)> {
        let (mut ty, mut values) = (ty.clone(), values.to_vec());
        for field in fields {
            let opened = self.open(out, &ty, &values);
            let (start, size, part) = self.part_of(&ty, std::slice::from_ref(field))?;
            values = opened[start..start + size].to_vec();
            ty = part;
        }
        Some((ty, values))
    }

    /// Where the part of a value of the type that the fields name is among its
    /// scalars, how many there are, and its type.
    fn part_of(&self, ty: &Ty, fields: &[String]) -> Option<(usize, usize, Ty)> {
        let defs = self.typed.defs;
        let (mut ty, mut start) = (ty.clone(), 0);
        for field in fields {
            let parts: Vec<(String, Ty)> = match &ty {
                Ty::Struct(s, args) => (defs.file.structs[*s].fields.iter())
                    .zip(&defs.fields[*s])
                    .map(|(f, t)| (f.name.clone(), t.subst(args)))
                    .collect(),
                Ty::Tuple(items) => (items.iter().enumerate())
                    .map(|(k, t)| (k.to_string(), t.clone()))
                    .collect(),
                _ => return None,
            };
            let mut found = None;
            for (name, t) in parts {
                if name == *field {
                    found = Some(t);
                    break;
                }
                start += self.size(&t);
            }
            ty = found?;
        }
        let size = self.size(&ty);
        Some((start, size, ty))
    }

    /// Detaches each child a value holds but for the fields in `except`, which
    /// were handed on.
    fn drop_except(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: &[form::Value],
        except: &[Vec<String>],
    ) {
        if except.is_empty() {
            self.drop_value(out, ty, values);
            return;
        }
        if except.iter().any(Vec::is_empty) {
            return;
        }
        let values = &self.open(out, ty, values)[..];
        let defs = self.typed.defs;
        if matches!(
            ty,
            Ty::Struct(s, _) if Some(*s) == defs.gpu_buffer || Some(*s) == defs.gpu_half_buffer
        ) && !except
            .iter()
            .any(|e| e.first().map(String::as_str) == Some("handle"))
            && let Some(&handle) = values.first()
        {
            self.free_gpu_buffer_handle(out, handle);
        }
        if matches!(ty, Ty::Struct(s, _) if Some(*s) == defs.gpu_mesh)
            && !except
                .iter()
                .any(|e| e.first().map(String::as_str) == Some("id"))
            && let Some(&mesh_id) = values.first()
        {
            self.free_window_mesh_handle(out, mesh_id);
        }
        let parts: Vec<(String, Ty)> = match ty {
            Ty::Struct(s, args) => (defs.file.structs[*s].fields.iter())
                .zip(&defs.fields[*s])
                .map(|(f, t)| (f.name.clone(), t.subst(args)))
                .collect(),
            Ty::Tuple(items) => (items.iter().enumerate())
                .map(|(k, t)| (k.to_string(), t.clone()))
                .collect(),
            _ => return,
        };
        let mut at = 0;
        for (name, part) in parts {
            let size = self.size(&part);
            let inside: Vec<Vec<String>> = (except.iter())
                .filter(|e| e[0] == name)
                .map(|e| e[1..].to_vec())
                .collect();
            let held = values[at..at + size].to_vec();
            self.drop_except(out, &part, &held, &inside);
            at += size;
        }
    }

    /// Frees a persistent GPU buffer handle when non-zero (CPU fallback handles
    /// are `0` and skipped without calling into the GPU runtime).
    fn free_gpu_buffer_handle(&mut self, out: &mut Out<'a>, handle: form::Value) {
        let zero = out.int(form::Bits::B64, 0);
        let is_zero = out.compare(form::Compare::Equal, handle, zero);
        let arms = out.switch(is_zero, 2);
        let (free_block, skip_block) = (arms[0], arms[1]);
        out.current = free_block;
        let _ = self.call_runtime(out, runtime::Runtime::GpuFree, vec![handle], Vec::new());
        let free_end = out.current;
        out.current = skip_block;
        let skip_end = out.current;
        out.join(&[], vec![(free_end, Vec::new()), (skip_end, Vec::new())]);
    }

    /// Frees a host-uploaded GPU mesh handle when non-zero (headless/offscreen
    /// handles are `0` and skipped without touching the window runtime).
    fn free_window_mesh_handle(&mut self, out: &mut Out<'a>, mesh_id: form::Value) {
        let zero = out.int(form::Bits::B64, 0);
        let is_zero = out.compare(form::Compare::Equal, mesh_id, zero);
        let arms = out.switch(is_zero, 2);
        let (free_block, skip_block) = (arms[0], arms[1]);
        out.current = free_block;
        let _ = self.call_runtime(
            out,
            runtime::Runtime::WindowFreeMesh,
            vec![mesh_id],
            Vec::new(),
        );
        let free_end = out.current;
        out.current = skip_block;
        let skip_end = out.current;
        out.join(&[], vec![(free_end, Vec::new()), (skip_end, Vec::new())]);
    }

    /// Detaches each child a value holds, as it is dropped, with the function
    /// the compiler writes for its type.
    fn drop_value(&mut self, out: &mut Out<'a>, ty: &Ty, values: &[form::Value]) {
        if self.closing {
            self.close_value(out, ty, values);
            return;
        }
        if self.holds_none(ty) {
            return;
        }
        let defs = self.typed.defs;
        if let Ty::Struct(s, args) = ty
            && (Some(*s) == defs.gpu_buffer || Some(*s) == defs.gpu_half_buffer)
            && defs.fields[*s]
                .get(1)
                .map(|t| t.subst(args))
                .is_none_or(|inner| self.holds_none(&inner))
        {
            let opened = self.open(out, ty, values);
            if let Some(&handle) = opened.first() {
                self.free_gpu_buffer_handle(out, handle);
            }
            return;
        }
        if let Ty::Struct(s, _) = ty
            && Some(*s) == defs.gpu_mesh
        {
            let opened = self.open(out, ty, values);
            if let Some(&mesh_id) = opened.first() {
                self.free_window_mesh_handle(out, mesh_id);
            }
            return;
        }
        let function = self.place(Body::Detach(ty.clone(), self.asking));
        let outer = std::mem::replace(&mut out.place, form::Place::of("<drop>"));
        out.emit(
            form::Op::Call {
                function,
                args: values.to_vec(),
            },
            Vec::new(),
        );
        out.place = outer;
    }

    /// The function that detaches each child that a value of the type holds,
    /// which takes its scalars. It follows the type as deep as it goes, by the
    /// function it calls for each part, which a type that holds itself calls
    /// for its own.
    fn detach_function(&mut self, ty: &Ty, asked: bool) -> form::Function {
        let before = std::mem::replace(&mut self.asking, asked);
        let mut out = Out::new();
        let values = out.params(&self.scalars(ty));
        self.detach_parts(&mut out, ty, &values);
        self.asking = before;
        out.blocks[out.current].end = form::End::Return(Vec::new());
        form::Function {
            types: out.types,
            results: Vec::new(),
            blocks: out.blocks,
            cold: true,
            name: "<drop>".to_string(),
        }
    }

    fn detach_parts(&mut self, out: &mut Out<'a>, ty: &Ty, values: &[form::Value]) {
        let defs = self.typed.defs;
        let values = &self.open(out, ty, values)[..];
        let parts: Vec<Ty> = match ty {
            Ty::Struct(s, _) if Some(*s) == defs.task => {
                self.detach(out, values[0]);
                return;
            }
            Ty::Struct(s, args)
                if Some(*s) == defs.gpu_buffer || Some(*s) == defs.gpu_half_buffer =>
            {
                if let Some(&handle) = values.first() {
                    self.free_gpu_buffer_handle(out, handle);
                }
                if let Some(inner_ty) = defs.fields[*s].get(1).map(|t| t.subst(args))
                    && !self.holds_none(&inner_ty)
                {
                    self.call_detach(out, &inner_ty, &values[1..]);
                }
                return;
            }
            Ty::Struct(s, _) if Some(*s) == defs.gpu_mesh => {
                if let Some(&mesh_id) = values.first() {
                    self.free_window_mesh_handle(out, mesh_id);
                }
                return;
            }
            Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
            Ty::Tuple(items) => items.clone(),
            Ty::Array(..) | Ty::Matrix(..) => {
                let (item, n) = ty.elements().expect("an array");
                if self.is_boxed_array(ty) {
                    let len = out.int(form::Bits::B64, i128::from(n));
                    self.detach_elements(out, item, &[values[0], len]);
                    return;
                }
                vec![item.clone(); n as usize]
            }
            Ty::List(of) => {
                self.detach_elements(out, &of[0], values);
                let (_, stride) = form::element(&self.scalars(&of[0]));
                self.free_list_buffer(out, values[0], values[2], stride);
                return;
            }
            Ty::Slice(of) => {
                self.detach_elements(out, &of[0], values);
                return;
            }
            Ty::Enum(e, args) => {
                let layout = self.layout(*e, args);
                let holds: Vec<Option<Ty>> = (defs.cases[*e].iter())
                    .map(|t| t.as_ref().map(|t| t.subst(args)))
                    .collect();
                let on = out.switch(values[0], holds.len());
                let mut ends = Vec::new();
                for (k, held) in holds.iter().enumerate() {
                    out.current = on[k];
                    if let Some(held) = held.as_ref().filter(|t| !self.holds_none(t)) {
                        let payload: Vec<form::Value> =
                            layout.cases[k].iter().map(|&p| values[1 + p]).collect();
                        self.call_detach(out, held, &payload);
                    }
                    ends.push((out.current, Vec::new()));
                }
                out.join(&[], ends);
                return;
            }
            _ => return,
        };
        let mut at = 0;
        for part in &parts {
            let size = self.size(part);
            self.call_detach(out, part, &values[at..at + size]);
            at += size;
        }
    }

    /// Calls the function that detaches the children of a part, if it holds
    /// any.
    fn call_detach(&mut self, out: &mut Out<'a>, ty: &Ty, values: &[form::Value]) {
        if self.holds_none(ty) {
            return;
        }
        if matches!(ty, Ty::Struct(s, _) if Some(*s) == self.typed.defs.task) {
            self.detach(out, values[0]);
            return;
        }
        self.drop_value(out, ty, values);
    }

    /// Frees a `List`'s backing buffer via `OwnedFree` when `stride > 0` and
    /// `room != 0` (skipping empty lists, zero-stride lists, and static top-level
    /// lists whose `room == 0`).
    pub(super) fn free_list_buffer(
        &mut self,
        out: &mut Out<'a>,
        ptr: form::Value,
        room: form::Value,
        stride: u64,
    ) {
        if stride == 0 {
            return;
        }
        let zero = out.int(form::Bits::B64, 0);
        let empty = out.compare(form::Compare::Equal, room, zero);
        let arms = out.switch(empty, 2);
        let (free_block, skip_block) = (arms[0], arms[1]);
        out.current = free_block;
        out.emit(
            form::Op::System {
                call: form::System::OwnedFree,
                args: vec![ptr],
            },
            Vec::new(),
        );
        let free_end = out.current;
        out.current = skip_block;
        let skip_end = out.current;
        out.join(&[], vec![(free_end, Vec::new()), (skip_end, Vec::new())]);
    }

    /// Drops a deferred temporary value, guarded by `owned_flag != 0` when
    /// `owned_flag` is `Some`.
    pub(super) fn drop_temp_entry(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: &[form::Value],
        owned_flag: Option<form::Value>,
    ) {
        if let Some(cond) = owned_flag {
            let arms = out.switch(cond, 2);
            let (skip_block, drop_block) = (arms[0], arms[1]);
            out.current = drop_block;
            self.drop_value(out, ty, values);
            let drop_end = out.current;
            out.current = skip_block;
            let skip_end = out.current;
            out.join(&[], vec![(skip_end, Vec::new()), (drop_end, Vec::new())]);
        } else {
            self.drop_value(out, ty, values);
        }
    }

    /// Drops a list of deferred temporary values in reverse order of creation.
    fn drain_temps(&mut self, out: &mut Out<'a>, temps: Vec<TempDrop>) {
        for (ty, values, cond) in temps.into_iter().rev() {
            self.drop_temp_entry(out, &ty, &values, cond);
        }
    }

    /// Drops active deferred temporaries from `from_depth` upward (on early exit
    /// via `return` or `break`) without popping the outer scopes so sibling
    /// control-flow paths and enclosing statements still see their own scopes.
    pub(super) fn drop_active_temps(&mut self, out: &mut Out<'a>, from_depth: usize) {
        let all: Vec<TempDrop> = out
            .temp_drops
            .get(from_depth..)
            .unwrap_or_default()
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev().cloned())
            .collect();
        for (ty, values, cond) in all {
            self.drop_temp_entry(out, &ty, &values, cond);
        }
    }

    /// Frees active resident GPU buffer handles from `from_depth` upward (on
    /// early exit via `return` or `break`) without popping the outer scopes so
    /// sibling control-flow paths still see their own scopes.
    pub(super) fn free_active_gpu_handles(&mut self, out: &mut Out<'a>, from_depth: usize) {
        let handles: Vec<form::Value> = out
            .gpu_handle_scopes
            .get(from_depth..)
            .unwrap_or_default()
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev().copied())
            .collect();
        for h in handles {
            let _ = self.call_runtime(out, runtime::Runtime::GpuFree, vec![h], Vec::new());
        }
    }

    /// Detaches the children of each element of a list or a slice, whose
    /// address and size are the first two of `values`.
    fn detach_elements(&mut self, out: &mut Out<'a>, element: &Ty, values: &[form::Value]) {
        if self.holds_none(element) {
            return;
        }
        let word = form::Type::Int(form::Bits::B64);
        let scalars = self.scalars(element);
        let (places, stride) = form::element(&scalars);
        let places: Vec<(form::Type, u64)> = scalars.into_iter().zip(places).collect();
        let stride = out.int(form::Bits::B64, i128::from(stride));
        let zero = out.int(form::Bits::B64, 0);
        let header = out.new_block();
        let i = out.fresh(word);
        out.blocks[header].params = vec![i];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![zero],
        });
        out.current = header;
        let more = out.compare(form::Compare::LessU, i, values[1]);
        let arms = out.switch(more, 2);
        let done = arms[0];
        out.current = arms[1];
        let offset = out.binary(form::Binary::Mul, i, stride);
        let at = out.binary(form::Binary::Add, values[0], offset);
        let held = self.load(out, at, &places);
        self.call_detach(out, element, &held);
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, i, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next],
        });
        out.current = done;
    }

    /// Ends the handles of each element of a list or a slice, whose address and
    /// size are the first two of `values`, one element after another.
    fn close_elements(&mut self, out: &mut Out<'a>, element: &Ty, values: &[form::Value]) {
        if !self.holds_handle(element, &mut Vec::new()) {
            return;
        }
        let word = form::Type::Int(form::Bits::B64);
        let scalars = self.scalars(element);
        let (places, stride) = form::element(&scalars);
        let places: Vec<(form::Type, u64)> = scalars.into_iter().zip(places).collect();
        let stride = out.int(form::Bits::B64, i128::from(stride));
        let zero = out.int(form::Bits::B64, 0);
        let header = out.new_block();
        let i = out.fresh(word);
        out.blocks[header].params = vec![i];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![zero],
        });
        out.current = header;
        let more = out.compare(form::Compare::LessU, i, values[1]);
        let arms = out.switch(more, 2);
        let done = arms[0];
        out.current = arms[1];
        let offset = out.binary(form::Binary::Mul, i, stride);
        let at = out.binary(form::Binary::Add, values[0], offset);
        let held = self.load(out, at, &places);
        self.close_value(out, element, &held);
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, i, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next],
        });
        out.current = done;
    }

    /// Marks the child with the number `number` as detached, in the word of its
    /// frame that its scheduler keeps its state in, so that the scheduler gives
    /// its frame and its stack back to the pool once it has ended, or at once if
    /// it has. It is `__set_word(number, 1, __word(number, 1) | 8)`.
    fn detach(&mut self, out: &mut Out<'a>, number: form::Value) {
        let word = form::Type::Int(form::Bits::B64);
        let slot = out.emit(form::Op::Frame { bytes: 8 }, vec![form::Type::Address])[0];
        out.emit(
            form::Op::Store {
                ty: word,
                address: slot,
                value: number,
            },
            Vec::new(),
        );
        let frame = out.emit(
            form::Op::Load {
                ty: form::Type::Address,
                address: slot,
            },
            vec![form::Type::Address],
        )[0];
        let by = out.int(form::Bits::B64, form::SCHEDULER_AT as i128 + 8);
        let address = out.binary(form::Binary::Add, frame, by);
        let state = out.emit(form::Op::Load { ty: word, address }, vec![word])[0];
        let mark = out.int(
            form::Bits::B64,
            if self.asking {
                8 | form::CANCEL as i128
            } else {
                8
            },
        );
        let marked = out.binary(form::Binary::Or, state, mark);
        out.emit(
            form::Op::Store {
                ty: word,
                address,
                value: marked,
            },
            Vec::new(),
        );
    }

    /// Says that what the assignment of `name` gives is kept in the region of the
    /// state of the handler whose operation is being lowered, where `name` is a
    /// name of that state that holds memory.
    fn keep_in_region(&mut self, out: &mut Out<'a>, name: &str, kept: &[form::Value]) {
        let Some((region, depth)) = self.region_for(out, name) else {
            return;
        };
        let mut args = vec![region, out.int(form::Bits::B64, depth as i128)];
        args.extend(kept.iter().copied());
        out.emit(
            form::Op::System {
                call: form::System::RegionKeep,
                args,
            },
            Vec::new(),
        );
    }

    /// Defers freeing a replaced loop-carried GPU handle until the current
    /// loop-body block exits, keeping any intra-iteration aliases valid.
    fn defer_loop_carried_gpu_free(
        &mut self,
        out: &mut Out<'a>,
        prev_h: form::Value,
        prev_owns: form::Value,
    ) {
        let zero64 = out.int(form::Bits::B64, 0);
        let free_prev = out.choose(prev_owns, prev_h, zero64);
        if let Some(scope) = out.gpu_handle_scopes.last_mut() {
            scope.push(free_prev);
        } else {
            let _ = self.call_runtime(out, runtime::Runtime::GpuFree, vec![free_prev], Vec::new());
        }
    }

    /// Updates a `loop_gpu_carried` variable after a whole-variable assignment
    /// (either GPU-resident `Some((h, borrowed))` or CPU fallback `None`).
    #[allow(clippy::too_many_arguments)]
    fn update_loop_carried_gpu_var(
        &mut self,
        out: &mut Out<'a>,
        name: String,
        prev_h: form::Value,
        prev_owns: form::Value,
        new_gpu: Option<(form::Value, bool)>,
        fallback_ty: &Ty,
        fallback_vals: &[form::Value],
    ) {
        if let Some((h, borrowed)) = new_gpu {
            if prev_h == h {
                out.loop_gpu_carried.insert(name.clone(), (h, prev_owns));
            } else {
                self.defer_loop_carried_gpu_free(out, prev_h, prev_owns);
                let next_owns = if borrowed {
                    out.int(form::Bits::B8, 0)
                } else {
                    out.int(form::Bits::B8, 1)
                };
                out.loop_gpu_carried.insert(name.clone(), (h, next_owns));
            }
            out.gpu_handle_owners.remove(name.as_str());
        } else {
            let uploaded = self.upload_gpu_values(out, fallback_ty, fallback_vals);
            self.defer_loop_carried_gpu_free(out, prev_h, prev_owns);
            let next_owns = out.int(form::Bits::B8, 1);
            out.gpu_handles.insert(name.clone(), uploaded);
            out.gpu_f16_handles.remove(name.as_str());
            out.gpu_handle_owners.remove(name.as_str());
            out.loop_gpu_carried.insert(name, (uploaded, next_owns));
        }
    }

    /// Lowers the statements of a block, and gives the values of the last
    /// if it is an expression.
    fn block(&mut self, out: &mut Out<'a>, stmts: &'a [Stmt], env: &[Ty]) -> Vec<form::Value> {
        let regions = out.regions.len();
        let track_gpu_scope = self.in_device > 0
            && self.in_gpu_run == 0
            && self.in_f16_device == 0
            && !self.in_gpu_kernel
            && !self.in_comptime;
        let track_fusion_scope = self.in_gpu_run == 0
            && self.in_f16_device == 0
            && !self.in_gpu_kernel
            && !self.in_comptime;
        let saved_fused = if track_fusion_scope && !out.fused_producers.is_empty() {
            Some(out.fused_producers.clone())
        } else {
            None
        };
        let mut inserted_fused = false;
        let saved_gpu_scope = if track_gpu_scope {
            let saved_handles = out.gpu_handles.clone();
            let saved_f16 = out.gpu_f16_handles.clone();
            let saved_owners = out.gpu_handle_owners.clone();
            let saved_aliases = out.loop_gpu_aliases.clone();
            out.gpu_handle_scopes.push(Vec::new());
            Some((saved_handles, saved_f16, saved_owners, saved_aliases))
        } else {
            None
        };
        let saved_gpu_downloaded =
            if track_gpu_scope || !out.gpu_handles.is_empty() || !out.gpu_downloaded.is_empty() {
                Some(out.gpu_downloaded.clone())
            } else {
                None
            };
        let saved_fused_scalars = if !out.fused_scalars.is_empty() {
            Some(out.fused_scalars.clone())
        } else {
            None
        };
        let mut local_mut_names: HashSet<&'a str> = HashSet::new();
        let block_ret_resident = if track_gpu_scope {
            self.resident_for_addr.take()
        } else {
            None
        };
        let mut result = Vec::new();
        for (stmt_idx, stmt) in stmts.iter().enumerate() {
            if !self.typed.proved_tests.is_empty()
                && is_proved_test_stmt(stmt, &self.typed.proved_tests)
            {
                continue;
            }
            let outer = out.place;
            out.place = self.place_of(
                out,
                match stmt {
                    Stmt::Define { pos, .. } | Stmt::Assign { pos, .. } => *pos,
                    Stmt::Destructure { pattern, .. } => pattern.pos(),
                    Stmt::Expr(value) => value.pos(),
                },
            );
            out.temp_drops.push(Vec::new());
            result = match stmt {
                Stmt::Define {
                    name,
                    pos,
                    var,
                    value,
                    ..
                } => {
                    // Elementwise array fusion (buffers.md): when an immutable
                    // `for` or `map` binding has a single elementwise consumer
                    // (`for`, `map`, `sum`, or `mean`) later in this block,
                    // defer its evaluation and fuse it directly into the
                    // consumer with zero intermediate buffer allocation.
                    let rest = &stmts[stmt_idx + 1..];
                    let key = super::ownership::discard_slot(name, *pos, *var);
                    let existing = out.find(&key);
                    if track_fusion_scope
                        && !*var
                        && existing.is_none()
                        && self.resident_for_addr.is_none()
                        && let Some(prod) = self.can_fuse_producer(out, name, value, rest, env)
                    {
                        inserted_fused = true;
                        out.fused_producers.insert(name.clone(), prod);
                        out.gpu_handles.remove(name.as_str());
                        out.gpu_f16_handles.remove(name.as_str());
                        out.loop_gpu_aliases.remove(name.as_str());
                        let temps = out.temp_drops.pop().unwrap_or_default();
                        self.drain_temps(out, temps);
                        out.place = outer;
                        result = Vec::new();
                        continue;
                    }
                    // A name stands for the values it is bound to, so a
                    // binding needs no instruction of its own. A block runs
                    // its statements once each, in order, so an assignment
                    // makes the name stand for the new values from then
                    // on, and a name bound to the old ones keeps them.
                    self.defining_frame =
                        matches!(value, Expr::Call(c) if crate::check::frames::is_frame_call(c));
                    let written = value;
                    self.last_comptime_fixed = None;
                    self.last_gpu_handle = None;
                    self.last_gpu_handle_is_f16 = false;
                    self.last_gpu_handle_borrowed = false;
                    self.last_gpu_handle_owner = None;
                    let for_match_return = matches!(
                        rest,
                        [Stmt::Expr(ret_e @ Expr::Name { name: ret_n, .. })]
                            if ret_n == name && block_ret_resident == Some(addr(ret_e))
                    );
                    let rhs_carried_root = match value {
                        Expr::Name { name: src, .. } if out.gpu_handles.contains_key(src) => {
                            if out.loop_gpu_carried.contains_key(src) {
                                Some(src.clone())
                            } else {
                                out.loop_gpu_aliases.get(src).cloned()
                            }
                        }
                        _ => None,
                    };
                    let rhs_is_resident_name = matches!(
                        value,
                        Expr::Name { name: src, .. }
                            if out.gpu_handles.contains_key(src)
                                && match rhs_carried_root.as_deref() {
                                    Some(root) => {
                                        !*var
                                            && existing.is_none()
                                            && !for_match_return
                                            && !self.stmts_mutate_var(root, rest, env)
                                    }
                                    None => true,
                                }
                    );
                    let loop_carried_prev = if existing.is_some() && !*var {
                        out.loop_gpu_carried.get(name.as_str()).copied()
                    } else {
                        None
                    };
                    let set_block_resident = track_gpu_scope
                        && self.resident_for_addr.is_none()
                        && !self.typed.widened.contains_key(&addr(value))
                        && !self.typed.wrapped.contains_key(&addr(value))
                        && !self.typed.dyn_coerced.contains_key(&addr(value))
                        && (self.expr_supports_gpu_resident(value, env) || rhs_is_resident_name)
                        && (for_match_return
                            || loop_carried_prev.is_some()
                            || if existing.is_some() {
                                local_mut_names.contains(name.as_str())
                                    && self.should_keep_mut_gpu_resident(name, rest, env)
                            } else if *var {
                                self.should_keep_mut_gpu_resident(name, rest, env)
                            } else {
                                self.should_keep_gpu_resident(name, rest, env)
                            });
                    let prev_resident = self.resident_for_addr;
                    if set_block_resident {
                        self.resident_for_addr = Some(addr(value));
                    }
                    let prev_gpu_read_bind = self.gpu_read_bind_addr;
                    self.gpu_read_bind_addr = if self.in_device > 0 && !*var && existing.is_none() {
                        Some(addr(value))
                    } else {
                        None
                    };
                    let (ty, value) = self.expr(out, value, env);
                    self.gpu_read_bind_addr = prev_gpu_read_bind;
                    if set_block_resident {
                        self.resident_for_addr = prev_resident;
                    }
                    let comptime_fixed = self.last_comptime_fixed.take();
                    let gpu_handle = self.last_gpu_handle.take();
                    let gpu_offset = std::mem::take(&mut self.last_gpu_offset);
                    let gpu_handle_is_f16 = std::mem::take(&mut self.last_gpu_handle_is_f16);
                    let gpu_handle_borrowed = std::mem::take(&mut self.last_gpu_handle_borrowed);
                    let gpu_handle_owner = self.last_gpu_handle_owner.take();
                    // What gives a function with a name is that function, whatever
                    // the call that gives it is lowered to.
                    let ty = match self.typed.types.get(&addr(written)).map(|t| t.subst(env)) {
                        Some(named @ Ty::Named(_)) => named,
                        _ => ty,
                    };
                    self.defining_frame = false;
                    self.keep_in_region(out, &key, &value);
                    // A `mut` that is bound again drops the value it held.
                    self.drop_at(out, Site::Replace(addr(stmt)));
                    let made = self.made_frame.take();
                    // A name bound to a function with a name holds that function,
                    // which is called, passed, and returned by its name.
                    let func = match &ty {
                        Ty::Named(g) => Some(Func::Named(Instance {
                            template: Template::Free(*g),
                            args: Vec::new(),
                        })),
                        _ => None,
                    };
                    match out.find(&key) {
                        Some(at) => out.assign(at, value),
                        None => {
                            if *var {
                                local_mut_names.insert(name.as_str());
                            }
                            out.define(&key, ty, value);
                        }
                    }
                    out.fused_producers.remove(key.as_ref());
                    out.fused_scalars.remove(key.as_ref());
                    out.gpu_downloaded.remove(key.as_ref());
                    out.loop_gpu_aliases.remove(key.as_ref());
                    if let Some(h) = gpu_handle {
                        out.gpu_handles.insert(key.to_string(), h);
                        if gpu_offset > 0 {
                            out.gpu_offsets.insert(key.to_string(), gpu_offset);
                        } else {
                            out.gpu_offsets.remove(key.as_ref());
                        }
                        if rhs_is_resident_name && let Some(root) = rhs_carried_root {
                            out.loop_gpu_aliases.insert(key.to_string(), root);
                        }
                        if gpu_handle_is_f16 {
                            out.gpu_f16_handles.insert(key.to_string());
                        } else {
                            out.gpu_f16_handles.remove(key.as_ref());
                        }
                        if let Some((prev_h, prev_owns)) = loop_carried_prev {
                            self.update_loop_carried_gpu_var(
                                out,
                                key.to_string(),
                                prev_h,
                                prev_owns,
                                Some((h, gpu_handle_borrowed)),
                                &Ty::Nothing,
                                &[],
                            );
                        } else if track_gpu_scope && !gpu_handle_borrowed {
                            let owner = gpu_handle_owner.unwrap_or(h);
                            if let Some(scope) = out.gpu_handle_scopes.last_mut()
                                && !scope.contains(&owner)
                            {
                                scope.push(owner);
                            }
                            out.gpu_handle_owners.insert(key.to_string(), owner);
                        } else {
                            out.gpu_handle_owners.remove(key.as_ref());
                        }
                    } else if let Some((prev_h, prev_owns)) = loop_carried_prev {
                        let at = out.find(&key).expect("defined");
                        let fallback_ty = out.names()[at].ty.clone();
                        let fallback_vals = out.read(at);
                        self.update_loop_carried_gpu_var(
                            out,
                            key.to_string(),
                            prev_h,
                            prev_owns,
                            None,
                            &fallback_ty,
                            &fallback_vals,
                        );
                    } else {
                        out.gpu_handles.remove(key.as_ref());
                        out.gpu_f16_handles.remove(key.as_ref());
                        out.gpu_handle_owners.remove(key.as_ref());
                    }
                    if func.is_some() {
                        let at = out.find(&key).expect("defined");
                        out.names_mut()[at].func = func;
                    }
                    if !*var && self.typed.comptime_known.contains(&addr(written)) {
                        let at = out.find(&key).expect("defined");
                        let adjusted = self.typed.widened.contains_key(&addr(written))
                            || self.typed.wrapped.contains_key(&addr(written))
                            || self.typed.dyn_coerced.contains_key(&addr(written));
                        out.names_mut()[at].comptime = Some(match comptime_fixed {
                            Some((fixed_addr, fixed))
                                if fixed_addr == addr(written) && !adjusted =>
                            {
                                comptime::Binding::Fixed(fixed)
                            }
                            _ => comptime::Binding::Expr(written, env.to_vec()),
                        });
                    }
                    if let Some(k) = made {
                        out.roots.push((key.into_owned(), k));
                    }
                    Vec::new()
                }
                Stmt::Assign {
                    name,
                    fields,
                    at: element,
                    value,
                    ..
                } => {
                    // What is built to be kept in the state of a handler is built
                    // in the region of that state.
                    let mut_writeback = match value {
                        Expr::Call(c) => c.args.iter().any(|a| a.given_back),
                        Expr::Name { name, .. } => {
                            name.starts_with("mut@") && !name.ends_with(".result")
                        }
                        _ => false,
                    };
                    let rest = &stmts[stmt_idx + 1..];
                    let whole_var = fields.is_empty() && element.is_none();
                    let loop_carried_prev = if whole_var {
                        out.loop_gpu_carried.get(name.as_str()).copied()
                    } else {
                        None
                    };
                    let assign_resident = track_gpu_scope
                        && whole_var
                        && self.resident_for_addr.is_none()
                        && !self.typed.widened.contains_key(&addr(value))
                        && !self.typed.wrapped.contains_key(&addr(value))
                        && !self.typed.dyn_coerced.contains_key(&addr(value))
                        && self.expr_supports_gpu_resident(value, env)
                        && (loop_carried_prev.is_some()
                            || (local_mut_names.contains(name.as_str())
                                && self.should_keep_mut_gpu_resident(name, rest, env)));
                    let prev_resident = self.resident_for_addr;
                    if assign_resident {
                        self.last_gpu_handle = None;
                        self.last_gpu_handle_is_f16 = false;
                        self.last_gpu_handle_borrowed = false;
                        self.last_gpu_handle_owner = None;
                        self.resident_for_addr = Some(addr(value));
                    }
                    let (val_ty, value) = self.expr(out, value, env);
                    if assign_resident {
                        self.resident_for_addr = prev_resident;
                    }
                    let assign_gpu_handle = if assign_resident {
                        self.last_gpu_handle.take()
                    } else {
                        None
                    };
                    let assign_gpu_is_f16 = if assign_resident {
                        std::mem::take(&mut self.last_gpu_handle_is_f16)
                    } else {
                        false
                    };
                    let assign_gpu_borrowed = if assign_resident {
                        std::mem::take(&mut self.last_gpu_handle_borrowed)
                    } else {
                        false
                    };
                    let assign_gpu_owner = if assign_resident {
                        self.last_gpu_handle_owner.take()
                    } else {
                        None
                    };
                    self.keep_in_region(out, name, &value);
                    // The value the name held is dropped where another takes
                    // its place.
                    self.drop_at(out, Site::Replace(addr(stmt)));
                    let at = out.find(name).expect("checked");
                    // An array that is kept in the frame is written there.
                    if let Some(home) = out.names()[at].home.clone() {
                        match element {
                            None => out.store_array(&home, &value),
                            Some(element) => {
                                let array = self.typed.type_of(&element.0, env);
                                let (_, slice_elems) = self.subarray_shape(&array, &element.1);
                                let address = match self.constant_index(&array, &element.1, env) {
                                    Some(at) => out.moved(home.frame, at as u64 * home.stride),
                                    None => self.element_address(
                                        out,
                                        home.frame,
                                        home.stride,
                                        (&array, &element.1),
                                        env,
                                    ),
                                };
                                self.store_subarray(
                                    out,
                                    address,
                                    (&home.scalars, home.stride),
                                    slice_elems,
                                    (&val_ty, &value),
                                );
                            }
                        }
                        out.gpu_downloaded.remove(name.as_str());
                        out.loop_gpu_aliases.remove(name.as_str());
                        if let Some(h) = assign_gpu_handle {
                            out.gpu_handles.insert(name.clone(), h);
                            if assign_gpu_is_f16 {
                                out.gpu_f16_handles.insert(name.clone());
                            } else {
                                out.gpu_f16_handles.remove(name.as_str());
                            }
                            if let Some((prev_h, prev_owns)) = loop_carried_prev {
                                self.update_loop_carried_gpu_var(
                                    out,
                                    name.clone(),
                                    prev_h,
                                    prev_owns,
                                    Some((h, assign_gpu_borrowed)),
                                    &val_ty,
                                    &[],
                                );
                            } else if !assign_gpu_borrowed {
                                let owner = assign_gpu_owner.unwrap_or(h);
                                if let Some(scope) = out.gpu_handle_scopes.last_mut()
                                    && !scope.contains(&owner)
                                {
                                    scope.push(owner);
                                }
                                out.gpu_handle_owners.insert(name.clone(), owner);
                            } else {
                                out.gpu_handle_owners.remove(name.as_str());
                            }
                        } else if let Some((prev_h, prev_owns)) = loop_carried_prev {
                            let fallback_ty = out.names()[at].ty.clone();
                            self.update_loop_carried_gpu_var(
                                out,
                                name.clone(),
                                prev_h,
                                prev_owns,
                                None,
                                &fallback_ty,
                                &value,
                            );
                        } else {
                            out.gpu_handles.remove(name.as_str());
                            out.gpu_f16_handles.remove(name.as_str());
                            out.gpu_handle_owners.remove(name.as_str());
                        }
                        out.fused_scalars.remove(name.as_str());
                        let temps = out.temp_drops.pop().unwrap_or_default();
                        self.drain_temps(out, temps);
                        out.place = outer;
                        result = Vec::new();
                        continue;
                    }
                    // A part of a value kept in a node is changed in new nodes.
                    let ty = out.names()[at].ty.clone();
                    if element.is_none() && self.through_node(&ty, fields) {
                        let held = out.read(at);
                        let changed = self.replaced(out, &ty, &held, fields, value);
                        out.assign(at, changed);
                        out.gpu_downloaded.remove(name.as_str());
                        out.gpu_handles.remove(name.as_str());
                        out.gpu_f16_handles.remove(name.as_str());
                        out.gpu_handle_owners.remove(name.as_str());
                        out.loop_gpu_aliases.remove(name.as_str());
                        out.fused_scalars.remove(name.as_str());
                        let temps = out.temp_drops.pop().unwrap_or_default();
                        self.drain_temps(out, temps);
                        out.place = outer;
                        result = Vec::new();
                        continue;
                    }
                    // An element of a list is written where the list holds it,
                    // as the list is held by this name alone.
                    if let Some(element) = element
                        && let ref list @ Ty::List(ref of) = self.typed.type_of(&element.0, env)
                    {
                        let elem_ty = of[0].clone();
                        let held = self.expr(out, &element.0, env).1;
                        let (at, number) = self.expr(out, &element.1, env);
                        let place = match at {
                            Ty::Int(t) if bits_of(t) == form::Bits::B64 => number[0],
                            _ => out.widen(false, number[0]),
                        };
                        let scalars = self.element(list);
                        let (places, stride) = form::element(&scalars);
                        let width = out.int(form::Bits::B64, i128::from(stride));
                        let offset = out.binary(form::Binary::Mul, place, width);
                        let address = out.binary(form::Binary::Add, held[0], offset);
                        if !mut_writeback && !self.holds_none(&elem_ty) {
                            let typed_places: Vec<(form::Type, u64)> = scalars
                                .iter()
                                .copied()
                                .zip(places.iter().copied())
                                .collect();
                            let old = self.load(out, address, &typed_places);
                            self.drop_value(out, &elem_ty, &old);
                        }
                        for ((ty, place), value) in scalars.iter().zip(places).zip(&value) {
                            let to = out.moved(address, place);
                            out.emit(
                                form::Op::Store {
                                    ty: *ty,
                                    address: to,
                                    value: *value,
                                },
                                Vec::new(),
                            );
                        }
                        let temps = out.temp_drops.pop().unwrap_or_default();
                        self.drain_temps(out, temps);
                        out.place = outer;
                        result = Vec::new();
                        continue;
                    }
                    let through_node = self.through_node(&ty, fields);
                    let (mut start, mut size) = if through_node {
                        (0, 0)
                    } else {
                        self.offset(&ty, fields)
                    };
                    let mut value = value;
                    if let Some(element) = element {
                        let old_field_vals = if through_node {
                            Some(self.expr(out, &element.0, env).1)
                        } else {
                            None
                        };
                        let (secret_struct, array) = match self.typed.type_of(&element.0, env) {
                            Ty::Struct(s, mut args)
                                if self.typed.defs.secret == Some(s)
                                    && matches!(args.first(), Some(Ty::Array(..))) =>
                            {
                                (Some(s), args.remove(0))
                            }
                            other => (None, other),
                        };
                        if let Ty::DynArray(of, dims) = &array {
                            let old_ptr = match &old_field_vals {
                                Some(v) => v[0],
                                None => out.names()[at].values[start],
                            };
                            let (new_ptr, total_elems, scalars, stride) =
                                self.alloc_dyn_array(out, &of[0], dims);
                            let stride_val = out.int(form::Bits::B64, i128::from(stride));
                            let byte_len = out.binary(form::Binary::Mul, total_elems, stride_val);
                            let _ = self.call_runtime(
                                out,
                                Runtime::Copy,
                                vec![new_ptr, old_ptr, byte_len],
                                Vec::new(),
                            );
                            let address = self
                                .dyn_element_address(out, new_ptr, stride, dims, &element.1, env);
                            let k = match &element.1 {
                                Expr::Tuple { items, .. } => items.len(),
                                _ => 1,
                            };
                            if k == dims.len() {
                                self.store_subarray(
                                    out,
                                    address,
                                    (&scalars, stride),
                                    1,
                                    (&val_ty, &value),
                                );
                            } else {
                                let rem = &dims[k..];
                                if matches!(val_ty, Ty::DynArray(..)) {
                                    let rem_elems = self.dyn_total_elems(out, rem);
                                    let rem_bytes =
                                        out.binary(form::Binary::Mul, rem_elems, stride_val);
                                    let _ = self.call_runtime(
                                        out,
                                        Runtime::Copy,
                                        vec![address, value[0], rem_bytes],
                                        Vec::new(),
                                    );
                                } else {
                                    let slice_elems: u64 = rem
                                        .iter()
                                        .map(|d| match d {
                                            DynDim::Const(n) => *n,
                                            DynDim::Var(_) => unreachable!(),
                                        })
                                        .product();
                                    self.store_subarray(
                                        out,
                                        address,
                                        (&scalars, stride),
                                        slice_elems,
                                        (&val_ty, &value),
                                    );
                                }
                            }
                            value = vec![new_ptr];
                        } else {
                            let (of, n) = array.elements().expect("checked");
                            let (_, slice_elems) = self.subarray_shape(&array, &element.1);
                            if n == 0 || slice_elems == 0 {
                                let _ = self.expr(out, &element.1, env);
                                size = 0;
                                value = old_field_vals.unwrap_or_default();
                            } else if secret_struct.is_none() && self.is_boxed_array(&array) {
                                let old_ptr = match &old_field_vals {
                                    Some(v) => v[0],
                                    None => out.names()[at].values[start],
                                };
                                let (new_ptr, scalars, stride) = self.alloc_boxed_array(out, of, n);
                                let byte_len = out.int(form::Bits::B64, i128::from(n * stride));
                                let _ = self.call_runtime(
                                    out,
                                    Runtime::Copy,
                                    vec![new_ptr, old_ptr, byte_len],
                                    Vec::new(),
                                );
                                let address = match self.constant_index(&array, &element.1, env) {
                                    Some(place) => out.moved(new_ptr, place as u64 * stride),
                                    None => self.element_address(
                                        out,
                                        new_ptr,
                                        stride,
                                        (&array, &element.1),
                                        env,
                                    ),
                                };
                                self.store_subarray(
                                    out,
                                    address,
                                    (&scalars, stride),
                                    slice_elems,
                                    (&val_ty, &value),
                                );
                                value = vec![new_ptr];
                            } else {
                                let field_size = match &old_field_vals {
                                    Some(v) => v.len(),
                                    None => size,
                                };
                                let one = field_size / n as usize;
                                match self.constant_index(&array, &element.1, env) {
                                    Some(place) => {
                                        if let Some(mut old) = old_field_vals {
                                            old.splice(
                                                place * one
                                                    ..place * one + slice_elems as usize * one,
                                                value,
                                            );
                                            value = old;
                                        } else {
                                            start += place * one;
                                            size = slice_elems as usize * one;
                                        }
                                    }
                                    None => {
                                        // The array is written to the frame, the element
                                        // or sub-array is stored in it, and the array is read back.
                                        let held = match old_field_vals {
                                            Some(v) => v,
                                            None => {
                                                out.names()[at].values[start..start + size].to_vec()
                                            }
                                        };
                                        let elem_ty = match secret_struct {
                                            Some(s) => Ty::Struct(s, vec![of.clone()]),
                                            None => of.clone(),
                                        };
                                        let (frame, scalars, stride) =
                                            self.written_to_frame(out, &elem_ty, n, &held);
                                        let address = self.element_address(
                                            out,
                                            frame,
                                            stride,
                                            (&array, &element.1),
                                            env,
                                        );
                                        self.store_subarray(
                                            out,
                                            address,
                                            (&scalars, stride),
                                            slice_elems,
                                            (&val_ty, &value),
                                        );
                                        let mut back = Vec::new();
                                        for k in 0..n {
                                            let base =
                                                out.int(form::Bits::B64, (k * stride) as i128);
                                            let at = out.binary(form::Binary::Add, frame, base);
                                            back.extend(self.load(out, at, &scalars));
                                        }
                                        // What is assigned is the array, as it was read back.
                                        value = back;
                                    }
                                }
                            }
                        }
                    }
                    if through_node {
                        let held = out.read(at);
                        let changed = self.replaced(out, &ty, &held, fields, value);
                        out.assign(at, changed);
                    } else {
                        out.names_mut()[at]
                            .values
                            .splice(start..start + size, value);
                    }
                    out.gpu_downloaded.remove(name.as_str());
                    out.loop_gpu_aliases.remove(name.as_str());
                    if let Some(h) = assign_gpu_handle {
                        out.gpu_handles.insert(name.clone(), h);
                        if assign_gpu_is_f16 {
                            out.gpu_f16_handles.insert(name.clone());
                        } else {
                            out.gpu_f16_handles.remove(name.as_str());
                        }
                        if let Some((prev_h, prev_owns)) = loop_carried_prev {
                            self.update_loop_carried_gpu_var(
                                out,
                                name.clone(),
                                prev_h,
                                prev_owns,
                                Some((h, assign_gpu_borrowed)),
                                &ty,
                                &[],
                            );
                        } else if !assign_gpu_borrowed {
                            let owner = assign_gpu_owner.unwrap_or(h);
                            if let Some(scope) = out.gpu_handle_scopes.last_mut()
                                && !scope.contains(&owner)
                            {
                                scope.push(owner);
                            }
                            out.gpu_handle_owners.insert(name.clone(), owner);
                        } else {
                            out.gpu_handle_owners.remove(name.as_str());
                        }
                    } else if let Some((prev_h, prev_owns)) = loop_carried_prev {
                        let fallback_vals = out.read(at);
                        self.update_loop_carried_gpu_var(
                            out,
                            name.clone(),
                            prev_h,
                            prev_owns,
                            None,
                            &ty,
                            &fallback_vals,
                        );
                    } else {
                        out.gpu_handles.remove(name.as_str());
                        out.gpu_f16_handles.remove(name.as_str());
                        out.gpu_handle_owners.remove(name.as_str());
                    }
                    out.fused_scalars.remove(name.as_str());
                    Vec::new()
                }
                Stmt::Destructure { pattern, value, .. } => {
                    let (ty, value) = self.expr(out, value, env);
                    self.bind(out, pattern, &ty, value);
                    for (n, _) in pattern_names(pattern) {
                        out.gpu_handles.remove(n);
                        out.gpu_f16_handles.remove(n);
                        out.gpu_handle_owners.remove(n);
                        out.gpu_downloaded.remove(n);
                        out.loop_gpu_aliases.remove(n);
                        out.fused_producers.remove(n);
                        out.fused_scalars.remove(n);
                    }
                    Vec::new()
                }
                Stmt::Expr(value) => {
                    let is_last = stmt_idx + 1 == stmts.len();
                    let prev_ret_addr = self.resident_block_ret_addr;
                    if is_last && block_ret_resident == Some(addr(value)) {
                        self.resident_for_addr = block_ret_resident;
                        self.resident_block_ret_addr = block_ret_resident;
                    }
                    let vals = self.expr(out, value, env).1;
                    if is_last && block_ret_resident == Some(addr(value)) {
                        self.resident_for_addr = None;
                        self.resident_block_ret_addr = prev_ret_addr;
                    }
                    vals
                }
            };
            let temps = out.temp_drops.pop().unwrap_or_default();
            self.drain_temps(out, temps);
            out.place = outer;
        }
        if track_gpu_scope {
            self.resident_for_addr = block_ret_resident;
        }
        if let Some(prev) = saved_fused {
            out.fused_producers = prev;
        } else if inserted_fused {
            out.fused_producers.clear();
        }
        if let Some((saved_handles, saved_f16, saved_owners, saved_aliases)) = saved_gpu_scope {
            let handles = out.gpu_handle_scopes.pop().unwrap_or_default();
            out.gpu_handles = saved_handles;
            out.gpu_f16_handles = saved_f16;
            out.gpu_handle_owners = saved_owners;
            out.loop_gpu_aliases = saved_aliases;
            let keep_owner = if !self.last_gpu_handle_borrowed {
                self.last_gpu_handle_owner.or(self.last_gpu_handle)
            } else {
                None
            };
            if !out.dead.contains(&out.current) {
                if !self.last_gpu_handle_borrowed
                    && let (Some(ret_h), Some(mut promoted_owner)) =
                        (self.last_gpu_handle, self.last_gpu_handle_owner)
                    && promoted_owner != ret_h
                {
                    for h in handles {
                        if Some(h) != keep_owner {
                            let matches_ret = out.compare(form::Compare::Equal, h, ret_h);
                            let zero64 = out.int(form::Bits::B64, 0);
                            let free_h = out.choose(matches_ret, zero64, h);
                            let _ = self.call_runtime(
                                out,
                                runtime::Runtime::GpuFree,
                                vec![free_h],
                                Vec::new(),
                            );
                            promoted_owner = out.choose(matches_ret, h, promoted_owner);
                        }
                    }
                    self.last_gpu_handle_owner = Some(promoted_owner);
                } else {
                    for h in handles {
                        if Some(h) != keep_owner {
                            let _ = self.call_runtime(
                                out,
                                runtime::Runtime::GpuFree,
                                vec![h],
                                Vec::new(),
                            );
                        }
                    }
                }
            }
        }
        if let Some(prev) = saved_gpu_downloaded {
            out.gpu_downloaded = prev;
        }
        if let Some(prev) = saved_fused_scalars {
            out.fused_scalars = prev;
        }
        // What the block owns and did not hand on ends with it.
        if let Some(last) = stmts.last() {
            self.drop_at(out, Site::After(addr(last)));
        }
        self.end_regions(out, regions, &result);
        result
    }

    /// Ends the regions of the handlers' state that the block made, in the
    /// reverse of the order they were made: the region goes into the region of a
    /// handler outside it whose state may keep memory that its state holds, with
    /// what the block gives when that holds memory, or when an operation of its
    /// handler gave out memory that the state holds, and is given back otherwise.
    fn end_regions(&mut self, out: &mut Out<'a>, from: usize, result: &[form::Value]) {
        while out.regions.len() > from {
            let made = out.regions.pop().expect("a region");
            let at = out.frames[made.frame]
                .iter()
                .rposition(|b| b.name == REGION)
                .expect("the region the handler made");
            let address = made.address;
            out.frames[made.frame].remove(at);
            let holds =
                made.escapes || result.iter().any(|v| out.types[v.0] == form::Type::Address);
            let into = made.into.map(|(keeper, _)| {
                let at = (out.handlers.iter())
                    .position(|h| h.id == keeper)
                    .expect("the handler outside is in force where the block ends");
                self.region_of(out, at)
                    .expect("the handler outside has a region")
            });
            let (call, args) = match into {
                Some(into) => (form::System::RegionMove, vec![address, into]),
                None if holds => (form::System::RegionMove, vec![address]),
                None => (form::System::RegionFree, vec![address]),
            };
            out.emit(form::Op::System { call, args }, Vec::new());
        }
    }

    /// The values an expression gives, and their type, where `env` stands
    /// for the type parameters of the definition it is written in.
    fn expr(&mut self, out: &mut Out<'a>, expr: &'a Expr, env: &[Ty]) -> (Ty, Vec<form::Value>) {
        // What the expression makes is placed where it is written, and what
        // follows it in the expression it is part of is placed there again.
        let outer = out.place;
        out.place = self.place_of(out, expr.pos());
        let call = matches!(expr, Expr::Call(_));
        if call {
            out.sites.push(addr(expr));
        }
        let (ty, values) = self.as_written(out, expr, env);
        if call {
            out.sites.pop();
        }
        // A value that is made and then only looked at is dropped once the
        // enclosing statement finishes using it.
        if self.typed.drops.temps.contains(&addr(expr)) && !self.holds_none(&ty) {
            if let Some(scope) = out.temp_drops.last_mut() {
                scope.push((ty.clone(), values.clone(), None));
            } else {
                self.drop_value(out, &ty, &values);
            }
        }
        let given = match (&ty, self.typed.widened.get(&addr(expr))) {
            (Ty::Int(from), Some(&to)) if to.wide() => {
                (Ty::Int(to), self.wide_from(out, *from, &values))
            }
            (Ty::Int(from), Some(&to)) => {
                // A range taken where a wider one is needed is the same number
                // at the size the wider one is kept at.
                let wide = out.resize(from.signed(), values[0], bits_of(to));
                (Ty::Int(to), vec![wide])
            }
            (Ty::Unit(inner, dim), Some(&to)) if let Ty::Int(from) = inner.as_ref() => {
                let resized = if to.wide() {
                    self.wide_from(out, *from, &values)
                } else {
                    vec![out.resize(from.signed(), values[0], bits_of(to))]
                };
                (Ty::Unit(Box::new(Ty::Int(to)), dim.clone()), resized)
            }
            _ => (ty, values),
        };
        let given = match self.typed.wrapped.get(&addr(expr)) {
            Some((to, k)) => {
                let to = to.subst(env);
                let values = self.wrap_case(out, &to, *k, &given.1);
                (to, values)
            }
            None => given,
        };
        let given = match self.typed.dyn_coerced.get(&addr(expr)) {
            Some(target_ty) => {
                let target_ty = target_ty.subst(env);
                let values = self.coerce_to_dyn_array(out, &given.0, given.1, &target_ty);
                (target_ty, values)
            }
            None => given,
        };
        out.place = outer;
        given
    }

    /// The place in the source a position is, in the function being lowered.
    /// The code of the prelude has none.
    fn place_of(&mut self, out: &Out<'a>, pos: Pos) -> form::Place {
        // The code of the prelude has no line to name: what it makes is placed
        // where the call or the loop that it is lowered for is.
        if of_prelude(pos) {
            return out.place;
        }
        let module = module_of(pos);
        let defs = self.typed.defs;
        let file = *self.files.entry(module).or_insert_with(|| {
            let name = (defs.file.modules.iter())
                .find(|(n, _)| *n == module)
                .map_or("main", |(_, name)| name.as_str());
            form::names::intern(&format!("{}.smith", name.replace('.', "/")))
        });
        form::Place {
            file,
            function: out.written,
            line: (pos.line % STEP) as u32,
            col: pos.col as u32,
        }
    }

    /// The values an expression gives as it is written, and their type.
    fn as_written(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let typed = self.typed;
        let defs = typed.defs;
        if let Some(ty) = typed.types.get(&addr(expr)) {
            let ty = ty.subst(env);
            if defs.is_proof_ty(&ty) {
                return (ty, Vec::new());
            }
        }
        if let Expr::Match(m) = expr
            && matches!(m.form, Form::Match)
            && let Some(of_ty) = typed.types.get(&addr(&m.of))
            && defs.is_proof_ty(&of_ty.subst(env))
        {
            return (Ty::Nothing, Vec::new());
        }
        if !self.in_comptime {
            let key = match expr {
                Expr::Call(call) => addr(call),
                _ => addr(expr),
            };
            if let Some(site) = self.typed.comptime_alloc.get(&key) {
                let (ty, fixed) = self.eval_comptime(out, expr, env, site);
                let values = fixed.iter().map(|&(c, t)| out.constant(c, t)).collect();
                self.last_comptime_fixed = Some((addr(expr), fixed));
                return (ty, values);
            }
        }
        match expr {
            Expr::Unbuilt { .. } => unreachable!("what is not built is an error"),
            Expr::Hole { .. } => unreachable!("a program with a hole is not built"),
            Expr::Text { text, .. } => (Ty::Text, self.text(out, text)),
            Expr::Number {
                magnitude,
                negative,
                ..
            } => self.number(out, expr, (*magnitude, *negative), env),
            Expr::Float { text, negative, .. } => {
                let ty = typed.type_of(expr, env);
                let Ty::Float(float) = *ty.strip_unit() else {
                    unreachable!("checked")
                };
                let bits = float.bits_of(text, *negative).expect("checked");
                (ty, vec![out.float(float_bits(float), bits)])
            }
            Expr::Interp { parts, .. } => self.interpolation(out, parts, env),
            Expr::Name { name, .. } => {
                // A top-level value imported from another module (checked before
                // locals so a callee default never captures a caller local of the
                // same name).
                if let Some(&f) = typed.top_value_names.get(&addr(expr)) {
                    let ty = typed.type_of(expr, env);
                    let instance = Instance {
                        template: Template::Free(f),
                        args: Vec::new(),
                    };
                    return self.read_value(out, &instance, &ty);
                }
                match out.find(name) {
                    Some(at) => {
                        let ty = out.names()[at].ty.clone();
                        let vals = out.read(at);
                        if !self.in_gpu_kernel
                            && let Some(&handle) = out.gpu_handles.get(name)
                        {
                            let owner_mismatch = out
                                .gpu_handle_owners
                                .get(name)
                                .is_some_and(|&owner| owner != handle);
                            let allow_owner_transfer =
                                self.resident_block_ret_addr == Some(addr(expr));
                            let blocks_loop_escape = self.resident_block_ret_addr
                                == Some(addr(expr))
                                && (out.loop_gpu_carried.contains_key(name)
                                    || out.loop_gpu_aliases.contains_key(name));
                            if self.resident_for_addr == Some(addr(expr))
                                && (!owner_mismatch || allow_owner_transfer)
                                && !blocks_loop_escape
                            {
                                self.last_gpu_handle = Some(handle);
                                self.last_gpu_handle_is_f16 = out.gpu_f16_handles.contains(name);
                                if let Some(&owner) = out.gpu_handle_owners.get(name)
                                    && out
                                        .gpu_handle_scopes
                                        .last()
                                        .is_some_and(|s| s.contains(&owner))
                                {
                                    self.last_gpu_handle_borrowed = false;
                                    self.last_gpu_handle_owner = Some(owner);
                                } else {
                                    self.last_gpu_handle_borrowed = true;
                                    self.last_gpu_handle_owner = None;
                                }
                                (ty, vals)
                            } else if let Some(cached) = out.gpu_downloaded.get(name) {
                                (ty, cached.clone())
                            } else {
                                let is_f16 = out.gpu_f16_handles.contains(name);
                                let materialized = self
                                    .download_gpu_values(out, handle, &ty, &vals, false, is_f16);
                                out.gpu_downloaded
                                    .insert(name.clone(), materialized.clone());
                                (ty, materialized)
                            }
                        } else {
                            (ty, vals)
                        }
                    }
                    // A function passed as a value is lowered to no values.
                    None if typed.fn_values.contains_key(&addr(expr)) => {
                        (typed.type_of(expr, env), Vec::new())
                    }
                    // A proof is erased: it has no value.
                    None if typed.proof_names.contains(&addr(expr)) => (Ty::Nothing, Vec::new()),
                    None => {
                        let k = defs.case_of(defs.boolean, name).expect("checked");
                        (
                            defs.bool_ty(),
                            vec![out.constant(
                                form::Constant::Int(k as u64),
                                form::Type::Int(form::Bits::B8),
                            )],
                        )
                    }
                }
            }
            // A call of a proof function is a proof, which is erased.
            Expr::Call(call)
                if call.qualifier.is_none()
                    && defs
                        .function(call.name_pos, &call.callee)
                        .is_some_and(|f| is_proof(&defs.file.functions[f])) =>
            {
                (Ty::Nothing, Vec::new())
            }
            Expr::Call(call)
                if self.bits_function(call).is_some()
                    && matches!(typed.type_of(expr, env), Ty::Int(_)) =>
            {
                let op = self.bits_function(call).expect("a function of `Bits`");
                self.bits_call(out, expr, call, op, env)
            }
            Expr::Call(call)
                if self.random_fill_kind(call).is_some()
                    && matches!(typed.type_of(expr, env), Ty::Array(..) | Ty::Matrix(..)) =>
            {
                let kind = self.random_fill_kind(call).expect("random fill");
                self.random_array_fill(out, expr, call, kind, env)
            }
            Expr::Call(call) if self.compares_scalars(call, "eq", env) => {
                self.equal_scalars(out, call, env)
            }
            Expr::Call(call) if self.compares_wide(call, env) => self.compare_wide(out, call, env),
            Expr::Call(call) if self.formats_wide(call, env) => self.format_wide(out, call, env),
            Expr::Call(call) if self.compares_mixed(call, env) => {
                self.compare_mixed(out, call, env)
            }
            Expr::Call(call) => {
                match self.callee_after_through(out, call, env) {
                    Callee::Env(s, args) => {
                        let values = self.held_values(out, call, s);
                        self.call_env(out, call, (s, args), values, env)
                    }
                    Callee::Construct(s, args) => {
                        let inner = args.clone();
                        let ty = Ty::Struct(s, args);
                        if self.boxed(&ty) && self.in_device == 0 && defs.secret != Some(s) {
                            let values = self.construct_boxed(out, call, s, &ty, env, &inner);
                            return (ty, values);
                        }
                        let mut values = self.construction(out, call, s, env, &inner);
                        let from_secret_select = call.args.first().is_some_and(|arg| {
                            matches!(&arg.value, Expr::Call(c) if c.callee == "__secret_select")
                        });
                        if defs.secret == Some(s)
                            && self.allow_boxed_arrays
                            && !from_secret_select
                            && let Some(inner_ty) = inner.first()
                        {
                            values = self.unbox_for_secret(out, inner_ty, values);
                        }
                        let values = self.close(out, &ty, values);
                        (ty, values)
                    }
                    Callee::Case(k) => {
                        let ty = typed.type_of(expr, env);
                        let payload = call.args.first().map(|a| &a.value);
                        let values = self.case(out, &ty, k, payload, env);
                        (ty, values)
                    }
                    Callee::Eprint => {
                        let stream = form::Stream::Stderr;
                        let (_, text) = self.expr(out, &call.args[0].value, env);
                        let newline = self.text(out, b"\n");
                        for args in [text, newline] {
                            out.emit(
                                form::Op::System {
                                    call: form::System::Write(stream),
                                    args,
                                },
                                Vec::new(),
                            );
                        }
                        (Ty::Nothing, Vec::new())
                    }
                    Callee::End => {
                        let (_, status) = self.expr(out, &call.args[0].value, env);
                        out.emit(
                            form::Op::System {
                                call: form::System::Exit,
                                args: status,
                            },
                            Vec::new(),
                        );
                        (Ty::Nothing, Vec::new())
                    }
                    Callee::Push => self.push(out, call, env),
                    Callee::Freeze => self.freeze(out, expr, call, env),
                    Callee::WithCapacity => self.with_capacity(out, expr, call, env),
                    Callee::Utf8 => self.utf8(out, expr, call, env),
                    Callee::Boundary => unreachable!("a fact is never computed"),
                    Callee::Narrow(narrowing) => self.narrow_call(out, expr, call, narrowing, env),
                    Callee::Float => self.float_call(out, expr, call, env),
                    Callee::Reduction => self.reduction_call(out, expr, call, env),
                    Callee::Map => self.map_call(out, expr, call, env),
                    Callee::Zeros => self.zeros_call(out, expr, env),
                    Callee::Concat => self.concat_call(out, expr, call, env),
                    Callee::Stack => self.stack_call(out, expr, call, env),
                    Callee::Reshape => self.reshape_call(out, expr, call, env),
                    Callee::Value => self.call_value(out, call, env),
                    Callee::Handle(effect) => self.handle(out, expr, call, effect, env),
                    Callee::Arena => self.arena(out, expr, call, env),
                    Callee::GpuCpu => self.gpu_cpu(out, expr, call, env),
                    Callee::Device => self.device(out, expr, call, env),
                    Callee::Unknown => {
                        if code::is_code_expr(call) || code::is_run_expr(call) {
                            self.errors.push(Error::new(
                            call.pos,
                            "`code { ... }` and `run(...)` can only be evaluated at compile time inside a function over code",
                        ));
                            let ty = self.typed.type_of(expr, env);
                            let vals = self
                                .scalars(&ty)
                                .into_iter()
                                .map(|t| out.constant(top_values::zero(t), t))
                                .collect();
                            (ty, vals)
                        } else {
                            unreachable!("checked")
                        }
                    }
                    Callee::Intrinsic => self.intrinsic_call(out, expr, call, env),
                    Callee::Kernel => self.kernel_call(out, expr, call, env),
                    Callee::Frames(kind) => self.frames_call(out, expr, call, kind, env),
                    Callee::Run(instance, _)
                        if !matches!(instance.template, Template::Given(..))
                            && matches!(typed.type_of(expr, env), Ty::Int(_))
                            && numbers_and_operators::number_function(
                                defs.view(instance.template).f,
                            )
                            .is_some() =>
                    {
                        let f = defs.view(instance.template).f;
                        let named = numbers_and_operators::number_function(f).expect("checked");
                        let places = params_of(
                            &defs.params(instance.template),
                            defs.by_position(instance.template),
                            &call.args,
                        )
                        .expect("checked");
                        self.number_call(out, expr, call, named, &places, env)
                    }
                    Callee::Run(instance, gives)
                        if matches!(instance.template, Template::Free(f)
                        if crate::parser::value_name(&defs.file.functions[f].name).is_some()) =>
                    {
                        self.read_value(out, &instance, &gives)
                    }
                    Callee::Run(instance, gives) if defs.is_operation_of(&instance) => {
                        self.operation_call(out, call, instance, gives, env)
                    }
                    Callee::Run(instance, gives)
                        if (defs.params(instance.template).iter()).any(|(_, t)| {
                            let t = t.subst(&instance.args);
                            t.holds_fn() && !defs.is_proof_ty(&t)
                        }) =>
                    {
                        let gpu_fn_name = match instance.template {
                            Template::Free(f) => {
                                let func = &defs.file.functions[f];
                                if defs.file.modules.iter().any(|(n, label)| {
                                    *n == module_of(func.pos) && label == "std.gpu"
                                }) {
                                    let base = written_name(&func.name);
                                    Some(base.split('#').next().unwrap_or(base))
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        let is_gpu_run = gpu_fn_name == Some("run");
                        let is_gpu_run_f16 = gpu_fn_name == Some("run_f16");
                        if gpu_fn_name == Some("pipeline") {
                            if !self.in_comptime
                                && let Some(res) =
                                    self.gpu_pipeline_call(out, call, &instance, &gives, env)
                            {
                                return res;
                            }
                            if self.gpu_graphics_pipelines.is_some()
                                && let Some(spec) =
                                    self.extract_graphics_pipeline(out, call, &instance, env)
                                && let Some(pipelines) = self.gpu_graphics_pipelines.as_mut()
                            {
                                pipelines.push(spec);
                            }
                        }
                        if gpu_fn_name == Some("read")
                            && !self.in_comptime
                            && let Some(res) =
                                self.gpu_read_call(out, addr(expr), call, &instance, &gives, env)
                        {
                            return res;
                        }
                        if is_gpu_run
                            && !self.in_comptime
                            && let Some(res) = self.gpu_run_call(out, call, &instance, &gives, env)
                        {
                            return res;
                        }
                        if is_gpu_run_f16
                            && !self.in_comptime
                            && let Some(res) =
                                self.gpu_run_f16_call(out, call, &instance, &gives, env)
                        {
                            return res;
                        }
                        if is_gpu_run || is_gpu_run_f16 {
                            self.in_device += 1;
                        }
                        if is_gpu_run_f16 {
                            self.in_f16_device += 1;
                        }
                        let res = self.in_place(out, call, instance, gives, env);
                        if is_gpu_run_f16 {
                            self.in_f16_device -= 1;
                        }
                        if is_gpu_run || is_gpu_run_f16 {
                            self.in_device -= 1;
                        }
                        res
                    }
                    Callee::Run(instance, gives) => {
                        let gpu_fn_name = match instance.template {
                            Template::Free(f) => {
                                let func = &defs.file.functions[f];
                                if defs.file.modules.iter().any(|(n, label)| {
                                    *n == module_of(func.pos) && label == "std.gpu"
                                }) {
                                    let base = written_name(&func.name);
                                    Some(base.split('#').next().unwrap_or(base))
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if !self.in_comptime {
                            if gpu_fn_name == Some("upload")
                                && let Some(res) =
                                    self.gpu_upload_call(out, call, &instance, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("download")
                                && let Some(res) =
                                    self.gpu_download_call(out, call, &instance, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("read")
                                && let Some(res) = self.gpu_read_call(
                                    out,
                                    addr(expr),
                                    call,
                                    &instance,
                                    &gives,
                                    env,
                                )
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("upload_f16")
                                && let Some(res) =
                                    self.gpu_upload_f16_call(out, call, &instance, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("download_f16")
                                && let Some(res) =
                                    self.gpu_download_f16_call(out, call, &instance, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("mesh")
                                && let Some(res) =
                                    self.gpu_mesh_call(out, call, &instance, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("window_clear")
                                && let Some(res) =
                                    self.gpu_window_clear_call(out, call, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("window_draw")
                                && let Some(res) = self.gpu_window_draw_call(out, call, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("window_upload_texture")
                                && let Some(res) =
                                    self.gpu_window_upload_texture_call(out, call, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("window_update_texture")
                                && let Some(res) =
                                    self.gpu_window_update_texture_call(out, call, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("blit_buffer_to_texture")
                                && let Some(res) =
                                    self.gpu_blit_buffer_to_texture_call(out, call, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("window_blit_buffer_to_texture")
                                && let Some(res) = self
                                    .gpu_window_blit_buffer_to_texture_call(out, call, &gives, env)
                            {
                                return res;
                            }
                            if gpu_fn_name == Some("window_draw_texture")
                                && let Some(res) =
                                    self.gpu_window_draw_texture_call(out, call, &gives, env)
                            {
                                return res;
                            }
                        }
                        if self.in_device > 0
                            && !self.in_gpu_kernel
                            && !self.in_comptime
                            && self.is_inlinable_gpu_helper(&instance, call)
                        {
                            return self.in_place_gpu_helper(out, expr, call, instance, gives, env);
                        }
                        let inner = typed.env_of(&Callee::Run(instance.clone(), gives.clone()));
                        let params = defs.params(instance.template);
                        // `Function.call` of a function that carries an effect a
                        // handler answers calls the function here, under the
                        // handlers in force, and not through a function of its
                        // own that has none.
                        let prepared = match self.handled_function_call(out, &instance) {
                            Some(f) => self.copy_for(
                                out,
                                &Instance {
                                    template: Template::Free(f),
                                    args: Vec::new(),
                                },
                            ),
                            None => self.copy_for(out, &instance),
                        };
                        // Arguments are worked out in the order they are
                        // written, and then passed in the order of the
                        // parameters.
                        let mut args: Vec<Vec<form::Value>> = vec![Vec::new(); params.len()];
                        for (arg, at) in call.args.iter().zip(
                            params_of(&params, defs.by_position(instance.template), &call.args)
                                .expect("checked"),
                        ) {
                            let param = params[at].1.subst(&instance.args);
                            args[at] = self.passed(out, &arg.value, &param, env);
                        }
                        // Then the defaults it leaves out, in the order of the
                        // parameters, as if they were written after the rest.
                        for (at, default) in defs.left_out(call) {
                            args[at] = self.expr(out, default, &inner).1;
                        }
                        let results = self.finish_call(out, prepared, args.concat(), &gives);
                        (gives, results)
                    }
                    Callee::CallTrait(instance, gives) => {
                        let params = defs.params(instance.template);
                        let prepared = self.copy_for(out, &instance);
                        let receiver_values = match (self.through_values.take(), &call.qualifier) {
                            (Some((_, values)), _) => values,
                            (None, Some((q, _))) => {
                                let at = out.find(q).expect("checked");
                                let ty = out.names()[at].ty.clone();
                                let values = out.read(at);
                                let values = self.open(out, &ty, &values);
                                let (start, size) =
                                    self.offset(&ty, &[(call.callee.clone(), call.name_pos)]);
                                values[start..start + size].to_vec()
                            }
                            (None, None) => {
                                let at = out.find(&call.callee).expect("checked");
                                out.read(at)
                            }
                        };
                        let param_arg = params[1].1.subst(&instance.args);
                        let mut arg_values = Vec::new();
                        match call.args.as_slice() {
                            [] => {}
                            [one] => {
                                arg_values = self.passed(out, &one.value, &param_arg, env);
                            }
                            many => {
                                let Ty::Tuple(item_tys) = &param_arg else {
                                    unreachable!("checked");
                                };
                                for (arg, item_ty) in many.iter().zip(item_tys) {
                                    arg_values.extend(self.passed(out, &arg.value, item_ty, env));
                                }
                            }
                        }
                        let mut all_args = receiver_values;
                        all_args.extend(arg_values);
                        let results = self.finish_call(out, prepared, all_args, &gives);
                        (gives, results)
                    }
                }
            }
            Expr::Field { of, name, .. } => self.field_expr(out, expr, of, name, env),
            Expr::Case { name, payload, .. } => {
                let ty = typed.type_of(expr, env);
                let Ty::Enum(e, _) = ty else {
                    unreachable!("checked")
                };
                let k = defs.case_of(e, name).expect("checked");
                let values = self.case(out, &ty, k, payload.as_deref(), env);
                (ty, values)
            }
            Expr::Match(m) => {
                let ty = typed.type_of(expr, env);
                if self.resident_for_addr == Some(addr(expr))
                    && m.arms.len() == 1
                    && matches!(&m.of, Expr::Tuple { items, .. } if items.is_empty())
                    && matches!(&m.arms[0].pattern, Pattern::Bind { name, .. } if name == "_")
                    && let Some(Stmt::Expr(last_e)) = m.arms[0].body.last()
                {
                    let saved_names = out.names().len();
                    let prev_res = self.resident_for_addr;
                    self.resident_for_addr = Some(addr(last_e));
                    let values = self.block(out, &m.arms[0].body, env);
                    self.resident_for_addr = prev_res;
                    out.names_mut().truncate(saved_names);
                    (ty, values)
                } else {
                    let values = self.match_expr(out, m, &ty, env);
                    (ty, values)
                }
            }
            // The result was proven to fit, so the operation is the one
            // instruction, and no result is tested.
            Expr::Arith {
                op,
                left,
                right,
                op_pos,
            } => self.operation(out, expr, (*op, left, right, *op_pos), env),
            Expr::Tuple { items, .. } => self.tuple_expr(out, items, env),
            Expr::List { items, .. } => self.list_literal(out, expr, items, env),
            Expr::Slice { of, from, to, .. } => {
                self.piece(out, expr, (of, from.as_deref(), to.as_deref()), env)
            }
            Expr::Index { of, index, .. } if defs.is_split_keys(&typed.type_of(of, env)) => {
                self.split_key_element(out, of, index, env)
            }
            Expr::Index { of, index, .. } if self.over_array(expr, env) => {
                self.array_element(out, expr, (of, index), env)
            }
            Expr::Index { of, index, .. } if self.by_trait(expr, env) => {
                let (instance, gives) = typed.indexer(expr, env).expect("checked");
                self.operator_call(out, instance, gives, (of, index), env)
            }
            Expr::Index { .. } => {
                let (ty, address, scalars) = self.element_at(out, expr, env);
                (ty, self.load(out, address, &scalars))
            }
            // A lambda that reads names, stored or returned, is the values it holds.
            Expr::Lambda(l) if defs.env_of(l).is_some() => self.env_value(out, l, env),
            Expr::Lambda(_) => unreachable!("checked"),
            Expr::Loop(l) => {
                match &l.over {
                    Some(o) if o.take.is_some() => self.take_loop(out, l, o, env),
                    Some(o) => self.each_loop(out, l, o, env),
                    None => self.round(out, l, None, env),
                }
                (Ty::Nothing, Vec::new())
            }
            Expr::For(f) => self.for_expr(out, expr, f, env),
            Expr::Return { value, .. } => {
                let values = match value {
                    Some(value) => self.expr(out, value, env).1,
                    None => Vec::new(),
                };
                // What the function owns and did not hand on ends where it
                // returns.
                let from_depth = out.returns.last().map(|r| r.temp_depth).unwrap_or(0);
                let from_gpu_depth = out.returns.last().map(|r| r.gpu_scope_depth).unwrap_or(0);
                self.drop_active_temps(out, from_depth);
                self.free_active_gpu_handles(out, from_gpu_depth);
                self.drop_at(out, Site::Leave(addr(expr)));
                match out.returns.last().and_then(|r| r.kept) {
                    // The block of a `loop` over a value keeps what it gives
                    // and answers `.stop`, and the function gives it once
                    // `each` is over.
                    Some(kept) => {
                        let ran = self.truth(out, true);
                        out.frames[kept.frame][kept.ran].values = vec![ran];
                        out.frames[kept.frame][kept.value].values = values;
                        let stop = self.flow(out, true);
                        self.leave(out, vec![stop]);
                    }
                    None => self.leave(out, values),
                }
                (Ty::Nothing, Vec::new())
            }
            Expr::Break { .. } => self.break_expr(out, expr),
        }
    }

    /// Lowers a call of a function that takes a function, in place: its
    /// body, with its parameters standing for the arguments, in a frame of
    /// its own.
    fn in_place(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        instance: Instance,
        gives: Ty,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let typed = self.typed;
        let defs = typed.defs;
        let inner = typed.env_of(&Callee::Run(instance.clone(), gives.clone()));
        let view = defs.view(instance.template);
        let params: Vec<(String, Ty)> = (view.params.iter())
            .map(|(n, t)| (n.clone(), t.subst(&instance.args)))
            .collect();
        // Arguments are worked out in the order they are written, and then
        // the defaults the call leaves out, as for any call.
        let mut args: Vec<Option<Bound<'a>>> = vec![None; params.len()];
        for (arg, at) in call.args.iter().zip(
            params_of(&params, defs.by_position(instance.template), &call.args).expect("checked"),
        ) {
            args[at] = Some(self.argument(out, &arg.value, &params[at], env));
        }
        for (at, default) in defs.left_out(call) {
            args[at] = Some(self.argument(out, default, &params[at], &inner));
        }
        let frame = args.into_iter().map(|a| a.expect("given")).collect();
        let limits = out.frames.iter().map(Vec::len).collect();
        out.frames.push(frame);
        let caller = std::mem::replace(&mut out.at, out.frames.len() - 1);
        let written = out.written;
        if !of_prelude(view.f.pos) {
            out.written = form::names::intern(&self.name_of(&instance));
        }
        let code = Code::Stmts(&view.f.body);
        let mut result = self.leaving(out, code, &instance.args, (&gives, false), limits);
        out.written = written;
        out.frames.pop();
        out.at = caller;
        if gives == Ty::Nothing {
            result.clear();
        }
        (gives, result)
    }

    /// What a call runs, after the call that gives the function it calls, as
    /// in `chosen()(x)`, is run for what it does, as an argument is.
    fn callee_after_through(&mut self, out: &mut Out<'a>, call: &'a Call, env: &[Ty]) -> Callee {
        let given = (call.through.as_ref()).map(|inner| self.expr(out, inner, env));
        let callee = self.typed.callee(call, env);
        self.through_values = given;
        callee
    }

    /// The values of the lambda that a call calls, which holds the values of what
    /// it read: those of the call that gave it, or of its field in the struct
    /// that holds it.
    fn held_values(&mut self, out: &mut Out<'a>, call: &'a Call, s: usize) -> Vec<form::Value> {
        let (ty, values) = match (self.through_values.take(), &call.qualifier) {
            (Some(given), _) => given,
            (None, Some((q, _))) => {
                let at = out.find(q).expect("checked");
                (out.names()[at].ty.clone(), out.read(at))
            }
            (None, None) => unreachable!("checked"),
        };
        // What gave the lambda is the lambda itself, or the struct that holds it.
        if matches!(ty, Ty::Struct(held, _) if held == s) {
            return values;
        }
        let (start, size) = self.offset(&ty, &[(call.callee.clone(), call.name_pos)]);
        values[start..start + size].to_vec()
    }

    /// Extracts a [`crate::target::spirv::GraphicsPipelineSpec`] from a call to
    /// `std.gpu.pipeline(vertex: ..., fragment: ...)`.
    fn extract_graphics_pipeline(
        &mut self,
        out: &Out<'a>,
        call: &'a Call,
        instance: &Instance,
        env: &[Ty],
    ) -> Option<crate::target::spirv::GraphicsPipelineSpec> {
        use crate::target::spirv::{GraphicsPipelineSpec, ShaderField};

        if instance.args.len() < 3 {
            return None;
        }
        let v_ty = instance.args[0].clone();
        let u_ty = instance.args[1].clone();
        let i_ty = instance.args[2].clone();

        let defs = self.typed.defs;
        let view = defs.view(instance.template);
        let params: Vec<(String, Ty)> = view
            .params
            .iter()
            .map(|(n, t)| (n.clone(), t.subst(&instance.args)))
            .collect();
        let order = params_of(&params, defs.by_position(instance.template), &call.args)?;
        let mut ordered_args: Vec<Option<&'a Expr>> = vec![None; params.len()];
        for (arg, at) in call.args.iter().zip(order) {
            ordered_args[at] = Some(&arg.value);
        }
        let vs_expr = ordered_args.first().copied().flatten()?;
        let fs_expr = ordered_args.get(1).copied().flatten()?;

        let mut vertex_fields: Vec<ShaderField> = Vec::new();
        let mut vertex_offset = 0u32;
        if !self.flatten_shader_type(&v_ty, "", false, &mut vertex_fields, &mut vertex_offset) {
            return None;
        }
        let vertex_stride = vertex_offset;

        let mut uniform_fields: Vec<ShaderField> = Vec::new();
        let mut uniform_offset = 0u32;
        if !self.flatten_shader_type(&u_ty, "", true, &mut uniform_fields, &mut uniform_offset) {
            return None;
        }
        let uniform_size = if uniform_fields.is_empty() {
            0
        } else {
            uniform_offset.div_ceil(16) * 16
        };

        let mut interpolant_fields: Vec<ShaderField> = Vec::new();
        let mut inter_offset = 0u32;
        if !self.flatten_shader_type(&i_ty, "", false, &mut interpolant_fields, &mut inter_offset) {
            return None;
        }

        let pipe_idx = self.gpu_graphics_pipelines.as_ref().map_or(0, Vec::len);
        let name = format!("gpu_pipeline_{pipe_idx}");

        // Find std.gpu.Vec4 struct index for expected return types.
        let vec4_idx = defs.file.structs.iter().position(|s| {
            s.name == "Vec4"
                && defs
                    .file
                    .modules
                    .iter()
                    .any(|(n, label)| *n == module_of(s.pos) && label == "std.gpu")
        })?;
        let vec4_ty = Ty::Struct(vec4_idx, Vec::new());
        let vs_ret_ty = Ty::Tuple(vec![vec4_ty.clone(), i_ty.clone()]);

        let saved_pipes = self.gpu_graphics_pipelines.take();
        let saved_kernels = self.gpu_kernels.take();
        let vertex_body = self.lower_shader_fn(
            out,
            vs_expr,
            &[v_ty, u_ty.clone()],
            &vs_ret_ty,
            &format!("{name}_vs"),
            env,
        );
        let fragment_body = self.lower_shader_fn(
            out,
            fs_expr,
            &[i_ty, u_ty],
            &vec4_ty,
            &format!("{name}_fs"),
            env,
        );
        self.gpu_graphics_pipelines = saved_pipes;
        self.gpu_kernels = saved_kernels;

        Some(GraphicsPipelineSpec {
            name,
            vertex_fields,
            vertex_stride,
            uniform_fields,
            uniform_size,
            interpolant_fields,
            vertex_body: vertex_body?,
            fragment_body: fragment_body?,
        })
    }

    fn flatten_shader_type(
        &self,
        ty: &Ty,
        prefix: &str,
        std140: bool,
        out: &mut Vec<crate::target::spirv::ShaderField>,
        offset: &mut u32,
    ) -> bool {
        use crate::target::spirv::{ShaderField, ShaderType};

        let mut push_field = |st: ShaderType| {
            let align = if std140 { st.std140_align() } else { 4 };
            let aligned = (*offset).div_ceil(align) * align;
            let loc = out.len() as u32;
            let name = if prefix.is_empty() {
                format!("f{loc}")
            } else {
                prefix.to_string()
            };
            out.push(ShaderField {
                name,
                ty: st,
                location: loc,
                offset: aligned,
            });
            *offset = aligned + st.byte_size();
        };

        match ty {
            Ty::Nothing => true,
            Ty::Float(Float::F32) => {
                push_field(ShaderType::F32);
                true
            }
            Ty::Int(int_ty) if bits_of(*int_ty).count() <= 32 => {
                if int_ty.signed() {
                    push_field(ShaderType::I32);
                } else {
                    push_field(ShaderType::U32);
                }
                true
            }
            Ty::Struct(s, args) => {
                let defs = self.typed.defs;
                let sdef = &defs.file.structs[*s];
                let is_std_gpu = defs
                    .file
                    .modules
                    .iter()
                    .any(|(n, label)| *n == module_of(sdef.pos) && label == "std.gpu");
                if is_std_gpu && sdef.name == "Vec2" {
                    push_field(ShaderType::Vec2);
                    return true;
                }
                if is_std_gpu && sdef.name == "Vec3" {
                    push_field(ShaderType::Vec3);
                    return true;
                }
                if is_std_gpu && sdef.name == "Vec4" {
                    push_field(ShaderType::Vec4);
                    return true;
                }
                for (fdecl, fty) in sdef.fields.iter().zip(&defs.fields[*s]) {
                    let sub_ty = fty.subst(args);
                    let sub_name = if prefix.is_empty() {
                        fdecl.name.clone()
                    } else {
                        format!("{prefix}_{}", fdecl.name)
                    };
                    if !self.flatten_shader_type(&sub_ty, &sub_name, std140, out, offset) {
                        return false;
                    }
                }
                true
            }
            Ty::Tuple(parts) => {
                for (i, part) in parts.iter().enumerate() {
                    let sub_name = if prefix.is_empty() {
                        format!("t{i}")
                    } else {
                        format!("{prefix}_{i}")
                    };
                    if !self.flatten_shader_type(part, &sub_name, std140, out, offset) {
                        return false;
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn lower_shader_fn(
        &mut self,
        out: &Out<'a>,
        expr: &'a Expr,
        param_tys: &[Ty],
        ret_ty: &Ty,
        name: &str,
        env: &[Ty],
    ) -> Option<form::Function> {
        let mut kout = Out::new();
        kout.place = out.place;
        kout.written = out.written;

        let mut param_scalar_groups: Vec<Vec<form::Value>> = Vec::with_capacity(param_tys.len());
        for pty in param_tys {
            let kinds = self.scalars(pty);
            let mut vals = Vec::with_capacity(kinds.len());
            for k in kinds {
                let id = form::Value(kout.types.len());
                kout.types.push(k);
                kout.blocks[0].params.push(id);
                vals.push(id);
            }
            param_scalar_groups.push(vals);
        }

        let (body_stmts, body_env): (&'a [Stmt], &[Ty]) = match expr {
            Expr::Lambda(l) => {
                if l.params.len() != param_tys.len() {
                    return None;
                }
                for ((param, pty), vals) in l
                    .params
                    .iter()
                    .zip(param_tys.iter())
                    .zip(param_scalar_groups)
                {
                    kout.define(&param.0, pty.clone(), vals);
                }
                (&l.body, env)
            }
            _ => {
                let &f_idx = self.typed.fn_values.get(&addr(expr))?;
                let func = &self.typed.defs.file.functions[f_idx];
                if func.params.len() != param_tys.len() {
                    return None;
                }
                for ((param, pty), vals) in func
                    .params
                    .iter()
                    .zip(param_tys.iter())
                    .zip(param_scalar_groups)
                {
                    kout.define(&param.name, pty.clone(), vals);
                }
                (&func.body, &[])
            }
        };

        let gives = self.block(&mut kout, body_stmts, body_env);
        let held = if let Some(Stmt::Expr(last_expr)) = body_stmts.last() {
            let given = self.typed.type_of(last_expr, body_env);
            self.held_as(&mut kout, &given, ret_ty, gives)
        } else {
            gives
        };
        let expected_results = self.scalars(ret_ty);
        if held.len() != expected_results.len() {
            return None;
        }
        kout.blocks[kout.current].end = form::End::Return(held);
        Some(form::Function {
            types: kout.types,
            results: expected_results,
            blocks: kout.blocks,
            cold: false,
            name: name.to_string(),
        })
    }
}

/// The size of the float that a type of the checker says.
fn float_bits(float: Float) -> form::FloatBits {
    match float {
        Float::F32 => form::FloatBits::F32,
        Float::F64 => form::FloatBits::F64,
    }
}

/// Whether `stmt` is the spawn or report statement in `smith_test_wave_<w>`
/// for a property `<k>` that the checker proved and should not run.
fn is_proved_test_stmt(stmt: &Stmt, proved: &std::collections::BTreeSet<usize>) -> bool {
    match stmt {
        Stmt::Define { name, .. } => name
            .strip_prefix("smith_test_task_")
            .and_then(|s| s.parse::<usize>().ok())
            .is_some_and(|k| proved.contains(&k)),
        Stmt::Expr(Expr::Call(c)) if c.callee == "smith_test_report" => {
            c.args.first().is_some_and(|a| {
                matches!(
                    a.value,
                    Expr::Number {
                        magnitude,
                        negative: false,
                        ..
                    } if usize::try_from(magnitude).is_ok_and(|k| proved.contains(&k))
                )
            })
        }
        _ => false,
    }
}
