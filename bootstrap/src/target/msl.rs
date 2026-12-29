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
    BufferBinding, DEFAULT_LOCAL_SIZE, ElementType, GEMM_TILE, GPU_INTRINSIC_COS,
    GPU_INTRINSIC_EXP, GPU_INTRINSIC_LN, GPU_INTRINSIC_SIN, GemmSpec, GraphicsPipelineSpec,
    KernelSpec, ReductionKind, ShaderField, ShaderType, StructuredCfg, analyze_structured_cfg,
    find_selection_merge_acyclic,
};

/// A compiled MSL compute kernel paired with its kernel metadata.
#[derive(Clone, Debug)]
pub struct CompiledMslKernel {
    pub spec: KernelSpec,
    pub entry_point: String,
    pub source: String,
}

/// A compiled MSL graphics pipeline (vertex + fragment functions in one MSL
/// library source) paired with its interface metadata.
#[derive(Clone, Debug)]
pub struct CompiledMslGraphicsPipeline {
    pub spec: GraphicsPipelineSpec,
    pub vertex_entry: String,
    pub fragment_entry: String,
    pub source: String,
}

impl CompiledMslGraphicsPipeline {
    pub fn vertex_entry(&self) -> &str {
        &self.vertex_entry
    }

    pub fn fragment_entry(&self) -> &str {
        &self.fragment_entry
    }

    pub fn source(&self) -> &str {
        &self.source
    }
}

/// Summary returned by [`validate_msl_graphics`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MslGraphicsSummary {
    pub vertex_entry: String,
    pub fragment_entry: String,
    pub vertex_attributes: Vec<u32>,
    pub has_uniforms: bool,
    pub has_position: bool,
    pub line_count: usize,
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
        if let Some(ref gemm) = self.spec.gemm {
            let (bm, bn, _, _, _) = msl_gemm_tile_config(gemm);
            return (
                gemm.n.max(1).div_ceil(bn),
                gemm.m.max(1).div_ceil(bm),
                gemm.batch.max(1),
            );
        }
        match self.spec.reduction {
            ReductionKind::None => {
                let lx = self.spec.local_size[0].max(1);
                let groups = self.spec.total_elements.max(1).div_ceil(lx);
                (groups, 1, 1)
            }
            ReductionKind::Sum | ReductionKind::Mean => (self.spec.output.len.max(1), 1, 1),
        }
    }

    /// Threads per threadgroup `(x, y, z)` for
    /// `dispatchThreadgroups:threadsPerThreadgroup:`.
    pub fn threads_per_threadgroup(&self) -> (u32, u32, u32) {
        if let Some(ref gemm) = self.spec.gemm {
            // 4 simdgroups (128 threads) across all tiers (`1x1`, `2x2`, or
            // `4x4` `simdgroup_float8x8` accumulators per simdgroup).
            let (_, _, _, num_sg, _) = msl_gemm_tile_config(gemm);
            return (num_sg * 32, 1, 1);
        }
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
    pub is_tiled_gemm: bool,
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
    /// A thread-private local array frame (`thread uint fN[words]`) offset by `byte_offset`.
    FrameAddr { name: String, byte_offset: String },
}

fn elem_msl_type(et: ElementType) -> Result<&'static str, String> {
    match et {
        ElementType::F16 => Ok("half"),
        ElementType::F32 => Ok("float"),
        ElementType::I32 => Ok("int"),
        ElementType::U32 => Ok("uint"),
        ElementType::I64 => Ok("long"),
        ElementType::U64 => Ok("ulong"),
        ElementType::F64 => {
            Err("f64 / double is not supported in Metal Shading Language compute kernels".into())
        }
    }
}

/// MSL pointee type for `device [const] T* [[buffer(N)]]` parameters.
/// Metal forbids 64-bit integer pointee types (`long*`/`ulong*`) in `[[buffer]]`
/// arguments, so 64-bit integer buffers are bound as `uint*` and accessed as
/// little-endian `(lo, hi)` `uint` word pairs.
fn buf_elem_msl_type(et: ElementType) -> Result<&'static str, String> {
    match et {
        ElementType::I64 | ElementType::U64 => Ok("uint"),
        _ => elem_msl_type(et),
    }
}

fn elem_zero_literal(et: ElementType) -> Result<&'static str, String> {
    match et {
        ElementType::F16 | ElementType::F32 => Ok("0.0f"),
        ElementType::I32 => Ok("0"),
        ElementType::U32 => Ok("0u"),
        ElementType::I64 => Ok("0l"),
        ElementType::U64 => Ok("0ul"),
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

/// Selects the Metal threadgroup tile configuration `(BM, BN, BK, num_sg, sg_rows)`
/// for a tiled GEMM kernel (always 2 simdgroup columns, `sg_cols = num_sg / sg_rows = 2`):
/// - `64x64, BK=16`, 4 simdgroups (`2x2`, 128 threads, `4x4 = 16` `simdgroup_float8x8`
///   accumulators per simdgroup, double-buffered with 1 barrier/K-tile) for `M >= 128 && N >= 128`
/// - `32x32, BK=16`, 4 simdgroups (`2x2`, 128 threads, `2x2 = 4` accumulators) for `M >= 64 && N >= 64`
/// - `16x16, BK=16`, 4 simdgroups (`2x2`, 128 threads, `1x1 = 1` accumulator) for smaller matrices
pub(crate) fn msl_gemm_tile_config(gemm: &GemmSpec) -> (u32, u32, u32, u32, u32) {
    if gemm.m >= 128 && gemm.n >= 128 {
        (64, 64, GEMM_TILE, 4, 2)
    } else if gemm.m >= 64 && gemm.n >= 64 {
        (32, 32, GEMM_TILE, 4, 2)
    } else {
        (GEMM_TILE, GEMM_TILE, GEMM_TILE, 4, 2)
    }
}

/// L2-cache-friendly 2D threadgroup swizzle for tiled GEMM grids.
///
/// When both grid dimensions are at least 4 (`grid_x >= 4 && grid_y >= 4`),
/// remaps `(tg_x, tg_y)` into vertical strips of `group_m = min(8, grid_y)`
/// rows traversed column-major so concurrent threadgroups share `A` and `B`
/// stripes in L2 cache. Strict bijection over `[0, grid_x) x [0, grid_y)`
/// even when `grid_y` is not a multiple of `group_m`.
pub fn swizzle_gemm_threadgroup(tg_x: u32, tg_y: u32, grid_x: u32, grid_y: u32) -> (u32, u32) {
    if grid_x < 4 || grid_y < 4 {
        return (tg_x, tg_y);
    }
    let group_m = 8u32.min(grid_y);
    let linear_id = tg_y * grid_x + tg_x;
    let group_size = group_m * grid_x;
    let group_id = linear_id / group_size;
    let first_m = group_id * group_m;
    let cur_group_m = group_m.min(grid_y - first_m);
    let in_group = linear_id - group_id * group_size;
    let swizzled_y = first_m + (in_group % cur_group_m);
    let swizzled_x = in_group / cur_group_m;
    (swizzled_x, swizzled_y)
}

/// Emits a 2D/batched tiled Metal `simdgroup_matrix` GEMM compute kernel:
/// `C[b, row, col] = sum_{k=0..K} A[b, row, k] * B[b, k, col] (+ bias[col])`
/// using tiered 4-simdgroup (128-thread) output tiles (`16x16` / `32x32`
/// single-buffered, or `64x64` double-buffered with `4x4` accumulators per
/// simdgroup, `BK = 16`, and one `threadgroup_barrier` per K-tile), 2D L2-cache
/// threadgroup swizzling for grids `>= 4x4`, compile-time branch-free interior
/// fast paths when `(M, N, K)` are exact tile multiples, vectorized
/// `float4`/`half4` global loads and `threadgroup` stores, register-prefetched
/// global->shared double-buffering, pipelined `simdgroup_load` overlapped with
/// `simdgroup_multiply_accumulate`, padded bank-conflict-free `threadgroup`
/// tiles, direct `simdgroup_store` for interior `f32` tiles, zero-padded bounds
/// checks for arbitrary non-tile-multiple shapes, `f32` accumulation for `half`
/// (`f16`) and `float` (`f32`) buffers, and a `#else` scalar fallback for
/// non-Apple7 Metal GPUs (`SMITH_NO_SIMDGROUP_MATRIX`).
fn emit_tiled_gemm_kernel(spec: &KernelSpec, gemm: &GemmSpec) -> Result<CompiledMslKernel, String> {
    let entry_point = sanitize_ident(&spec.name);
    let out_elem = spec.output.element;
    let out_elem_msl = elem_msl_type(out_elem)?;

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

    let a_buf = &buf_names[gemm.a_input];
    let b_buf = &buf_names[gemm.b_input];
    let a_elem = all_buffers[gemm.a_input].element;
    let b_elem = all_buffers[gemm.b_input].element;
    let a_elem_msl = elem_msl_type(a_elem)?;
    let b_elem_msl = elem_msl_type(b_elem)?;
    let native_f16_tiles = a_elem == ElementType::F16 && b_elem == ElementType::F16;
    let tile_msl = if native_f16_tiles { "half" } else { "float" };
    let vec4_msl = if native_f16_tiles { "half4" } else { "float4" };
    let frag_msl = if native_f16_tiles {
        "simdgroup_half8x8"
    } else {
        "simdgroup_float8x8"
    };
    let (bm, bn, bk, num_sg, sg_rows) = msl_gemm_tile_config(gemm);
    let double_buffer = bm >= 64;
    let num_threads = num_sg * 32;
    let sg_cols = num_sg / sg_rows; // 2
    // Pad larger tiles by 16 bytes (4 floats or 8 halfs) per row to eliminate
    // shared-memory bank conflicts during `simdgroup_load`, while keeping
    // `16x16` compact (`256`).
    let pad: u32 = if native_f16_tiles { 8 } else { 4 };
    let a_stride = if bm == GEMM_TILE { bk } else { bk + pad };
    let b_stride = if bn == GEMM_TILE { bn } else { bn + pad };
    let tile_a_elems = bm * a_stride;
    let tile_b_elems = bk * b_stride;
    let sg_stage_elems = num_sg * 64;
    let a_load_elems = bm * bk;
    let b_load_elems = bk * bn;
    let bk_shift = bk.trailing_zeros();
    let bk_mask = bk - 1;
    let bn_shift = bn.trailing_zeros();
    let bn_mask = bn - 1;
    let sg_m = bm / sg_rows;
    let sg_n = bn / sg_cols;
    let sg_m_tiles = sg_m / 8;
    let sg_n_tiles = sg_n / 8;
    let elems_per_thread = (bm * bn) / num_threads;

    let grid_x = gemm.n.max(1).div_ceil(bn);
    let grid_y = gemm.m.max(1).div_ceil(bm);
    let use_swizzle = grid_x >= 4 && grid_y >= 4;
    let all_aligned = gemm.m > 0
        && gemm.n > 0
        && gemm.k > 0
        && gemm.m.is_multiple_of(bm)
        && gemm.n.is_multiple_of(bn)
        && gemm.k.is_multiple_of(bk);

    // Vectorized `float4`/`half4` global loads are safe whenever the operand
    // element type matches the tile type, the batch stride is a multiple of 4,
    // and the contiguous inner matrix dimension is a multiple of 4 (since
    // `tile_row`, `tile_col`, `k0`, and `MTLBuffer` base addresses are all
    // multiples of 4 elements).
    let a_elem_matches_tile = native_f16_tiles || a_elem == ElementType::F32;
    let b_elem_matches_tile = native_f16_tiles || b_elem == ElementType::F32;
    let a_inner_dim = if gemm.a_trans { gemm.m } else { gemm.k };
    let b_inner_dim = if gemm.b_trans { gemm.k } else { gemm.n };
    let a_can_vec4 = a_elem_matches_tile
        && gemm.a_batch_stride.is_multiple_of(4)
        && a_inner_dim.is_multiple_of(4);
    let b_can_vec4 = b_elem_matches_tile
        && gemm.b_batch_stride.is_multiple_of(4)
        && b_inner_dim.is_multiple_of(4);

    let store_expr = if out_elem == ElementType::F16 {
        "half(val)".to_string()
    } else {
        format!("{out_elem_msl}(val)")
    };
    let can_direct_store = out_elem == ElementType::F32 && gemm.bias_input.is_none();
    let need_subtile_store = !(can_direct_store && all_aligned);
    let bias_info: Option<(&str, &str)> = match gemm.bias_input {
        Some(idx) => Some((
            buf_names[idx].as_str(),
            elem_msl_type(all_buffers[idx].element)?,
        )),
        None => None,
    };

    let a_vec_elems = a_load_elems / 4;
    let b_vec_elems = b_load_elems / 4;
    let bk_vec = bk / 4;
    let bk_vec_shift = bk_vec.trailing_zeros();
    let bk_vec_mask = bk_vec - 1;
    let bm_vec = bm / 4;
    let bm_vec_shift = bm_vec.trailing_zeros();
    let bm_vec_mask = bm_vec - 1;
    let bn_vec = bn / 4;
    let bn_vec_shift = bn_vec.trailing_zeros();
    let bn_vec_mask = bn_vec - 1;

    // Register-prefetched double-buffered fast path for aligned 64x64 tiles:
    // hoists thread-local tile offsets outside the K-loop and overlaps async
    // `float4`/`half4` global loads into registers with `simdgroup_matrix`
    // compute before writing `tile_a[next_buf]`/`tile_b[next_buf]`.
    let fast_prefetch = double_buffer
        && all_aligned
        && a_can_vec4
        && b_can_vec4
        && a_vec_elems == num_threads * 2
        && b_vec_elems == num_threads * 2;

    let mut src = String::with_capacity(4096);
    src.push_str("#include <metal_stdlib>\n");
    src.push_str("#ifndef SMITH_NO_SIMDGROUP_MATRIX\n");
    src.push_str("#include <metal_simdgroup_matrix>\n");
    src.push_str("#endif\n");
    src.push_str("using namespace metal;\n\n");

    let a_idx = if gemm.a_trans {
        format!("a_base + k_a * {}u + r", gemm.m)
    } else {
        format!("a_base + r * {}u + k_a", gemm.k)
    };
    let b_idx = if gemm.b_trans {
        format!("b_base + c * {}u + k_b", gemm.k)
    } else {
        format!("b_base + k_b * {}u + c", gemm.n)
    };
    let a_load_expr = if native_f16_tiles {
        format!("{a_buf}[{a_idx}]")
    } else {
        format!("float({a_buf}[{a_idx}])")
    };
    let b_load_expr = if native_f16_tiles {
        format!("{b_buf}[{b_idx}]")
    } else {
        format!("float({b_buf}[{b_idx}])")
    };
    let tile_zero = if native_f16_tiles {
        "half(0.0f)"
    } else {
        "0.0f"
    };

    // Shared global->threadgroup tile loader helper (used by non-prefetched
    // paths and the `#else` scalar fallback to keep MSL compact).
    let same_ab = gemm.a_input == gemm.b_input;
    let emit_fast_loader_body = |out: &mut String, indent: &str| {
        if a_can_vec4 {
            let _ = writeln!(out, "{indent}#pragma unroll");
            let _ = writeln!(
                out,
                "{indent}for (uint v = tid; v < {a_vec_elems}u; v += {num_threads}u) {{"
            );
            if gemm.a_trans {
                let _ = writeln!(out, "{indent}    const uint lc = v >> {bm_vec_shift}u;");
                let _ = writeln!(
                    out,
                    "{indent}    const uint lr = (v & {bm_vec_mask}u) << 2u;"
                );
                let _ = writeln!(out, "{indent}    const uint r = tile_row + lr;");
                let _ = writeln!(out, "{indent}    const uint k_a = k0 + lc;");
                let _ = writeln!(
                    out,
                    "{indent}    const {vec4_msl} av = *(device const {vec4_msl}*)({a_buf} + a_base + k_a * {}u + r);",
                    gemm.m
                );
                let _ = writeln!(out, "{indent}    tile_a[lr * {a_stride}u + lc] = av.x;");
                let _ = writeln!(
                    out,
                    "{indent}    tile_a[(lr + 1u) * {a_stride}u + lc] = av.y;"
                );
                let _ = writeln!(
                    out,
                    "{indent}    tile_a[(lr + 2u) * {a_stride}u + lc] = av.z;"
                );
                let _ = writeln!(
                    out,
                    "{indent}    tile_a[(lr + 3u) * {a_stride}u + lc] = av.w;"
                );
            } else {
                let _ = writeln!(out, "{indent}    const uint lr = v >> {bk_vec_shift}u;");
                let _ = writeln!(
                    out,
                    "{indent}    const uint lc = (v & {bk_vec_mask}u) << 2u;"
                );
                let _ = writeln!(out, "{indent}    const uint r = tile_row + lr;");
                let _ = writeln!(out, "{indent}    const uint k_a = k0 + lc;");
                let _ = writeln!(
                    out,
                    "{indent}    const {vec4_msl} av = *(device const {vec4_msl}*)({a_buf} + a_base + r * {}u + k_a);",
                    gemm.k
                );
                let _ = writeln!(
                    out,
                    "{indent}    *(threadgroup {vec4_msl}*)(tile_a + lr * {a_stride}u + lc) = av;"
                );
            }
            let _ = writeln!(out, "{indent}}}");
        } else {
            let _ = writeln!(
                out,
                "{indent}for (uint e = tid; e < {a_load_elems}u; e += {num_threads}u) {{"
            );
            let _ = writeln!(out, "{indent}    const uint lr = e >> {bk_shift}u;");
            let _ = writeln!(out, "{indent}    const uint lc = e & {bk_mask}u;");
            let _ = writeln!(out, "{indent}    const uint r = tile_row + lr;");
            let _ = writeln!(out, "{indent}    const uint k_a = k0 + lc;");
            let _ = writeln!(
                out,
                "{indent}    tile_a[lr * {a_stride}u + lc] = {a_load_expr};"
            );
            let _ = writeln!(out, "{indent}}}");
        }
        if b_can_vec4 {
            let _ = writeln!(out, "{indent}#pragma unroll");
            let _ = writeln!(
                out,
                "{indent}for (uint v = tid; v < {b_vec_elems}u; v += {num_threads}u) {{"
            );
            if gemm.b_trans {
                let _ = writeln!(out, "{indent}    const uint lc = v >> {bk_vec_shift}u;");
                let _ = writeln!(
                    out,
                    "{indent}    const uint lr = (v & {bk_vec_mask}u) << 2u;"
                );
                let _ = writeln!(out, "{indent}    const uint k_b = k0 + lr;");
                let _ = writeln!(out, "{indent}    const uint c = tile_col + lc;");
                let _ = writeln!(
                    out,
                    "{indent}    const {vec4_msl} bv = *(device const {vec4_msl}*)({b_buf} + b_base + c * {}u + k_b);",
                    gemm.k
                );
                let _ = writeln!(out, "{indent}    tile_b[lr * {b_stride}u + lc] = bv.x;");
                let _ = writeln!(
                    out,
                    "{indent}    tile_b[(lr + 1u) * {b_stride}u + lc] = bv.y;"
                );
                let _ = writeln!(
                    out,
                    "{indent}    tile_b[(lr + 2u) * {b_stride}u + lc] = bv.z;"
                );
                let _ = writeln!(
                    out,
                    "{indent}    tile_b[(lr + 3u) * {b_stride}u + lc] = bv.w;"
                );
            } else {
                let _ = writeln!(out, "{indent}    const uint lr = v >> {bn_vec_shift}u;");
                let _ = writeln!(
                    out,
                    "{indent}    const uint lc = (v & {bn_vec_mask}u) << 2u;"
                );
                let _ = writeln!(out, "{indent}    const uint k_b = k0 + lr;");
                let _ = writeln!(out, "{indent}    const uint c = tile_col + lc;");
                let _ = writeln!(
                    out,
                    "{indent}    const {vec4_msl} bv = *(device const {vec4_msl}*)({b_buf} + b_base + k_b * {}u + c);",
                    gemm.n
                );
                let _ = writeln!(
                    out,
                    "{indent}    *(threadgroup {vec4_msl}*)(tile_b + lr * {b_stride}u + lc) = bv;"
                );
            }
            let _ = writeln!(out, "{indent}}}");
        } else {
            let _ = writeln!(
                out,
                "{indent}for (uint e = tid; e < {b_load_elems}u; e += {num_threads}u) {{"
            );
            let _ = writeln!(out, "{indent}    const uint lr = e >> {bn_shift}u;");
            let _ = writeln!(out, "{indent}    const uint lc = e & {bn_mask}u;");
            let _ = writeln!(out, "{indent}    const uint k_b = k0 + lr;");
            let _ = writeln!(out, "{indent}    const uint c = tile_col + lc;");
            let _ = writeln!(
                out,
                "{indent}    tile_b[lr * {b_stride}u + lc] = {b_load_expr};"
            );
            let _ = writeln!(out, "{indent}}}");
        }
    };

    if fast_prefetch {
        src.push_str("#ifdef SMITH_NO_SIMDGROUP_MATRIX\n");
    }
    let _ = writeln!(src, "static inline void {entry_point}_load_tile(");
    let _ = writeln!(src, "    device const {a_elem_msl}* {a_buf},");
    if !same_ab {
        let _ = writeln!(src, "    device const {b_elem_msl}* {b_buf},");
    }
    let _ = writeln!(src, "    threadgroup {tile_msl}* tile_a,");
    let _ = writeln!(src, "    threadgroup {tile_msl}* tile_b,");
    src.push_str("    uint a_base,\n");
    src.push_str("    uint b_base,\n");
    src.push_str("    uint tile_row,\n");
    src.push_str("    uint tile_col,\n");
    src.push_str("    uint k0,\n");
    if all_aligned {
        src.push_str("    uint tid\n");
        src.push_str(") {\n");
        emit_fast_loader_body(&mut src, "    ");
        src.push_str("}\n");
    } else {
        src.push_str("    uint tid,\n");
        src.push_str("    bool full_tile\n");
        src.push_str(") {\n");
        let _ = writeln!(src, "    if (full_tile && k0 + {bk}u <= {}u) {{", gemm.k);
        emit_fast_loader_body(&mut src, "        ");
        src.push_str("    } else {\n");
        let _ = writeln!(
            src,
            "        for (uint e = tid; e < {a_load_elems}u; e += {num_threads}u) {{"
        );
        let _ = writeln!(src, "            const uint lr = e >> {bk_shift}u;");
        let _ = writeln!(src, "            const uint lc = e & {bk_mask}u;");
        src.push_str("            const uint r = tile_row + lr;\n");
        src.push_str("            const uint k_a = k0 + lc;\n");
        let _ = writeln!(
            src,
            "            tile_a[lr * {a_stride}u + lc] = (r < {}u && k_a < {}u) ? {a_load_expr} : {tile_zero};",
            gemm.m, gemm.k
        );
        src.push_str("        }\n");
        let _ = writeln!(
            src,
            "        for (uint e = tid; e < {b_load_elems}u; e += {num_threads}u) {{"
        );
        let _ = writeln!(src, "            const uint lr = e >> {bn_shift}u;");
        let _ = writeln!(src, "            const uint lc = e & {bn_mask}u;");
        src.push_str("            const uint k_b = k0 + lr;\n");
        src.push_str("            const uint c = tile_col + lc;\n");
        let _ = writeln!(
            src,
            "            tile_b[lr * {b_stride}u + lc] = (k_b < {}u && c < {}u) ? {b_load_expr} : {tile_zero};",
            gemm.k, gemm.n
        );
        src.push_str("        }\n");
        src.push_str("    }\n");
        src.push_str("}\n");
    }
    if fast_prefetch {
        src.push_str("#endif\n");
    }
    src.push('\n');

    let load_buf_args = if same_ab {
        format!("{a_buf}, ")
    } else {
        format!("{a_buf}, {b_buf}, ")
    };
    let load_tail_args = if all_aligned { "tid" } else { "tid, full_tile" };

    // Staged 8x8 sub-tile store helper (reuses `tile_a` / `tile_a[0]` for f32
    // tiles, or `sg_stage` for native half tiles) for edge tiles, `f16` output,
    // or fused bias epilogues. Omitted when direct `simdgroup_store` handles
    // every tile unconditionally.
    if need_subtile_store {
        src.push_str("#ifndef SMITH_NO_SIMDGROUP_MATRIX\n");
        let _ = writeln!(src, "static inline void {entry_point}_store_subtile(");
        src.push_str("    simdgroup_float8x8 frag,\n");
        src.push_str("    threadgroup float* sg_buf,\n");
        let _ = writeln!(src, "    device {out_elem_msl}* out_buf,");
        if let Some((_, bias_msl)) = bias_info {
            let _ = writeln!(src, "    device const {bias_msl}* bias_buf,");
        }
        src.push_str("    uint c_base,\n");
        src.push_str("    uint r0,\n");
        src.push_str("    uint c0,\n");
        src.push_str("    uint lane_id\n");
        src.push_str(") {\n");
        src.push_str("    simdgroup_store(frag, sg_buf, 8u);\n");
        src.push_str("    simdgroup_barrier(mem_flags::mem_threadgroup);\n");
        src.push_str("    #pragma unroll\n");
        src.push_str("    for (uint e = lane_id; e < 64u; e += 32u) {\n");
        src.push_str("        const uint lr = e >> 3u;\n");
        src.push_str("        const uint lc = e & 7u;\n");
        src.push_str("        const uint r = r0 + lr;\n");
        src.push_str("        const uint c = c0 + lc;\n");
        if all_aligned {
            src.push_str("        float val = sg_buf[e];\n");
            if bias_info.is_some() {
                src.push_str("        val = val + float(bias_buf[c]);\n");
            }
            let _ = writeln!(
                src,
                "        out_buf[c_base + r * {}u + c] = {store_expr};",
                gemm.n
            );
        } else {
            let _ = writeln!(src, "        if (r < {}u && c < {}u) {{", gemm.m, gemm.n);
            src.push_str("            float val = sg_buf[e];\n");
            if bias_info.is_some() {
                src.push_str("            val = val + float(bias_buf[c]);\n");
            }
            let _ = writeln!(
                src,
                "            out_buf[c_base + r * {}u + c] = {store_expr};",
                gemm.n
            );
            src.push_str("        }\n");
        }
        src.push_str("    }\n");
        src.push_str("    simdgroup_barrier(mem_flags::mem_threadgroup);\n");
        src.push_str("}\n");
        src.push_str("#endif\n\n");
    }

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
    src.push_str("    uint3 tg_id [[threadgroup_position_in_grid]],\n");
    src.push_str("    uint tid [[thread_index_in_threadgroup]],\n");
    src.push_str("    uint sg_id [[simdgroup_index_in_threadgroup]],\n");
    src.push_str("    uint lane_id [[thread_index_in_simdgroup]]\n");
    src.push_str(") {\n");

    if double_buffer {
        let _ = writeln!(
            src,
            "    alignas(16) threadgroup {tile_msl} tile_a[2][{tile_a_elems}];"
        );
        let _ = writeln!(
            src,
            "    alignas(16) threadgroup {tile_msl} tile_b[2][{tile_b_elems}];"
        );
    } else {
        let _ = writeln!(
            src,
            "    alignas(16) threadgroup {tile_msl} tile_a[{tile_a_elems}];"
        );
        let _ = writeln!(
            src,
            "    alignas(16) threadgroup {tile_msl} tile_b[{tile_b_elems}];"
        );
    }
    if native_f16_tiles {
        src.push_str("#ifndef SMITH_NO_SIMDGROUP_MATRIX\n");
        let _ = writeln!(src, "    threadgroup float sg_stage[{sg_stage_elems}];");
        src.push_str("#endif\n");
    }
    if use_swizzle {
        let group_m = 8u32.min(grid_y);
        let group_size = group_m * grid_x;
        let _ = writeln!(
            src,
            "    const uint linear_id = tg_id.y * {grid_x}u + tg_id.x;"
        );
        let _ = writeln!(src, "    const uint group_id = linear_id / {group_size}u;");
        let _ = writeln!(src, "    const uint first_m = group_id * {group_m}u;");
        let _ = writeln!(
            src,
            "    const uint in_group = linear_id - group_id * {group_size}u;"
        );
        if grid_y.is_multiple_of(group_m) {
            let _ = writeln!(
                src,
                "    const uint swizzled_y = first_m + (in_group % {group_m}u);"
            );
            let _ = writeln!(src, "    const uint swizzled_x = in_group / {group_m}u;");
        } else {
            let _ = writeln!(
                src,
                "    const uint cur_group_m = min({group_m}u, {grid_y}u - first_m);"
            );
            let _ = writeln!(
                src,
                "    const uint swizzled_y = first_m + (in_group % cur_group_m);"
            );
            let _ = writeln!(src, "    const uint swizzled_x = in_group / cur_group_m;");
        }
        let _ = writeln!(src, "    const uint tile_row = swizzled_y * {bm}u;");
        let _ = writeln!(src, "    const uint tile_col = swizzled_x * {bn}u;");
    } else {
        let _ = writeln!(src, "    const uint tile_row = tg_id.y * {bm}u;");
        let _ = writeln!(src, "    const uint tile_col = tg_id.x * {bn}u;");
    }
    if !all_aligned {
        let _ = writeln!(
            src,
            "    const bool full_tile = (tile_row + {bm}u <= {}u) && (tile_col + {bn}u <= {}u);",
            gemm.m, gemm.n
        );
    }

    if gemm.a_batch_stride > 0 {
        let _ = writeln!(
            src,
            "    const uint a_base = tg_id.z * {}u;",
            gemm.a_batch_stride
        );
    } else {
        src.push_str("    const uint a_base = 0u;\n");
    }
    if gemm.b_batch_stride > 0 {
        let _ = writeln!(
            src,
            "    const uint b_base = tg_id.z * {}u;",
            gemm.b_batch_stride
        );
    } else {
        src.push_str("    const uint b_base = 0u;\n");
    }
    if gemm.batch > 1 {
        let _ = writeln!(
            src,
            "    const uint c_base = tg_id.z * {}u;",
            gemm.m * gemm.n
        );
    } else {
        src.push_str("    const uint c_base = 0u;\n");
    }

    // Helper to emit pipelined `simdgroup_load` + `simdgroup_multiply_accumulate`
    // for a `BK`-deep tile: loads `k_sub = 0` fragments up front, then overlaps
    // each subsequent `k_sub + 8` `simdgroup_load` immediately after the last
    // FMA consumer of each `a_{mi}` and `b_{ni}` fragment (zero extra fragment
    // registers, hiding `threadgroup` load latency behind `simdgroup` FMAs).
    let emit_pipelined_sg_compute = |out: &mut String, tile_a_read: &str, tile_b_read: &str| {
        let _ = writeln!(out, "        if (sg_id < {num_sg}u) {{");
        for mi in 0..sg_m_tiles {
            let _ = writeln!(out, "            {frag_msl} a_{mi};");
        }
        for ni in 0..sg_n_tiles {
            let _ = writeln!(out, "            {frag_msl} b_{ni};");
        }
        for mi in 0..sg_m_tiles {
            let row_off = mi * 8;
            let _ = writeln!(
                out,
                "            simdgroup_load(a_{mi}, {tile_a_read} + (sg_row + {row_off}u) * {a_stride}u, {a_stride}u);"
            );
        }
        for ni in 0..sg_n_tiles {
            let col_off = ni * 8;
            let _ = writeln!(
                out,
                "            simdgroup_load(b_{ni}, {tile_b_read} + sg_col + {col_off}u, {b_stride}u);"
            );
        }
        let mut k_sub = 0u32;
        while k_sub < bk {
            let next_k = k_sub + 8;
            let has_next_k = next_k < bk;
            for mi in 0..sg_m_tiles {
                for ni in 0..sg_n_tiles {
                    let _ = writeln!(
                        out,
                        "            simdgroup_multiply_accumulate(acc_{mi}_{ni}, a_{mi}, b_{ni}, acc_{mi}_{ni});"
                    );
                    if has_next_k && mi + 1 == sg_m_tiles {
                        let col_off = ni * 8;
                        let _ = writeln!(
                            out,
                            "            simdgroup_load(b_{ni}, {tile_b_read} + {next_k}u * {b_stride}u + sg_col + {col_off}u, {b_stride}u);"
                        );
                    }
                }
                if has_next_k {
                    let row_off = mi * 8;
                    let _ = writeln!(
                        out,
                        "            simdgroup_load(a_{mi}, {tile_a_read} + (sg_row + {row_off}u) * {a_stride}u + {next_k}u, {a_stride}u);"
                    );
                }
            }
            k_sub = next_k;
        }
        out.push_str("        }\n");
    };

    src.push_str("#ifndef SMITH_NO_SIMDGROUP_MATRIX\n");
    let _ = writeln!(src, "    const uint sg_row = (sg_id >> 1u) * {sg_m}u;");
    let _ = writeln!(src, "    const uint sg_col = (sg_id & 1u) * {sg_n}u;");
    for mi in 0..sg_m_tiles {
        for ni in 0..sg_n_tiles {
            let _ = writeln!(
                src,
                "    simdgroup_float8x8 acc_{mi}_{ni} = make_filled_simdgroup_matrix<float, 8, 8>(0.0f);"
            );
        }
    }

    if fast_prefetch {
        // Precompute loop-invariant per-thread global and shared offsets for
        // the two `float4`/`half4` loads of `A` and `B`.
        for idx in 0..2u32 {
            let v_expr = if idx == 0 {
                "tid".to_string()
            } else {
                format!("(tid + {num_threads}u)")
            };
            if gemm.a_trans {
                let _ = writeln!(
                    src,
                    "    const uint a_lc{idx} = {v_expr} >> {bm_vec_shift}u;"
                );
                let _ = writeln!(
                    src,
                    "    const uint a_lr{idx} = ({v_expr} & {bm_vec_mask}u) << 2u;"
                );
                let _ = writeln!(
                    src,
                    "    const uint a_goff{idx} = a_base + a_lc{idx} * {}u + (tile_row + a_lr{idx});",
                    gemm.m
                );
            } else {
                let _ = writeln!(
                    src,
                    "    const uint a_lr{idx} = {v_expr} >> {bk_vec_shift}u;"
                );
                let _ = writeln!(
                    src,
                    "    const uint a_lc{idx} = ({v_expr} & {bk_vec_mask}u) << 2u;"
                );
                let _ = writeln!(
                    src,
                    "    const uint a_goff{idx} = a_base + (tile_row + a_lr{idx}) * {}u + a_lc{idx};",
                    gemm.k
                );
            }
            let _ = writeln!(
                src,
                "    const uint a_toff{idx} = a_lr{idx} * {a_stride}u + a_lc{idx};"
            );
            if gemm.b_trans {
                let _ = writeln!(
                    src,
                    "    const uint b_lc{idx} = {v_expr} >> {bk_vec_shift}u;"
                );
                let _ = writeln!(
                    src,
                    "    const uint b_lr{idx} = ({v_expr} & {bk_vec_mask}u) << 2u;"
                );
                let _ = writeln!(
                    src,
                    "    const uint b_goff{idx} = b_base + (tile_col + b_lc{idx}) * {}u + b_lr{idx};",
                    gemm.k
                );
            } else {
                let _ = writeln!(
                    src,
                    "    const uint b_lr{idx} = {v_expr} >> {bn_vec_shift}u;"
                );
                let _ = writeln!(
                    src,
                    "    const uint b_lc{idx} = ({v_expr} & {bn_vec_mask}u) << 2u;"
                );
                let _ = writeln!(
                    src,
                    "    const uint b_goff{idx} = b_base + b_lr{idx} * {}u + (tile_col + b_lc{idx});",
                    gemm.n
                );
            }
            let _ = writeln!(
                src,
                "    const uint b_toff{idx} = b_lr{idx} * {b_stride}u + b_lc{idx};"
            );
        }

        let emit_store_pf = |out: &mut String, indent: &str, buf_expr: &str| {
            for idx in 0..2u32 {
                if gemm.a_trans {
                    let _ = writeln!(
                        out,
                        "{indent}tile_a[{buf_expr}][a_toff{idx}] = a_pf{idx}.x;"
                    );
                    let _ = writeln!(
                        out,
                        "{indent}tile_a[{buf_expr}][a_toff{idx} + {a_stride}u] = a_pf{idx}.y;"
                    );
                    let _ = writeln!(
                        out,
                        "{indent}tile_a[{buf_expr}][a_toff{idx} + {}u] = a_pf{idx}.z;",
                        a_stride * 2
                    );
                    let _ = writeln!(
                        out,
                        "{indent}tile_a[{buf_expr}][a_toff{idx} + {}u] = a_pf{idx}.w;",
                        a_stride * 3
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "{indent}*(threadgroup {vec4_msl}*)(tile_a[{buf_expr}] + a_toff{idx}) = a_pf{idx};"
                    );
                }
                if gemm.b_trans {
                    let _ = writeln!(
                        out,
                        "{indent}tile_b[{buf_expr}][b_toff{idx}] = b_pf{idx}.x;"
                    );
                    let _ = writeln!(
                        out,
                        "{indent}tile_b[{buf_expr}][b_toff{idx} + {b_stride}u] = b_pf{idx}.y;"
                    );
                    let _ = writeln!(
                        out,
                        "{indent}tile_b[{buf_expr}][b_toff{idx} + {}u] = b_pf{idx}.z;",
                        b_stride * 2
                    );
                    let _ = writeln!(
                        out,
                        "{indent}tile_b[{buf_expr}][b_toff{idx} + {}u] = b_pf{idx}.w;",
                        b_stride * 3
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "{indent}*(threadgroup {vec4_msl}*)(tile_b[{buf_expr}] + b_toff{idx}) = b_pf{idx};"
                    );
                }
            }
        };

        // Prologue: load K-tile 0 into `tile_a[0]` / `tile_b[0]`.
        let _ = writeln!(
            src,
            "    {vec4_msl} a_pf0 = *(device const {vec4_msl}*)({a_buf} + a_goff0);"
        );
        let _ = writeln!(
            src,
            "    {vec4_msl} a_pf1 = *(device const {vec4_msl}*)({a_buf} + a_goff1);"
        );
        let _ = writeln!(
            src,
            "    {vec4_msl} b_pf0 = *(device const {vec4_msl}*)({b_buf} + b_goff0);"
        );
        let _ = writeln!(
            src,
            "    {vec4_msl} b_pf1 = *(device const {vec4_msl}*)({b_buf} + b_goff1);"
        );
        emit_store_pf(&mut src, "    ", "0");
        src.push_str("    threadgroup_barrier(mem_flags::mem_threadgroup);\n");
        src.push_str("    uint buf = 0u;\n");
        let a_k_step = if gemm.a_trans {
            format!("next_k0 * {}u", gemm.m)
        } else {
            "next_k0".to_string()
        };
        let b_k_step = if gemm.b_trans {
            "next_k0".to_string()
        } else {
            format!("next_k0 * {}u", gemm.n)
        };
        let _ = writeln!(
            src,
            "    for (uint k0 = 0u; k0 < {}u; k0 += {bk}u) {{",
            gemm.k
        );
        src.push_str("        const uint next_buf = buf ^ 1u;\n");
        let _ = writeln!(src, "        const uint next_k0 = k0 + {bk}u;");
        let _ = writeln!(src, "        if (next_k0 < {}u) {{", gemm.k);
        let _ = writeln!(
            src,
            "            a_pf0 = *(device const {vec4_msl}*)({a_buf} + a_goff0 + {a_k_step});"
        );
        let _ = writeln!(
            src,
            "            a_pf1 = *(device const {vec4_msl}*)({a_buf} + a_goff1 + {a_k_step});"
        );
        let _ = writeln!(
            src,
            "            b_pf0 = *(device const {vec4_msl}*)({b_buf} + b_goff0 + {b_k_step});"
        );
        let _ = writeln!(
            src,
            "            b_pf1 = *(device const {vec4_msl}*)({b_buf} + b_goff1 + {b_k_step});"
        );
        src.push_str("        }\n");
        emit_pipelined_sg_compute(&mut src, "tile_a[buf]", "tile_b[buf]");
        let _ = writeln!(src, "        if (next_k0 < {}u) {{", gemm.k);
        emit_store_pf(&mut src, "            ", "next_buf");
        src.push_str("            threadgroup_barrier(mem_flags::mem_threadgroup);\n");
        src.push_str("        }\n");
        src.push_str("        buf = next_buf;\n");
        src.push_str("    }\n");
        if need_subtile_store && !native_f16_tiles {
            // Reusing `tile_a[0]` as `sg_buf` in the epilogue requires all
            // simdgroups to finish reading the last K-tile first.
            src.push_str("    threadgroup_barrier(mem_flags::mem_threadgroup);\n");
        }
    } else if double_buffer {
        let _ = writeln!(
            src,
            "    uint buf = 0u;\n    {entry_point}_load_tile({load_buf_args}tile_a[0], tile_b[0], a_base, b_base, tile_row, tile_col, 0u, {load_tail_args});"
        );
        src.push_str("    threadgroup_barrier(mem_flags::mem_threadgroup);\n");
        let _ = writeln!(
            src,
            "    for (uint k0 = 0u; k0 < {}u; k0 += {bk}u) {{",
            gemm.k
        );
        src.push_str("        const uint next_buf = buf ^ 1u;\n");
        let _ = writeln!(src, "        const uint next_k0 = k0 + {bk}u;");
        let _ = writeln!(src, "        if (next_k0 < {}u) {{", gemm.k);
        let _ = writeln!(
            src,
            "            {entry_point}_load_tile({load_buf_args}tile_a[next_buf], tile_b[next_buf], a_base, b_base, tile_row, tile_col, next_k0, {load_tail_args});"
        );
        src.push_str("        }\n");
        emit_pipelined_sg_compute(&mut src, "tile_a[buf]", "tile_b[buf]");
        src.push_str("        threadgroup_barrier(mem_flags::mem_threadgroup);\n");
        src.push_str("        buf = next_buf;\n");
        src.push_str("    }\n");
    } else {
        let _ = writeln!(
            src,
            "    for (uint k0 = 0u; k0 < {}u; k0 += {bk}u) {{",
            gemm.k
        );
        let _ = writeln!(
            src,
            "        {entry_point}_load_tile({load_buf_args}tile_a, tile_b, a_base, b_base, tile_row, tile_col, k0, {load_tail_args});"
        );
        src.push_str("        threadgroup_barrier(mem_flags::mem_threadgroup);\n");
        emit_pipelined_sg_compute(&mut src, "tile_a", "tile_b");
        src.push_str("        threadgroup_barrier(mem_flags::mem_threadgroup);\n");
        src.push_str("    }\n");
    }

    let stage_base = if native_f16_tiles {
        "sg_stage"
    } else if double_buffer {
        "tile_a[0]"
    } else {
        "tile_a"
    };
    let _ = writeln!(src, "    if (sg_id < {num_sg}u) {{");
    if can_direct_store && all_aligned {
        for mi in 0..sg_m_tiles {
            let row_off = mi * 8;
            for ni in 0..sg_n_tiles {
                let col_off = ni * 8;
                let _ = writeln!(
                    src,
                    "        simdgroup_store(acc_{mi}_{ni}, out_buf + c_base + (tile_row + sg_row + {row_off}u) * {}u + (tile_col + sg_col + {col_off}u), {}u);",
                    gemm.n, gemm.n
                );
            }
        }
    } else if can_direct_store {
        src.push_str("        if (full_tile) {\n");
        for mi in 0..sg_m_tiles {
            let row_off = mi * 8;
            for ni in 0..sg_n_tiles {
                let col_off = ni * 8;
                let _ = writeln!(
                    src,
                    "            simdgroup_store(acc_{mi}_{ni}, out_buf + c_base + (tile_row + sg_row + {row_off}u) * {}u + (tile_col + sg_col + {col_off}u), {}u);",
                    gemm.n, gemm.n
                );
            }
        }
        src.push_str("        } else {\n");
        let _ = writeln!(
            src,
            "            threadgroup float* sg_buf = {stage_base} + sg_id * 64u;"
        );
        for mi in 0..sg_m_tiles {
            let row_off = mi * 8;
            for ni in 0..sg_n_tiles {
                let col_off = ni * 8;
                let _ = writeln!(
                    src,
                    "            {entry_point}_store_subtile(acc_{mi}_{ni}, sg_buf, out_buf, c_base, tile_row + sg_row + {row_off}u, tile_col + sg_col + {col_off}u, lane_id);"
                );
            }
        }
        src.push_str("        }\n");
    } else {
        let _ = writeln!(
            src,
            "        threadgroup float* sg_buf = {stage_base} + sg_id * 64u;"
        );
        let bias_arg = match bias_info {
            Some((bname, _)) => format!("{bname}, "),
            None => String::new(),
        };
        for mi in 0..sg_m_tiles {
            let row_off = mi * 8;
            for ni in 0..sg_n_tiles {
                let col_off = ni * 8;
                let _ = writeln!(
                    src,
                    "        {entry_point}_store_subtile(acc_{mi}_{ni}, sg_buf, out_buf, {bias_arg}c_base, tile_row + sg_row + {row_off}u, tile_col + sg_col + {col_off}u, lane_id);"
                );
            }
        }
    }
    src.push_str("    }\n");

    src.push_str("#else\n");
    src.push_str("    (void)sg_id;\n");
    src.push_str("    (void)lane_id;\n");
    let _ = writeln!(src, "    float s_acc[{elems_per_thread}];");
    let _ = writeln!(
        src,
        "    for (uint p = 0u; p < {elems_per_thread}u; ++p) {{"
    );
    src.push_str("        s_acc[p] = 0.0f;\n");
    src.push_str("    }\n");
    let tile_a_fb = if double_buffer { "tile_a[0]" } else { "tile_a" };
    let tile_b_fb = if double_buffer { "tile_b[0]" } else { "tile_b" };
    let _ = writeln!(
        src,
        "    for (uint k0 = 0u; k0 < {}u; k0 += {bk}u) {{",
        gemm.k
    );
    let _ = writeln!(
        src,
        "        {entry_point}_load_tile({load_buf_args}{tile_a_fb}, {tile_b_fb}, a_base, b_base, tile_row, tile_col, k0, {load_tail_args});"
    );
    src.push_str("        threadgroup_barrier(mem_flags::mem_threadgroup);\n");
    let _ = writeln!(
        src,
        "        for (uint p = 0u; p < {elems_per_thread}u; ++p) {{"
    );
    let _ = writeln!(src, "            const uint e = tid + p * {num_threads}u;");
    let _ = writeln!(src, "            const uint lr = e >> {bn_shift}u;");
    let _ = writeln!(src, "            const uint lc = e & {bn_mask}u;");
    src.push_str("            float acc_p = s_acc[p];\n");
    let _ = writeln!(src, "            for (uint kk = 0u; kk < {bk}u; ++kk) {{");
    if native_f16_tiles {
        let _ = writeln!(
            src,
            "                acc_p += float({tile_a_fb}[lr * {a_stride}u + kk]) * float({tile_b_fb}[kk * {b_stride}u + lc]);"
        );
    } else {
        let _ = writeln!(
            src,
            "                acc_p += {tile_a_fb}[lr * {a_stride}u + kk] * {tile_b_fb}[kk * {b_stride}u + lc];"
        );
    }
    src.push_str("            }\n");
    src.push_str("            s_acc[p] = acc_p;\n");
    src.push_str("        }\n");
    src.push_str("        threadgroup_barrier(mem_flags::mem_threadgroup);\n");
    src.push_str("    }\n");
    let _ = writeln!(
        src,
        "    for (uint p = 0u; p < {elems_per_thread}u; ++p) {{"
    );
    let _ = writeln!(src, "        const uint e = tid + p * {num_threads}u;");
    let _ = writeln!(src, "        const uint lr = e >> {bn_shift}u;");
    let _ = writeln!(src, "        const uint lc = e & {bn_mask}u;");
    src.push_str("        const uint r = tile_row + lr;\n");
    src.push_str("        const uint c = tile_col + lc;\n");
    if all_aligned {
        src.push_str("        float val = s_acc[p];\n");
        if let Some((bias_buf, _)) = bias_info {
            let _ = writeln!(src, "        val = val + float({bias_buf}[c]);");
        }
        let _ = writeln!(
            src,
            "        out_buf[c_base + r * {}u + c] = {store_expr};",
            gemm.n
        );
    } else {
        let _ = writeln!(src, "        if (r < {}u && c < {}u) {{", gemm.m, gemm.n);
        src.push_str("            float val = s_acc[p];\n");
        if let Some((bias_buf, _)) = bias_info {
            let _ = writeln!(src, "            val = val + float({bias_buf}[c]);");
        }
        let _ = writeln!(
            src,
            "            out_buf[c_base + r * {}u + c] = {store_expr};",
            gemm.n
        );
        src.push_str("        }\n");
    }
    src.push_str("    }\n");
    src.push_str("#endif\n");
    src.push_str("}\n");

    Ok(CompiledMslKernel {
        spec: spec.clone(),
        entry_point,
        source: src,
    })
}

/// Emits a valid Metal Shading Language compute kernel for `spec`.
pub fn emit_kernel(spec: &KernelSpec) -> Result<CompiledMslKernel, String> {
    if let Some(ref gemm) = spec.gemm {
        return emit_tiled_gemm_kernel(spec, gemm);
    }
    let entry_point = sanitize_ident(&spec.name);
    let out_elem = spec.output.element;
    let acc_elem = if out_elem == ElementType::F16 {
        ElementType::F32
    } else {
        out_elem
    };
    let acc_elem_msl = elem_msl_type(acc_elem)?;
    let _ = elem_msl_type(out_elem)?;
    let is_reduction = spec.reduction != ReductionKind::None;
    let is_multi_reduction = spec.is_multi_output_reduction();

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
        let ty_str = buf_elem_msl_type(buf.element)?;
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
    if is_multi_reduction {
        src.push_str("    uint tid [[thread_position_in_threadgroup]],\n");
        src.push_str("    uint wg_id [[threadgroup_position_in_grid]]\n");
    } else if is_reduction {
        src.push_str("    uint tid [[thread_position_in_threadgroup]]\n");
    } else {
        src.push_str("    uint gid [[thread_position_in_grid]]\n");
    }
    src.push_str(") {\n");

    let total_expr = if let Some(dyn_bind) = spec.dynamic_total_binding {
        let bind_idx = dyn_bind as usize;
        if bind_idx >= spec.inputs.len() {
            return Err(format!(
                "dynamic_total_binding {dyn_bind} out of range ({} inputs)",
                spec.inputs.len()
            ));
        }
        let _ = writeln!(
            src,
            "    const uint total_elements = {}[0];",
            buf_names[bind_idx]
        );
        "total_elements".to_string()
    } else {
        format!("{}u", spec.total_elements)
    };

    if !is_reduction {
        let _ = writeln!(src, "    if (gid >= {total_expr}) {{");
        src.push_str("        return;\n");
        src.push_str("    }\n");
        let _ = writeln!(src, "    {acc_elem_msl} result_val;");
        emit_scalar_body(
            &mut src,
            &spec.body,
            "gid",
            &all_buffers,
            &buf_names,
            acc_elem,
            "result_val",
            1,
        )?;
        if out_elem == ElementType::F16 {
            src.push_str("    out_buf[gid] = half(result_val);\n");
        } else if matches!(out_elem, ElementType::I64 | ElementType::U64) {
            src.push_str("    out_buf[gid * 2u] = uint(ulong(result_val) & 0xfffffffful);\n");
            src.push_str("    out_buf[gid * 2u + 1u] = uint(ulong(result_val) >> 32ul);\n");
        } else {
            src.push_str("    out_buf[gid] = result_val;\n");
        }
    } else {
        let local_x = DEFAULT_LOCAL_SIZE;
        let zero = elem_zero_literal(acc_elem)?;
        let _ = writeln!(src, "    threadgroup {acc_elem_msl} shared_acc[{local_x}];");
        let _ = writeln!(src, "    {acc_elem_msl} acc = {zero};");
        let _ = writeln!(
            src,
            "    for (uint idx = tid; idx < {total_expr}; idx += {local_x}u) {{"
        );
        let _ = writeln!(src, "        {acc_elem_msl} elem_val;");
        src.push_str("        {\n");
        if is_multi_reduction {
            emit_scalar_body_with_indices(
                &mut src,
                &spec.body,
                &["wg_id", "idx"],
                &all_buffers,
                &buf_names,
                acc_elem,
                "elem_val",
                3,
            )?;
        } else {
            emit_scalar_body(
                &mut src,
                &spec.body,
                "idx",
                &all_buffers,
                &buf_names,
                acc_elem,
                "elem_val",
                3,
            )?;
        }
        src.push_str("        }\n");
        match acc_elem {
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
        match acc_elem {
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
        let out_idx_expr = if is_multi_reduction { "wg_id" } else { "0u" };
        let final_expr = if spec.reduction == ReductionKind::Mean
            && (spec.dynamic_total_binding.is_some() || spec.total_elements > 0)
        {
            let denom = if spec.dynamic_total_binding.is_some() {
                match acc_elem {
                    ElementType::F16 | ElementType::F32 => "float(total_elements)".to_string(),
                    ElementType::I32 => "int(total_elements)".to_string(),
                    ElementType::U32 => "total_elements".to_string(),
                    ElementType::I64 => "long(total_elements)".to_string(),
                    ElementType::U64 => "ulong(total_elements)".to_string(),
                    ElementType::F64 => unreachable!(),
                }
            } else {
                match acc_elem {
                    ElementType::F16 | ElementType::F32 => format!(
                        "as_type<float>(0x{:08x}u)",
                        (spec.total_elements as f32).to_bits()
                    ),
                    ElementType::I32 => format!("{}", spec.total_elements as i32),
                    ElementType::U32 => format!("{}u", spec.total_elements),
                    ElementType::I64 => format!("{}l", spec.total_elements as i64),
                    ElementType::U64 => format!("{}ul", spec.total_elements),
                    ElementType::F64 => unreachable!(),
                }
            };
            format!("(shared_acc[0] / {denom})")
        } else {
            "shared_acc[0]".to_string()
        };
        if out_elem == ElementType::F16 {
            let _ = writeln!(src, "        out_buf[{out_idx_expr}] = half({final_expr});");
        } else if matches!(out_elem, ElementType::I64 | ElementType::U64) {
            let _ = writeln!(src, "        const ulong final_u64 = ulong({final_expr});");
            let _ = writeln!(
                src,
                "        out_buf[({out_idx_expr}) * 2u] = uint(final_u64 & 0xfffffffful);"
            );
            let _ = writeln!(
                src,
                "        out_buf[({out_idx_expr}) * 2u + 1u] = uint(final_u64 >> 32ul);"
            );
        } else {
            let _ = writeln!(src, "        out_buf[{out_idx_expr}] = {final_expr};");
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

fn shader_type_msl(st: ShaderType) -> &'static str {
    match st {
        ShaderType::F32 => "float",
        ShaderType::Vec2 => "float2",
        ShaderType::Vec3 => "float3",
        ShaderType::Vec4 => "float4",
        ShaderType::I32 => "int",
        ShaderType::U32 => "uint",
    }
}

fn unpack_msl_shader_field(base_expr: &str, field: &ShaderField, dst: &mut Vec<MslVal>) {
    match field.ty {
        ShaderType::F32 => dst.push(MslVal::Ssa(base_expr.to_string(), MslTy::F32)),
        ShaderType::U32 => dst.push(MslVal::Ssa(base_expr.to_string(), MslTy::U32)),
        ShaderType::I32 => dst.push(MslVal::Ssa(format!("uint({base_expr})"), MslTy::U32)),
        ShaderType::Vec2 => {
            dst.push(MslVal::Ssa(format!("{base_expr}.x"), MslTy::F32));
            dst.push(MslVal::Ssa(format!("{base_expr}.y"), MslTy::F32));
        }
        ShaderType::Vec3 => {
            dst.push(MslVal::Ssa(format!("{base_expr}.x"), MslTy::F32));
            dst.push(MslVal::Ssa(format!("{base_expr}.y"), MslTy::F32));
            dst.push(MslVal::Ssa(format!("{base_expr}.z"), MslTy::F32));
        }
        ShaderType::Vec4 => {
            dst.push(MslVal::Ssa(format!("{base_expr}.x"), MslTy::F32));
            dst.push(MslVal::Ssa(format!("{base_expr}.y"), MslTy::F32));
            dst.push(MslVal::Ssa(format!("{base_expr}.z"), MslTy::F32));
            dst.push(MslVal::Ssa(format!("{base_expr}.w"), MslTy::F32));
        }
    }
}

fn pack_msl_shader_expr(vars: &[(String, MslTy)], st: ShaderType) -> String {
    match st {
        ShaderType::F32 | ShaderType::U32 => vars[0].0.clone(),
        ShaderType::I32 => format!("int({})", vars[0].0),
        ShaderType::Vec2 => format!("float2({}, {})", vars[0].0, vars[1].0),
        ShaderType::Vec3 => format!("float3({}, {}, {})", vars[0].0, vars[1].0, vars[2].0),
        ShaderType::Vec4 => format!(
            "float4({}, {}, {}, {})",
            vars[0].0, vars[1].0, vars[2].0, vars[3].0
        ),
    }
}

/// Emits a valid Metal Shading Language graphics pipeline (vertex + fragment
/// shader pair in one MSL library) for `spec`.
pub fn emit_graphics_pipeline(
    spec: &GraphicsPipelineSpec,
) -> Result<CompiledMslGraphicsPipeline, String> {
    let base = sanitize_ident(&spec.name);
    let vertex_entry = format!("{base}_vs");
    let fragment_entry = format!("{base}_fs");

    let mut src = String::with_capacity(2048);
    src.push_str("#include <metal_stdlib>\n");
    src.push_str("using namespace metal;\n\n");

    // Vertex input struct (`[[stage_in]]`).
    src.push_str("struct VertexIn {\n");
    for field in &spec.vertex_fields {
        let ty = shader_type_msl(field.ty);
        let fname = sanitize_ident(&field.name);
        let _ = writeln!(src, "    {ty} {fname} [[attribute({})]];", field.location);
    }
    src.push_str("};\n\n");

    // Uniform struct (`[[buffer(1)]]`) if non-empty.
    let has_uniforms = !spec.uniform_fields.is_empty();
    if has_uniforms {
        src.push_str("struct Uniforms {\n");
        for field in &spec.uniform_fields {
            let fname = sanitize_ident(&field.name);
            if field.ty == ShaderType::Vec3 {
                // `float3` has sizeof == 16 in MSL, whereas std140 gives `Vec3`
                // alignment 16 and size 12 so a trailing `f32` packs at offset +12.
                let _ = writeln!(src, "    alignas(16) packed_float3 {fname};");
            } else {
                let ty = shader_type_msl(field.ty);
                let _ = writeln!(src, "    {ty} {fname};");
            }
        }
        src.push_str("};\n\n");
    }

    // Vertex output / Fragment input struct (`[[position]]` + interpolants).
    src.push_str("struct VertexOut {\n");
    src.push_str("    float4 _smith_position [[position]];\n");
    for field in &spec.interpolant_fields {
        let ty = shader_type_msl(field.ty);
        let fname = sanitize_ident(&field.name);
        let flat = if field.ty.is_integer() {
            " [[flat]]"
        } else {
            ""
        };
        let _ = writeln!(src, "    {ty} {fname}{flat};");
    }
    src.push_str("};\n\n");

    // Vertex shader function.
    let _ = writeln!(src, "vertex VertexOut {vertex_entry}(");
    if has_uniforms {
        src.push_str("    VertexIn v_in [[stage_in]],\n");
        src.push_str("    constant Uniforms& u_in [[buffer(1)]]\n");
    } else {
        src.push_str("    VertexIn v_in [[stage_in]]\n");
    }
    src.push_str(") {\n");

    let mut vs_params = Vec::new();
    for field in &spec.vertex_fields {
        let fname = sanitize_ident(&field.name);
        unpack_msl_shader_field(&format!("v_in.{fname}"), field, &mut vs_params);
    }
    for field in &spec.uniform_fields {
        let fname = sanitize_ident(&field.name);
        unpack_msl_shader_field(&format!("u_in.{fname}"), field, &mut vs_params);
    }

    let expected_inter: usize = spec
        .interpolant_fields
        .iter()
        .map(|f| f.ty.scalar_count())
        .sum();
    let vs_ret_count = 4 + expected_inter;
    let mut vs_ret_vars: Vec<(String, MslTy)> = Vec::with_capacity(vs_ret_count);
    for (idx, &rty) in spec.vertex_body.results.iter().enumerate() {
        let mty = scalar_to_msl_ty(rty)?;
        let rname = format!("vs_ret_{idx}");
        let _ = writeln!(src, "    {} {rname};", mty.msl_name());
        vs_ret_vars.push((rname, mty));
    }
    if vs_ret_vars.len() != vs_ret_count {
        return Err(format!(
            "vertex shader `{}` returns {} scalars, expected {vs_ret_count}",
            spec.name,
            vs_ret_vars.len()
        ));
    }
    emit_scalar_body_multi(
        &mut src,
        &spec.vertex_body,
        &vs_params,
        &[],
        &[],
        ReturnSink::Multi { vars: &vs_ret_vars },
        1,
    )?;
    src.push_str("    VertexOut out;\n");
    let pos_expr = pack_msl_shader_expr(&vs_ret_vars[0..4], ShaderType::Vec4);
    let _ = writeln!(src, "    out._smith_position = {pos_expr};");
    let mut cursor = 4usize;
    for field in &spec.interpolant_fields {
        let n = field.ty.scalar_count();
        let fname = sanitize_ident(&field.name);
        let expr = pack_msl_shader_expr(&vs_ret_vars[cursor..cursor + n], field.ty);
        let _ = writeln!(src, "    out.{fname} = {expr};");
        cursor += n;
    }
    src.push_str("    return out;\n");
    src.push_str("}\n\n");

    // Fragment shader function.
    let _ = writeln!(src, "fragment float4 {fragment_entry}(");
    if has_uniforms {
        src.push_str("    VertexOut v_out [[stage_in]],\n");
        src.push_str("    constant Uniforms& u_in [[buffer(1)]]\n");
    } else {
        src.push_str("    VertexOut v_out [[stage_in]]\n");
    }
    src.push_str(") {\n");

    let mut fs_params = Vec::new();
    for field in &spec.interpolant_fields {
        let fname = sanitize_ident(&field.name);
        unpack_msl_shader_field(&format!("v_out.{fname}"), field, &mut fs_params);
    }
    for field in &spec.uniform_fields {
        let fname = sanitize_ident(&field.name);
        unpack_msl_shader_field(&format!("u_in.{fname}"), field, &mut fs_params);
    }

    let mut fs_ret_vars: Vec<(String, MslTy)> = Vec::with_capacity(4);
    for (idx, &rty) in spec.fragment_body.results.iter().enumerate() {
        let mty = scalar_to_msl_ty(rty)?;
        let rname = format!("fs_ret_{idx}");
        let _ = writeln!(src, "    {} {rname};", mty.msl_name());
        fs_ret_vars.push((rname, mty));
    }
    if fs_ret_vars.len() != 4 {
        return Err(format!(
            "fragment shader `{}` returns {} scalars, expected 4 (Vec4 color)",
            spec.name,
            fs_ret_vars.len()
        ));
    }
    emit_scalar_body_multi(
        &mut src,
        &spec.fragment_body,
        &fs_params,
        &[],
        &[],
        ReturnSink::Multi { vars: &fs_ret_vars },
        1,
    )?;
    let color_expr = pack_msl_shader_expr(&fs_ret_vars[0..4], ShaderType::Vec4);
    let _ = writeln!(src, "    return {color_expr};");
    src.push_str("}\n");

    Ok(CompiledMslGraphicsPipeline {
        spec: spec.clone(),
        vertex_entry,
        fragment_entry,
        source: src,
    })
}

fn push_indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("    ");
    }
}

#[derive(Clone, Copy)]
enum ReturnSink<'a> {
    Single { elem: ElementType, var: &'a str },
    Multi { vars: &'a [(String, MslTy)] },
}

fn emit_return_assign(
    out: &mut String,
    vals: &HashMap<Value, MslVal>,
    ret_vals: &[Value],
    sink: ReturnSink<'_>,
    indent: usize,
) -> Result<(), String> {
    match sink {
        ReturnSink::Single { elem, var } => {
            if ret_vals.len() != 1 {
                return Err("kernel body must return a single scalar value".to_string());
            }
            let (expr, mty) = expect_ssa(vals, ret_vals[0])?;
            let casted = cast_to_elem(expr, mty, elem)?;
            push_indent(out, indent);
            let _ = writeln!(out, "{var} = {casted};");
            Ok(())
        }
        ReturnSink::Multi { vars } => {
            if ret_vals.len() != vars.len() {
                return Err(format!(
                    "shader body returned {} values, expected {}",
                    ret_vals.len(),
                    vars.len()
                ));
            }
            for (&rv, (vname, want_ty)) in ret_vals.iter().zip(vars.iter()) {
                let (expr, mty) = expect_ssa(vals, rv)?;
                let coerced = ensure_matching(expr, mty, *want_ty);
                push_indent(out, indent);
                let _ = writeln!(out, "{vname} = {coerced};");
            }
            Ok(())
        }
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
    emit_scalar_body_with_indices(
        out,
        func,
        &[gid_expr],
        all_buffers,
        buf_names,
        out_elem,
        out_var,
        indent,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_scalar_body_with_indices(
    out: &mut String,
    func: &Function,
    idx_exprs: &[&str],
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
    if entry_params.len() < idx_exprs.len() {
        return Err("kernel body missing invocation index parameter".to_string());
    }
    let mut init_params = Vec::with_capacity(entry_params.len());
    for &expr in idx_exprs {
        init_params.push(MslVal::Ssa(expr.to_string(), MslTy::U32));
    }
    for idx in 0..entry_params.len().saturating_sub(idx_exprs.len()) {
        init_params.push(MslVal::BufferBase(idx));
    }
    emit_scalar_body_multi(
        out,
        func,
        &init_params,
        all_buffers,
        buf_names,
        ReturnSink::Single {
            elem: out_elem,
            var: out_var,
        },
        indent,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_scalar_body_multi(
    out: &mut String,
    func: &Function,
    init_params: &[MslVal],
    all_buffers: &[&BufferBinding],
    buf_names: &[String],
    sink: ReturnSink<'_>,
    indent: usize,
) -> Result<(), String> {
    if func.blocks.is_empty() {
        return Err("shader body has no blocks".to_string());
    }
    let entry_params = &func.blocks[0].params;
    if entry_params.len() != init_params.len() {
        return Err(format!(
            "shader body expects {} parameters, got {}",
            entry_params.len(),
            init_params.len()
        ));
    }

    if func.blocks.len() == 1 {
        let mut vals: HashMap<Value, MslVal> = HashMap::new();
        for (&p, mv) in entry_params.iter().zip(init_params.iter()) {
            vals.insert(p, mv.clone());
        }
        let block = &func.blocks[0];
        for inst in &block.instructions {
            emit_scalar_inst(out, func, inst, &mut vals, all_buffers, buf_names, indent)?;
        }
        return match &block.end {
            End::Return(ret_vals) => emit_return_assign(out, &vals, ret_vals, sink, indent),
            _ => Err("single-block shader body must end with Return".to_string()),
        };
    }

    // Multi-block structured CFG lowering (selection diamonds and natural loops).
    let cfg = analyze_structured_cfg(func)?;
    let norm = &cfg.func;
    let order = &cfg.order;

    let mut vals: HashMap<Value, MslVal> = HashMap::new();
    let norm_entry_params = &norm.blocks[0].params;
    for (&p, mv) in norm_entry_params.iter().zip(init_params.iter()) {
        vals.insert(p, mv.clone());
    }

    // Pre-declare all block parameters (phis) in the enclosing scope so branches
    // and loop back-edges can assign to them before reaching the merge/header block.
    let mut phi_tys: HashMap<(usize, usize), (String, MslTy)> = HashMap::new();
    for &bi in order {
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
        &cfg,
        0,
        None,
        None,
        &mut vals,
        &phi_tys,
        all_buffers,
        buf_names,
        sink,
        indent,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_region(
    out: &mut String,
    cfg: &StructuredCfg,
    start: usize,
    stop: Option<usize>,
    loop_merge: Option<usize>,
    vals: &mut HashMap<Value, MslVal>,
    phi_tys: &HashMap<(usize, usize), (String, MslTy)>,
    all_buffers: &[&BufferBinding],
    buf_names: &[String],
    sink: ReturnSink<'_>,
    indent: usize,
) -> Result<(), String> {
    let func = &cfg.func;
    let mut curr = start;
    while Some(curr) != stop {
        if let Some(loop_info) = cfg.loops.get(&curr) {
            push_indent(out, indent);
            out.push_str("while (true) {\n");
            let blk = &func.blocks[curr];
            for inst in &blk.instructions {
                emit_scalar_inst(out, func, inst, vals, all_buffers, buf_names, indent + 1)?;
            }
            let End::Switch { on, jumps } = &blk.end else {
                return Err("loop header must end with Switch in MSL shader".to_string());
            };
            let (cond_expr, cond_ty) = expect_ssa(vals, *on)?;
            let cond_bool = ensure_bool(cond_expr, cond_ty);
            let (exit_jump, body_jump, exit_cond) = if loop_info.exit_on_zero {
                (&jumps[0], &jumps[1], format!("!({cond_bool})"))
            } else {
                (&jumps[1], &jumps[0], cond_bool)
            };
            push_indent(out, indent + 1);
            let _ = writeln!(out, "if ({exit_cond}) {{");
            emit_phi_assigns(
                out,
                vals,
                phi_tys,
                exit_jump.block,
                &exit_jump.args,
                indent + 2,
            )?;
            push_indent(out, indent + 2);
            out.push_str("break;\n");
            push_indent(out, indent + 1);
            out.push_str("}\n");
            emit_phi_assigns(
                out,
                vals,
                phi_tys,
                body_jump.block,
                &body_jump.args,
                indent + 1,
            )?;
            emit_region(
                out,
                cfg,
                body_jump.block,
                Some(loop_info.header),
                Some(loop_info.merge),
                vals,
                phi_tys,
                all_buffers,
                buf_names,
                sink,
                indent + 1,
            )?;
            push_indent(out, indent);
            out.push_str("}\n");
            curr = loop_info.merge;
            continue;
        }

        let blk = &func.blocks[curr];
        for inst in &blk.instructions {
            emit_scalar_inst(out, func, inst, vals, all_buffers, buf_names, indent)?;
        }
        match &blk.end {
            End::Jump(j) => {
                emit_phi_assigns(out, vals, phi_tys, j.block, &j.args, indent)?;
                if Some(j.block) == loop_merge && Some(j.block) != stop {
                    push_indent(out, indent);
                    out.push_str("break;\n");
                    break;
                }
                curr = j.block;
            }
            End::Switch { on, jumps } => {
                if jumps.is_empty() {
                    return Err("empty switch in MSL shader".to_string());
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
                    let merge = find_selection_merge_acyclic(func, &targets, &cfg.back_edges)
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
                        cfg,
                        jumps[1].block,
                        Some(merge),
                        loop_merge,
                        vals,
                        phi_tys,
                        all_buffers,
                        buf_names,
                        sink,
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
                        cfg,
                        jumps[0].block,
                        Some(merge),
                        loop_merge,
                        vals,
                        phi_tys,
                        all_buffers,
                        buf_names,
                        sink,
                        indent + 1,
                    )?;
                    push_indent(out, indent);
                    out.push_str("}\n");
                    curr = merge;
                } else {
                    let (sel_expr, sel_ty) = expect_ssa(vals, *on)?;
                    let sel_u32 = ensure_u32(sel_expr, sel_ty);
                    let targets: Vec<usize> = jumps.iter().map(|j| j.block).collect();
                    let merge = find_selection_merge_acyclic(func, &targets, &cfg.back_edges)
                        .ok_or_else(|| "cannot find selection merge block".to_string())?;

                    push_indent(out, indent);
                    let _ = writeln!(out, "switch ({sel_u32}) {{");
                    for (k, j) in jumps.iter().enumerate().skip(1) {
                        push_indent(out, indent + 1);
                        let _ = writeln!(out, "case {k}u: {{");
                        emit_phi_assigns(out, vals, phi_tys, j.block, &j.args, indent + 2)?;
                        emit_region(
                            out,
                            cfg,
                            j.block,
                            Some(merge),
                            loop_merge,
                            vals,
                            phi_tys,
                            all_buffers,
                            buf_names,
                            sink,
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
                        cfg,
                        jumps[0].block,
                        Some(merge),
                        loop_merge,
                        vals,
                        phi_tys,
                        all_buffers,
                        buf_names,
                        sink,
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
            End::Return(ret_vals) => {
                emit_return_assign(out, vals, ret_vals, sink, indent)?;
                break;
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
    if args.len() <= 1 {
        for (pi, &a) in args.iter().enumerate() {
            let (a_expr, a_ty) = expect_ssa(vals, a)?;
            let (phi_name, want_ty) = phi_tys
                .get(&(target_block, pi))
                .ok_or_else(|| format!("missing phi for block {target_block} param {pi}"))?;
            let coerced = ensure_matching(a_expr, a_ty, *want_ty);
            push_indent(out, indent);
            let _ = writeln!(out, "{phi_name} = {coerced};");
        }
        return Ok(());
    }
    // Parallel-copy semantics via block-scoped temporaries so cyclic phi updates
    // (e.g. loop-carried variable swaps) cannot clobber each other.
    push_indent(out, indent);
    out.push_str("{\n");
    let mut assigns = Vec::with_capacity(args.len());
    for (pi, &a) in args.iter().enumerate() {
        let (a_expr, a_ty) = expect_ssa(vals, a)?;
        let (phi_name, want_ty) = phi_tys
            .get(&(target_block, pi))
            .ok_or_else(|| format!("missing phi for block {target_block} param {pi}"))?;
        let coerced = ensure_matching(a_expr, a_ty, *want_ty);
        let tmp = format!("_phi_tmp_{pi}");
        push_indent(out, indent + 1);
        let _ = writeln!(out, "{} {tmp} = {coerced};", want_ty.msl_name());
        assigns.push((phi_name.as_str(), tmp));
    }
    for (phi_name, tmp) in assigns {
        push_indent(out, indent + 1);
        let _ = writeln!(out, "{phi_name} = {tmp};");
    }
    push_indent(out, indent);
    out.push_str("}\n");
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
        (MslTy::F32, ElementType::F16 | ElementType::F32) => Ok(expr.to_string()),
        (MslTy::U32, ElementType::U32) => Ok(expr.to_string()),
        (MslTy::U32, ElementType::I32) => Ok(format!("int({expr})")),
        (MslTy::U64, ElementType::U64) => Ok(expr.to_string()),
        (MslTy::U64, ElementType::I64) => Ok(format!("long({expr})")),
        (MslTy::U32, ElementType::U64) => Ok(format!("ulong({expr})")),
        (MslTy::U32, ElementType::I64) => Ok(format!("long(int({expr}))")),
        (MslTy::Bool, ElementType::U32) => Ok(format!("({expr} ? 1u : 0u)")),
        (MslTy::Bool, ElementType::I32) => Ok(format!("({expr} ? 1 : 0)")),
        (MslTy::Bool, ElementType::U64) => Ok(format!("({expr} ? 1ul : 0ul)")),
        (MslTy::Bool, ElementType::I64) => Ok(format!("({expr} ? 1l : 0l)")),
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
        Op::Binary { op, a, b, .. } => {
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
                    (
                        Some(MslVal::FrameAddr { name, byte_offset }),
                        Some(MslVal::Ssa(off_expr, off_ty)),
                    )
                    | (
                        Some(MslVal::Ssa(off_expr, off_ty)),
                        Some(MslVal::FrameAddr { name, byte_offset }),
                    ) => {
                        let off_u32 = ensure_u32(&off_expr, off_ty);
                        let var = format!("v{}", r.0);
                        push_indent(out, indent);
                        let _ = writeln!(out, "const uint {var} = ({byte_offset} + {off_u32});");
                        vals.insert(
                            r,
                            MslVal::FrameAddr {
                                name,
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
        Op::Compare { op, a, b, .. } => {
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
        Op::Swizzle { values, indices } => {
            let src_ty = match values.len() {
                2 => "float2",
                3 => "float3",
                4 => "float4",
                n => return Err(format!("unsupported swizzle source length {n} in MSL")),
            };
            let dst_ty = match indices.len() {
                2 => "float2",
                3 => "float3",
                4 => "float4",
                n => return Err(format!("unsupported swizzle result length {n} in MSL")),
            };
            let mut src_exprs = Vec::with_capacity(values.len());
            for v in values {
                let (expr, _) = expect_ssa(vals, *v)?;
                src_exprs.push(expr);
            }
            const COMPS: [char; 4] = ['x', 'y', 'z', 'w'];
            let swiz: String = indices.iter().map(|&idx| COMPS[usize::from(idx)]).collect();
            let swiz_var = format!("swiz_{}", inst.results[0].0);
            push_indent(out, indent);
            let _ = writeln!(
                out,
                "const {dst_ty} {swiz_var} = {src_ty}({}).{swiz};",
                src_exprs.join(", ")
            );
            for (k, &r) in inst.results.iter().enumerate() {
                let var = format!("v{}", r.0);
                let comp = COMPS[k];
                push_indent(out, indent);
                let _ = writeln!(out, "const float {var} = {swiz_var}.{comp};");
                vals.insert(r, MslVal::Ssa(var, MslTy::F32));
            }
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
            ..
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
        Op::Frame { bytes } => {
            let r = inst.results[0];
            let words = (*bytes as usize).div_ceil(4).max(1);
            let fname = format!("f{}", r.0);
            push_indent(out, indent);
            let _ = writeln!(out, "thread uint {fname}[{words}];");
            vals.insert(
                r,
                MslVal::FrameAddr {
                    name: fname,
                    byte_offset: "0u".to_string(),
                },
            );
        }
        Op::Store { ty, address, value } => {
            let Some(MslVal::FrameAddr { name, byte_offset }) = vals.get(address).cloned() else {
                return Err("store to non-frame address in MSL kernel".to_string());
            };
            let (v_expr, v_ty) = expect_ssa(vals, *value)?;
            let word_idx = format!("(({byte_offset}) >> 2u)");
            match ty {
                Type::Float(FloatBits::F32) => {
                    let f_val = ensure_matching(v_expr, v_ty, MslTy::F32);
                    push_indent(out, indent);
                    let _ = writeln!(out, "{name}[{word_idx}] = as_type<uint>({f_val});");
                }
                Type::Int(Bits::B32) => {
                    let u_val = ensure_u32(v_expr, v_ty);
                    push_indent(out, indent);
                    let _ = writeln!(out, "{name}[{word_idx}] = {u_val};");
                }
                Type::Int(Bits::B16) => {
                    let u_val = ensure_u32(v_expr, v_ty);
                    push_indent(out, indent);
                    let _ = writeln!(
                        out,
                        "{{ const uint _w = {word_idx}; const uint _sh = (({byte_offset}) & 3u) * 8u; {name}[_w] = ({name}[_w] & ~(0xffffu << _sh)) | (({u_val} & 0xffffu) << _sh); }}"
                    );
                }
                Type::Int(Bits::B8) => {
                    let u_val = ensure_u32(v_expr, v_ty);
                    push_indent(out, indent);
                    let _ = writeln!(
                        out,
                        "{{ const uint _w = {word_idx}; const uint _sh = (({byte_offset}) & 3u) * 8u; {name}[_w] = ({name}[_w] & ~(0xffu << _sh)) | (({u_val} & 0xffu) << _sh); }}"
                    );
                }
                Type::Int(Bits::B64) => {
                    let u64_val = ensure_matching(v_expr, v_ty, MslTy::U64);
                    push_indent(out, indent);
                    let _ = writeln!(
                        out,
                        "{{ const uint _w = {word_idx}; {name}[_w] = uint({u64_val}); {name}[_w + 1u] = uint({u64_val} >> 32ul); }}"
                    );
                }
                _ => {
                    return Err(format!(
                        "unsupported local frame store type {ty:?} in MSL kernel"
                    ));
                }
            }
        }
        Op::Load { ty, address } => {
            let r = inst.results[0];
            if let Some(MslVal::FrameAddr { name, byte_offset }) = vals.get(address).cloned() {
                let word_idx = format!("(({byte_offset}) >> 2u)");
                let (var_ty, load_expr) = match ty {
                    Type::Float(FloatBits::F32) => {
                        (MslTy::F32, format!("as_type<float>({name}[{word_idx}])"))
                    }
                    Type::Int(Bits::B32) => (MslTy::U32, format!("{name}[{word_idx}]")),
                    Type::Int(Bits::B16) => (
                        MslTy::U32,
                        format!(
                            "(({name}[{word_idx}] >> ((({byte_offset}) & 3u) * 8u)) & 0xffffu)"
                        ),
                    ),
                    Type::Int(Bits::B8) => (
                        MslTy::U32,
                        format!("(({name}[{word_idx}] >> ((({byte_offset}) & 3u) * 8u)) & 0xffu)"),
                    ),
                    Type::Int(Bits::B64) => (
                        MslTy::U64,
                        format!(
                            "(ulong({name}[{word_idx}]) | (ulong({name}[({word_idx}) + 1u]) << 32ul))"
                        ),
                    ),
                    _ => {
                        return Err(format!(
                            "unsupported local frame load type {ty:?} in MSL kernel"
                        ));
                    }
                };
                let var = format!("v{}", r.0);
                push_indent(out, indent);
                let _ = writeln!(out, "const {} {var} = {load_expr};", var_ty.msl_name());
                vals.insert(r, MslVal::Ssa(var, var_ty));
                return Ok(());
            }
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
                ElementType::F16 => (MslTy::F32, format!("float({buf_name}[{elem_idx_expr}])")),
                ElementType::F32 => (MslTy::F32, format!("{buf_name}[{elem_idx_expr}]")),
                ElementType::U32 => (MslTy::U32, format!("{buf_name}[{elem_idx_expr}]")),
                ElementType::I32 => (MslTy::U32, format!("uint({buf_name}[{elem_idx_expr}])")),
                ElementType::U64 | ElementType::I64 => (
                    MslTy::U64,
                    format!(
                        "(ulong({buf_name}[({elem_idx_expr}) * 2u]) | (ulong({buf_name}[({elem_idx_expr}) * 2u + 1u]) << 32ul))"
                    ),
                ),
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
        Op::Call { function, args }
            if matches!(
                *function,
                GPU_INTRINSIC_EXP | GPU_INTRINSIC_LN | GPU_INTRINSIC_SIN | GPU_INTRINSIC_COS
            ) =>
        {
            if args.is_empty() || inst.results.is_empty() {
                return Err("malformed GPU math intrinsic call in MSL kernel".to_string());
            }
            let r = inst.results[0];
            let dst_ty = scalar_to_msl_ty(func.types[r.0])?;
            let (v_expr, _) = expect_ssa(vals, args[0])?;
            let fn_name = match *function {
                GPU_INTRINSIC_EXP => "exp",
                GPU_INTRINSIC_LN => "log",
                GPU_INTRINSIC_SIN => "sin",
                GPU_INTRINSIC_COS => "cos",
                _ => unreachable!(),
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
    let is_tiled_gemm = source.contains("[[threadgroup_position_in_grid]]")
        && source.contains("[[simdgroup_index_in_threadgroup]]");
    if !has_grid && !has_tg && !is_tiled_gemm {
        return Err(
            "MSL compute kernel missing `[[thread_position_in_grid]]`, `[[thread_position_in_threadgroup]]`, or tiled GEMM threadgroup attributes"
                .to_string(),
        );
    }

    let is_reduction = has_tg && !is_tiled_gemm;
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
    if is_tiled_gemm {
        if !source.contains("#include <metal_simdgroup_matrix>") {
            return Err(
                "MSL tiled GEMM kernel missing `#include <metal_simdgroup_matrix>`".to_string(),
            );
        }
        if !source.contains("simdgroup_float8x8")
            || !source.contains("simdgroup_multiply_accumulate")
        {
            return Err(
                "MSL tiled GEMM kernel missing `simdgroup_float8x8` / `simdgroup_multiply_accumulate`"
                    .to_string(),
            );
        }
        if !source.contains("threadgroup ")
            || !source.contains("threadgroup_barrier(mem_flags::mem_threadgroup)")
        {
            return Err(
                "MSL tiled GEMM kernel missing `threadgroup` shared tiles or barrier".to_string(),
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
        is_tiled_gemm,
        line_count: source.lines().count(),
    })
}

/// Structurally validates a generated MSL graphics pipeline source string
/// (containing both a `vertex` and a `fragment` function) on any platform.
pub fn validate_msl_graphics(source: &str) -> Result<MslGraphicsSummary, String> {
    if !source.contains("#include <metal_stdlib>") {
        return Err("MSL graphics shader missing `#include <metal_stdlib>`".to_string());
    }
    if !source.contains("using namespace metal;") {
        return Err("MSL graphics shader missing `using namespace metal;`".to_string());
    }

    // Balanced braces check.
    let mut brace_depth = 0i32;
    let mut paren_depth = 0i32;
    for ch in source.chars() {
        match ch {
            '{' => brace_depth += 1,
            '}' => {
                brace_depth -= 1;
                if brace_depth < 0 {
                    return Err("unmatched `}` in MSL graphics shader".to_string());
                }
            }
            '(' => paren_depth += 1,
            ')' => {
                paren_depth -= 1;
                if paren_depth < 0 {
                    return Err("unmatched `)` in MSL graphics shader".to_string());
                }
            }
            _ => {}
        }
    }
    if brace_depth != 0 {
        return Err(format!(
            "unbalanced braces in MSL graphics shader (depth={brace_depth})"
        ));
    }
    if paren_depth != 0 {
        return Err(format!(
            "unbalanced parentheses in MSL graphics shader (depth={paren_depth})"
        ));
    }

    // Extract vertex entry point (`vertex VertexOut <name>(`).
    let vertex_entry = source
        .find("vertex VertexOut ")
        .and_then(|pos| {
            let after = &source[pos + "vertex VertexOut ".len()..];
            after.find('(').map(|end| after[..end].trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "MSL graphics shader missing `vertex VertexOut <name>(`".to_string())?;

    // Extract fragment entry point (`fragment float4 <name>(`).
    let fragment_entry = source
        .find("fragment float4 ")
        .and_then(|pos| {
            let after = &source[pos + "fragment float4 ".len()..];
            after.find('(').map(|end| after[..end].trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "MSL graphics shader missing `fragment float4 <name>(`".to_string())?;

    let has_position = source.contains("[[position]]");
    if !has_position {
        return Err("MSL graphics shader missing `[[position]]` output".to_string());
    }
    if !source.contains("[[stage_in]]") {
        return Err("MSL graphics shader missing `[[stage_in]]`".to_string());
    }

    // Parse `[[attribute(N)]]` indices.
    let mut vertex_attributes = Vec::new();
    let mut rest = source;
    while let Some(pos) = rest.find("[[attribute(") {
        let tail = &rest[pos + "[[attribute(".len()..];
        let end = tail
            .find(")]]")
            .ok_or_else(|| "unterminated `[[attribute(...)]]`".to_string())?;
        let idx: u32 = tail[..end]
            .trim()
            .parse()
            .map_err(|_| format!("invalid attribute index `{}`", &tail[..end]))?;
        vertex_attributes.push(idx);
        rest = &tail[end + ")]]".len()..];
    }

    let has_uniforms = source.contains("struct Uniforms");

    for token in source.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if token == "double" {
            return Err("MSL graphics shader contains unsupported `double` type".to_string());
        }
    }

    Ok(MslGraphicsSummary {
        vertex_entry,
        fragment_entry,
        vertex_attributes,
        has_uniforms,
        has_position,
        line_count: source.lines().count(),
    })
}
