//! Metal Shading Language (MSL) compute kernel emitter and structural validator.
//!
//! Translates Smith's scalar SSA IR for `for` comprehensions and reductions
//! inside `with device(gpu)` directly into MSL compute kernels with zero
//! external dependencies or compiler tools.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::scalar::{
    self, Binary, Bits, Compare, Constant, End, FloatBinary, FloatBits, FloatCompare, Function,
    Fused, Op, Rounding, Type, Value,
};

use super::spirv::{
    BufferBinding, DEFAULT_LOCAL_SIZE, ElementType, KernelSpec, ReductionKind,
    find_selection_merge, normalize_selection_cfg, topo_order,
};

/// A compiled MSL compute kernel paired with its kernel metadata.
#[derive(Clone, Debug)]
pub struct CompiledMslKernel {
    pub spec: KernelSpec,
    pub entry_point: String,
    pub source: String,
}

impl CompiledMslKernel {
    /// Entry point function name in the generated MSL source.
    pub fn entry_point(&self) -> &str {
        &self.entry_point
    }

    /// Generated Metal Shading Language source code.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Threadgroup dispatch counts `(x, y, z)` for
    /// `dispatchThreadgroups:threadsPerThreadgroup:`.
    pub fn dispatch_groups(&self) -> (u32, u32, u32) {
        match self.spec.reduction {
            ReductionKind::None => {
                let lx = self.spec.local_size[0].max(1);
                let groups = self.spec.total_elements.max(1).div_ceil(lx);
                (groups, 1, 1)
            }
            ReductionKind::Sum | ReductionKind::Mean => (1, 1, 1),
        }
    }

    /// Threads per threadgroup `(x, y, z)` for
    /// `dispatchThreadgroups:threadsPerThreadgroup:`.
    pub fn threads_per_threadgroup(&self) -> (u32, u32, u32) {
        match self.spec.reduction {
            ReductionKind::None => (
                self.spec.local_size[0].max(1),
                self.spec.local_size[1].max(1),
                self.spec.local_size[2].max(1),
            ),
            ReductionKind::Sum | ReductionKind::Mean => (DEFAULT_LOCAL_SIZE, 1, 1),
        }
    }

    /// Total number of storage buffer bindings (inputs + 1 output).
    pub fn binding_count(&self) -> u32 {
        self.spec.inputs.len() as u32 + 1
    }
}

/// Summary returned by [`validate_msl`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MslSummary {
    pub entry_point: String,
    pub buffer_bindings: Vec<u32>,
    pub is_reduction: bool,
    pub line_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MslTy {
    Bool,
    U32,
    U64,
    F32,
}

impl MslTy {
    fn msl_name(self) -> &'static str {
        match self {
            MslTy::Bool => "bool",
            MslTy::U32 => "uint",
            MslTy::U64 => "ulong",
            MslTy::F32 => "float",
        }
    }
}

#[derive(Clone, Debug)]
enum MslVal {
    /// A scalar MSL expression or local variable name with its MSL type.
    Ssa(String, MslTy),
    /// A storage buffer base pointer (`index` into `all_buffers`).
    BufferBase(usize),
    /// A storage buffer pointer offset by `byte_offset` (`uint` expression).
    BufferAddr { buf_idx: usize, byte_offset: String },
}

fn elem_msl_type(et: ElementType) -> Result<&'static str, String> {
    match et {
        ElementType::F32 => Ok("float"),
        ElementType::I32 => Ok("int"),
        ElementType::U32 => Ok("uint"),
        ElementType::F64 => {
            Err("f64 / double is not supported in Metal Shading Language compute kernels".into())
        }
    }
}

fn elem_zero_literal(et: ElementType) -> Result<&'static str, String> {
    match et {
        ElementType::F32 => Ok("0.0f"),
        ElementType::I32 => Ok("0"),
        ElementType::U32 => Ok("0u"),
        ElementType::F64 => {
            Err("f64 / double is not supported in Metal Shading Language compute kernels".into())
        }
    }
}

fn scalar_to_msl_ty(ty: Type) -> Result<MslTy, String> {
    match ty {
        Type::Int(Bits::B8 | Bits::B16 | Bits::B32) => Ok(MslTy::U32),
        Type::Int(Bits::B64) => Ok(MslTy::U64),
        Type::Float(FloatBits::F32) => Ok(MslTy::F32),
        Type::Float(FloatBits::F64) => {
            Err("f64 / double is not supported in Metal Shading Language compute kernels".into())
        }
        Type::Address => Err("unexpected address type as MSL scalar".to_string()),
        Type::Vector(_) => {
            Err("SIMD vectors in MSL compute kernels are not supported yet".to_string())
        }
    }
}

fn sanitize_ident(name: &str) -> String {
    let mut out = String::from("smith_");
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out == "smith_" {
        out.push_str("kernel");
    }
    out
}

/// Emits a valid Metal Shading Language compute kernel for `spec`.
pub fn emit_kernel(spec: &KernelSpec) -> Result<CompiledMslKernel, String> {
    let entry_point = sanitize_ident(&spec.name);
    let out_elem = spec.output.element;
    let out_elem_msl = elem_msl_type(out_elem)?;
    let is_reduction = spec.reduction != ReductionKind::None;

    let mut all_buffers: Vec<&BufferBinding> = spec.inputs.iter().collect();
    all_buffers.push(&spec.output);
    let mut buf_names: Vec<String> = Vec::with_capacity(all_buffers.len());
    for (i, buf) in all_buffers.iter().enumerate() {
        let _ = elem_msl_type(buf.element)?;
        if i + 1 == all_buffers.len() {
            buf_names.push("out_buf".to_string());
        } else {
            buf_names.push(format!("in_buf_{i}"));
        }
    }

    let mut src = String::with_capacity(1024);
    src.push_str("#include <metal_stdlib>\n");
    src.push_str("using namespace metal;\n\n");

    let _ = writeln!(src, "kernel void {entry_point}(");
    for (i, buf) in all_buffers.iter().enumerate() {
        let ty_str = elem_msl_type(buf.element)?;
        let qualifier = if buf.writable {
            "device"
        } else {
            "device const"
        };
        let _ = writeln!(
            src,
            "    {qualifier} {ty_str}* {} [[buffer({})]],",
            buf_names[i], buf.binding
        );
    }
    if is_reduction {
        src.push_str("    uint tid [[thread_position_in_threadgroup]]\n");
    } else {
        src.push_str("    uint gid [[thread_position_in_grid]]\n");
    }
    src.push_str(") {\n");

    if !is_reduction {
        let _ = writeln!(src, "    if (gid >= {}u) {{", spec.total_elements);
        src.push_str("        return;\n");
        src.push_str("    }\n");
        let _ = writeln!(src, "    {out_elem_msl} result_val;");
        emit_scalar_body(
            &mut src,
            &spec.body,
            "gid",
            &all_buffers,
            &buf_names,
            out_elem,
            "result_val",
            1,
        )?;
        src.push_str("    out_buf[gid] = result_val;\n");
    } else {
        let local_x = DEFAULT_LOCAL_SIZE;
        let zero = elem_zero_literal(out_elem)?;
        let _ = writeln!(src, "    threadgroup {out_elem_msl} shared_acc[{local_x}];");
        let _ = writeln!(src, "    {out_elem_msl} acc = {zero};");
        let _ = writeln!(
            src,
            "    for (uint idx = tid; idx < {}u; idx += {local_x}u) {{",
            spec.total_elements
        );
        let _ = writeln!(src, "        {out_elem_msl} elem_val;");
        src.push_str("        {\n");
        emit_scalar_body(
            &mut src,
            &spec.body,
            "idx",
            &all_buffers,
            &buf_names,
            out_elem,
            "elem_val",
            3,
        )?;
        src.push_str("        }\n");
        match out_elem {
            ElementType::I32 => {
                src.push_str("        acc = int(uint(acc) + uint(elem_val));\n");
            }
            _ => {
                src.push_str("        acc = acc + elem_val;\n");
            }
        }
        src.push_str("    }\n");
        src.push_str("    shared_acc[tid] = acc;\n");
        src.push_str("    threadgroup_barrier(mem_flags::mem_threadgroup);\n");
        let _ = writeln!(
            src,
            "    for (uint stride = {}u; stride > 0u; stride >>= 1u) {{",
            local_x / 2
        );
        src.push_str("        if (tid < stride) {\n");
        match out_elem {
            ElementType::I32 => {
                src.push_str(
                    "            shared_acc[tid] = int(uint(shared_acc[tid]) + uint(shared_acc[tid + stride]));\n",
                );
            }
            _ => {
                src.push_str(
                    "            shared_acc[tid] = shared_acc[tid] + shared_acc[tid + stride];\n",
                );
            }
        }
        src.push_str("        }\n");
        src.push_str("        threadgroup_barrier(mem_flags::mem_threadgroup);\n");
        src.push_str("    }\n");
        src.push_str("    if (tid == 0u) {\n");
        if spec.reduction == ReductionKind::Mean && spec.total_elements > 0 {
            let denom = match out_elem {
                ElementType::F32 => format!(
                    "as_type<float>(0x{:08x}u)",
                    (spec.total_elements as f32).to_bits()
                ),
                ElementType::I32 => format!("{}", spec.total_elements as i32),
                ElementType::U32 => format!("{}u", spec.total_elements),
                ElementType::F64 => unreachable!(),
            };
            let _ = writeln!(src, "        out_buf[0] = shared_acc[0] / {denom};");
        } else {
            src.push_str("        out_buf[0] = shared_acc[0];\n");
        }
        src.push_str("    }\n");
    }

    src.push_str("}\n");

    Ok(CompiledMslKernel {
        spec: spec.clone(),
        entry_point,
        source: src,
    })
}

fn push_indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("    ");
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_scalar_body(
    out: &mut String,
    func: &Function,
    gid_expr: &str,
    all_buffers: &[&BufferBinding],
    buf_names: &[String],
    out_elem: ElementType,
    out_var: &str,
    indent: usize,
) -> Result<(), String> {
    if func.blocks.is_empty() {
        return Err("kernel body has no blocks".to_string());
    }
    let entry_params = &func.blocks[0].params;
    if entry_params.is_empty() {
        return Err("kernel body missing invocation index parameter".to_string());
    }

    if func.blocks.len() == 1 {
        let mut vals: HashMap<Value, MslVal> = HashMap::new();
        vals.insert(
            entry_params[0],
            MslVal::Ssa(gid_expr.to_string(), MslTy::U32),
        );
        for (idx, &p) in entry_params.iter().skip(1).enumerate() {
            vals.insert(p, MslVal::BufferBase(idx));
        }
        let block = &func.blocks[0];
        for inst in &block.instructions {
            emit_scalar_inst(out, func, inst, &mut vals, all_buffers, buf_names, indent)?;
        }
        return match &block.end {
            End::Return(ret_vals) if ret_vals.len() == 1 => {
                let (expr, mty) = expect_ssa(&vals, ret_vals[0])?;
                let casted = cast_to_elem(expr, mty, out_elem)?;
                push_indent(out, indent);
                let _ = writeln!(out, "{out_var} = {casted};");
                Ok(())
            }
            _ => Err("kernel body must return a single scalar value".to_string()),
        };
    }

    // Multi-block structured CFG lowering (acyclic selection DAG).
    let norm = normalize_selection_cfg(func)?;
    let order = topo_order(&norm)?;

    let mut vals: HashMap<Value, MslVal> = HashMap::new();
    let norm_entry_params = &norm.blocks[0].params;
    vals.insert(
        norm_entry_params[0],
        MslVal::Ssa(gid_expr.to_string(), MslTy::U32),
    );
    for (idx, &p) in norm_entry_params.iter().skip(1).enumerate() {
        vals.insert(p, MslVal::BufferBase(idx));
    }

    // Pre-declare all block parameters (phis) in the enclosing scope so branches
    // can assign to them before reaching the merge block.
    let mut phi_tys: HashMap<(usize, usize), (String, MslTy)> = HashMap::new();
    for &bi in &order {
        if bi == 0 {
            continue;
        }
        for (pi, &pval) in norm.blocks[bi].params.iter().enumerate() {
            let mty = scalar_to_msl_ty(norm.types[pval.0])?;
            let var_name = format!("v{}", pval.0);
            push_indent(out, indent);
            let _ = writeln!(out, "{} {var_name};", mty.msl_name());
            phi_tys.insert((bi, pi), (var_name.clone(), mty));
            vals.insert(pval, MslVal::Ssa(var_name, mty));
        }
    }

    emit_region(
        out,
        &norm,
        0,
        None,
        &mut vals,
        &phi_tys,
        all_buffers,
        buf_names,
        out_elem,
        out_var,
        indent,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_region(
    out: &mut String,
    func: &Function,
    start: usize,
    stop: Option<usize>,
    vals: &mut HashMap<Value, MslVal>,
    phi_tys: &HashMap<(usize, usize), (String, MslTy)>,
    all_buffers: &[&BufferBinding],
    buf_names: &[String],
    out_elem: ElementType,
    out_var: &str,
    indent: usize,
) -> Result<(), String> {
    let mut curr = start;
    while Some(curr) != stop {
        let blk = &func.blocks[curr];
        for inst in &blk.instructions {
            emit_scalar_inst(out, func, inst, vals, all_buffers, buf_names, indent)?;
        }
        match &blk.end {
            End::Jump(j) => {
                emit_phi_assigns(out, vals, phi_tys, j.block, &j.args, indent)?;
                curr = j.block;
            }
            End::Switch { on, jumps } => {
                if jumps.is_empty() {
                    return Err("empty switch in MSL kernel".to_string());
                }
                let all_same = jumps
                    .iter()
                    .all(|j| j.block == jumps[0].block && j.args == jumps[0].args);
                if jumps.len() == 1 || all_same {
                    emit_phi_assigns(out, vals, phi_tys, jumps[0].block, &jumps[0].args, indent)?;
                    curr = jumps[0].block;
                } else if jumps.len() == 2 {
                    let (cond_expr, cond_ty) = expect_ssa(vals, *on)?;
                    let cond_bool = ensure_bool(cond_expr, cond_ty);
                    // In Smith's scalar IR, jumps[0] is taken when on == 0 (false)
                    // and jumps[1] when on == 1 (true).
                    let targets = [jumps[1].block, jumps[0].block];
                    let merge = find_selection_merge(func, &targets)
                        .ok_or_else(|| "cannot find selection merge block".to_string())?;

                    push_indent(out, indent);
                    let _ = writeln!(out, "if ({cond_bool}) {{");
                    emit_phi_assigns(
                        out,
                        vals,
                        phi_tys,
                        jumps[1].block,
                        &jumps[1].args,
                        indent + 1,
                    )?;
                    emit_region(
                        out,
                        func,
                        jumps[1].block,
                        Some(merge),
                        vals,
                        phi_tys,
                        all_buffers,
                        buf_names,
                        out_elem,
                        out_var,
                        indent + 1,
                    )?;
                    push_indent(out, indent);
                    out.push_str("} else {\n");
                    emit_phi_assigns(
                        out,
                        vals,
                        phi_tys,
                        jumps[0].block,
                        &jumps[0].args,
                        indent + 1,
                    )?;
                    emit_region(
                        out,
                        func,
                        jumps[0].block,
                        Some(merge),
                        vals,
                        phi_tys,
                        all_buffers,
                        buf_names,
                        out_elem,
                        out_var,
                        indent + 1,
                    )?;
                    push_indent(out, indent);
                    out.push_str("}\n");
                    curr = merge;
                } else {
                    let (sel_expr, sel_ty) = expect_ssa(vals, *on)?;
                    let sel_u32 = ensure_u32(sel_expr, sel_ty);
                    let targets: Vec<usize> = jumps.iter().map(|j| j.block).collect();
                    let merge = find_selection_merge(func, &targets)
                        .ok_or_else(|| "cannot find selection merge block".to_string())?;

                    push_indent(out, indent);
                    let _ = writeln!(out, "switch ({sel_u32}) {{");
                    for (k, j) in jumps.iter().enumerate().skip(1) {
                        push_indent(out, indent + 1);
                        let _ = writeln!(out, "case {k}u: {{");
                        emit_phi_assigns(out, vals, phi_tys, j.block, &j.args, indent + 2)?;
                        emit_region(
                            out,
                            func,
                            j.block,
                            Some(merge),
                            vals,
                            phi_tys,
                            all_buffers,
                            buf_names,
                            out_elem,
                            out_var,
                            indent + 2,
                        )?;
                        push_indent(out, indent + 2);
                        out.push_str("break;\n");
                        push_indent(out, indent + 1);
                        out.push_str("}\n");
                    }
                    push_indent(out, indent + 1);
                    out.push_str("default: {\n");
                    emit_phi_assigns(
                        out,
                        vals,
                        phi_tys,
                        jumps[0].block,
                        &jumps[0].args,
                        indent + 2,
                    )?;
                    emit_region(
                        out,
                        func,
                        jumps[0].block,
                        Some(merge),
                        vals,
                        phi_tys,
                        all_buffers,
                        buf_names,
                        out_elem,
                        out_var,
                        indent + 2,
                    )?;
                    push_indent(out, indent + 2);
                    out.push_str("break;\n");
                    push_indent(out, indent + 1);
                    out.push_str("}\n");
                    push_indent(out, indent);
                    out.push_str("}\n");
                    curr = merge;
                }
            }
            End::Return(ret_vals) if ret_vals.len() == 1 => {
                let (expr, mty) = expect_ssa(vals, ret_vals[0])?;
                let casted = cast_to_elem(expr, mty, out_elem)?;
                push_indent(out, indent);
                let _ = writeln!(out, "{out_var} = {casted};");
                break;
            }
            End::Return(_) => {
                return Err("kernel body must return a single scalar value".to_string());
            }
        }
    }
    Ok(())
}

fn emit_phi_assigns(
    out: &mut String,
    vals: &HashMap<Value, MslVal>,
    phi_tys: &HashMap<(usize, usize), (String, MslTy)>,
    target_block: usize,
    args: &[Value],
    indent: usize,
) -> Result<(), String> {
    for (pi, &a) in args.iter().enumerate() {
        let (a_expr, a_ty) = expect_ssa(vals, a)?;
        let (phi_name, want_ty) = phi_tys
            .get(&(target_block, pi))
            .ok_or_else(|| format!("missing phi for block {target_block} param {pi}"))?;
        let coerced = ensure_matching(a_expr, a_ty, *want_ty);
        push_indent(out, indent);
        let _ = writeln!(out, "{phi_name} = {coerced};");
    }
    Ok(())
}

fn expect_ssa(vals: &HashMap<Value, MslVal>, v: Value) -> Result<(&str, MslTy), String> {
    match vals.get(&v) {
        Some(MslVal::Ssa(expr, ty)) => Ok((expr.as_str(), *ty)),
        Some(_) => Err(format!("expected scalar SSA value for v{}", v.0)),
        None => Err(format!("undefined SSA value v{}", v.0)),
    }
}

fn ensure_bool(expr: &str, ty: MslTy) -> String {
    match ty {
        MslTy::Bool => expr.to_string(),
        MslTy::U64 => format!("({expr} != 0ul)"),
        _ => format!("({expr} != 0u)"),
    }
}

fn ensure_u32(expr: &str, ty: MslTy) -> String {
    match ty {
        MslTy::U32 => expr.to_string(),
        MslTy::U64 => format!("uint({expr})"),
        MslTy::Bool => format!("({expr} ? 1u : 0u)"),
        MslTy::F32 => format!("as_type<uint>({expr})"),
    }
}

fn ensure_matching(expr: &str, ty: MslTy, want: MslTy) -> String {
    if ty == want {
        return expr.to_string();
    }
    match want {
        MslTy::U32 => ensure_u32(expr, ty),
        MslTy::U64 => match ty {
            MslTy::Bool => format!("({expr} ? 1ul : 0ul)"),
            _ => format!("ulong({})", ensure_u32(expr, ty)),
        },
        MslTy::Bool => ensure_bool(expr, ty),
        MslTy::F32 => expr.to_string(),
    }
}

fn sign_extend_i32(expr: &str, ir_ty: Type) -> String {
    if let Type::Int(sb) = ir_ty
        && sb.count() < 32
    {
        let shift = 32 - sb.count();
        format!("(int(({expr}) << {shift}u) >> {shift}u)")
    } else {
        format!("int({expr})")
    }
}

fn cast_to_elem(expr: &str, ty: MslTy, elem: ElementType) -> Result<String, String> {
    match (ty, elem) {
        (MslTy::F32, ElementType::F32) => Ok(expr.to_string()),
        (MslTy::U32, ElementType::U32) => Ok(expr.to_string()),
        (MslTy::U32, ElementType::I32) => Ok(format!("int({expr})")),
        (MslTy::Bool, ElementType::U32) => Ok(format!("({expr} ? 1u : 0u)")),
        (MslTy::Bool, ElementType::I32) => Ok(format!("({expr} ? 1 : 0)")),
        _ => Err(format!("cannot convert MSL value {ty:?} to {elem:?}")),
    }
}

fn emit_scalar_inst(
    out: &mut String,
    func: &Function,
    inst: &scalar::Instruction,
    vals: &mut HashMap<Value, MslVal>,
    all_buffers: &[&BufferBinding],
    buf_names: &[String],
    indent: usize,
) -> Result<(), String> {
    match &inst.op {
        Op::Constant(c) => {
            let r = inst.results[0];
            let ty = func.types[r.0];
            match (c, ty) {
                (Constant::Int(v), Type::Int(Bits::B8 | Bits::B16 | Bits::B32)) => {
                    vals.insert(r, MslVal::Ssa(format!("{}u", *v as u32), MslTy::U32));
                }
                (Constant::Int(v), Type::Int(Bits::B64)) => {
                    vals.insert(r, MslVal::Ssa(format!("ulong(0x{:x}ul)", *v), MslTy::U64));
                }
                (Constant::Float(bits), Type::Float(FloatBits::F32)) => {
                    vals.insert(
                        r,
                        MslVal::Ssa(
                            format!("as_type<float>(0x{:08x}u)", *bits as u32),
                            MslTy::F32,
                        ),
                    );
                }
                (Constant::Float(_), Type::Float(FloatBits::F64)) => {
                    return Err(
                        "f64 / double is not supported in Metal Shading Language compute kernels"
                            .into(),
                    );
                }
                _ => return Err(format!("unsupported constant in MSL kernel: {c:?}")),
            }
        }
        Op::Binary { op, a, b } => {
            let r = inst.results[0];
            let r_ty = func.types[r.0];
            // Address arithmetic on a storage buffer pointer: `base + byte_offset`.
            if r_ty == Type::Address && *op == Binary::Add {
                match (vals.get(a).cloned(), vals.get(b).cloned()) {
                    (Some(MslVal::BufferBase(buf_idx)), Some(MslVal::Ssa(off_expr, off_ty)))
                    | (Some(MslVal::Ssa(off_expr, off_ty)), Some(MslVal::BufferBase(buf_idx))) => {
                        let off_u32 = ensure_u32(&off_expr, off_ty);
                        vals.insert(
                            r,
                            MslVal::BufferAddr {
                                buf_idx,
                                byte_offset: off_u32,
                            },
                        );
                        return Ok(());
                    }
                    (
                        Some(MslVal::BufferAddr {
                            buf_idx,
                            byte_offset,
                        }),
                        Some(MslVal::Ssa(off_expr, off_ty)),
                    ) => {
                        let off_u32 = ensure_u32(&off_expr, off_ty);
                        let var = format!("v{}", r.0);
                        push_indent(out, indent);
                        let _ = writeln!(out, "const uint {var} = ({byte_offset} + {off_u32});");
                        vals.insert(
                            r,
                            MslVal::BufferAddr {
                                buf_idx,
                                byte_offset: var,
                            },
                        );
                        return Ok(());
                    }
                    _ => return Err("unsupported address arithmetic in MSL kernel".to_string()),
                }
            }

            let dst_ty = scalar_to_msl_ty(r_ty)?;
            let (a_expr, a_ty) = expect_ssa(vals, *a)?;
            let (b_expr, b_ty) = expect_ssa(vals, *b)?;
            let lhs = ensure_matching(a_expr, a_ty, dst_ty);
            let rhs = ensure_matching(b_expr, b_ty, dst_ty);
            let a_ir = func.types[a.0];
            let b_ir = func.types[b.0];

            let expr = match op {
                Binary::Add => format!("({lhs} + {rhs})"),
                Binary::Sub => format!("({lhs} - {rhs})"),
                Binary::Mul => format!("({lhs} * {rhs})"),
                Binary::DivU => format!("({lhs} / {rhs})"),
                Binary::DivS => match dst_ty {
                    MslTy::U64 => format!("ulong(long({lhs}) / long({rhs}))"),
                    _ => {
                        let sl = sign_extend_i32(&lhs, a_ir);
                        let sr = sign_extend_i32(&rhs, b_ir);
                        format!("uint({sl} / {sr})")
                    }
                },
                Binary::RemU => format!("({lhs} % {rhs})"),
                Binary::RemS => match dst_ty {
                    MslTy::U64 => format!("ulong(long({lhs}) % long({rhs}))"),
                    _ => {
                        let sl = sign_extend_i32(&lhs, a_ir);
                        let sr = sign_extend_i32(&rhs, b_ir);
                        format!("uint({sl} % {sr})")
                    }
                },
                Binary::And => format!("({lhs} & {rhs})"),
                Binary::Or => format!("({lhs} | {rhs})"),
                Binary::Xor => format!("({lhs} ^ {rhs})"),
                Binary::ShiftLeft => format!("({lhs} << {rhs})"),
                Binary::ShiftRightU => format!("({lhs} >> {rhs})"),
                Binary::ShiftRightS => match dst_ty {
                    MslTy::U64 => format!("ulong(long({lhs}) >> long({rhs}))"),
                    _ => {
                        let sl = sign_extend_i32(&lhs, a_ir);
                        format!("uint({sl} >> int({rhs}))")
                    }
                },
                Binary::MulHighU | Binary::MulHighS => {
                    return Err(format!("unsupported integer op {op:?} in MSL kernel"));
                }
            };
            let expr = if dst_ty == MslTy::U32
                && let Type::Int(db) = r_ty
                && db.count() < 32
            {
                let mask = (1u32 << db.count()) - 1;
                format!("(({expr}) & 0x{mask:x}u)")
            } else {
                expr
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = {expr};", dst_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::Compare { op, a, b } => {
            let r = inst.results[0];
            let (a_expr, a_ty) = expect_ssa(vals, *a)?;
            let (b_expr, b_ty) = expect_ssa(vals, *b)?;
            let common_ty = if a_ty == MslTy::U64 || b_ty == MslTy::U64 {
                MslTy::U64
            } else {
                MslTy::U32
            };
            let lhs = ensure_matching(a_expr, a_ty, common_ty);
            let rhs = ensure_matching(b_expr, b_ty, common_ty);
            let expr = match op {
                Compare::Equal => format!("({lhs} == {rhs})"),
                Compare::LessU => format!("({lhs} < {rhs})"),
                Compare::LessS => match common_ty {
                    MslTy::U64 => format!("(long({lhs}) < long({rhs}))"),
                    _ => {
                        let sl = sign_extend_i32(&lhs, func.types[a.0]);
                        let sr = sign_extend_i32(&rhs, func.types[b.0]);
                        format!("({sl} < {sr})")
                    }
                },
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const bool {var} = {expr};");
            vals.insert(r, MslVal::Ssa(var, MslTy::Bool));
        }
        Op::FloatBinary { op, a, b } => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (a_expr, _) = expect_ssa(vals, *a)?;
            let (b_expr, _) = expect_ssa(vals, *b)?;
            let sym = match op {
                FloatBinary::Add => "+",
                FloatBinary::Sub => "-",
                FloatBinary::Mul => "*",
                FloatBinary::Div => "/",
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(
                out,
                "const {} {var} = ({a_expr} {sym} {b_expr});",
                dst_ty.msl_name()
            );
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::FloatFused { op, a, b, c } => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (a_expr, _) = expect_ssa(vals, *a)?;
            let (b_expr, _) = expect_ssa(vals, *b)?;
            let (c_expr, _) = expect_ssa(vals, *c)?;
            let expr = match op {
                Fused::MulAdd => format!("fma({a_expr}, {b_expr}, {c_expr})"),
                Fused::MulSub => format!("fma({a_expr}, {b_expr}, -({c_expr}))"),
                Fused::NegMulAdd => format!("fma(-({a_expr}), {b_expr}, {c_expr})"),
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = {expr};", dst_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::FloatNegate(v) => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (v_expr, _) = expect_ssa(vals, *v)?;
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = (-{v_expr});", dst_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::FloatSqrt(v) => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (v_expr, _) = expect_ssa(vals, *v)?;
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = sqrt({v_expr});", dst_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::FloatRound { mode, value } => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (v_expr, _) = expect_ssa(vals, *value)?;
            let fn_name = match mode {
                Rounding::Floor => "floor",
                Rounding::Ceil => "ceil",
                Rounding::Trunc => "trunc",
                Rounding::Nearest => "rint",
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(
                out,
                "const {} {var} = {fn_name}({v_expr});",
                dst_ty.msl_name()
            );
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::FloatBits(v) => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (v_expr, _) = expect_ssa(vals, *v)?;
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(
                out,
                "const {} {var} = as_type<{}>({v_expr});",
                dst_ty.msl_name(),
                dst_ty.msl_name()
            );
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::FloatFromBits(v) => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (v_expr, _) = expect_ssa(vals, *v)?;
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(
                out,
                "const {} {var} = as_type<{}>({v_expr});",
                dst_ty.msl_name(),
                dst_ty.msl_name()
            );
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::FloatCompare { op, a, b } => {
            let r = inst.results[0];
            let (a_expr, _) = expect_ssa(vals, *a)?;
            let (b_expr, _) = expect_ssa(vals, *b)?;
            let sym = match op {
                FloatCompare::Equal => "==",
                FloatCompare::NotEqual => "!=",
                FloatCompare::Less => "<",
                FloatCompare::LessEqual => "<=",
                FloatCompare::Greater => ">",
                FloatCompare::GreaterEqual => ">=",
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const bool {var} = ({a_expr} {sym} {b_expr});");
            vals.insert(r, MslVal::Ssa(var, MslTy::Bool));
        }
        Op::FloatFromInt { signed, value } => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (v_expr, v_ty) = expect_ssa(vals, *value)?;
            let src = if v_ty == MslTy::Bool {
                ensure_u32(v_expr, v_ty)
            } else {
                v_expr.to_string()
            };
            let conv = if *signed {
                match v_ty {
                    MslTy::U64 => format!("float(long({src}))"),
                    _ => format!("float({})", sign_extend_i32(&src, func.types[value.0])),
                }
            } else {
                format!("float({src})")
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = {conv};", dst_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::IntFromFloat { signed, value } => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (v_expr, _) = expect_ssa(vals, *value)?;
            let conv = match (*signed, dst_ty) {
                (true, MslTy::U64) => format!("ulong(long({v_expr}))"),
                (false, MslTy::U64) => format!("ulong({v_expr})"),
                (true, _) => format!("uint(int({v_expr}))"),
                (false, _) => format!("uint({v_expr})"),
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = {conv};", dst_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::FloatResize(v) => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (v_expr, _) = expect_ssa(vals, *v)?;
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = {v_expr};", dst_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::Widen { signed, value } => {
            let r = inst.results[0];
            let src_ir = func.types[value.0];
            let dst_ir = func.types[r.0];
            let dst_ty = scalar_to_msl_ty(dst_ir)?;
            let (v_expr, v_ty) = expect_ssa(vals, *value)?;
            let expr = match (v_ty, dst_ty) {
                (MslTy::Bool, MslTy::U32) => format!("({v_expr} ? 1u : 0u)"),
                (MslTy::Bool, MslTy::U64) => format!("({v_expr} ? 1ul : 0ul)"),
                (MslTy::U32, MslTy::U64) => {
                    if *signed {
                        let sext = sign_extend_i32(v_expr, src_ir);
                        format!("ulong(long({sext}))")
                    } else {
                        format!("ulong({v_expr})")
                    }
                }
                (MslTy::U32, MslTy::U32) => {
                    if *signed
                        && let (Type::Int(sb), Type::Int(db)) = (src_ir, dst_ir)
                        && sb.count() < 32
                        && db.count() > sb.count()
                    {
                        let sext = sign_extend_i32(v_expr, src_ir);
                        if db.count() < 32 {
                            let mask = (1u32 << db.count()) - 1;
                            format!("(uint({sext}) & {mask}u)")
                        } else {
                            format!("uint({sext})")
                        }
                    } else {
                        v_expr.to_string()
                    }
                }
                _ => v_expr.to_string(),
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = {expr};", dst_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::Narrow(value) => {
            let r = inst.results[0];
            let dst_ir = func.types[r.0];
            let dst_ty = scalar_to_msl_ty(dst_ir)?;
            let (v_expr, v_ty) = expect_ssa(vals, *value)?;
            let mut expr = match (v_ty, dst_ty) {
                (MslTy::U64, MslTy::U32) => format!("uint({v_expr})"),
                (MslTy::Bool, MslTy::U32) => format!("({v_expr} ? 1u : 0u)"),
                _ => v_expr.to_string(),
            };
            if dst_ty == MslTy::U32
                && let Type::Int(db) = dst_ir
                && db.count() < 32
            {
                let mask = (1u32 << db.count()) - 1;
                expr = format!("(({expr}) & {mask}u)");
            }
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = {expr};", dst_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::Choose {
            on,
            then,
            otherwise,
        } => {
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (c_expr, c_ty) = expect_ssa(vals, *on)?;
            let cond_bool = ensure_bool(c_expr, c_ty);
            let (t_expr, t_ty) = expect_ssa(vals, *then)?;
            let (o_expr, o_ty) = expect_ssa(vals, *otherwise)?;
            let t_val = ensure_matching(t_expr, t_ty, dst_ty);
            let o_val = ensure_matching(o_expr, o_ty, dst_ty);
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(
                out,
                "const {} {var} = ({cond_bool} ? {t_val} : {o_val});",
                dst_ty.msl_name()
            );
            vals.insert(r, MslVal::Ssa(var, dst_ty));
        }
        Op::Load { address, .. } => {
            let r = inst.results[0];
            let (buf_idx, elem_idx_expr) = match vals.get(address) {
                Some(MslVal::BufferBase(buf_idx)) => (*buf_idx, "0u".to_string()),
                Some(MslVal::BufferAddr {
                    buf_idx,
                    byte_offset,
                }) => {
                    let stride = all_buffers[*buf_idx].element.byte_stride();
                    let idx_expr = if stride == 1 {
                        byte_offset.clone()
                    } else {
                        format!("(({byte_offset}) / {stride}u)")
                    };
                    (*buf_idx, idx_expr)
                }
                _ => return Err("load from non-buffer address in MSL kernel".to_string()),
            };
            let buf = all_buffers[buf_idx];
            let buf_name = &buf_names[buf_idx];
            let (var_ty, load_expr) = match buf.element {
                ElementType::F32 => (MslTy::F32, format!("{buf_name}[{elem_idx_expr}]")),
                ElementType::U32 => (MslTy::U32, format!("{buf_name}[{elem_idx_expr}]")),
                ElementType::I32 => (MslTy::U32, format!("uint({buf_name}[{elem_idx_expr}])")),
                ElementType::F64 => {
                    return Err(
                        "f64 / double is not supported in Metal Shading Language compute kernels"
                            .into(),
                    );
                }
            };
            let var = format!("v{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "const {} {var} = {load_expr};", var_ty.msl_name());
            vals.insert(r, MslVal::Ssa(var, var_ty));
        }
        other => {
            return Err(format!(
                "unsupported scalar IR instruction in MSL kernel: {other:?}"
            ));
        }
    }
    Ok(())
}

/// Structurally validates a generated MSL compute shader source string:
/// checks required Metal headers, `kernel void` entry point, contiguous
/// `[[buffer(N)]]` bindings, grid/threadgroup thread position attributes,
/// balanced delimiters, and absence of unsupported `double`.
pub fn validate_msl(source: &str) -> Result<MslSummary, String> {
    if !source.contains("#include <metal_stdlib>") {
        return Err("MSL source missing `#include <metal_stdlib>`".to_string());
    }
    if !source.contains("using namespace metal;") {
        return Err("MSL source missing `using namespace metal;`".to_string());
    }

    // Check balanced braces and parentheses.
    let mut brace_depth: i32 = 0;
    let mut paren_depth: i32 = 0;
    for ch in source.chars() {
        match ch {
            '{' => brace_depth += 1,
            '}' => {
                brace_depth -= 1;
                if brace_depth < 0 {
                    return Err("unbalanced `}` in MSL source".to_string());
                }
            }
            '(' => paren_depth += 1,
            ')' => {
                paren_depth -= 1;
                if paren_depth < 0 {
                    return Err("unbalanced `)` in MSL source".to_string());
                }
            }
            _ => {}
        }
    }
    if brace_depth != 0 {
        return Err(format!("unclosed `{{` in MSL source (depth={brace_depth})"));
    }
    if paren_depth != 0 {
        return Err(format!("unclosed `(` in MSL source (depth={paren_depth})"));
    }

    // Extract `kernel void <entry_point>(`.
    let kernel_pos = source
        .find("kernel void ")
        .ok_or_else(|| "MSL source missing `kernel void` entry point".to_string())?;
    let after_kw = &source[kernel_pos + "kernel void ".len()..];
    let paren_pos = after_kw
        .find('(')
        .ok_or_else(|| "MSL kernel entry point missing parameter list".to_string())?;
    let entry_point = after_kw[..paren_pos].trim().to_string();
    if entry_point.is_empty()
        || !entry_point
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(format!("invalid MSL entry point name: `{entry_point}`"));
    }

    // Extract all `[[buffer(N)]]` attributes.
    let mut buffer_bindings = Vec::new();
    let mut rest = source;
    while let Some(pos) = rest.find("[[buffer(") {
        let tail = &rest[pos + "[[buffer(".len()..];
        let end = tail
            .find(")]]")
            .ok_or_else(|| "malformed `[[buffer(...)]]` attribute in MSL source".to_string())?;
        let idx: u32 = tail[..end]
            .trim()
            .parse()
            .map_err(|_| format!("invalid buffer index `{}` in MSL source", &tail[..end]))?;
        buffer_bindings.push(idx);
        rest = &tail[end + ")]]".len()..];
    }
    if buffer_bindings.is_empty() {
        return Err("MSL compute kernel has no `[[buffer(N)]]` bindings".to_string());
    }
    for (expected, &got) in buffer_bindings.iter().enumerate() {
        if got != expected as u32 {
            return Err(format!(
                "expected contiguous `[[buffer({expected})]]`, found `[[buffer({got})]]`"
            ));
        }
    }

    let has_grid = source.contains("[[thread_position_in_grid]]");
    let has_tg = source.contains("[[thread_position_in_threadgroup]]");
    if !has_grid && !has_tg {
        return Err(
            "MSL compute kernel missing `[[thread_position_in_grid]]` or `[[thread_position_in_threadgroup]]`"
                .to_string(),
        );
    }

    let is_reduction = has_tg;
    if is_reduction {
        if !source.contains("threadgroup ") {
            return Err("MSL reduction kernel missing `threadgroup` shared memory".to_string());
        }
        if !source.contains("threadgroup_barrier(mem_flags::mem_threadgroup)") {
            return Err(
                "MSL reduction kernel missing `threadgroup_barrier(mem_flags::mem_threadgroup)`"
                    .to_string(),
            );
        }
    }

    // Ensure no `double` type leaked into MSL source.
    for token in source.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if token == "double" {
            return Err("MSL compute kernel contains unsupported `double` type".to_string());
        }
    }

    Ok(MslSummary {
        entry_point,
        buffer_bindings,
        is_reduction,
        line_count: source.lines().count(),
    })
}
