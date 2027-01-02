//! SPIR-V 1.3 compute shader emitter and structural validator.
//!
//! Translates Smith's scalar SSA IR for `for` comprehensions and reductions
//! inside `with device(gpu)` directly into SPIR-V 1.3 binary modules with zero
//! external dependencies or compiler tools.

use std::collections::{HashMap, HashSet};

use crate::scalar::{
    self, Binary, Bits, Compare, Constant, End, FloatBinary, FloatBits, FloatCompare, Function,
    Fused, Op, Rounding, Type, Value,
};

/// SPIR-V binary magic number.
pub const SPIRV_MAGIC: u32 = 0x0723_0203;
/// SPIR-V version 1.3 (`(1 << 16) | (3 << 8)`).
pub const SPIRV_VERSION_1_3: u32 = 0x0001_0300;
/// Unregistered generator magic.
const GENERATOR_MAGIC: u32 = 0x0000_0000;

// SPIR-V 1.3 opcodes.
const OP_NAME: u16 = 5;
const OP_EXTENSION: u16 = 10;
const OP_EXT_INST_IMPORT: u16 = 11;
const OP_EXT_INST: u16 = 12;
const OP_MEMORY_MODEL: u16 = 14;
const OP_ENTRY_POINT: u16 = 15;
const OP_EXECUTION_MODE: u16 = 16;
const OP_CAPABILITY: u16 = 17;
const OP_TYPE_VOID: u16 = 19;
const OP_TYPE_BOOL: u16 = 20;
const OP_TYPE_INT: u16 = 21;
const OP_TYPE_FLOAT: u16 = 22;
const OP_TYPE_VECTOR: u16 = 23;
const OP_TYPE_ARRAY: u16 = 28;
const OP_TYPE_RUNTIME_ARRAY: u16 = 29;
const OP_TYPE_STRUCT: u16 = 30;
const OP_TYPE_POINTER: u16 = 32;
const OP_TYPE_FUNCTION: u16 = 33;
const OP_CONSTANT_TRUE: u16 = 41;
const OP_CONSTANT_FALSE: u16 = 42;
const OP_CONSTANT: u16 = 43;
const OP_FUNCTION: u16 = 54;
const OP_FUNCTION_END: u16 = 56;
const OP_VARIABLE: u16 = 59;
const OP_LOAD: u16 = 61;
const OP_STORE: u16 = 62;
const OP_ACCESS_CHAIN: u16 = 65;
const OP_DECORATE: u16 = 71;
const OP_MEMBER_DECORATE: u16 = 72;
const OP_VECTOR_SHUFFLE: u16 = 79;
const OP_COMPOSITE_CONSTRUCT: u16 = 80;
const OP_COMPOSITE_EXTRACT: u16 = 81;
const OP_CONVERT_F_TO_U: u16 = 109;
const OP_CONVERT_F_TO_S: u16 = 110;
const OP_CONVERT_S_TO_F: u16 = 111;
const OP_CONVERT_U_TO_F: u16 = 112;
const OP_U_CONVERT: u16 = 113;
const OP_S_CONVERT: u16 = 114;
const OP_F_CONVERT: u16 = 115;
const OP_BITCAST: u16 = 124;
const OP_F_NEGATE: u16 = 127;
const OP_I_ADD: u16 = 128;
const OP_F_ADD: u16 = 129;
const OP_I_SUB: u16 = 130;
const OP_F_SUB: u16 = 131;
const OP_I_MUL: u16 = 132;
const OP_F_MUL: u16 = 133;
const OP_U_DIV: u16 = 134;
const OP_S_DIV: u16 = 135;
const OP_F_DIV: u16 = 136;
const OP_U_MOD: u16 = 137;
const OP_S_REM: u16 = 138;
const OP_LOGICAL_AND: u16 = 167;
const OP_SELECT: u16 = 169;
const OP_I_EQUAL: u16 = 170;
const OP_I_NOT_EQUAL: u16 = 171;
const OP_U_GREATER_THAN: u16 = 172;
const OP_S_GREATER_THAN: u16 = 173;
const OP_U_GREATER_THAN_EQUAL: u16 = 174;
const OP_S_GREATER_THAN_EQUAL: u16 = 175;
const OP_U_LESS_THAN: u16 = 176;
const OP_S_LESS_THAN: u16 = 177;
const OP_U_LESS_THAN_EQUAL: u16 = 178;
const OP_S_LESS_THAN_EQUAL: u16 = 179;
const OP_F_ORD_EQUAL: u16 = 180;
const OP_F_UNORD_NOT_EQUAL: u16 = 183;
const OP_F_ORD_LESS_THAN: u16 = 184;
const OP_F_ORD_GREATER_THAN: u16 = 186;
const OP_F_ORD_LESS_THAN_EQUAL: u16 = 188;
const OP_F_ORD_GREATER_THAN_EQUAL: u16 = 190;
const OP_SHIFT_RIGHT_LOGICAL: u16 = 194;
const OP_SHIFT_RIGHT_ARITHMETIC: u16 = 195;
const OP_SHIFT_LEFT_LOGICAL: u16 = 196;
const OP_BITWISE_OR: u16 = 197;
const OP_BITWISE_XOR: u16 = 198;
const OP_BITWISE_AND: u16 = 199;
const OP_CONTROL_BARRIER: u16 = 224;
const OP_PHI: u16 = 245;
const OP_LOOP_MERGE: u16 = 246;
const OP_SELECTION_MERGE: u16 = 247;
const OP_LABEL: u16 = 248;
const OP_BRANCH: u16 = 249;
const OP_BRANCH_CONDITIONAL: u16 = 250;
const OP_SWITCH: u16 = 251;
const OP_RETURN: u16 = 253;

// SPIR-V 1.3 enum constants.
const CAP_SHADER: u32 = 1;
const CAP_FLOAT16: u32 = 9;
const CAP_FLOAT64: u32 = 10;
const CAP_INT64: u32 = 11;
const CAP_STORAGE_BUFFER_16BIT_ACCESS: u32 = 4433;

const ADDR_MODEL_LOGICAL: u32 = 0;
const MEM_MODEL_GLSL450: u32 = 1;

const EXEC_MODEL_VERTEX: u32 = 0;
const EXEC_MODEL_FRAGMENT: u32 = 4;
const EXEC_MODEL_GL_COMPUTE: u32 = 5;

const EXEC_MODE_ORIGIN_UPPER_LEFT: u32 = 7;
const EXEC_MODE_LOCAL_SIZE: u32 = 17;

const STORAGE_INPUT: u32 = 1;
const STORAGE_UNIFORM: u32 = 2;
const STORAGE_OUTPUT: u32 = 3;
const STORAGE_WORKGROUP: u32 = 4;
const STORAGE_FUNCTION: u32 = 7;
const STORAGE_STORAGE_BUFFER: u32 = 12;

const DEC_BLOCK: u32 = 2;
const DEC_ARRAY_STRIDE: u32 = 6;
const DEC_BUILT_IN: u32 = 11;
const DEC_FLAT: u32 = 14;
const DEC_NON_WRITABLE: u32 = 24;
const DEC_LOCATION: u32 = 30;
const DEC_BINDING: u32 = 33;
const DEC_DESCRIPTOR_SET: u32 = 34;
const DEC_OFFSET: u32 = 35;

const BUILTIN_POSITION: u32 = 0;
const BUILTIN_WORKGROUP_ID: u32 = 26;
const BUILTIN_LOCAL_INVOCATION_ID: u32 = 27;
const BUILTIN_GLOBAL_INVOCATION_ID: u32 = 28;

const SCOPE_WORKGROUP: u32 = 2;
const MEM_SEM_ACQUIRE_RELEASE_WORKGROUP: u32 = 0x8 | 0x100;

// GLSL.std.450 instruction numbers.
const GLSL_ROUND_EVEN: u32 = 2;
const GLSL_TRUNC: u32 = 3;
const GLSL_FLOOR: u32 = 8;
const GLSL_CEIL: u32 = 9;
const GLSL_SIN: u32 = 13;
const GLSL_COS: u32 = 14;
const GLSL_EXP: u32 = 27;
const GLSL_LOG: u32 = 28;
const GLSL_SQRT: u32 = 31;
const GLSL_FMA: u32 = 50;

/// Sentinel function IDs used in finalized GPU kernel/shader IR for native
/// GPU transcendental math instructions (`exp`, `ln`, `sin`, `cos`).
pub const GPU_INTRINSIC_EXP: usize = usize::MAX;
pub const GPU_INTRINSIC_LN: usize = usize::MAX - 1;
pub const GPU_INTRINSIC_SIN: usize = usize::MAX - 2;
pub const GPU_INTRINSIC_COS: usize = usize::MAX - 3;

/// Default compute workgroup size along X.
pub const DEFAULT_LOCAL_SIZE: u32 = 64;

/// Tile edge size (16x16) for tiled GEMM compute kernels in both SPIR-V and MSL.
pub const GEMM_TILE: u32 = 16;

/// Element type of a GPU storage buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ElementType {
    F16,
    F32,
    F64,
    I32,
    U32,
    I64,
    U64,
}

impl ElementType {
    /// Byte stride between adjacent elements in a storage buffer.
    pub fn byte_stride(self) -> u32 {
        match self {
            ElementType::F16 => 2,
            ElementType::F32 | ElementType::I32 | ElementType::U32 => 4,
            ElementType::F64 | ElementType::I64 | ElementType::U64 => 8,
        }
    }

    /// Corresponding Smith scalar IR type.
    pub fn scalar_type(self) -> Type {
        match self {
            ElementType::F16 | ElementType::F32 => Type::Float(FloatBits::F32),
            ElementType::F64 => Type::Float(FloatBits::F64),
            ElementType::I32 | ElementType::U32 => Type::Int(Bits::B32),
            ElementType::I64 | ElementType::U64 => Type::Int(Bits::B64),
        }
    }

    /// Whether this element type is floating-point.
    pub fn is_float(self) -> bool {
        matches!(self, ElementType::F16 | ElementType::F32 | ElementType::F64)
    }

    /// Whether this element type requires `OpCapability Float16` and 16-bit storage.
    pub fn needs_f16(self) -> bool {
        matches!(self, ElementType::F16)
    }

    /// Whether this element type requires `OpCapability Float64`.
    pub fn needs_f64(self) -> bool {
        matches!(self, ElementType::F64)
    }
}

/// A storage buffer binding in descriptor set 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferBinding {
    pub binding: u32,
    pub name: String,
    pub element: ElementType,
    pub len: u32,
    pub shape: Vec<u32>,
    pub writable: bool,
}

/// Whether a compute kernel writes an elementwise array or reduces to a scalar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReductionKind {
    None,
    Sum,
    Mean,
}

/// Metadata for a detected 2D or batched matrix-multiply contraction kernel:
/// `C[b, i, j] = sum_{k=0..K} A[b, i, k] * B[b, k, j] (+ bias[j])`
/// with optional transposition of `A` and/or `B`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GemmSpec {
    /// Batch size (`1` for 2D matmul, `> 1` for batched 3D matmul `[B, M, N]`).
    pub batch: u32,
    /// Output rows `M`.
    pub m: u32,
    /// Output cols `N`.
    pub n: u32,
    /// Inner contraction dimension `K`.
    pub k: u32,
    /// Index into `KernelSpec::inputs` for matrix `A`.
    pub a_input: usize,
    /// Index into `KernelSpec::inputs` for matrix `B`.
    pub b_input: usize,
    /// Whether `A` is transposed (`[K, M]` indexed `A[k, i]`) rather than `[M, K]` (`A[i, k]`).
    pub a_trans: bool,
    /// Whether `B` is transposed (`[N, K]` indexed `B[j, k]`) rather than `[K, N]` (`B[k, j]`).
    pub b_trans: bool,
    /// Element stride between batches of `A` (`0` if broadcast 2D, else `M * K`).
    pub a_batch_stride: u32,
    /// Element stride between batches of `B` (`0` if broadcast 2D, else `K * N`).
    pub b_batch_stride: u32,
    /// Optional 1D bias input buffer index (length `N`, added to column `j`).
    pub bias_input: Option<usize>,
}

/// A GPU compute kernel extracted from a `for` comprehension (or reduction)
/// inside `with device(gpu)`.
///
/// Calling convention of `body`:
/// - `params[0]`: linear element index (`Type::Int(Bits::B32)`), `0..total_elements`.
/// - `params[1..=inputs.len()]`: `Type::Address` for each input `BufferBinding`.
/// - Returns 1 scalar value of `output.element.scalar_type()`.
#[derive(Clone, Debug)]
pub struct KernelSpec {
    pub name: String,
    pub shape: Vec<u32>,
    pub total_elements: u32,
    pub dynamic_total_binding: Option<u32>,
    pub local_size: [u32; 3],
    pub inputs: Vec<BufferBinding>,
    pub output: BufferBinding,
    pub reduction: ReductionKind,
    pub gemm: Option<GemmSpec>,
    pub body: Function,
}

impl KernelSpec {
    /// Whether this kernel is a multi-output parallel tree reduction
    /// (`for outer... { sum/mean(for inner... { ... }) }`), where each
    /// workgroup/threadgroup computes one output element `wg_id in 0..output.len`
    /// and `body` takes `(out_idx: u32, red_idx: u32, in0: Address, ...)`.
    pub fn is_multi_output_reduction(&self) -> bool {
        self.reduction != ReductionKind::None
            && self
                .body
                .blocks
                .first()
                .is_some_and(|b| b.params.len() == self.inputs.len() + 2)
    }
}

/// A compiled SPIR-V 1.3 compute shader binary paired with its kernel metadata.
#[derive(Clone, Debug)]
pub struct CompiledKernel {
    pub spec: KernelSpec,
    pub words: Vec<u32>,
}

impl CompiledKernel {
    /// Little-endian bytes of the SPIR-V binary.
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.words.len() * 4);
        for &w in &self.words {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out
    }

    /// Workgroup dispatch counts `(x, y, z)` for `vkCmdDispatch`.
    pub fn dispatch_groups(&self) -> (u32, u32, u32) {
        if let Some(ref gemm) = self.spec.gemm {
            return (
                gemm.n.max(1).div_ceil(GEMM_TILE),
                gemm.m.max(1).div_ceil(GEMM_TILE),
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

    /// Total number of storage buffer bindings (inputs + 1 output).
    pub fn binding_count(&self) -> u32 {
        self.spec.inputs.len() as u32 + 1
    }

    /// Whether the shader requires `shaderFloat16` / 16-bit storage.
    pub fn uses_f16(&self) -> bool {
        self.words_have_capability(CAP_FLOAT16)
            || self.words_have_capability(CAP_STORAGE_BUFFER_16BIT_ACCESS)
    }

    /// Whether the shader requires `shaderFloat64`.
    pub fn uses_f64(&self) -> bool {
        self.words_have_capability(CAP_FLOAT64)
    }

    /// Whether the shader requires `shaderInt64`.
    pub fn uses_i64(&self) -> bool {
        self.words_have_capability(CAP_INT64)
    }

    fn words_have_capability(&self, cap: u32) -> bool {
        let mut i = 5;
        while i < self.words.len() {
            let word = self.words[i];
            let wc = (word >> 16) as usize;
            let op = (word & 0xFFFF) as u16;
            if wc == 0 || i + wc > self.words.len() {
                break;
            }
            if op == OP_CAPABILITY && wc == 2 && self.words[i + 1] == cap {
                return true;
            }
            if op != OP_CAPABILITY {
                break;
            }
            i += wc;
        }
        false
    }
}

/// A fixed-size scalar or vector type usable at a graphics shader interface
/// boundary (vertex input, uniform buffer field, or vertex-to-fragment interpolant).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderType {
    F32,
    Vec2,
    Vec3,
    Vec4,
    I32,
    U32,
}

impl ShaderType {
    /// Number of scalar IR values representing this shader type.
    pub fn scalar_count(self) -> usize {
        match self {
            ShaderType::F32 | ShaderType::I32 | ShaderType::U32 => 1,
            ShaderType::Vec2 => 2,
            ShaderType::Vec3 => 3,
            ShaderType::Vec4 => 4,
        }
    }

    /// Byte size in a packed vertex buffer or uniform struct.
    pub fn byte_size(self) -> u32 {
        match self {
            ShaderType::F32 | ShaderType::I32 | ShaderType::U32 => 4,
            ShaderType::Vec2 => 8,
            ShaderType::Vec3 => 12,
            ShaderType::Vec4 => 16,
        }
    }

    /// Alignment in bytes under std140 (Vulkan UBO) and MSL `constant` structs.
    pub fn std140_align(self) -> u32 {
        match self {
            ShaderType::F32 | ShaderType::I32 | ShaderType::U32 => 4,
            ShaderType::Vec2 => 8,
            ShaderType::Vec3 => 16,
            ShaderType::Vec4 => 16,
        }
    }

    /// Whether this shader type is an integer type (requires `Flat` interpolation).
    pub fn is_integer(self) -> bool {
        matches!(self, ShaderType::I32 | ShaderType::U32)
    }
}

/// One field in a vertex input struct, uniform struct, or vertex-to-fragment interpolant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderField {
    pub name: String,
    pub ty: ShaderType,
    pub location: u32,
    pub offset: u32,
}

/// A typed graphics pipeline extracted from `std.gpu.pipeline(vertex: ..., fragment: ...)`.
///
/// Calling conventions:
/// - `vertex_body`: parameters are `[vertex_scalars..., uniform_scalars...]`;
///   returns `[clip_x, clip_y, clip_z, clip_w, interpolant_scalars...]`.
/// - `fragment_body`: parameters are `[interpolant_scalars..., uniform_scalars...]`;
///   returns `[r, g, b, a]`.
#[derive(Clone, Debug)]
pub struct GraphicsPipelineSpec {
    pub name: String,
    pub vertex_fields: Vec<ShaderField>,
    pub vertex_stride: u32,
    pub uniform_fields: Vec<ShaderField>,
    pub uniform_size: u32,
    pub interpolant_fields: Vec<ShaderField>,
    pub vertex_body: Function,
    pub fragment_body: Function,
}

/// A compiled SPIR-V 1.3 vertex + fragment shader pair with its interface metadata.
#[derive(Clone, Debug)]
pub struct CompiledGraphicsPipeline {
    pub spec: GraphicsPipelineSpec,
    pub vertex_words: Vec<u32>,
    pub fragment_words: Vec<u32>,
}

impl CompiledGraphicsPipeline {
    /// Little-endian bytes of the vertex SPIR-V binary.
    pub fn vertex_bytes(&self) -> Vec<u8> {
        words_to_bytes(&self.vertex_words)
    }

    /// Little-endian bytes of the fragment SPIR-V binary.
    pub fn fragment_bytes(&self) -> Vec<u8> {
        words_to_bytes(&self.fragment_words)
    }
}

fn words_to_bytes(words: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(words.len() * 4);
    for &w in words {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out
}

/// SPIR-V entry point execution model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionModel {
    Vertex,
    Fragment,
    GLCompute,
}

/// Summary returned by [`validate_spirv`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpirvSummary {
    pub version: u32,
    pub bound: u32,
    pub capabilities: Vec<u32>,
    pub execution_model: ExecutionModel,
    pub entry_point: String,
    pub local_size: [u32; 3],
    pub storage_bindings: Vec<(u32, u32)>,
    pub uniform_bindings: Vec<(u32, u32)>,
    pub input_locations: Vec<u32>,
    pub output_locations: Vec<u32>,
    pub has_origin_upper_left: bool,
    pub has_position_builtin: bool,
    pub has_workgroup_memory: bool,
    pub has_control_barrier: bool,
    pub instruction_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SpirvTy {
    Void,
    Bool,
    U32,
    I32,
    U64,
    F16,
    F32,
    F64,
    Vec2,
    Vec3,
    Vec4,
    UVec3,
    RuntimeArray(ElementType),
    BufferStruct(ElementType),
    WorkgroupArray(ElementType, u32),
    PtrInputUVec3,
    PtrInputU32,
    PtrInputShader(ShaderType),
    PtrOutputShader(ShaderType),
    PtrUniformShader(ShaderType),
    PtrStorageStruct(ElementType),
    PtrStorageElem(ElementType),
    PtrWorkgroupArray(ElementType, u32),
    PtrWorkgroupElem(ElementType),
    FnArrayU32(u32),
    PtrFnArrayU32(u32),
    PtrFnU32,
    FnVoid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ConstKey {
    U32(u32),
    I32(u32),
    U64(u64),
    F32(u32),
    F64(u64),
}

/// Tracks what a Smith `scalar::Value` maps to in SPIR-V.
#[derive(Clone, Copy, Debug)]
enum MappedVal {
    /// A normal SPIR-V SSA ID with its SPIR-V type.
    Ssa(u32, SpirvTy),
    /// A storage buffer base pointer (`binding` index into `all_buffers`).
    BufferBase(usize),
    /// A storage buffer pointer offset by `byte_offset` (or `elem_index`).
    BufferAddr {
        buf_idx: usize,
        /// SPIR-V `u32` ID of the byte offset from buffer base.
        byte_offset: u32,
        /// Optional known element index `u32` ID (avoids dividing by stride).
        elem_index: Option<u32>,
    },
    /// A thread-private `StorageClass::Function` `[words]u32` local frame variable.
    FrameAddr {
        var_id: u32,
        /// SPIR-V `u32` ID of the byte offset from frame base.
        byte_offset: u32,
    },
}

struct Emitter {
    next_id: u32,
    capabilities: Vec<u32>,
    extensions: Vec<u32>,
    ext_inst_imports: Vec<u32>,
    memory_model: Vec<u32>,
    entry_points: Vec<u32>,
    execution_modes: Vec<u32>,
    debug: Vec<u32>,
    annotations: Vec<u32>,
    types_consts_globals: Vec<u32>,
    functions: Vec<u32>,

    types: HashMap<SpirvTy, u32>,
    consts: HashMap<ConstKey, u32>,
    glsl_ext: Option<u32>,
    cap_f16: bool,
    cap_f64: bool,
    cap_i64: bool,
    frame_vars: HashMap<Value, u32>,
}

impl Emitter {
    fn new() -> Self {
        Self {
            next_id: 1,
            capabilities: Vec::new(),
            extensions: Vec::new(),
            ext_inst_imports: Vec::new(),
            memory_model: Vec::new(),
            entry_points: Vec::new(),
            execution_modes: Vec::new(),
            debug: Vec::new(),
            annotations: Vec::new(),
            types_consts_globals: Vec::new(),
            functions: Vec::new(),
            types: HashMap::new(),
            consts: HashMap::new(),
            glsl_ext: None,
            cap_f16: false,
            cap_f64: false,
            cap_i64: false,
            frame_vars: HashMap::new(),
        }
    }

    /// Declares `StorageClass::Function` `OpVariable` arrays for every `Op::Frame`
    /// in `func` at the top of the entry basic block (as required by SPIR-V 1.3).
    fn declare_function_frames(&mut self, fn_body: &mut Vec<u32>, func: &Function) {
        self.frame_vars.clear();
        for blk in &func.blocks {
            for inst in &blk.instructions {
                if let Op::Frame { bytes } = inst.op
                    && let Some(&r) = inst.results.first()
                {
                    let words = (bytes as u32).div_ceil(4).max(1);
                    let ptr_ty = self.ty(SpirvTy::PtrFnArrayU32(words));
                    let var_id = self.fresh();
                    Self::emit_inst(fn_body, OP_VARIABLE, &[ptr_ty, var_id, STORAGE_FUNCTION]);
                    self.frame_vars.insert(r, var_id);
                }
            }
        }
    }

    fn fresh(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn emit_inst(buf: &mut Vec<u32>, op: u16, words: &[u32]) {
        let wc = (words.len() + 1) as u32;
        buf.push((wc << 16) | u32::from(op));
        buf.extend_from_slice(words);
    }

    fn encode_string(s: &str) -> Vec<u32> {
        let bytes = s.as_bytes();
        let word_len = (bytes.len() + 1).div_ceil(4);
        let mut out = vec![0u32; word_len];
        for (i, &b) in bytes.iter().enumerate() {
            out[i / 4] |= u32::from(b) << ((i % 4) * 8);
        }
        out
    }

    fn ensure_glsl(&mut self) -> u32 {
        if let Some(id) = self.glsl_ext {
            return id;
        }
        let id = self.fresh();
        let mut words = vec![id];
        words.extend(Self::encode_string("GLSL.std.450"));
        Self::emit_inst(&mut self.ext_inst_imports, OP_EXT_INST_IMPORT, &words);
        self.glsl_ext = Some(id);
        id
    }

    fn ensure_f16(&mut self) {
        if !self.cap_f16 {
            self.cap_f16 = true;
            Self::emit_inst(&mut self.capabilities, OP_CAPABILITY, &[CAP_FLOAT16]);
            Self::emit_inst(
                &mut self.capabilities,
                OP_CAPABILITY,
                &[CAP_STORAGE_BUFFER_16BIT_ACCESS],
            );
            let ext_words = Self::encode_string("SPV_KHR_16bit_storage");
            Self::emit_inst(&mut self.extensions, OP_EXTENSION, &ext_words);
        }
    }

    fn ensure_f64(&mut self) {
        if !self.cap_f64 {
            self.cap_f64 = true;
            Self::emit_inst(&mut self.capabilities, OP_CAPABILITY, &[CAP_FLOAT64]);
        }
    }

    fn ensure_i64(&mut self) {
        if !self.cap_i64 {
            self.cap_i64 = true;
            Self::emit_inst(&mut self.capabilities, OP_CAPABILITY, &[CAP_INT64]);
        }
    }

    fn ty(&mut self, t: SpirvTy) -> u32 {
        if let Some(&id) = self.types.get(&t) {
            return id;
        }
        let id = match t {
            SpirvTy::Void => {
                let id = self.fresh();
                Self::emit_inst(&mut self.types_consts_globals, OP_TYPE_VOID, &[id]);
                id
            }
            SpirvTy::Bool => {
                let id = self.fresh();
                Self::emit_inst(&mut self.types_consts_globals, OP_TYPE_BOOL, &[id]);
                id
            }
            SpirvTy::U32 => {
                let id = self.fresh();
                Self::emit_inst(&mut self.types_consts_globals, OP_TYPE_INT, &[id, 32, 0]);
                id
            }
            SpirvTy::I32 => {
                let id = self.fresh();
                Self::emit_inst(&mut self.types_consts_globals, OP_TYPE_INT, &[id, 32, 1]);
                id
            }
            SpirvTy::U64 => {
                self.ensure_i64();
                let id = self.fresh();
                Self::emit_inst(&mut self.types_consts_globals, OP_TYPE_INT, &[id, 64, 0]);
                id
            }
            SpirvTy::F16 => {
                self.ensure_f16();
                let id = self.fresh();
                Self::emit_inst(&mut self.types_consts_globals, OP_TYPE_FLOAT, &[id, 16]);
                id
            }
            SpirvTy::F32 => {
                let id = self.fresh();
                Self::emit_inst(&mut self.types_consts_globals, OP_TYPE_FLOAT, &[id, 32]);
                id
            }
            SpirvTy::F64 => {
                self.ensure_f64();
                let id = self.fresh();
                Self::emit_inst(&mut self.types_consts_globals, OP_TYPE_FLOAT, &[id, 64]);
                id
            }
            SpirvTy::Vec2 => {
                let f32_id = self.ty(SpirvTy::F32);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_VECTOR,
                    &[id, f32_id, 2],
                );
                id
            }
            SpirvTy::Vec3 => {
                let f32_id = self.ty(SpirvTy::F32);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_VECTOR,
                    &[id, f32_id, 3],
                );
                id
            }
            SpirvTy::Vec4 => {
                let f32_id = self.ty(SpirvTy::F32);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_VECTOR,
                    &[id, f32_id, 4],
                );
                id
            }
            SpirvTy::UVec3 => {
                let u32_id = self.ty(SpirvTy::U32);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_VECTOR,
                    &[id, u32_id, 3],
                );
                id
            }
            SpirvTy::RuntimeArray(et) => {
                let elem_id = self.ty(elem_spirv_ty(et));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_RUNTIME_ARRAY,
                    &[id, elem_id],
                );
                Self::emit_inst(
                    &mut self.annotations,
                    OP_DECORATE,
                    &[id, DEC_ARRAY_STRIDE, et.byte_stride()],
                );
                id
            }
            SpirvTy::BufferStruct(et) => {
                let arr_id = self.ty(SpirvTy::RuntimeArray(et));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_STRUCT,
                    &[id, arr_id],
                );
                Self::emit_inst(&mut self.annotations, OP_DECORATE, &[id, DEC_BLOCK]);
                Self::emit_inst(
                    &mut self.annotations,
                    OP_MEMBER_DECORATE,
                    &[id, 0, DEC_OFFSET, 0],
                );
                id
            }
            SpirvTy::WorkgroupArray(et, len) => {
                let elem_id = self.ty(elem_spirv_ty(et));
                let len_id = self.const_u32(len);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_ARRAY,
                    &[id, elem_id, len_id],
                );
                id
            }
            SpirvTy::PtrInputUVec3 => {
                let base = self.ty(SpirvTy::UVec3);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_INPUT, base],
                );
                id
            }
            SpirvTy::PtrInputShader(st) => {
                let base = self.ty(shader_spirv_ty(st));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_INPUT, base],
                );
                id
            }
            SpirvTy::PtrOutputShader(st) => {
                let base = self.ty(shader_spirv_ty(st));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_OUTPUT, base],
                );
                id
            }
            SpirvTy::PtrUniformShader(st) => {
                let base = self.ty(shader_spirv_ty(st));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_UNIFORM, base],
                );
                id
            }
            SpirvTy::PtrInputU32 => {
                let base = self.ty(SpirvTy::U32);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_INPUT, base],
                );
                id
            }
            SpirvTy::PtrStorageStruct(et) => {
                let base = self.ty(SpirvTy::BufferStruct(et));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_STORAGE_BUFFER, base],
                );
                id
            }
            SpirvTy::PtrStorageElem(et) => {
                let base = self.ty(elem_spirv_ty(et));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_STORAGE_BUFFER, base],
                );
                id
            }
            SpirvTy::PtrWorkgroupArray(et, len) => {
                let base = self.ty(SpirvTy::WorkgroupArray(et, len));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_WORKGROUP, base],
                );
                id
            }
            SpirvTy::PtrWorkgroupElem(et) => {
                let base = self.ty(elem_spirv_ty(et));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_WORKGROUP, base],
                );
                id
            }
            SpirvTy::FnArrayU32(len) => {
                let u32_id = self.ty(SpirvTy::U32);
                let len_id = self.const_u32(len);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_ARRAY,
                    &[id, u32_id, len_id],
                );
                id
            }
            SpirvTy::PtrFnArrayU32(len) => {
                let base = self.ty(SpirvTy::FnArrayU32(len));
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_FUNCTION, base],
                );
                id
            }
            SpirvTy::PtrFnU32 => {
                let base = self.ty(SpirvTy::U32);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_POINTER,
                    &[id, STORAGE_FUNCTION, base],
                );
                id
            }
            SpirvTy::FnVoid => {
                let void_id = self.ty(SpirvTy::Void);
                let id = self.fresh();
                Self::emit_inst(
                    &mut self.types_consts_globals,
                    OP_TYPE_FUNCTION,
                    &[id, void_id],
                );
                id
            }
        };
        self.types.insert(t, id);
        id
    }

    fn const_u32(&mut self, v: u32) -> u32 {
        let key = ConstKey::U32(v);
        if let Some(&id) = self.consts.get(&key) {
            return id;
        }
        let ty = self.ty(SpirvTy::U32);
        let id = self.fresh();
        Self::emit_inst(&mut self.types_consts_globals, OP_CONSTANT, &[ty, id, v]);
        self.consts.insert(key, id);
        id
    }

    fn const_i32(&mut self, v: i32) -> u32 {
        let bits = v as u32;
        let key = ConstKey::I32(bits);
        if let Some(&id) = self.consts.get(&key) {
            return id;
        }
        let ty = self.ty(SpirvTy::I32);
        let id = self.fresh();
        Self::emit_inst(&mut self.types_consts_globals, OP_CONSTANT, &[ty, id, bits]);
        self.consts.insert(key, id);
        id
    }

    fn const_u64(&mut self, v: u64) -> u32 {
        let key = ConstKey::U64(v);
        if let Some(&id) = self.consts.get(&key) {
            return id;
        }
        let ty = self.ty(SpirvTy::U64);
        let id = self.fresh();
        let lo = v as u32;
        let hi = (v >> 32) as u32;
        Self::emit_inst(
            &mut self.types_consts_globals,
            OP_CONSTANT,
            &[ty, id, lo, hi],
        );
        self.consts.insert(key, id);
        id
    }

    fn const_f32(&mut self, bits: u32) -> u32 {
        let key = ConstKey::F32(bits);
        if let Some(&id) = self.consts.get(&key) {
            return id;
        }
        let ty = self.ty(SpirvTy::F32);
        let id = self.fresh();
        Self::emit_inst(&mut self.types_consts_globals, OP_CONSTANT, &[ty, id, bits]);
        self.consts.insert(key, id);
        id
    }

    fn const_f64(&mut self, bits: u64) -> u32 {
        let key = ConstKey::F64(bits);
        if let Some(&id) = self.consts.get(&key) {
            return id;
        }
        let ty = self.ty(SpirvTy::F64);
        let id = self.fresh();
        let lo = bits as u32;
        let hi = (bits >> 32) as u32;
        Self::emit_inst(
            &mut self.types_consts_globals,
            OP_CONSTANT,
            &[ty, id, lo, hi],
        );
        self.consts.insert(key, id);
        id
    }

    fn zero_const(&mut self, et: ElementType) -> u32 {
        match et {
            ElementType::F16 | ElementType::F32 => self.const_f32(0.0f32.to_bits()),
            ElementType::F64 => self.const_f64(0.0f64.to_bits()),
            ElementType::I32 => self.const_i32(0),
            ElementType::U32 => self.const_u32(0),
            ElementType::I64 | ElementType::U64 => self.const_u64(0),
        }
    }

    fn name(&mut self, target: u32, name: &str) {
        let mut words = vec![target];
        words.extend(Self::encode_string(name));
        Self::emit_inst(&mut self.debug, OP_NAME, &words);
    }

    fn finish(self) -> Vec<u32> {
        let mut words = Vec::with_capacity(
            5 + self.capabilities.len()
                + self.extensions.len()
                + self.ext_inst_imports.len()
                + self.memory_model.len()
                + self.entry_points.len()
                + self.execution_modes.len()
                + self.debug.len()
                + self.annotations.len()
                + self.types_consts_globals.len()
                + self.functions.len(),
        );
        // Header.
        words.push(SPIRV_MAGIC);
        words.push(SPIRV_VERSION_1_3);
        words.push(GENERATOR_MAGIC);
        words.push(self.next_id);
        words.push(0); // Schema.
        // Sections in strict SPIR-V 1.3 logical order.
        words.extend_from_slice(&self.capabilities);
        words.extend_from_slice(&self.extensions);
        words.extend_from_slice(&self.ext_inst_imports);
        words.extend_from_slice(&self.memory_model);
        words.extend_from_slice(&self.entry_points);
        words.extend_from_slice(&self.execution_modes);
        words.extend_from_slice(&self.debug);
        words.extend_from_slice(&self.annotations);
        words.extend_from_slice(&self.types_consts_globals);
        words.extend_from_slice(&self.functions);
        words
    }
}

fn elem_spirv_ty(et: ElementType) -> SpirvTy {
    match et {
        ElementType::F16 => SpirvTy::F16,
        ElementType::F32 => SpirvTy::F32,
        ElementType::F64 => SpirvTy::F64,
        ElementType::I32 => SpirvTy::I32,
        ElementType::U32 => SpirvTy::U32,
        ElementType::I64 | ElementType::U64 => SpirvTy::U64,
    }
}

fn scalar_to_spirv_ty(ty: Type) -> Result<SpirvTy, String> {
    match ty {
        Type::Int(Bits::B8 | Bits::B16 | Bits::B32) => Ok(SpirvTy::U32),
        Type::Int(Bits::B64) => Ok(SpirvTy::U64),
        Type::Float(FloatBits::F32) => Ok(SpirvTy::F32),
        Type::Float(FloatBits::F64) => Ok(SpirvTy::F64),
        Type::Address => Err("unexpected address type as SPIR-V scalar".to_string()),
        Type::Vector(_) => {
            Err("SIMD vectors in SPIR-V compute kernels are not supported yet".to_string())
        }
    }
}

/// Emits a 2D/batched tiled workgroup shared-memory GEMM SPIR-V 1.3 compute shader:
/// `C[b, row, col] = sum_{k=0..K} A[b, row, k] * B[b, k, col] (+ bias[col])`
/// with `LocalSize = (GEMM_TILE, GEMM_TILE, 1)`, `Workgroup` shared tiles,
/// `OpControlBarrier` synchronization, zero-padded bounds-checked loads/stores
/// for non-tile-multiple dimensions, and `f32` accumulation for `f16`/`f32` storage.
fn emit_tiled_gemm_kernel(spec: &KernelSpec, gemm: &GemmSpec) -> Result<CompiledKernel, String> {
    let mut e = Emitter::new();

    Emitter::emit_inst(&mut e.capabilities, OP_CAPABILITY, &[CAP_SHADER]);
    Emitter::emit_inst(
        &mut e.memory_model,
        OP_MEMORY_MODEL,
        &[ADDR_MODEL_LOGICAL, MEM_MODEL_GLSL450],
    );

    let main_id = e.fresh();
    e.name(main_id, "main");

    let ptr_in_uvec3 = e.ty(SpirvTy::PtrInputUVec3);
    let wg_id_var = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_VARIABLE,
        &[ptr_in_uvec3, wg_id_var, STORAGE_INPUT],
    );
    Emitter::emit_inst(
        &mut e.annotations,
        OP_DECORATE,
        &[wg_id_var, DEC_BUILT_IN, BUILTIN_WORKGROUP_ID],
    );
    e.name(wg_id_var, "wg_id");

    let lid_var = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_VARIABLE,
        &[ptr_in_uvec3, lid_var, STORAGE_INPUT],
    );
    Emitter::emit_inst(
        &mut e.annotations,
        OP_DECORATE,
        &[lid_var, DEC_BUILT_IN, BUILTIN_LOCAL_INVOCATION_ID],
    );
    e.name(lid_var, "lid");

    let mut ep_words = vec![EXEC_MODEL_GL_COMPUTE, main_id];
    ep_words.extend(Emitter::encode_string("main"));
    ep_words.push(wg_id_var);
    ep_words.push(lid_var);
    Emitter::emit_inst(&mut e.entry_points, OP_ENTRY_POINT, &ep_words);

    Emitter::emit_inst(
        &mut e.execution_modes,
        OP_EXECUTION_MODE,
        &[main_id, EXEC_MODE_LOCAL_SIZE, GEMM_TILE, GEMM_TILE, 1],
    );

    let mut all_buffers: Vec<&BufferBinding> = spec.inputs.iter().collect();
    all_buffers.push(&spec.output);
    let mut buffer_vars: Vec<u32> = Vec::with_capacity(all_buffers.len());
    for buf in &all_buffers {
        let ptr_struct = e.ty(SpirvTy::PtrStorageStruct(buf.element));
        let var_id = e.fresh();
        Emitter::emit_inst(
            &mut e.types_consts_globals,
            OP_VARIABLE,
            &[ptr_struct, var_id, STORAGE_STORAGE_BUFFER],
        );
        Emitter::emit_inst(
            &mut e.annotations,
            OP_DECORATE,
            &[var_id, DEC_DESCRIPTOR_SET, 0],
        );
        Emitter::emit_inst(
            &mut e.annotations,
            OP_DECORATE,
            &[var_id, DEC_BINDING, buf.binding],
        );
        if !buf.writable {
            Emitter::emit_inst(&mut e.annotations, OP_DECORATE, &[var_id, DEC_NON_WRITABLE]);
        }
        e.name(var_id, &buf.name);
        buffer_vars.push(var_id);
    }

    let out_elem = spec.output.element;
    let acc_elem = if out_elem == ElementType::F64 {
        ElementType::F64
    } else {
        ElementType::F32
    };
    let tile_elems = GEMM_TILE * GEMM_TILE;
    let ptr_wg_arr = e.ty(SpirvTy::PtrWorkgroupArray(acc_elem, tile_elems));
    let tile_a_var = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_VARIABLE,
        &[ptr_wg_arr, tile_a_var, STORAGE_WORKGROUP],
    );
    e.name(tile_a_var, "tile_a");

    let tile_b_var = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_VARIABLE,
        &[ptr_wg_arr, tile_b_var, STORAGE_WORKGROUP],
    );
    e.name(tile_b_var, "tile_b");

    let void_ty = e.ty(SpirvTy::Void);
    let fn_void_ty = e.ty(SpirvTy::FnVoid);
    let u32_ty = e.ty(SpirvTy::U32);
    let bool_ty = e.ty(SpirvTy::Bool);
    let acc_ty = e.ty(elem_spirv_ty(acc_elem));
    let ptr_in_u32 = e.ty(SpirvTy::PtrInputU32);
    let ptr_wg_elem = e.ty(SpirvTy::PtrWorkgroupElem(acc_elem));

    let c0 = e.const_u32(0);
    let c1 = e.const_u32(1);
    let c2 = e.const_u32(2);
    let c_tile = e.const_u32(GEMM_TILE);
    let c_m = e.const_u32(gemm.m);
    let c_n = e.const_u32(gemm.n);
    let c_k = e.const_u32(gemm.k);
    let c_num_tiles = e.const_u32(gemm.k.div_ceil(GEMM_TILE));
    let c_scope_wg = e.const_u32(SCOPE_WORKGROUP);
    let c_mem_sem = e.const_u32(MEM_SEM_ACQUIRE_RELEASE_WORKGROUP);
    let zero_acc = e.zero_const(acc_elem);

    let a_buf_var = buffer_vars[gemm.a_input];
    let a_elem = spec.inputs[gemm.a_input].element;
    let a_elem_ty = e.ty(elem_spirv_ty(a_elem));
    let ptr_a_elem = e.ty(SpirvTy::PtrStorageElem(a_elem));

    let b_buf_var = buffer_vars[gemm.b_input];
    let b_elem = spec.inputs[gemm.b_input].element;
    let b_elem_ty = e.ty(elem_spirv_ty(b_elem));
    let ptr_b_elem = e.ty(SpirvTy::PtrStorageElem(b_elem));

    let out_buf_var = *buffer_vars.last().expect("output buffer");
    let out_elem_ty = e.ty(elem_spirv_ty(out_elem));
    let ptr_out_elem = e.ty(SpirvTy::PtrStorageElem(out_elem));

    let mut fn_body = Vec::new();
    Emitter::emit_inst(
        &mut fn_body,
        OP_FUNCTION,
        &[void_ty, main_id, 0, fn_void_ty],
    );
    let entry_label = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[entry_label]);

    // Load wg_id.{x,y,z} and lid.{x,y}.
    let load_comp = |e: &mut Emitter, body: &mut Vec<u32>, var: u32, idx_c: u32| -> u32 {
        let ptr = e.fresh();
        Emitter::emit_inst(body, OP_ACCESS_CHAIN, &[ptr_in_u32, ptr, var, idx_c]);
        let val = e.fresh();
        Emitter::emit_inst(body, OP_LOAD, &[u32_ty, val, ptr]);
        val
    };
    let wg_x = load_comp(&mut e, &mut fn_body, wg_id_var, c0);
    let wg_y = load_comp(&mut e, &mut fn_body, wg_id_var, c1);
    let wg_z = load_comp(&mut e, &mut fn_body, wg_id_var, c2);
    let lx = load_comp(&mut e, &mut fn_body, lid_var, c0);
    let ly = load_comp(&mut e, &mut fn_body, lid_var, c1);

    let wg_y_tile = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, wg_y_tile, wg_y, c_tile]);
    let row = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, row, wg_y_tile, ly]);

    let wg_x_tile = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, wg_x_tile, wg_x, c_tile]);
    let col = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, col, wg_x_tile, lx]);

    let ly_tile = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, ly_tile, ly, c_tile]);
    let tile_idx = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, tile_idx, ly_tile, lx]);

    let a_base = if gemm.a_batch_stride > 0 {
        let cs = e.const_u32(gemm.a_batch_stride);
        let id = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, id, wg_z, cs]);
        id
    } else {
        c0
    };
    let b_base = if gemm.b_batch_stride > 0 {
        let cs = e.const_u32(gemm.b_batch_stride);
        let id = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, id, wg_z, cs]);
        id
    } else {
        c0
    };
    let c_base = if gemm.batch > 1 {
        let cs = e.const_u32(gemm.m * gemm.n);
        let id = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, id, wg_z, cs]);
        id
    } else {
        c0
    };

    let row_in = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_U_LESS_THAN, &[bool_ty, row_in, row, c_m]);
    let col_in = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_U_LESS_THAN, &[bool_ty, col_in, col, c_n]);

    // Outer loop over K-tiles: t = 0..num_tiles
    let tile_hdr = e.fresh();
    let tile_body = e.fresh();
    let tile_cont = e.fresh();
    let tile_merge = e.fresh();

    Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[tile_hdr]);
    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[tile_hdr]);

    let phi_t = e.fresh();
    let phi_acc = e.fresh();
    let next_t = e.fresh();
    let phi_inner_acc = e.fresh();

    Emitter::emit_inst(
        &mut fn_body,
        OP_PHI,
        &[u32_ty, phi_t, c0, entry_label, next_t, tile_cont],
    );
    Emitter::emit_inst(
        &mut fn_body,
        OP_PHI,
        &[
            acc_ty,
            phi_acc,
            zero_acc,
            entry_label,
            phi_inner_acc,
            tile_cont,
        ],
    );
    let t_cond = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_U_LESS_THAN,
        &[bool_ty, t_cond, phi_t, c_num_tiles],
    );
    Emitter::emit_inst(&mut fn_body, OP_LOOP_MERGE, &[tile_merge, tile_cont, 0]);
    Emitter::emit_inst(
        &mut fn_body,
        OP_BRANCH_CONDITIONAL,
        &[t_cond, tile_body, tile_merge],
    );

    // Tile body: load tile_a[tile_idx] and tile_b[tile_idx] with bounds checks.
    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[tile_body]);
    let k0 = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, k0, phi_t, c_tile]);

    // Load A element (row, k_a = k0 + lx)
    let k_a = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, k_a, k0, lx]);
    let k_a_in = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_U_LESS_THAN, &[bool_ty, k_a_in, k_a, c_k]);
    let a_in = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_LOGICAL_AND,
        &[bool_ty, a_in, row_in, k_a_in],
    );
    let a_load_blk = e.fresh();
    let a_merge = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_SELECTION_MERGE, &[a_merge, 0]);
    Emitter::emit_inst(
        &mut fn_body,
        OP_BRANCH_CONDITIONAL,
        &[a_in, a_load_blk, a_merge],
    );

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[a_load_blk]);
    let a_off = if gemm.a_trans {
        let p = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, p, k_a, c_m]);
        let s = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, s, p, row]);
        s
    } else {
        let p = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, p, row, c_k]);
        let s = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, s, p, k_a]);
        s
    };
    let a_idx = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, a_idx, a_base, a_off]);
    let a_ptr = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_ACCESS_CHAIN,
        &[ptr_a_elem, a_ptr, a_buf_var, c0, a_idx],
    );
    let a_raw = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_LOAD, &[a_elem_ty, a_raw, a_ptr]);
    let a_val = if a_elem != acc_elem {
        let conv = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_F_CONVERT, &[acc_ty, conv, a_raw]);
        conv
    } else {
        a_raw
    };
    Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[a_merge]);

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[a_merge]);
    let val_a = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_PHI,
        &[acc_ty, val_a, a_val, a_load_blk, zero_acc, tile_body],
    );
    let ta_store_ptr = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_ACCESS_CHAIN,
        &[ptr_wg_elem, ta_store_ptr, tile_a_var, tile_idx],
    );
    Emitter::emit_inst(&mut fn_body, OP_STORE, &[ta_store_ptr, val_a]);

    // Load B element (k_b = k0 + ly, col)
    let k_b = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, k_b, k0, ly]);
    let k_b_in = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_U_LESS_THAN, &[bool_ty, k_b_in, k_b, c_k]);
    let b_in = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_LOGICAL_AND,
        &[bool_ty, b_in, k_b_in, col_in],
    );
    let b_load_blk = e.fresh();
    let b_merge = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_SELECTION_MERGE, &[b_merge, 0]);
    Emitter::emit_inst(
        &mut fn_body,
        OP_BRANCH_CONDITIONAL,
        &[b_in, b_load_blk, b_merge],
    );

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[b_load_blk]);
    let b_off = if gemm.b_trans {
        let p = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, p, col, c_k]);
        let s = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, s, p, k_b]);
        s
    } else {
        let p = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, p, k_b, c_n]);
        let s = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, s, p, col]);
        s
    };
    let b_idx = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, b_idx, b_base, b_off]);
    let b_ptr = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_ACCESS_CHAIN,
        &[ptr_b_elem, b_ptr, b_buf_var, c0, b_idx],
    );
    let b_raw = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_LOAD, &[b_elem_ty, b_raw, b_ptr]);
    let b_val = if b_elem != acc_elem {
        let conv = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_F_CONVERT, &[acc_ty, conv, b_raw]);
        conv
    } else {
        b_raw
    };
    Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[b_merge]);

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[b_merge]);
    let val_b = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_PHI,
        &[acc_ty, val_b, b_val, b_load_blk, zero_acc, a_merge],
    );
    let tb_store_ptr = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_ACCESS_CHAIN,
        &[ptr_wg_elem, tb_store_ptr, tile_b_var, tile_idx],
    );
    Emitter::emit_inst(&mut fn_body, OP_STORE, &[tb_store_ptr, val_b]);

    // Synchronize all threads before reading shared tiles.
    Emitter::emit_inst(
        &mut fn_body,
        OP_CONTROL_BARRIER,
        &[c_scope_wg, c_scope_wg, c_mem_sem],
    );

    // Inner loop: kk = 0..GEMM_TILE
    let kk_hdr = e.fresh();
    let kk_body = e.fresh();
    let kk_cont = e.fresh();
    let kk_merge = e.fresh();

    Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[kk_hdr]);
    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[kk_hdr]);

    let phi_kk = e.fresh();
    let next_kk = e.fresh();
    let next_inner_acc = e.fresh();

    Emitter::emit_inst(
        &mut fn_body,
        OP_PHI,
        &[u32_ty, phi_kk, c0, b_merge, next_kk, kk_cont],
    );
    Emitter::emit_inst(
        &mut fn_body,
        OP_PHI,
        &[
            acc_ty,
            phi_inner_acc,
            phi_acc,
            b_merge,
            next_inner_acc,
            kk_cont,
        ],
    );
    let kk_cond = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_U_LESS_THAN,
        &[bool_ty, kk_cond, phi_kk, c_tile],
    );
    Emitter::emit_inst(&mut fn_body, OP_LOOP_MERGE, &[kk_merge, kk_cont, 0]);
    Emitter::emit_inst(
        &mut fn_body,
        OP_BRANCH_CONDITIONAL,
        &[kk_cond, kk_body, kk_merge],
    );

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[kk_body]);
    let ta_idx = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, ta_idx, ly_tile, phi_kk]);
    let ta_ptr = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_ACCESS_CHAIN,
        &[ptr_wg_elem, ta_ptr, tile_a_var, ta_idx],
    );
    let va = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_LOAD, &[acc_ty, va, ta_ptr]);

    let kk_tile = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, kk_tile, phi_kk, c_tile]);
    let tb_idx = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, tb_idx, kk_tile, lx]);
    let tb_ptr = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_ACCESS_CHAIN,
        &[ptr_wg_elem, tb_ptr, tile_b_var, tb_idx],
    );
    let vb = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_LOAD, &[acc_ty, vb, tb_ptr]);

    let prod = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_F_MUL, &[acc_ty, prod, va, vb]);
    Emitter::emit_inst(
        &mut fn_body,
        OP_F_ADD,
        &[acc_ty, next_inner_acc, phi_inner_acc, prod],
    );
    Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[kk_cont]);

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[kk_cont]);
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, next_kk, phi_kk, c1]);
    Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[kk_hdr]);

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[kk_merge]);
    // Synchronize before loading the next K-tile.
    Emitter::emit_inst(
        &mut fn_body,
        OP_CONTROL_BARRIER,
        &[c_scope_wg, c_scope_wg, c_mem_sem],
    );
    Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[tile_cont]);

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[tile_cont]);
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, next_t, phi_t, c1]);
    Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[tile_hdr]);

    // Store output if row < M && col < N.
    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[tile_merge]);
    let out_in = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_LOGICAL_AND,
        &[bool_ty, out_in, row_in, col_in],
    );
    let store_blk = e.fresh();
    let store_merge = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_SELECTION_MERGE, &[store_merge, 0]);
    Emitter::emit_inst(
        &mut fn_body,
        OP_BRANCH_CONDITIONAL,
        &[out_in, store_blk, store_merge],
    );

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[store_blk]);
    let mut final_acc = phi_acc;
    if let Some(bias_idx) = gemm.bias_input {
        let bias_buf_var = buffer_vars[bias_idx];
        let bias_elem = spec.inputs[bias_idx].element;
        let bias_elem_ty = e.ty(elem_spirv_ty(bias_elem));
        let ptr_bias_elem = e.ty(SpirvTy::PtrStorageElem(bias_elem));
        let bias_ptr = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_ACCESS_CHAIN,
            &[ptr_bias_elem, bias_ptr, bias_buf_var, c0, col],
        );
        let bias_raw = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_LOAD, &[bias_elem_ty, bias_raw, bias_ptr]);
        let bias_val = if bias_elem != acc_elem {
            let conv = e.fresh();
            Emitter::emit_inst(&mut fn_body, OP_F_CONVERT, &[acc_ty, conv, bias_raw]);
            conv
        } else {
            bias_raw
        };
        let added = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_F_ADD,
            &[acc_ty, added, final_acc, bias_val],
        );
        final_acc = added;
    }
    let out_val = if out_elem != acc_elem {
        let conv = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_F_CONVERT, &[out_elem_ty, conv, final_acc]);
        conv
    } else {
        final_acc
    };
    let row_n = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_MUL, &[u32_ty, row_n, row, c_n]);
    let row_n_col = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, row_n_col, row_n, col]);
    let c_idx = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_I_ADD, &[u32_ty, c_idx, c_base, row_n_col]);
    let out_ptr = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_ACCESS_CHAIN,
        &[ptr_out_elem, out_ptr, out_buf_var, c0, c_idx],
    );
    Emitter::emit_inst(&mut fn_body, OP_STORE, &[out_ptr, out_val]);
    Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[store_merge]);

    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[store_merge]);
    Emitter::emit_inst(&mut fn_body, OP_RETURN, &[]);
    Emitter::emit_inst(&mut fn_body, OP_FUNCTION_END, &[]);
    e.functions.extend_from_slice(&fn_body);

    let words = e.finish();
    Ok(CompiledKernel {
        spec: spec.clone(),
        words,
    })
}

/// Emits a valid SPIR-V 1.3 compute shader binary for `spec`.
pub fn emit_kernel(spec: &KernelSpec) -> Result<CompiledKernel, String> {
    if let Some(ref gemm) = spec.gemm {
        return emit_tiled_gemm_kernel(spec, gemm);
    }
    let mut e = Emitter::new();

    // Base capability and memory model.
    Emitter::emit_inst(&mut e.capabilities, OP_CAPABILITY, &[CAP_SHADER]);
    Emitter::emit_inst(
        &mut e.memory_model,
        OP_MEMORY_MODEL,
        &[ADDR_MODEL_LOGICAL, MEM_MODEL_GLSL450],
    );

    let main_id = e.fresh();
    e.name(main_id, "main");

    let is_reduction = spec.reduction != ReductionKind::None;
    let is_multi_reduction = spec.is_multi_output_reduction();
    let builtin_id = e.fresh();
    let ptr_in_uvec3 = e.ty(SpirvTy::PtrInputUVec3);
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_VARIABLE,
        &[ptr_in_uvec3, builtin_id, STORAGE_INPUT],
    );
    let builtin_enum = if is_reduction {
        BUILTIN_LOCAL_INVOCATION_ID
    } else {
        BUILTIN_GLOBAL_INVOCATION_ID
    };
    Emitter::emit_inst(
        &mut e.annotations,
        OP_DECORATE,
        &[builtin_id, DEC_BUILT_IN, builtin_enum],
    );

    let wg_id_var = if is_multi_reduction {
        let id = e.fresh();
        Emitter::emit_inst(
            &mut e.types_consts_globals,
            OP_VARIABLE,
            &[ptr_in_uvec3, id, STORAGE_INPUT],
        );
        Emitter::emit_inst(
            &mut e.annotations,
            OP_DECORATE,
            &[id, DEC_BUILT_IN, BUILTIN_WORKGROUP_ID],
        );
        Some(id)
    } else {
        None
    };

    // Entry point (SPIR-V 1.3: only Input/Output interface variables).
    let mut ep_words = vec![EXEC_MODEL_GL_COMPUTE, main_id];
    ep_words.extend(Emitter::encode_string("main"));
    ep_words.push(builtin_id);
    if let Some(wg_var) = wg_id_var {
        ep_words.push(wg_var);
    }
    Emitter::emit_inst(&mut e.entry_points, OP_ENTRY_POINT, &ep_words);

    // LocalSize execution mode.
    let local_x = if is_reduction {
        DEFAULT_LOCAL_SIZE
    } else {
        spec.local_size[0].max(1)
    };
    let local_y = if is_reduction {
        1
    } else {
        spec.local_size[1].max(1)
    };
    let local_z = if is_reduction {
        1
    } else {
        spec.local_size[2].max(1)
    };
    Emitter::emit_inst(
        &mut e.execution_modes,
        OP_EXECUTION_MODE,
        &[main_id, EXEC_MODE_LOCAL_SIZE, local_x, local_y, local_z],
    );

    // Storage buffer global variables: inputs at 0..inputs.len(), output at inputs.len().
    let mut all_buffers: Vec<&BufferBinding> = spec.inputs.iter().collect();
    all_buffers.push(&spec.output);

    let mut buffer_vars: Vec<u32> = Vec::with_capacity(all_buffers.len());
    for buf in &all_buffers {
        let ptr_struct = e.ty(SpirvTy::PtrStorageStruct(buf.element));
        let var_id = e.fresh();
        Emitter::emit_inst(
            &mut e.types_consts_globals,
            OP_VARIABLE,
            &[ptr_struct, var_id, STORAGE_STORAGE_BUFFER],
        );
        Emitter::emit_inst(
            &mut e.annotations,
            OP_DECORATE,
            &[var_id, DEC_DESCRIPTOR_SET, 0],
        );
        Emitter::emit_inst(
            &mut e.annotations,
            OP_DECORATE,
            &[var_id, DEC_BINDING, buf.binding],
        );
        if !buf.writable {
            Emitter::emit_inst(&mut e.annotations, OP_DECORATE, &[var_id, DEC_NON_WRITABLE]);
        }
        e.name(var_id, &buf.name);
        buffer_vars.push(var_id);
    }

    let out_elem = spec.output.element;
    let acc_elem = if out_elem == ElementType::F16 {
        ElementType::F32
    } else {
        out_elem
    };

    // Optional workgroup shared memory for tree reduction.
    let shared_var = if is_reduction {
        let ptr_wg = e.ty(SpirvTy::PtrWorkgroupArray(acc_elem, local_x));
        let id = e.fresh();
        Emitter::emit_inst(
            &mut e.types_consts_globals,
            OP_VARIABLE,
            &[ptr_wg, id, STORAGE_WORKGROUP],
        );
        e.name(id, "shared_acc");
        Some(id)
    } else {
        None
    };

    // Emit `main` function.
    let void_ty = e.ty(SpirvTy::Void);
    let fn_void_ty = e.ty(SpirvTy::FnVoid);
    let u32_ty = e.ty(SpirvTy::U32);
    let bool_ty = e.ty(SpirvTy::Bool);
    let ptr_in_u32 = e.ty(SpirvTy::PtrInputU32);
    let c0 = e.const_u32(0);

    let mut fn_body = Vec::new();
    Emitter::emit_inst(
        &mut fn_body,
        OP_FUNCTION,
        &[void_ty, main_id, 0, fn_void_ty],
    );
    let entry_label = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[entry_label]);
    e.declare_function_frames(&mut fn_body, &spec.body);

    let c_total = if let Some(dyn_bind) = spec.dynamic_total_binding {
        let bind_idx = dyn_bind as usize;
        if bind_idx >= spec.inputs.len() {
            return Err(format!(
                "dynamic_total_binding {dyn_bind} out of range ({} inputs)",
                spec.inputs.len()
            ));
        }
        let ptr_u32 = e.ty(SpirvTy::PtrStorageElem(ElementType::U32));
        let p = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_ACCESS_CHAIN,
            &[ptr_u32, p, buffer_vars[bind_idx], c0, c0],
        );
        let v = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_LOAD, &[u32_ty, v, p]);
        v
    } else {
        e.const_u32(spec.total_elements)
    };

    // Load GlobalInvocationID.x (or LocalInvocationID.x for reduction).
    let id_ptr = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_ACCESS_CHAIN,
        &[ptr_in_u32, id_ptr, builtin_id, c0],
    );
    let inv_x = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_LOAD, &[u32_ty, inv_x, id_ptr]);

    let wg_x = if let Some(wg_var) = wg_id_var {
        let wg_ptr = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_ACCESS_CHAIN,
            &[ptr_in_u32, wg_ptr, wg_var, c0],
        );
        let id = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_LOAD, &[u32_ty, id, wg_ptr]);
        Some(id)
    } else {
        None
    };

    let out_buf_var = *buffer_vars.last().expect("output buffer");
    let out_elem_ty = e.ty(elem_spirv_ty(acc_elem));
    let ptr_out_elem = e.ty(SpirvTy::PtrStorageElem(out_elem));

    if !is_reduction {
        // Elementwise kernel:
        // if (gid < total_elements) { out[gid] = body(gid, in0, ...); }
        let in_bounds = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_U_LESS_THAN,
            &[bool_ty, in_bounds, inv_x, c_total],
        );
        let body_label = e.fresh();
        let merge_label = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_SELECTION_MERGE, &[merge_label, 0]);
        Emitter::emit_inst(
            &mut fn_body,
            OP_BRANCH_CONDITIONAL,
            &[in_bounds, body_label, merge_label],
        );
        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[body_label]);

        let result_id = emit_scalar_body(
            &mut e,
            &mut fn_body,
            &spec.body,
            inv_x,
            &all_buffers,
            &buffer_vars,
            out_elem,
        )?;

        let out_ptr = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_ACCESS_CHAIN,
            &[ptr_out_elem, out_ptr, out_buf_var, c0, inv_x],
        );
        Emitter::emit_inst(&mut fn_body, OP_STORE, &[out_ptr, result_id]);
        Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[merge_label]);

        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[merge_label]);
        Emitter::emit_inst(&mut fn_body, OP_RETURN, &[]);
    } else {
        // Parallel workgroup tree reduction kernel:
        // 1. Stride loop: acc = 0; for (idx = tid; idx < total; idx += local_x) acc += body(idx);
        // 2. shared[tid] = acc; barrier();
        // 3. Binary tree reduction: for (stride = local_x/2; stride > 0; stride >>= 1) {
        //        if (tid < stride) shared[tid] += shared[tid + stride];
        //        barrier();
        //    }
        // 4. if (tid == 0) out[0] = (Mean ? shared[0] / total : shared[0]);
        let shared = shared_var.expect("shared memory");
        let ptr_wg_elem = e.ty(SpirvTy::PtrWorkgroupElem(acc_elem));
        let zero_acc = e.zero_const(acc_elem);
        let c_local_x = e.const_u32(local_x);

        let loop_header = e.fresh();
        let loop_body = e.fresh();
        let loop_continue = e.fresh();
        let loop_merge = e.fresh();

        Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[loop_header]);
        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[loop_header]);

        let phi_idx = e.fresh();
        let phi_acc = e.fresh();
        let next_idx = e.fresh();
        let next_acc = e.fresh();

        Emitter::emit_inst(
            &mut fn_body,
            OP_PHI,
            &[u32_ty, phi_idx, inv_x, entry_label, next_idx, loop_continue],
        );
        Emitter::emit_inst(
            &mut fn_body,
            OP_PHI,
            &[
                out_elem_ty,
                phi_acc,
                zero_acc,
                entry_label,
                next_acc,
                loop_continue,
            ],
        );

        let cond = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_U_LESS_THAN,
            &[bool_ty, cond, phi_idx, c_total],
        );
        Emitter::emit_inst(&mut fn_body, OP_LOOP_MERGE, &[loop_merge, loop_continue, 0]);
        Emitter::emit_inst(
            &mut fn_body,
            OP_BRANCH_CONDITIONAL,
            &[cond, loop_body, loop_merge],
        );

        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[loop_body]);
        let elem_val = if let Some(out_idx_id) = wg_x {
            emit_scalar_body_with_indices(
                &mut e,
                &mut fn_body,
                &spec.body,
                &[out_idx_id, phi_idx],
                &all_buffers,
                &buffer_vars,
                acc_elem,
            )?
        } else {
            emit_scalar_body(
                &mut e,
                &mut fn_body,
                &spec.body,
                phi_idx,
                &all_buffers,
                &buffer_vars,
                acc_elem,
            )?
        };
        let add_op = if acc_elem.is_float() {
            OP_F_ADD
        } else {
            OP_I_ADD
        };
        Emitter::emit_inst(
            &mut fn_body,
            add_op,
            &[out_elem_ty, next_acc, phi_acc, elem_val],
        );
        Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[loop_continue]);

        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[loop_continue]);
        Emitter::emit_inst(
            &mut fn_body,
            OP_I_ADD,
            &[u32_ty, next_idx, phi_idx, c_local_x],
        );
        Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[loop_header]);

        // After stride loop: store thread partial sum to shared[tid] and sync.
        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[loop_merge]);
        let wg_ptr_tid = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_ACCESS_CHAIN,
            &[ptr_wg_elem, wg_ptr_tid, shared, inv_x],
        );
        Emitter::emit_inst(&mut fn_body, OP_STORE, &[wg_ptr_tid, phi_acc]);

        let c_scope_wg = e.const_u32(SCOPE_WORKGROUP);
        let c_mem_sem = e.const_u32(MEM_SEM_ACQUIRE_RELEASE_WORKGROUP);
        Emitter::emit_inst(
            &mut fn_body,
            OP_CONTROL_BARRIER,
            &[c_scope_wg, c_scope_wg, c_mem_sem],
        );

        // Tree reduction loop over stride = local_x/2, local_x/4, ..., 1.
        let c_half = e.const_u32(local_x / 2);
        let c_one = e.const_u32(1);
        let red_header = e.fresh();
        let red_body = e.fresh();
        let red_do_add = e.fresh();
        let red_after_if = e.fresh();
        let red_continue = e.fresh();
        let red_merge = e.fresh();

        Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[red_header]);
        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[red_header]);
        let phi_stride = e.fresh();
        let next_stride = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_PHI,
            &[
                u32_ty,
                phi_stride,
                c_half,
                loop_merge,
                next_stride,
                red_continue,
            ],
        );
        let stride_pos = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_U_GREATER_THAN,
            &[bool_ty, stride_pos, phi_stride, c0],
        );
        Emitter::emit_inst(&mut fn_body, OP_LOOP_MERGE, &[red_merge, red_continue, 0]);
        Emitter::emit_inst(
            &mut fn_body,
            OP_BRANCH_CONDITIONAL,
            &[stride_pos, red_body, red_merge],
        );

        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[red_body]);
        let active = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_U_LESS_THAN,
            &[bool_ty, active, inv_x, phi_stride],
        );
        Emitter::emit_inst(&mut fn_body, OP_SELECTION_MERGE, &[red_after_if, 0]);
        Emitter::emit_inst(
            &mut fn_body,
            OP_BRANCH_CONDITIONAL,
            &[active, red_do_add, red_after_if],
        );

        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[red_do_add]);
        let partner_idx = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_I_ADD,
            &[u32_ty, partner_idx, inv_x, phi_stride],
        );
        let partner_ptr = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_ACCESS_CHAIN,
            &[ptr_wg_elem, partner_ptr, shared, partner_idx],
        );
        let lhs = e.fresh();
        let rhs = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_LOAD, &[out_elem_ty, lhs, wg_ptr_tid]);
        Emitter::emit_inst(&mut fn_body, OP_LOAD, &[out_elem_ty, rhs, partner_ptr]);
        let combined = e.fresh();
        Emitter::emit_inst(&mut fn_body, add_op, &[out_elem_ty, combined, lhs, rhs]);
        Emitter::emit_inst(&mut fn_body, OP_STORE, &[wg_ptr_tid, combined]);
        Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[red_after_if]);

        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[red_after_if]);
        Emitter::emit_inst(
            &mut fn_body,
            OP_CONTROL_BARRIER,
            &[c_scope_wg, c_scope_wg, c_mem_sem],
        );
        Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[red_continue]);

        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[red_continue]);
        Emitter::emit_inst(
            &mut fn_body,
            OP_SHIFT_RIGHT_LOGICAL,
            &[u32_ty, next_stride, phi_stride, c_one],
        );
        Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[red_header]);

        // Thread 0 writes final reduced scalar to out[0].
        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[red_merge]);
        let is_zero = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_I_EQUAL, &[bool_ty, is_zero, inv_x, c0]);
        let write_label = e.fresh();
        let done_label = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_SELECTION_MERGE, &[done_label, 0]);
        Emitter::emit_inst(
            &mut fn_body,
            OP_BRANCH_CONDITIONAL,
            &[is_zero, write_label, done_label],
        );

        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[write_label]);
        let wg_ptr_0 = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_ACCESS_CHAIN,
            &[ptr_wg_elem, wg_ptr_0, shared, c0],
        );
        let mut final_val = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_LOAD, &[out_elem_ty, final_val, wg_ptr_0]);
        if spec.reduction == ReductionKind::Mean
            && (spec.dynamic_total_binding.is_some() || spec.total_elements > 0)
        {
            let denom = if spec.dynamic_total_binding.is_some() {
                match acc_elem {
                    ElementType::F16 | ElementType::F32 | ElementType::F64 => {
                        let id = e.fresh();
                        Emitter::emit_inst(
                            &mut fn_body,
                            OP_CONVERT_U_TO_F,
                            &[out_elem_ty, id, c_total],
                        );
                        id
                    }
                    ElementType::I32 => {
                        let id = e.fresh();
                        Emitter::emit_inst(&mut fn_body, OP_BITCAST, &[out_elem_ty, id, c_total]);
                        id
                    }
                    ElementType::U32 => c_total,
                    ElementType::I64 => {
                        let u64_ty = e.ty(SpirvTy::U64);
                        let w = e.fresh();
                        Emitter::emit_inst(&mut fn_body, OP_U_CONVERT, &[u64_ty, w, c_total]);
                        let id = e.fresh();
                        Emitter::emit_inst(&mut fn_body, OP_BITCAST, &[out_elem_ty, id, w]);
                        id
                    }
                    ElementType::U64 => {
                        let id = e.fresh();
                        Emitter::emit_inst(&mut fn_body, OP_U_CONVERT, &[out_elem_ty, id, c_total]);
                        id
                    }
                }
            } else {
                match acc_elem {
                    ElementType::F16 | ElementType::F32 => {
                        e.const_f32((spec.total_elements as f32).to_bits())
                    }
                    ElementType::F64 => e.const_f64((spec.total_elements as f64).to_bits()),
                    ElementType::I32 => e.const_i32(spec.total_elements as i32),
                    ElementType::U32 => e.const_u32(spec.total_elements),
                    ElementType::I64 | ElementType::U64 => {
                        e.const_u64(u64::from(spec.total_elements))
                    }
                }
            };
            let div_op = match acc_elem {
                ElementType::F16 | ElementType::F32 | ElementType::F64 => OP_F_DIV,
                ElementType::I32 | ElementType::I64 => OP_S_DIV,
                ElementType::U32 | ElementType::U64 => OP_U_DIV,
            };
            let divided = e.fresh();
            Emitter::emit_inst(
                &mut fn_body,
                div_op,
                &[out_elem_ty, divided, final_val, denom],
            );
            final_val = divided;
        }
        let store_val = if out_elem == ElementType::F16 {
            let f16_ty = e.ty(SpirvTy::F16);
            let conv = e.fresh();
            Emitter::emit_inst(&mut fn_body, OP_F_CONVERT, &[f16_ty, conv, final_val]);
            conv
        } else {
            final_val
        };
        let out_idx_val = wg_x.unwrap_or(c0);
        let out_ptr = e.fresh();
        Emitter::emit_inst(
            &mut fn_body,
            OP_ACCESS_CHAIN,
            &[ptr_out_elem, out_ptr, out_buf_var, c0, out_idx_val],
        );
        Emitter::emit_inst(&mut fn_body, OP_STORE, &[out_ptr, store_val]);
        Emitter::emit_inst(&mut fn_body, OP_BRANCH, &[done_label]);

        Emitter::emit_inst(&mut fn_body, OP_LABEL, &[done_label]);
        Emitter::emit_inst(&mut fn_body, OP_RETURN, &[]);
    }

    Emitter::emit_inst(&mut fn_body, OP_FUNCTION_END, &[]);
    e.functions.extend_from_slice(&fn_body);

    let words = e.finish();
    Ok(CompiledKernel {
        spec: spec.clone(),
        words,
    })
}

fn shader_spirv_ty(st: ShaderType) -> SpirvTy {
    match st {
        ShaderType::F32 => SpirvTy::F32,
        ShaderType::Vec2 => SpirvTy::Vec2,
        ShaderType::Vec3 => SpirvTy::Vec3,
        ShaderType::Vec4 => SpirvTy::Vec4,
        ShaderType::I32 => SpirvTy::I32,
        ShaderType::U32 => SpirvTy::U32,
    }
}

/// Emits valid SPIR-V 1.3 vertex and fragment shader binaries for `spec`.
pub fn emit_graphics_pipeline(
    spec: &GraphicsPipelineSpec,
) -> Result<CompiledGraphicsPipeline, String> {
    let vertex_words = emit_vertex_shader(spec)?;
    let fragment_words = emit_fragment_shader(spec)?;
    Ok(CompiledGraphicsPipeline {
        spec: spec.clone(),
        vertex_words,
        fragment_words,
    })
}

fn unpack_shader_value(
    e: &mut Emitter,
    out: &mut Vec<u32>,
    val_id: u32,
    st: ShaderType,
    dst: &mut Vec<MappedVal>,
) {
    match st {
        ShaderType::F32 => dst.push(MappedVal::Ssa(val_id, SpirvTy::F32)),
        ShaderType::U32 => dst.push(MappedVal::Ssa(val_id, SpirvTy::U32)),
        ShaderType::I32 => {
            let u32_ty = e.ty(SpirvTy::U32);
            let cast = e.fresh();
            Emitter::emit_inst(out, OP_BITCAST, &[u32_ty, cast, val_id]);
            dst.push(MappedVal::Ssa(cast, SpirvTy::U32));
        }
        ShaderType::Vec2 => {
            let f32_ty = e.ty(SpirvTy::F32);
            for comp in 0..2u32 {
                let c = e.fresh();
                Emitter::emit_inst(out, OP_COMPOSITE_EXTRACT, &[f32_ty, c, val_id, comp]);
                dst.push(MappedVal::Ssa(c, SpirvTy::F32));
            }
        }
        ShaderType::Vec3 => {
            let f32_ty = e.ty(SpirvTy::F32);
            for comp in 0..3u32 {
                let c = e.fresh();
                Emitter::emit_inst(out, OP_COMPOSITE_EXTRACT, &[f32_ty, c, val_id, comp]);
                dst.push(MappedVal::Ssa(c, SpirvTy::F32));
            }
        }
        ShaderType::Vec4 => {
            let f32_ty = e.ty(SpirvTy::F32);
            for comp in 0..4u32 {
                let c = e.fresh();
                Emitter::emit_inst(out, OP_COMPOSITE_EXTRACT, &[f32_ty, c, val_id, comp]);
                dst.push(MappedVal::Ssa(c, SpirvTy::F32));
            }
        }
    }
}

fn pack_shader_value(
    e: &mut Emitter,
    out: &mut Vec<u32>,
    scalars: &[(u32, SpirvTy)],
    st: ShaderType,
) -> Result<u32, String> {
    match st {
        ShaderType::F32 => {
            let (id, ty) = scalars[0];
            if ty != SpirvTy::F32 {
                return Err(format!("expected f32 shader output, got {ty:?}"));
            }
            Ok(id)
        }
        ShaderType::U32 => {
            let (id, ty) = scalars[0];
            Ok(ensure_u32(e, out, id, ty))
        }
        ShaderType::I32 => {
            let (id, ty) = scalars[0];
            let u = ensure_u32(e, out, id, ty);
            let i32_ty = e.ty(SpirvTy::I32);
            let cast = e.fresh();
            Emitter::emit_inst(out, OP_BITCAST, &[i32_ty, cast, u]);
            Ok(cast)
        }
        ShaderType::Vec2 => {
            let vec2_ty = e.ty(SpirvTy::Vec2);
            let id = e.fresh();
            Emitter::emit_inst(
                out,
                OP_COMPOSITE_CONSTRUCT,
                &[vec2_ty, id, scalars[0].0, scalars[1].0],
            );
            Ok(id)
        }
        ShaderType::Vec3 => {
            let vec3_ty = e.ty(SpirvTy::Vec3);
            let id = e.fresh();
            Emitter::emit_inst(
                out,
                OP_COMPOSITE_CONSTRUCT,
                &[vec3_ty, id, scalars[0].0, scalars[1].0, scalars[2].0],
            );
            Ok(id)
        }
        ShaderType::Vec4 => {
            let vec4_ty = e.ty(SpirvTy::Vec4);
            let id = e.fresh();
            Emitter::emit_inst(
                out,
                OP_COMPOSITE_CONSTRUCT,
                &[
                    vec4_ty,
                    id,
                    scalars[0].0,
                    scalars[1].0,
                    scalars[2].0,
                    scalars[3].0,
                ],
            );
            Ok(id)
        }
    }
}

fn emit_uniform_buffer(e: &mut Emitter, fields: &[ShaderField]) -> Option<u32> {
    if fields.is_empty() {
        return None;
    }
    let member_tys: Vec<u32> = fields.iter().map(|f| e.ty(shader_spirv_ty(f.ty))).collect();
    let struct_ty = e.fresh();
    let mut struct_words = vec![struct_ty];
    struct_words.extend_from_slice(&member_tys);
    Emitter::emit_inst(&mut e.types_consts_globals, OP_TYPE_STRUCT, &struct_words);
    Emitter::emit_inst(&mut e.annotations, OP_DECORATE, &[struct_ty, DEC_BLOCK]);
    for (idx, field) in fields.iter().enumerate() {
        Emitter::emit_inst(
            &mut e.annotations,
            OP_MEMBER_DECORATE,
            &[struct_ty, idx as u32, DEC_OFFSET, field.offset],
        );
    }
    let ptr_ubo = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_TYPE_POINTER,
        &[ptr_ubo, STORAGE_UNIFORM, struct_ty],
    );
    let ubo_var = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_VARIABLE,
        &[ptr_ubo, ubo_var, STORAGE_UNIFORM],
    );
    Emitter::emit_inst(
        &mut e.annotations,
        OP_DECORATE,
        &[ubo_var, DEC_DESCRIPTOR_SET, 0],
    );
    Emitter::emit_inst(&mut e.annotations, OP_DECORATE, &[ubo_var, DEC_BINDING, 0]);
    Some(ubo_var)
}

fn load_uniform_params(
    e: &mut Emitter,
    out: &mut Vec<u32>,
    ubo_var: Option<u32>,
    fields: &[ShaderField],
    dst: &mut Vec<MappedVal>,
) {
    let Some(ubo) = ubo_var else {
        return;
    };
    for (idx, field) in fields.iter().enumerate() {
        let ptr_ty = e.ty(SpirvTy::PtrUniformShader(field.ty));
        let val_ty = e.ty(shader_spirv_ty(field.ty));
        let c_idx = e.const_u32(idx as u32);
        let ptr = e.fresh();
        Emitter::emit_inst(out, OP_ACCESS_CHAIN, &[ptr_ty, ptr, ubo, c_idx]);
        let loaded = e.fresh();
        Emitter::emit_inst(out, OP_LOAD, &[val_ty, loaded, ptr]);
        unpack_shader_value(e, out, loaded, field.ty, dst);
    }
}

fn emit_vertex_shader(spec: &GraphicsPipelineSpec) -> Result<Vec<u32>, String> {
    let mut e = Emitter::new();
    Emitter::emit_inst(&mut e.capabilities, OP_CAPABILITY, &[CAP_SHADER]);
    Emitter::emit_inst(
        &mut e.memory_model,
        OP_MEMORY_MODEL,
        &[ADDR_MODEL_LOGICAL, MEM_MODEL_GLSL450],
    );

    let void_ty = e.ty(SpirvTy::Void);
    let fn_void_ty = e.ty(SpirvTy::FnVoid);
    let vec4_ty = e.ty(SpirvTy::Vec4);
    let ptr_out_vec4 = e.ty(SpirvTy::PtrOutputShader(ShaderType::Vec4));

    // Built-in gl_PerVertex { vec4 gl_Position; } output block.
    let per_vertex_ty = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_TYPE_STRUCT,
        &[per_vertex_ty, vec4_ty],
    );
    Emitter::emit_inst(&mut e.annotations, OP_DECORATE, &[per_vertex_ty, DEC_BLOCK]);
    Emitter::emit_inst(
        &mut e.annotations,
        OP_MEMBER_DECORATE,
        &[per_vertex_ty, 0, DEC_BUILT_IN, BUILTIN_POSITION],
    );
    let ptr_out_per_vertex = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_TYPE_POINTER,
        &[ptr_out_per_vertex, STORAGE_OUTPUT, per_vertex_ty],
    );
    let per_vertex_var = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_VARIABLE,
        &[ptr_out_per_vertex, per_vertex_var, STORAGE_OUTPUT],
    );

    let mut interface_vars = vec![per_vertex_var];

    // Vertex input variables (Location 0, 1, ...).
    let mut in_vars = Vec::with_capacity(spec.vertex_fields.len());
    for field in &spec.vertex_fields {
        let ptr_ty = e.ty(SpirvTy::PtrInputShader(field.ty));
        let var_id = e.fresh();
        Emitter::emit_inst(
            &mut e.types_consts_globals,
            OP_VARIABLE,
            &[ptr_ty, var_id, STORAGE_INPUT],
        );
        Emitter::emit_inst(
            &mut e.annotations,
            OP_DECORATE,
            &[var_id, DEC_LOCATION, field.location],
        );
        interface_vars.push(var_id);
        in_vars.push(var_id);
    }

    // Interpolant output variables (Location 0, 1, ...).
    let mut out_vars = Vec::with_capacity(spec.interpolant_fields.len());
    for field in &spec.interpolant_fields {
        let ptr_ty = e.ty(SpirvTy::PtrOutputShader(field.ty));
        let var_id = e.fresh();
        Emitter::emit_inst(
            &mut e.types_consts_globals,
            OP_VARIABLE,
            &[ptr_ty, var_id, STORAGE_OUTPUT],
        );
        Emitter::emit_inst(
            &mut e.annotations,
            OP_DECORATE,
            &[var_id, DEC_LOCATION, field.location],
        );
        if field.ty.is_integer() {
            Emitter::emit_inst(&mut e.annotations, OP_DECORATE, &[var_id, DEC_FLAT]);
        }
        interface_vars.push(var_id);
        out_vars.push(var_id);
    }

    // Uniform buffer (DescriptorSet 0, Binding 0) if uniforms are non-empty.
    let ubo_var = emit_uniform_buffer(&mut e, &spec.uniform_fields);

    let main_fn = e.fresh();
    let mut ep_words = vec![EXEC_MODEL_VERTEX, main_fn];
    ep_words.extend(Emitter::encode_string("main"));
    ep_words.extend_from_slice(&interface_vars);
    Emitter::emit_inst(&mut e.entry_points, OP_ENTRY_POINT, &ep_words);

    let mut fn_body = Vec::new();
    Emitter::emit_inst(
        &mut fn_body,
        OP_FUNCTION,
        &[void_ty, main_fn, 0, fn_void_ty],
    );
    let entry_label = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[entry_label]);

    // Load vertex attributes + uniforms into scalar IR parameters.
    let mut param_vals = Vec::new();
    for (field, &var_id) in spec.vertex_fields.iter().zip(&in_vars) {
        let val_ty = e.ty(shader_spirv_ty(field.ty));
        let loaded = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_LOAD, &[val_ty, loaded, var_id]);
        unpack_shader_value(&mut e, &mut fn_body, loaded, field.ty, &mut param_vals);
    }
    load_uniform_params(
        &mut e,
        &mut fn_body,
        ubo_var,
        &spec.uniform_fields,
        &mut param_vals,
    );

    let ret_vals = emit_scalar_body_multi(
        &mut e,
        &mut fn_body,
        &spec.vertex_body,
        &param_vals,
        &[],
        &[],
    )?;
    let expected_inter: usize = spec
        .interpolant_fields
        .iter()
        .map(|f| f.ty.scalar_count())
        .sum();
    if ret_vals.len() != 4 + expected_inter {
        return Err(format!(
            "vertex shader `{}` returned {} scalars, expected {} (4 position + {} interpolant)",
            spec.name,
            ret_vals.len(),
            4 + expected_inter,
            expected_inter
        ));
    }

    // Store clip-space position to gl_PerVertex.gl_Position.
    let pos_vec = pack_shader_value(&mut e, &mut fn_body, &ret_vals[0..4], ShaderType::Vec4)?;
    let c0 = e.const_u32(0);
    let pos_ptr = e.fresh();
    Emitter::emit_inst(
        &mut fn_body,
        OP_ACCESS_CHAIN,
        &[ptr_out_vec4, pos_ptr, per_vertex_var, c0],
    );
    Emitter::emit_inst(&mut fn_body, OP_STORE, &[pos_ptr, pos_vec]);

    // Store interpolant outputs.
    let mut cursor = 4usize;
    for (field, &var_id) in spec.interpolant_fields.iter().zip(&out_vars) {
        let n = field.ty.scalar_count();
        let packed = pack_shader_value(
            &mut e,
            &mut fn_body,
            &ret_vals[cursor..cursor + n],
            field.ty,
        )?;
        Emitter::emit_inst(&mut fn_body, OP_STORE, &[var_id, packed]);
        cursor += n;
    }

    Emitter::emit_inst(&mut fn_body, OP_RETURN, &[]);
    Emitter::emit_inst(&mut fn_body, OP_FUNCTION_END, &[]);
    e.functions.extend_from_slice(&fn_body);
    Ok(e.finish())
}

fn emit_fragment_shader(spec: &GraphicsPipelineSpec) -> Result<Vec<u32>, String> {
    let mut e = Emitter::new();
    Emitter::emit_inst(&mut e.capabilities, OP_CAPABILITY, &[CAP_SHADER]);
    Emitter::emit_inst(
        &mut e.memory_model,
        OP_MEMORY_MODEL,
        &[ADDR_MODEL_LOGICAL, MEM_MODEL_GLSL450],
    );

    let void_ty = e.ty(SpirvTy::Void);
    let fn_void_ty = e.ty(SpirvTy::FnVoid);
    let ptr_out_vec4 = e.ty(SpirvTy::PtrOutputShader(ShaderType::Vec4));

    let mut interface_vars = Vec::new();

    // Interpolant input variables (matching vertex shader Location 0, 1, ...).
    let mut in_vars = Vec::with_capacity(spec.interpolant_fields.len());
    for field in &spec.interpolant_fields {
        let ptr_ty = e.ty(SpirvTy::PtrInputShader(field.ty));
        let var_id = e.fresh();
        Emitter::emit_inst(
            &mut e.types_consts_globals,
            OP_VARIABLE,
            &[ptr_ty, var_id, STORAGE_INPUT],
        );
        Emitter::emit_inst(
            &mut e.annotations,
            OP_DECORATE,
            &[var_id, DEC_LOCATION, field.location],
        );
        if field.ty.is_integer() {
            Emitter::emit_inst(&mut e.annotations, OP_DECORATE, &[var_id, DEC_FLAT]);
        }
        interface_vars.push(var_id);
        in_vars.push(var_id);
    }

    // Fragment color output (Location 0, Vec4).
    let out_color = e.fresh();
    Emitter::emit_inst(
        &mut e.types_consts_globals,
        OP_VARIABLE,
        &[ptr_out_vec4, out_color, STORAGE_OUTPUT],
    );
    Emitter::emit_inst(
        &mut e.annotations,
        OP_DECORATE,
        &[out_color, DEC_LOCATION, 0],
    );
    interface_vars.push(out_color);

    // Uniform buffer (DescriptorSet 0, Binding 0) if uniforms are non-empty.
    let ubo_var = emit_uniform_buffer(&mut e, &spec.uniform_fields);

    let main_fn = e.fresh();
    let mut ep_words = vec![EXEC_MODEL_FRAGMENT, main_fn];
    ep_words.extend(Emitter::encode_string("main"));
    ep_words.extend_from_slice(&interface_vars);
    Emitter::emit_inst(&mut e.entry_points, OP_ENTRY_POINT, &ep_words);
    Emitter::emit_inst(
        &mut e.execution_modes,
        OP_EXECUTION_MODE,
        &[main_fn, EXEC_MODE_ORIGIN_UPPER_LEFT],
    );

    let mut fn_body = Vec::new();
    Emitter::emit_inst(
        &mut fn_body,
        OP_FUNCTION,
        &[void_ty, main_fn, 0, fn_void_ty],
    );
    let entry_label = e.fresh();
    Emitter::emit_inst(&mut fn_body, OP_LABEL, &[entry_label]);

    // Load interpolants + uniforms into scalar IR parameters.
    let mut param_vals = Vec::new();
    for (field, &var_id) in spec.interpolant_fields.iter().zip(&in_vars) {
        let val_ty = e.ty(shader_spirv_ty(field.ty));
        let loaded = e.fresh();
        Emitter::emit_inst(&mut fn_body, OP_LOAD, &[val_ty, loaded, var_id]);
        unpack_shader_value(&mut e, &mut fn_body, loaded, field.ty, &mut param_vals);
    }
    load_uniform_params(
        &mut e,
        &mut fn_body,
        ubo_var,
        &spec.uniform_fields,
        &mut param_vals,
    );

    let ret_vals = emit_scalar_body_multi(
        &mut e,
        &mut fn_body,
        &spec.fragment_body,
        &param_vals,
        &[],
        &[],
    )?;
    if ret_vals.len() != 4 {
        return Err(format!(
            "fragment shader `{}` returned {} scalars, expected 4 (Vec4 color)",
            spec.name,
            ret_vals.len()
        ));
    }

    let color_vec = pack_shader_value(&mut e, &mut fn_body, &ret_vals[0..4], ShaderType::Vec4)?;
    Emitter::emit_inst(&mut fn_body, OP_STORE, &[out_color, color_vec]);

    Emitter::emit_inst(&mut fn_body, OP_RETURN, &[]);
    Emitter::emit_inst(&mut fn_body, OP_FUNCTION_END, &[]);
    e.functions.extend_from_slice(&fn_body);
    Ok(e.finish())
}

/// Emits the instructions of a Smith `scalar::Function` inside the current
/// SPIR-V basic block (or structured CFG if multi-block) and returns the
/// SPIR-V SSA ID of its single return value (cast to `out_elem`).
fn emit_scalar_body(
    e: &mut Emitter,
    out: &mut Vec<u32>,
    func: &Function,
    gid_id: u32,
    all_buffers: &[&BufferBinding],
    buffer_vars: &[u32],
    out_elem: ElementType,
) -> Result<u32, String> {
    emit_scalar_body_with_indices(e, out, func, &[gid_id], all_buffers, buffer_vars, out_elem)
}

fn emit_scalar_body_with_indices(
    e: &mut Emitter,
    out: &mut Vec<u32>,
    func: &Function,
    idx_ids: &[u32],
    all_buffers: &[&BufferBinding],
    buffer_vars: &[u32],
    out_elem: ElementType,
) -> Result<u32, String> {
    if func.blocks.is_empty() {
        return Err("kernel body has no blocks".to_string());
    }
    let entry_params = &func.blocks[0].params;
    if entry_params.len() < idx_ids.len() {
        return Err("kernel body missing invocation index parameter".to_string());
    }
    let mut init_params = Vec::with_capacity(entry_params.len());
    for &id in idx_ids {
        init_params.push(MappedVal::Ssa(id, SpirvTy::U32));
    }
    for idx in 0..entry_params.len().saturating_sub(idx_ids.len()) {
        init_params.push(MappedVal::BufferBase(idx));
    }
    let rets = emit_scalar_body_multi(e, out, func, &init_params, all_buffers, buffer_vars)?;
    if rets.len() != 1 {
        return Err("kernel body must return a single scalar value".to_string());
    }
    cast_to_elem(e, out, rets[0].0, rets[0].1, out_elem)
}

/// Emits a Smith `scalar::Function` with arbitrary entry parameter bindings
/// and returns all SPIR-V SSA return values `(id, SpirvTy)`.
fn emit_scalar_body_multi(
    e: &mut Emitter,
    out: &mut Vec<u32>,
    func: &Function,
    init_params: &[MappedVal],
    all_buffers: &[&BufferBinding],
    buffer_vars: &[u32],
) -> Result<Vec<(u32, SpirvTy)>, String> {
    if func.blocks.is_empty() {
        return Err("shader body has no blocks".to_string());
    }
    let mut vals: HashMap<Value, MappedVal> = HashMap::new();
    let entry_params = &func.blocks[0].params;
    if entry_params.len() != init_params.len() {
        return Err(format!(
            "shader body expects {} parameters, got {}",
            entry_params.len(),
            init_params.len()
        ));
    }
    for (&p, &mv) in entry_params.iter().zip(init_params.iter()) {
        vals.insert(p, mv);
    }

    if func.blocks.len() == 1 {
        let block = &func.blocks[0];
        for inst in &block.instructions {
            emit_scalar_inst(e, out, func, inst, &mut vals, all_buffers, buffer_vars)?;
        }
        return match &block.end {
            End::Return(ret_vals) => ret_vals
                .iter()
                .map(|&v| expect_ssa(&vals, v))
                .collect::<Result<Vec<_>, _>>(),
            _ => Err("single-block shader body must end with Return".to_string()),
        };
    }

    // Multi-block structured CFG lowering (selection diamonds and natural loops).
    let cfg = analyze_structured_cfg(func)?;
    let norm = &cfg.func;
    let order = &cfg.order;

    // Pre-allocate a SPIR-V label for each reachable block in `norm`.
    let block_labels: Vec<u32> = (0..norm.blocks.len()).map(|_| e.fresh()).collect();

    // Map entry parameters of `norm` (same indices as `func`).
    vals.clear();
    let norm_entry_params = &norm.blocks[0].params;
    for (&p, &mv) in norm_entry_params.iter().zip(init_params.iter()) {
        vals.insert(p, mv);
    }

    // Pre-allocate SPIR-V IDs for all block parameters (for OpPhi).
    let mut phi_ids: HashMap<(usize, usize), (u32, SpirvTy)> = HashMap::new();
    for &bi in order {
        if bi == 0 {
            continue;
        }
        for (pi, &pval) in norm.blocks[bi].params.iter().enumerate() {
            let sty = scalar_to_spirv_ty(norm.types[pval.0])?;
            let id = e.fresh();
            phi_ids.insert((bi, pi), (id, sty));
            vals.insert(pval, MappedVal::Ssa(id, sty));
        }
    }

    // Collect incoming edges per reachable target block.
    let reachable_set: HashSet<usize> = order.iter().copied().collect();
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); norm.blocks.len()];
    for &bi in order {
        match &norm.blocks[bi].end {
            End::Jump(j) if reachable_set.contains(&j.block) => preds[j.block].push(bi),
            End::Switch { jumps, .. } => {
                let mut seen_targets = HashSet::new();
                for j in jumps {
                    if reachable_set.contains(&j.block) && seen_targets.insert(j.block) {
                        preds[j.block].push(bi);
                    }
                }
            }
            _ => {}
        }
    }

    // Branch from caller block into block 0.
    Emitter::emit_inst(out, OP_BRANCH, &[block_labels[0]]);

    // Emit blocks in RPO order, coercing edge arguments to each target's OpPhi type.
    let mut block_streams: Vec<Vec<u32>> = vec![Vec::new(); norm.blocks.len()];
    let mut emitted_edge_vals: HashMap<(usize, usize), Vec<u32>> = HashMap::new();
    let mut final_ret: Option<Vec<(u32, SpirvTy)>> = None;

    for &bi in order {
        let blk = &norm.blocks[bi];
        let stream = &mut block_streams[bi];
        for inst in &blk.instructions {
            emit_scalar_inst(e, stream, norm, inst, &mut vals, all_buffers, buffer_vars)?;
        }
        match &blk.end {
            End::Jump(j) => {
                let coerced = coerce_edge_args(e, stream, &vals, &phi_ids, j.block, &j.args)?;
                emitted_edge_vals.insert((bi, j.block), coerced);
                Emitter::emit_inst(stream, OP_BRANCH, &[block_labels[j.block]]);
            }
            End::Switch { on, jumps } => {
                if jumps.is_empty() {
                    return Err("empty switch in SPIR-V shader".to_string());
                }
                for j in jumps {
                    let coerced = coerce_edge_args(e, stream, &vals, &phi_ids, j.block, &j.args)?;
                    emitted_edge_vals.insert((bi, j.block), coerced);
                }
                let all_same = jumps.iter().all(|j| j.block == jumps[0].block);
                if jumps.len() == 1 || all_same {
                    Emitter::emit_inst(stream, OP_BRANCH, &[block_labels[jumps[0].block]]);
                } else if jumps.len() == 2 {
                    let (cond_id, cond_ty) = expect_ssa(&vals, *on)?;
                    let cond_bool = ensure_bool(e, stream, cond_id, cond_ty);
                    // In Smith's scalar IR, Switch jumps[0] is taken when on == 0 (false)
                    // and jumps[1] when on == 1 (true).
                    if let Some(loop_info) = cfg.loops.get(&bi) {
                        Emitter::emit_inst(
                            stream,
                            OP_LOOP_MERGE,
                            &[
                                block_labels[loop_info.merge],
                                block_labels[loop_info.latch],
                                0,
                            ],
                        );
                    } else {
                        let targets = [jumps[1].block, jumps[0].block];
                        let merge_block =
                            find_selection_merge_acyclic(norm, &targets, &cfg.back_edges)
                                .ok_or_else(|| "cannot find selection merge block".to_string())?;
                        Emitter::emit_inst(
                            stream,
                            OP_SELECTION_MERGE,
                            &[block_labels[merge_block], 0],
                        );
                    }
                    Emitter::emit_inst(
                        stream,
                        OP_BRANCH_CONDITIONAL,
                        &[
                            cond_bool,
                            block_labels[jumps[1].block],
                            block_labels[jumps[0].block],
                        ],
                    );
                } else {
                    let (sel_id, sel_ty) = expect_ssa(&vals, *on)?;
                    let sel_u32 = ensure_u32(e, stream, sel_id, sel_ty);
                    let targets: Vec<usize> = jumps.iter().map(|j| j.block).collect();
                    let merge_block = find_selection_merge_acyclic(norm, &targets, &cfg.back_edges)
                        .ok_or_else(|| "cannot find selection merge block".to_string())?;
                    Emitter::emit_inst(stream, OP_SELECTION_MERGE, &[block_labels[merge_block], 0]);
                    let mut switch_words = vec![sel_u32, block_labels[jumps[0].block]];
                    for (k, j) in jumps.iter().enumerate().skip(1) {
                        switch_words.push(k as u32);
                        switch_words.push(block_labels[j.block]);
                    }
                    Emitter::emit_inst(stream, OP_SWITCH, &switch_words);
                }
            }
            End::Return(ret_vals) => {
                let mut rets = Vec::with_capacity(ret_vals.len());
                for &v in ret_vals {
                    rets.push(expect_ssa(&vals, v)?);
                }
                final_ret = Some(rets);
            }
        }
    }

    // Stitch blocks together in RPO order with OpLabel + OpPhi + body.
    for &bi in order {
        let blk = &norm.blocks[bi];
        Emitter::emit_inst(out, OP_LABEL, &[block_labels[bi]]);
        if bi > 0 {
            for (pi, _) in blk.params.iter().enumerate() {
                let (pid, pty) = phi_ids[&(bi, pi)];
                let pty_id = e.ty(pty);
                let mut phi_words = vec![pty_id, pid];
                for &pred_bi in &preds[bi] {
                    let val_id = emitted_edge_vals[&(pred_bi, bi)][pi];
                    phi_words.push(val_id);
                    phi_words.push(block_labels[pred_bi]);
                }
                Emitter::emit_inst(out, OP_PHI, &phi_words);
            }
        }
        out.extend_from_slice(&block_streams[bi]);
    }

    final_ret.ok_or_else(|| "shader body has no return block".to_string())
}

/// Coerces each outgoing edge argument to match the target block's `OpPhi` SPIR-V type.
fn coerce_edge_args(
    e: &mut Emitter,
    stream: &mut Vec<u32>,
    vals: &HashMap<Value, MappedVal>,
    phi_ids: &HashMap<(usize, usize), (u32, SpirvTy)>,
    target_block: usize,
    args: &[Value],
) -> Result<Vec<u32>, String> {
    let mut out = Vec::with_capacity(args.len());
    for (pi, &a) in args.iter().enumerate() {
        let (aid, aty) = expect_ssa(vals, a)?;
        let &(_, want_ty) = phi_ids
            .get(&(target_block, pi))
            .ok_or_else(|| format!("missing phi for block {target_block} param {pi}"))?;
        let coerced = if aty == want_ty {
            aid
        } else {
            ensure_int_matching(e, stream, aid, aty, want_ty)
        };
        out.push(coerced);
    }
    Ok(out)
}

/// Metadata for a natural structured loop in a GPU kernel/shader CFG.
#[derive(Clone, Debug)]
pub(super) struct LoopInfo {
    /// Loop header block (dominates every block in the loop).
    pub header: usize,
    /// Single latch block whose back-edge returns to `header` (SPIR-V continue target).
    pub latch: usize,
    /// First block inside the loop body.
    pub body_entry: usize,
    /// Unique exit/merge block immediately after the loop.
    pub merge: usize,
    /// True if `header`'s `Switch` exits on case 0 (`on == 0`) and enters `body_entry` on case 1.
    pub exit_on_zero: bool,
    /// All blocks belonging to this loop (including `header` and `latch`, excluding `merge`).
    pub body_blocks: HashSet<usize>,
}

/// Normalized structured CFG supporting both selections (`if`/`else`/`switch`)
/// and natural loops (`sum(for k { ... })`, `loop`), shared by SPIR-V and MSL.
pub(super) struct StructuredCfg {
    pub func: Function,
    pub order: Vec<usize>,
    pub loops: HashMap<usize, LoopInfo>,
    pub back_edges: HashSet<(usize, usize)>,
}

fn block_successors(blk: &scalar::Block) -> Vec<usize> {
    match &blk.end {
        End::Jump(j) => vec![j.block],
        End::Switch { jumps, .. } => {
            let mut out = Vec::with_capacity(jumps.len());
            for j in jumps {
                if !out.contains(&j.block) {
                    out.push(j.block);
                }
            }
            out
        }
        End::Return(_) => Vec::new(),
    }
}

fn compute_dominators(func: &Function, reachable: &[usize]) -> HashMap<usize, HashSet<usize>> {
    let all: HashSet<usize> = reachable.iter().copied().collect();
    let mut preds: HashMap<usize, Vec<usize>> = HashMap::new();
    for &b in reachable {
        preds.entry(b).or_default();
        for s in block_successors(&func.blocks[b]) {
            if all.contains(&s) {
                preds.entry(s).or_default().push(b);
            }
        }
    }
    let mut dom: HashMap<usize, HashSet<usize>> = HashMap::new();
    for &b in reachable {
        if b == 0 {
            let mut s = HashSet::new();
            s.insert(0);
            dom.insert(0, s);
        } else {
            dom.insert(b, all.clone());
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for &b in reachable {
            if b == 0 {
                continue;
            }
            let ps = &preds[&b];
            if ps.is_empty() {
                continue;
            }
            let mut new_set = dom[&ps[0]].clone();
            for &p in &ps[1..] {
                let dp = &dom[&p];
                new_set.retain(|x| dp.contains(x));
            }
            new_set.insert(b);
            if new_set != dom[&b] {
                dom.insert(b, new_set);
                changed = true;
            }
        }
    }
    dom
}

fn natural_loop_body(func: &Function, header: usize, latch: usize) -> HashSet<usize> {
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); func.blocks.len()];
    for (u, blk) in func.blocks.iter().enumerate() {
        for s in block_successors(blk) {
            preds[s].push(u);
        }
    }
    let mut body = HashSet::new();
    body.insert(header);
    if latch != header {
        body.insert(latch);
        let mut stack = vec![latch];
        while let Some(u) = stack.pop() {
            for &p in &preds[u] {
                if body.insert(p) {
                    stack.push(p);
                }
            }
        }
    }
    body
}

/// Analyzes and normalizes a multi-block scalar function into a structured CFG
/// supporting both selections and natural reducible loops. Rejects irreducible
/// cycles cleanly.
pub(super) fn analyze_structured_cfg(func: &Function) -> Result<StructuredCfg, String> {
    let mut f = func.clone();

    // 1. Unify multiple Return blocks into a single return block so every
    //    selection has a concrete merge block in `f.blocks`.
    let ret_blocks: Vec<usize> = f
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(i, b)| matches!(b.end, End::Return(_)).then_some(i))
        .collect();
    if ret_blocks.len() > 1 {
        let ret_count = f.results.len();
        let mut ret_params = Vec::with_capacity(ret_count);
        for &ret_ty in &f.results {
            let p = Value(f.types.len());
            f.types.push(ret_ty);
            ret_params.push(p);
        }
        let exit_idx = f.blocks.len();
        f.blocks.push(scalar::Block {
            params: ret_params.clone(),
            instructions: Vec::new(),
            end: End::Return(ret_params),
        });
        for bi in ret_blocks {
            let End::Return(vals) = std::mem::replace(&mut f.blocks[bi].end, End::Return(vec![]))
            else {
                unreachable!()
            };
            if vals.len() != ret_count {
                return Err(format!(
                    "shader body returned {} values, expected {ret_count}",
                    vals.len()
                ));
            }
            f.blocks[bi].end = End::Jump(scalar::Jump {
                block: exit_idx,
                args: vals,
            });
        }
    }

    // 2. Discover reachable blocks and cycle edges via DFS.
    let mut state = vec![0u8; f.blocks.len()];
    let mut reachable = Vec::new();
    let mut cycle_edges: Vec<(usize, usize)> = Vec::new();
    fn dfs_cycles(
        f: &Function,
        u: usize,
        state: &mut [u8],
        reachable: &mut Vec<usize>,
        cycle_edges: &mut Vec<(usize, usize)>,
    ) {
        state[u] = 1;
        reachable.push(u);
        for s in block_successors(&f.blocks[u]) {
            if state[s] == 1 {
                cycle_edges.push((u, s));
            } else if state[s] == 0 {
                dfs_cycles(f, s, state, reachable, cycle_edges);
            }
        }
        state[u] = 2;
    }
    dfs_cycles(&f, 0, &mut state, &mut reachable, &mut cycle_edges);

    // 3. Classify cycle edges using dominators: natural back-edges vs irreducible.
    let dom = compute_dominators(&f, &reachable);
    let mut header_latches: HashMap<usize, Vec<usize>> = HashMap::new();
    for (u, h) in cycle_edges {
        if dom.get(&u).is_some_and(|d| d.contains(&h)) {
            header_latches.entry(h).or_default().push(u);
        } else {
            return Err(
                "irreducible loop inside GPU compute kernel body is not supported".to_string(),
            );
        }
    }

    // 4. Normalize each natural loop to have a single latch block != header,
    //    and identify its body_entry and unique merge/exit block.
    let mut loops: HashMap<usize, LoopInfo> = HashMap::new();
    let mut back_edges: HashSet<(usize, usize)> = HashSet::new();
    let mut headers: Vec<usize> = header_latches.keys().copied().collect();
    headers.sort_unstable();

    for h in headers {
        let latches = &header_latches[&h];
        let latch = if latches.len() == 1 && latches[0] != h {
            latches[0]
        } else {
            // Insert a dedicated latch block forwarding `h`'s block params to `h`.
            let param_tys: Vec<Type> = f.blocks[h].params.iter().map(|p| f.types[p.0]).collect();
            let mut latch_params = Vec::with_capacity(param_tys.len());
            for ty in param_tys {
                let v = Value(f.types.len());
                f.types.push(ty);
                latch_params.push(v);
            }
            let synth_latch = f.blocks.len();
            f.blocks.push(scalar::Block {
                params: latch_params.clone(),
                instructions: Vec::new(),
                end: End::Jump(scalar::Jump {
                    block: h,
                    args: latch_params,
                }),
            });
            for &u in latches {
                match &mut f.blocks[u].end {
                    End::Jump(j) if j.block == h => j.block = synth_latch,
                    End::Switch { jumps, .. } => {
                        for j in jumps {
                            if j.block == h {
                                j.block = synth_latch;
                            }
                        }
                    }
                    _ => {}
                }
            }
            synth_latch
        };

        let body_blocks = natural_loop_body(&f, h, latch);
        let End::Switch { jumps, .. } = &f.blocks[h].end else {
            return Err("unstructured loop header in GPU compute kernel body".to_string());
        };
        if jumps.len() != 2 {
            return Err("loop header must be a binary condition in GPU compute kernel".to_string());
        }
        let t0_in = body_blocks.contains(&jumps[0].block);
        let t1_in = body_blocks.contains(&jumps[1].block);
        let (body_entry, merge, exit_on_zero) = match (t0_in, t1_in) {
            (false, true) => (jumps[1].block, jumps[0].block, true),
            (true, false) => (jumps[0].block, jumps[1].block, false),
            _ => {
                return Err(
                    "loop header must branch between loop body and loop exit in GPU compute kernel"
                        .to_string(),
                );
            }
        };

        // Ensure no block inside the loop exits to a different block than `merge`.
        for &b in &body_blocks {
            for s in block_successors(&f.blocks[b]) {
                if !body_blocks.contains(&s) && s != merge {
                    return Err(
                        "loop with multiple exit blocks inside GPU compute kernel is not supported"
                            .to_string(),
                    );
                }
            }
        }

        back_edges.insert((latch, h));
        loops.insert(
            h,
            LoopInfo {
                header: h,
                latch,
                body_entry,
                merge,
                exit_on_zero,
                body_blocks,
            },
        );
    }

    // 5. Compute initial RPO (ignoring back-edges, placing loop bodies before exits)
    //    and normalize selection merges so no two selections (or loops) share a merge block.
    let mut claimed_merges: HashSet<usize> = loops.values().map(|l| l.merge).collect();
    let initial_order = rpo_order(&f, &loops, &back_edges)?;

    for bi in initial_order {
        if loops.contains_key(&bi) {
            continue;
        }
        let targets: Vec<usize> = match &f.blocks[bi].end {
            End::Switch { jumps, .. }
                if jumps.len() >= 2 && !jumps.iter().all(|j| j.block == jumps[0].block) =>
            {
                jumps.iter().map(|j| j.block).collect()
            }
            _ => continue,
        };
        let Some(m) = find_selection_merge_acyclic(&f, &targets, &back_edges) else {
            return Err("cannot find selection merge block".to_string());
        };
        if claimed_merges.insert(m) {
            continue;
        }
        // `m` is already claimed by an enclosing selection or loop. Insert a fresh
        // trampoline block `tramp` -> `m` and redirect edges within `bi`'s region.
        let param_tys: Vec<Type> = f.blocks[m].params.iter().map(|p| f.types[p.0]).collect();
        let mut tramp_params = Vec::with_capacity(param_tys.len());
        for ty in param_tys {
            let v = Value(f.types.len());
            f.types.push(ty);
            tramp_params.push(v);
        }
        let tramp = f.blocks.len();
        f.blocks.push(scalar::Block {
            params: tramp_params.clone(),
            instructions: Vec::new(),
            end: End::Jump(scalar::Jump {
                block: m,
                args: tramp_params,
            }),
        });
        claimed_merges.insert(tramp);

        let mut region: HashSet<usize> = HashSet::new();
        region.insert(bi);
        let mut stack: Vec<usize> = targets.into_iter().filter(|&t| t != m).collect();
        while let Some(u) = stack.pop() {
            if !region.insert(u) {
                continue;
            }
            match &f.blocks[u].end {
                End::Jump(j) if j.block != m && !back_edges.contains(&(u, j.block)) => {
                    stack.push(j.block);
                }
                End::Switch { jumps, .. } => {
                    for j in jumps {
                        if j.block != m && !back_edges.contains(&(u, j.block)) {
                            stack.push(j.block);
                        }
                    }
                }
                _ => {}
            }
        }

        for u in region {
            match &mut f.blocks[u].end {
                End::Jump(j) if j.block == m => j.block = tramp,
                End::Switch { jumps, .. } => {
                    for j in jumps {
                        if j.block == m {
                            j.block = tramp;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Recompute loop body_blocks in case any trampoline was inserted inside a loop.
    for info in loops.values_mut() {
        info.body_blocks = natural_loop_body(&f, info.header, info.latch);
    }

    let order = rpo_order(&f, &loops, &back_edges)?;
    Ok(StructuredCfg {
        func: f,
        order,
        loops,
        back_edges,
    })
}

/// Computes Reverse Post-Order over reachable blocks while ignoring `back_edges`,
/// visiting loop exits before loop bodies in DFS so loop bodies appear before
/// loop exits in the reversed result.
fn rpo_order(
    func: &Function,
    loops: &HashMap<usize, LoopInfo>,
    back_edges: &HashSet<(usize, usize)>,
) -> Result<Vec<usize>, String> {
    let mut state = vec![0u8; func.blocks.len()];
    let mut post = Vec::with_capacity(func.blocks.len());
    fn dfs(
        func: &Function,
        loops: &HashMap<usize, LoopInfo>,
        back_edges: &HashSet<(usize, usize)>,
        u: usize,
        state: &mut [u8],
        post: &mut Vec<usize>,
    ) -> Result<(), String> {
        state[u] = 1;
        let succs: Vec<usize> = if let Some(info) = loops.get(&u) {
            // Visit merge first so in reversed post-order, body precedes merge.
            vec![info.merge, info.body_entry]
        } else {
            block_successors(&func.blocks[u])
        };
        for s in succs {
            if back_edges.contains(&(u, s)) {
                continue;
            }
            if state[s] == 1 {
                return Err(
                    "irreducible loop inside GPU compute kernel body is not supported".to_string(),
                );
            }
            if state[s] == 0 {
                dfs(func, loops, back_edges, s, state, post)?;
            }
        }
        state[u] = 2;
        post.push(u);
        Ok(())
    }
    dfs(func, loops, back_edges, 0, &mut state, &mut post)?;
    post.reverse();
    Ok(post)
}

/// Finds the immediate common successor of all `targets` for `OpSelectionMerge`,
/// ignoring loop back-edges, or `None` if branches have no common successor.
pub(super) fn find_selection_merge_acyclic(
    func: &Function,
    targets: &[usize],
    back_edges: &HashSet<(usize, usize)>,
) -> Option<usize> {
    fn reachable(
        func: &Function,
        start: usize,
        back_edges: &HashSet<(usize, usize)>,
    ) -> Vec<usize> {
        let mut seen = HashSet::new();
        let mut order = Vec::new();
        let mut stack = vec![start];
        while let Some(b) = stack.pop() {
            if !seen.insert(b) {
                continue;
            }
            order.push(b);
            match &func.blocks[b].end {
                End::Jump(j) => {
                    if !back_edges.contains(&(b, j.block)) {
                        stack.push(j.block);
                    }
                }
                End::Switch { jumps, .. } => {
                    for j in jumps.iter().rev() {
                        if !back_edges.contains(&(b, j.block)) {
                            stack.push(j.block);
                        }
                    }
                }
                End::Return(_) => {}
            }
        }
        order
    }
    let first = reachable(func, *targets.first()?, back_edges);
    let others: Vec<HashSet<usize>> = targets
        .iter()
        .skip(1)
        .map(|&t| reachable(func, t, back_edges).into_iter().collect())
        .collect();
    first
        .into_iter()
        .find(|b| others.iter().all(|set| set.contains(b)))
}

fn expect_ssa(vals: &HashMap<Value, MappedVal>, v: Value) -> Result<(u32, SpirvTy), String> {
    match vals.get(&v) {
        Some(&MappedVal::Ssa(id, ty)) => Ok((id, ty)),
        Some(_) => Err(format!("expected scalar SSA value for v{}", v.0)),
        None => Err(format!("undefined SSA value v{}", v.0)),
    }
}

fn ensure_bool(e: &mut Emitter, out: &mut Vec<u32>, id: u32, ty: SpirvTy) -> u32 {
    if ty == SpirvTy::Bool {
        return id;
    }
    let bool_ty = e.ty(SpirvTy::Bool);
    let zero = match ty {
        SpirvTy::U64 => e.const_u64(0),
        SpirvTy::I32 => e.const_i32(0),
        _ => e.const_u32(0),
    };
    let res = e.fresh();
    Emitter::emit_inst(out, OP_I_NOT_EQUAL, &[bool_ty, res, id, zero]);
    res
}

fn ensure_u32(e: &mut Emitter, out: &mut Vec<u32>, id: u32, ty: SpirvTy) -> u32 {
    match ty {
        SpirvTy::U32 => id,
        SpirvTy::I32 => {
            let u32_ty = e.ty(SpirvTy::U32);
            let res = e.fresh();
            Emitter::emit_inst(out, OP_BITCAST, &[u32_ty, res, id]);
            res
        }
        SpirvTy::U64 => {
            let u32_ty = e.ty(SpirvTy::U32);
            let res = e.fresh();
            Emitter::emit_inst(out, OP_U_CONVERT, &[u32_ty, res, id]);
            res
        }
        SpirvTy::Bool => {
            let u32_ty = e.ty(SpirvTy::U32);
            let c1 = e.const_u32(1);
            let c0 = e.const_u32(0);
            let res = e.fresh();
            Emitter::emit_inst(out, OP_SELECT, &[u32_ty, res, id, c1, c0]);
            res
        }
        _ => id,
    }
}

fn ensure_int_matching(
    e: &mut Emitter,
    out: &mut Vec<u32>,
    id: u32,
    ty: SpirvTy,
    want: SpirvTy,
) -> u32 {
    if ty == want {
        return id;
    }
    match want {
        SpirvTy::U32 => ensure_u32(e, out, id, ty),
        SpirvTy::U64 => {
            let u64_ty = e.ty(SpirvTy::U64);
            let src = ensure_u32(e, out, id, ty);
            let res = e.fresh();
            Emitter::emit_inst(out, OP_U_CONVERT, &[u64_ty, res, src]);
            res
        }
        _ => id,
    }
}

fn cast_to_elem(
    e: &mut Emitter,
    out: &mut Vec<u32>,
    id: u32,
    ty: SpirvTy,
    elem: ElementType,
) -> Result<u32, String> {
    let want = elem_spirv_ty(elem);
    if ty == want {
        return Ok(id);
    }
    match (ty, want) {
        (SpirvTy::U32, SpirvTy::I32) | (SpirvTy::I32, SpirvTy::U32) => {
            let dst_ty = e.ty(want);
            let res = e.fresh();
            Emitter::emit_inst(out, OP_BITCAST, &[dst_ty, res, id]);
            Ok(res)
        }
        (SpirvTy::Bool, SpirvTy::U32) => Ok(ensure_u32(e, out, id, ty)),
        (SpirvTy::Bool, SpirvTy::I32) => {
            let u = ensure_u32(e, out, id, ty);
            let dst_ty = e.ty(SpirvTy::I32);
            let res = e.fresh();
            Emitter::emit_inst(out, OP_BITCAST, &[dst_ty, res, u]);
            Ok(res)
        }
        (SpirvTy::F32, SpirvTy::F16) | (SpirvTy::F16, SpirvTy::F32) => {
            let dst_ty = e.ty(want);
            let res = e.fresh();
            Emitter::emit_inst(out, OP_F_CONVERT, &[dst_ty, res, id]);
            Ok(res)
        }
        _ => Err(format!("cannot convert SPIR-V value {ty:?} to {want:?}")),
    }
}

fn emit_scalar_inst(
    e: &mut Emitter,
    out: &mut Vec<u32>,
    func: &Function,
    inst: &scalar::Instruction,
    vals: &mut HashMap<Value, MappedVal>,
    all_buffers: &[&BufferBinding],
    buffer_vars: &[u32],
) -> Result<(), String> {
    match &inst.op {
        Op::Constant(c) => {
            let r = inst.results[0];
            let ty = func.types[r.0];
            match (c, ty) {
                (Constant::Int(v), Type::Int(Bits::B8 | Bits::B16 | Bits::B32)) => {
                    let id = e.const_u32(*v as u32);
                    vals.insert(r, MappedVal::Ssa(id, SpirvTy::U32));
                }
                (Constant::Int(v), Type::Int(Bits::B64)) => {
                    let id = e.const_u64(*v);
                    vals.insert(r, MappedVal::Ssa(id, SpirvTy::U64));
                }
                (Constant::Float(bits), Type::Float(FloatBits::F32)) => {
                    let id = e.const_f32(*bits as u32);
                    vals.insert(r, MappedVal::Ssa(id, SpirvTy::F32));
                }
                (Constant::Float(bits), Type::Float(FloatBits::F64)) => {
                    let id = e.const_f64(*bits);
                    vals.insert(r, MappedVal::Ssa(id, SpirvTy::F64));
                }
                _ => return Err(format!("unsupported constant in SPIR-V kernel: {c:?}")),
            }
        }
        Op::Binary { op, a, b, .. } => {
            let r = inst.results[0];
            let r_ty = func.types[r.0];
            // Address arithmetic on a storage buffer pointer: `base + byte_offset`.
            if r_ty == Type::Address && *op == Binary::Add {
                match (vals.get(a).copied(), vals.get(b).copied()) {
                    (
                        Some(MappedVal::BufferBase(buf_idx)),
                        Some(MappedVal::Ssa(off_id, off_ty)),
                    )
                    | (
                        Some(MappedVal::Ssa(off_id, off_ty)),
                        Some(MappedVal::BufferBase(buf_idx)),
                    ) => {
                        let off_u32 = ensure_u32(e, out, off_id, off_ty);
                        vals.insert(
                            r,
                            MappedVal::BufferAddr {
                                buf_idx,
                                byte_offset: off_u32,
                                elem_index: None,
                            },
                        );
                        return Ok(());
                    }
                    (
                        Some(MappedVal::BufferAddr {
                            buf_idx,
                            byte_offset,
                            ..
                        }),
                        Some(MappedVal::Ssa(off_id, off_ty)),
                    ) => {
                        let off_u32 = ensure_u32(e, out, off_id, off_ty);
                        let u32_ty = e.ty(SpirvTy::U32);
                        let sum = e.fresh();
                        Emitter::emit_inst(out, OP_I_ADD, &[u32_ty, sum, byte_offset, off_u32]);
                        vals.insert(
                            r,
                            MappedVal::BufferAddr {
                                buf_idx,
                                byte_offset: sum,
                                elem_index: None,
                            },
                        );
                        return Ok(());
                    }
                    (
                        Some(MappedVal::FrameAddr {
                            var_id,
                            byte_offset,
                        }),
                        Some(MappedVal::Ssa(off_id, off_ty)),
                    )
                    | (
                        Some(MappedVal::Ssa(off_id, off_ty)),
                        Some(MappedVal::FrameAddr {
                            var_id,
                            byte_offset,
                        }),
                    ) => {
                        let off_u32 = ensure_u32(e, out, off_id, off_ty);
                        let u32_ty = e.ty(SpirvTy::U32);
                        let sum = e.fresh();
                        Emitter::emit_inst(out, OP_I_ADD, &[u32_ty, sum, byte_offset, off_u32]);
                        vals.insert(
                            r,
                            MappedVal::FrameAddr {
                                var_id,
                                byte_offset: sum,
                            },
                        );
                        return Ok(());
                    }
                    _ => return Err("unsupported address arithmetic in SPIR-V kernel".to_string()),
                }
            }

            let dst_sty = scalar_to_spirv_ty(r_ty)?;
            let (aid, aty) = expect_ssa(vals, *a)?;
            let (bid, bty) = expect_ssa(vals, *b)?;
            let lhs = ensure_int_matching(e, out, aid, aty, dst_sty);
            let rhs = ensure_int_matching(e, out, bid, bty, dst_sty);
            let ty_id = e.ty(dst_sty);
            let res = e.fresh();
            let spirv_op = match op {
                Binary::Add => OP_I_ADD,
                Binary::Sub => OP_I_SUB,
                Binary::Mul => OP_I_MUL,
                Binary::DivU => OP_U_DIV,
                Binary::DivS => OP_S_DIV,
                Binary::RemU => OP_U_MOD,
                Binary::RemS => OP_S_REM,
                Binary::And => OP_BITWISE_AND,
                Binary::Or => OP_BITWISE_OR,
                Binary::Xor => OP_BITWISE_XOR,
                Binary::ShiftLeft => OP_SHIFT_LEFT_LOGICAL,
                Binary::ShiftRightU => OP_SHIFT_RIGHT_LOGICAL,
                Binary::ShiftRightS => OP_SHIFT_RIGHT_ARITHMETIC,
                Binary::MulHighU | Binary::MulHighS => {
                    return Err(format!("unsupported integer op {op:?} in SPIR-V kernel"));
                }
            };
            Emitter::emit_inst(out, spirv_op, &[ty_id, res, lhs, rhs]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::Compare { op, a, b, .. } => {
            let r = inst.results[0];
            let (aid, aty) = expect_ssa(vals, *a)?;
            let (bid, bty) = expect_ssa(vals, *b)?;
            let common_ty = if aty == SpirvTy::U64 || bty == SpirvTy::U64 {
                SpirvTy::U64
            } else {
                SpirvTy::U32
            };
            let mut lhs = ensure_int_matching(e, out, aid, aty, common_ty);
            let mut rhs = ensure_int_matching(e, out, bid, bty, common_ty);
            // Sign-extend narrow signed integers (8/16-bit) held in u32 for LessS.
            if *op == Compare::LessS
                && common_ty == SpirvTy::U32
                && let Type::Int(sb) = func.types[a.0]
                && sb.count() < 32
            {
                let shift = e.const_u32(32 - sb.count());
                let u32_ty = e.ty(SpirvTy::U32);
                let l_shl = e.fresh();
                Emitter::emit_inst(out, OP_SHIFT_LEFT_LOGICAL, &[u32_ty, l_shl, lhs, shift]);
                let l_sar = e.fresh();
                Emitter::emit_inst(
                    out,
                    OP_SHIFT_RIGHT_ARITHMETIC,
                    &[u32_ty, l_sar, l_shl, shift],
                );
                lhs = l_sar;
                let r_shl = e.fresh();
                Emitter::emit_inst(out, OP_SHIFT_LEFT_LOGICAL, &[u32_ty, r_shl, rhs, shift]);
                let r_sar = e.fresh();
                Emitter::emit_inst(
                    out,
                    OP_SHIFT_RIGHT_ARITHMETIC,
                    &[u32_ty, r_sar, r_shl, shift],
                );
                rhs = r_sar;
            }
            let bool_ty = e.ty(SpirvTy::Bool);
            let res = e.fresh();
            let spirv_op = match op {
                Compare::Equal => OP_I_EQUAL,
                Compare::LessU => OP_U_LESS_THAN,
                Compare::LessS => OP_S_LESS_THAN,
            };
            Emitter::emit_inst(out, spirv_op, &[bool_ty, res, lhs, rhs]);
            vals.insert(r, MappedVal::Ssa(res, SpirvTy::Bool));
        }
        Op::FloatBinary { op, a, b } => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let (aid, _) = expect_ssa(vals, *a)?;
            let (bid, _) = expect_ssa(vals, *b)?;
            let ty_id = e.ty(dst_sty);
            let res = e.fresh();
            let spirv_op = match op {
                FloatBinary::Add => OP_F_ADD,
                FloatBinary::Sub => OP_F_SUB,
                FloatBinary::Mul => OP_F_MUL,
                FloatBinary::Div => OP_F_DIV,
            };
            Emitter::emit_inst(out, spirv_op, &[ty_id, res, aid, bid]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::FloatFused { op, a, b, c } => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let glsl = e.ensure_glsl();
            let (aid, _) = expect_ssa(vals, *a)?;
            let (bid, _) = expect_ssa(vals, *b)?;
            let (cid, _) = expect_ssa(vals, *c)?;
            let (fa, fb, fc) = match op {
                Fused::MulAdd => (aid, bid, cid),
                Fused::MulSub => {
                    let neg_c = e.fresh();
                    Emitter::emit_inst(out, OP_F_NEGATE, &[ty_id, neg_c, cid]);
                    (aid, bid, neg_c)
                }
                Fused::NegMulAdd => {
                    let neg_a = e.fresh();
                    Emitter::emit_inst(out, OP_F_NEGATE, &[ty_id, neg_a, aid]);
                    (neg_a, bid, cid)
                }
            };
            let res = e.fresh();
            Emitter::emit_inst(out, OP_EXT_INST, &[ty_id, res, glsl, GLSL_FMA, fa, fb, fc]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::FloatNegate(v) => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let (vid, _) = expect_ssa(vals, *v)?;
            let res = e.fresh();
            Emitter::emit_inst(out, OP_F_NEGATE, &[ty_id, res, vid]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::Swizzle { values, indices } => {
            let src_spirv_ty = match values.len() {
                2 => SpirvTy::Vec2,
                3 => SpirvTy::Vec3,
                4 => SpirvTy::Vec4,
                n => return Err(format!("unsupported swizzle source length {n} in SPIR-V")),
            };
            let dst_spirv_ty = match indices.len() {
                2 => SpirvTy::Vec2,
                3 => SpirvTy::Vec3,
                4 => SpirvTy::Vec4,
                n => return Err(format!("unsupported swizzle result length {n} in SPIR-V")),
            };
            let src_vec_ty = e.ty(src_spirv_ty);
            let dst_vec_ty = e.ty(dst_spirv_ty);
            let f32_ty = e.ty(SpirvTy::F32);

            let src_vec = e.fresh();
            let mut construct_ops = Vec::with_capacity(2 + values.len());
            construct_ops.push(src_vec_ty);
            construct_ops.push(src_vec);
            for v in values {
                let (vid, _) = expect_ssa(vals, *v)?;
                construct_ops.push(vid);
            }
            Emitter::emit_inst(out, OP_COMPOSITE_CONSTRUCT, &construct_ops);

            let shuffled = e.fresh();
            let mut shuffle_ops = Vec::with_capacity(4 + indices.len());
            shuffle_ops.push(dst_vec_ty);
            shuffle_ops.push(shuffled);
            shuffle_ops.push(src_vec);
            shuffle_ops.push(src_vec);
            for &idx in indices {
                shuffle_ops.push(u32::from(idx));
            }
            Emitter::emit_inst(out, OP_VECTOR_SHUFFLE, &shuffle_ops);

            for (k, &r) in inst.results.iter().enumerate() {
                let comp = e.fresh();
                Emitter::emit_inst(
                    out,
                    OP_COMPOSITE_EXTRACT,
                    &[f32_ty, comp, shuffled, k as u32],
                );
                vals.insert(r, MappedVal::Ssa(comp, SpirvTy::F32));
            }
        }
        Op::FloatSqrt(v) => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let glsl = e.ensure_glsl();
            let (vid, _) = expect_ssa(vals, *v)?;
            let res = e.fresh();
            Emitter::emit_inst(out, OP_EXT_INST, &[ty_id, res, glsl, GLSL_SQRT, vid]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::FloatRound { mode, value } => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let glsl = e.ensure_glsl();
            let (vid, _) = expect_ssa(vals, *value)?;
            let ext_op = match mode {
                Rounding::Floor => GLSL_FLOOR,
                Rounding::Ceil => GLSL_CEIL,
                Rounding::Trunc => GLSL_TRUNC,
                Rounding::Nearest => GLSL_ROUND_EVEN,
            };
            let res = e.fresh();
            Emitter::emit_inst(out, OP_EXT_INST, &[ty_id, res, glsl, ext_op, vid]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::FloatBits(v) | Op::FloatFromBits(v) => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let (vid, _) = expect_ssa(vals, *v)?;
            let res = e.fresh();
            Emitter::emit_inst(out, OP_BITCAST, &[ty_id, res, vid]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::FloatCompare { op, a, b } => {
            let r = inst.results[0];
            let (aid, _) = expect_ssa(vals, *a)?;
            let (bid, _) = expect_ssa(vals, *b)?;
            let bool_ty = e.ty(SpirvTy::Bool);
            let res = e.fresh();
            let spirv_op = match op {
                FloatCompare::Equal => OP_F_ORD_EQUAL,
                FloatCompare::NotEqual => OP_F_UNORD_NOT_EQUAL,
                FloatCompare::Less => OP_F_ORD_LESS_THAN,
                FloatCompare::LessEqual => OP_F_ORD_LESS_THAN_EQUAL,
                FloatCompare::Greater => OP_F_ORD_GREATER_THAN,
                FloatCompare::GreaterEqual => OP_F_ORD_GREATER_THAN_EQUAL,
            };
            Emitter::emit_inst(out, spirv_op, &[bool_ty, res, aid, bid]);
            vals.insert(r, MappedVal::Ssa(res, SpirvTy::Bool));
        }
        Op::FloatFromInt { signed, value } => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let (vid, vty) = expect_ssa(vals, *value)?;
            let mut src = if vty == SpirvTy::Bool {
                ensure_u32(e, out, vid, vty)
            } else {
                vid
            };
            if *signed
                && vty == SpirvTy::U32
                && let Type::Int(sb) = func.types[value.0]
                && sb.count() < 32
            {
                let shift = e.const_u32(32 - sb.count());
                let u32_ty = e.ty(SpirvTy::U32);
                let shl = e.fresh();
                Emitter::emit_inst(out, OP_SHIFT_LEFT_LOGICAL, &[u32_ty, shl, src, shift]);
                let sar = e.fresh();
                Emitter::emit_inst(out, OP_SHIFT_RIGHT_ARITHMETIC, &[u32_ty, sar, shl, shift]);
                src = sar;
            }
            let res = e.fresh();
            let spirv_op = if *signed {
                OP_CONVERT_S_TO_F
            } else {
                OP_CONVERT_U_TO_F
            };
            Emitter::emit_inst(out, spirv_op, &[ty_id, res, src]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::IntFromFloat { signed, value } => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let (vid, _) = expect_ssa(vals, *value)?;
            let res = e.fresh();
            let spirv_op = if *signed {
                OP_CONVERT_F_TO_S
            } else {
                OP_CONVERT_F_TO_U
            };
            Emitter::emit_inst(out, spirv_op, &[ty_id, res, vid]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::FloatResize(v) => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let (vid, _) = expect_ssa(vals, *v)?;
            let res = e.fresh();
            Emitter::emit_inst(out, OP_F_CONVERT, &[ty_id, res, vid]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::Widen { signed, value } => {
            let r = inst.results[0];
            let src_ir = func.types[value.0];
            let dst_ir = func.types[r.0];
            let dst_sty = scalar_to_spirv_ty(dst_ir)?;
            let (vid, vty) = expect_ssa(vals, *value)?;
            let res = match (vty, dst_sty) {
                (SpirvTy::Bool, SpirvTy::U32) => ensure_u32(e, out, vid, vty),
                (SpirvTy::Bool, SpirvTy::U64) => {
                    let u32_v = ensure_u32(e, out, vid, vty);
                    let u64_ty = e.ty(SpirvTy::U64);
                    let id = e.fresh();
                    Emitter::emit_inst(out, OP_U_CONVERT, &[u64_ty, id, u32_v]);
                    id
                }
                (SpirvTy::U32, SpirvTy::U64) => {
                    let mut src = vid;
                    if *signed
                        && let Type::Int(sb) = src_ir
                        && sb.count() < 32
                    {
                        let shift = e.const_u32(32 - sb.count());
                        let u32_ty = e.ty(SpirvTy::U32);
                        let shl = e.fresh();
                        Emitter::emit_inst(out, OP_SHIFT_LEFT_LOGICAL, &[u32_ty, shl, src, shift]);
                        let sar = e.fresh();
                        Emitter::emit_inst(
                            out,
                            OP_SHIFT_RIGHT_ARITHMETIC,
                            &[u32_ty, sar, shl, shift],
                        );
                        src = sar;
                    }
                    let u64_ty = e.ty(SpirvTy::U64);
                    let id = e.fresh();
                    let op = if *signed { OP_S_CONVERT } else { OP_U_CONVERT };
                    Emitter::emit_inst(out, op, &[u64_ty, id, src]);
                    id
                }
                (SpirvTy::U32, SpirvTy::U32) => {
                    if *signed
                        && let (Type::Int(sb), Type::Int(db)) = (src_ir, dst_ir)
                        && sb.count() < 32
                        && db.count() > sb.count()
                    {
                        let shift = e.const_u32(32 - sb.count());
                        let u32_ty = e.ty(SpirvTy::U32);
                        let shl = e.fresh();
                        Emitter::emit_inst(out, OP_SHIFT_LEFT_LOGICAL, &[u32_ty, shl, vid, shift]);
                        let sar = e.fresh();
                        Emitter::emit_inst(
                            out,
                            OP_SHIFT_RIGHT_ARITHMETIC,
                            &[u32_ty, sar, shl, shift],
                        );
                        if db.count() < 32 {
                            let mask = e.const_u32((1u32 << db.count()) - 1);
                            let masked = e.fresh();
                            Emitter::emit_inst(out, OP_BITWISE_AND, &[u32_ty, masked, sar, mask]);
                            masked
                        } else {
                            sar
                        }
                    } else {
                        vid
                    }
                }
                _ => vid,
            };
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::Narrow(value) => {
            let r = inst.results[0];
            let dst_ir = func.types[r.0];
            let dst_sty = scalar_to_spirv_ty(dst_ir)?;
            let (vid, vty) = expect_ssa(vals, *value)?;
            let mut res = match (vty, dst_sty) {
                (SpirvTy::U64, SpirvTy::U32) => {
                    let u32_ty = e.ty(SpirvTy::U32);
                    let id = e.fresh();
                    Emitter::emit_inst(out, OP_U_CONVERT, &[u32_ty, id, vid]);
                    id
                }
                (SpirvTy::Bool, SpirvTy::U32) => ensure_u32(e, out, vid, vty),
                _ => vid,
            };
            if dst_sty == SpirvTy::U32
                && let Type::Int(db) = dst_ir
                && db.count() < 32
            {
                let mask = e.const_u32((1u32 << db.count()) - 1);
                let u32_ty = e.ty(SpirvTy::U32);
                let masked = e.fresh();
                Emitter::emit_inst(out, OP_BITWISE_AND, &[u32_ty, masked, res, mask]);
                res = masked;
            }
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::Choose {
            on,
            then,
            otherwise,
            ..
        } => {
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let (cid, cty) = expect_ssa(vals, *on)?;
            let cond_bool = ensure_bool(e, out, cid, cty);
            let (tid, tty) = expect_ssa(vals, *then)?;
            let (oid, oty) = expect_ssa(vals, *otherwise)?;
            let t_val = ensure_int_matching(e, out, tid, tty, dst_sty);
            let o_val = ensure_int_matching(e, out, oid, oty, dst_sty);
            let res = e.fresh();
            Emitter::emit_inst(out, OP_SELECT, &[ty_id, res, cond_bool, t_val, o_val]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        Op::Frame { .. } => {
            let r = inst.results[0];
            let Some(&var_id) = e.frame_vars.get(&r) else {
                return Err("undeclared local frame variable in SPIR-V kernel".to_string());
            };
            let c0 = e.const_u32(0);
            vals.insert(
                r,
                MappedVal::FrameAddr {
                    var_id,
                    byte_offset: c0,
                },
            );
        }
        Op::Store { ty, address, value } => {
            let Some(MappedVal::FrameAddr {
                var_id,
                byte_offset,
            }) = vals.get(address).copied()
            else {
                return Err("store to non-frame address in SPIR-V kernel".to_string());
            };
            let (vid, vty) = expect_ssa(vals, *value)?;
            let u32_ty = e.ty(SpirvTy::U32);
            let ptr_fn_u32 = e.ty(SpirvTy::PtrFnU32);
            let c2 = e.const_u32(2);
            let word_idx = e.fresh();
            Emitter::emit_inst(
                out,
                OP_SHIFT_RIGHT_LOGICAL,
                &[u32_ty, word_idx, byte_offset, c2],
            );
            match ty {
                Type::Float(FloatBits::F32) => {
                    let f_val = ensure_int_matching(e, out, vid, vty, SpirvTy::F32);
                    let bits = e.fresh();
                    Emitter::emit_inst(out, OP_BITCAST, &[u32_ty, bits, f_val]);
                    let ptr = e.fresh();
                    Emitter::emit_inst(out, OP_ACCESS_CHAIN, &[ptr_fn_u32, ptr, var_id, word_idx]);
                    Emitter::emit_inst(out, OP_STORE, &[ptr, bits]);
                }
                Type::Int(Bits::B32) => {
                    let u_val = ensure_u32(e, out, vid, vty);
                    let ptr = e.fresh();
                    Emitter::emit_inst(out, OP_ACCESS_CHAIN, &[ptr_fn_u32, ptr, var_id, word_idx]);
                    Emitter::emit_inst(out, OP_STORE, &[ptr, u_val]);
                }
                Type::Int(Bits::B16 | Bits::B8) => {
                    let mask_val = if matches!(ty, Type::Int(Bits::B16)) {
                        0xffffu32
                    } else {
                        0xffu32
                    };
                    let u_val = ensure_u32(e, out, vid, vty);
                    let c3 = e.const_u32(3);
                    let c8 = e.const_u32(8);
                    let c_mask = e.const_u32(mask_val);
                    let c_all = e.const_u32(u32::MAX);
                    let lane = e.fresh();
                    Emitter::emit_inst(out, OP_BITWISE_AND, &[u32_ty, lane, byte_offset, c3]);
                    let sh = e.fresh();
                    Emitter::emit_inst(out, OP_I_MUL, &[u32_ty, sh, lane, c8]);
                    let sh_mask = e.fresh();
                    Emitter::emit_inst(out, OP_SHIFT_LEFT_LOGICAL, &[u32_ty, sh_mask, c_mask, sh]);
                    let inv_mask = e.fresh();
                    Emitter::emit_inst(out, OP_BITWISE_XOR, &[u32_ty, inv_mask, sh_mask, c_all]);
                    let ptr = e.fresh();
                    Emitter::emit_inst(out, OP_ACCESS_CHAIN, &[ptr_fn_u32, ptr, var_id, word_idx]);
                    let old_w = e.fresh();
                    Emitter::emit_inst(out, OP_LOAD, &[u32_ty, old_w, ptr]);
                    let cleared = e.fresh();
                    Emitter::emit_inst(out, OP_BITWISE_AND, &[u32_ty, cleared, old_w, inv_mask]);
                    let masked_v = e.fresh();
                    Emitter::emit_inst(out, OP_BITWISE_AND, &[u32_ty, masked_v, u_val, c_mask]);
                    let shifted_v = e.fresh();
                    Emitter::emit_inst(
                        out,
                        OP_SHIFT_LEFT_LOGICAL,
                        &[u32_ty, shifted_v, masked_v, sh],
                    );
                    let merged = e.fresh();
                    Emitter::emit_inst(out, OP_BITWISE_OR, &[u32_ty, merged, cleared, shifted_v]);
                    Emitter::emit_inst(out, OP_STORE, &[ptr, merged]);
                }
                Type::Int(Bits::B64) => {
                    let u64_ty = e.ty(SpirvTy::U64);
                    let u64_val = ensure_int_matching(e, out, vid, vty, SpirvTy::U64);
                    let lo = e.fresh();
                    Emitter::emit_inst(out, OP_U_CONVERT, &[u32_ty, lo, u64_val]);
                    let c32_64 = e.const_u64(32);
                    let hi64 = e.fresh();
                    Emitter::emit_inst(
                        out,
                        OP_SHIFT_RIGHT_LOGICAL,
                        &[u64_ty, hi64, u64_val, c32_64],
                    );
                    let hi = e.fresh();
                    Emitter::emit_inst(out, OP_U_CONVERT, &[u32_ty, hi, hi64]);
                    let ptr0 = e.fresh();
                    Emitter::emit_inst(out, OP_ACCESS_CHAIN, &[ptr_fn_u32, ptr0, var_id, word_idx]);
                    Emitter::emit_inst(out, OP_STORE, &[ptr0, lo]);
                    let c1 = e.const_u32(1);
                    let word_idx1 = e.fresh();
                    Emitter::emit_inst(out, OP_I_ADD, &[u32_ty, word_idx1, word_idx, c1]);
                    let ptr1 = e.fresh();
                    Emitter::emit_inst(
                        out,
                        OP_ACCESS_CHAIN,
                        &[ptr_fn_u32, ptr1, var_id, word_idx1],
                    );
                    Emitter::emit_inst(out, OP_STORE, &[ptr1, hi]);
                }
                _ => {
                    return Err(format!(
                        "unsupported local frame store type {ty:?} in SPIR-V kernel"
                    ));
                }
            }
        }
        Op::Load { ty, address } => {
            let r = inst.results[0];
            if let Some(MappedVal::FrameAddr {
                var_id,
                byte_offset,
            }) = vals.get(address).copied()
            {
                let u32_ty = e.ty(SpirvTy::U32);
                let ptr_fn_u32 = e.ty(SpirvTy::PtrFnU32);
                let c2 = e.const_u32(2);
                let word_idx = e.fresh();
                Emitter::emit_inst(
                    out,
                    OP_SHIFT_RIGHT_LOGICAL,
                    &[u32_ty, word_idx, byte_offset, c2],
                );
                let ptr0 = e.fresh();
                Emitter::emit_inst(out, OP_ACCESS_CHAIN, &[ptr_fn_u32, ptr0, var_id, word_idx]);
                let raw0 = e.fresh();
                Emitter::emit_inst(out, OP_LOAD, &[u32_ty, raw0, ptr0]);
                let mapped = match ty {
                    Type::Float(FloatBits::F32) => {
                        let f32_ty = e.ty(SpirvTy::F32);
                        let fv = e.fresh();
                        Emitter::emit_inst(out, OP_BITCAST, &[f32_ty, fv, raw0]);
                        MappedVal::Ssa(fv, SpirvTy::F32)
                    }
                    Type::Int(Bits::B32) => MappedVal::Ssa(raw0, SpirvTy::U32),
                    Type::Int(Bits::B16 | Bits::B8) => {
                        let mask_val = if matches!(ty, Type::Int(Bits::B16)) {
                            0xffffu32
                        } else {
                            0xffu32
                        };
                        let c3 = e.const_u32(3);
                        let c8 = e.const_u32(8);
                        let c_mask = e.const_u32(mask_val);
                        let lane = e.fresh();
                        Emitter::emit_inst(out, OP_BITWISE_AND, &[u32_ty, lane, byte_offset, c3]);
                        let sh = e.fresh();
                        Emitter::emit_inst(out, OP_I_MUL, &[u32_ty, sh, lane, c8]);
                        let shifted = e.fresh();
                        Emitter::emit_inst(
                            out,
                            OP_SHIFT_RIGHT_LOGICAL,
                            &[u32_ty, shifted, raw0, sh],
                        );
                        let masked = e.fresh();
                        Emitter::emit_inst(out, OP_BITWISE_AND, &[u32_ty, masked, shifted, c_mask]);
                        MappedVal::Ssa(masked, SpirvTy::U32)
                    }
                    Type::Int(Bits::B64) => {
                        let u64_ty = e.ty(SpirvTy::U64);
                        let c1 = e.const_u32(1);
                        let word_idx1 = e.fresh();
                        Emitter::emit_inst(out, OP_I_ADD, &[u32_ty, word_idx1, word_idx, c1]);
                        let ptr1 = e.fresh();
                        Emitter::emit_inst(
                            out,
                            OP_ACCESS_CHAIN,
                            &[ptr_fn_u32, ptr1, var_id, word_idx1],
                        );
                        let raw1 = e.fresh();
                        Emitter::emit_inst(out, OP_LOAD, &[u32_ty, raw1, ptr1]);
                        let lo64 = e.fresh();
                        Emitter::emit_inst(out, OP_U_CONVERT, &[u64_ty, lo64, raw0]);
                        let hi64 = e.fresh();
                        Emitter::emit_inst(out, OP_U_CONVERT, &[u64_ty, hi64, raw1]);
                        let c32_64 = e.const_u64(32);
                        let hi_sh = e.fresh();
                        Emitter::emit_inst(
                            out,
                            OP_SHIFT_LEFT_LOGICAL,
                            &[u64_ty, hi_sh, hi64, c32_64],
                        );
                        let combined = e.fresh();
                        Emitter::emit_inst(out, OP_BITWISE_OR, &[u64_ty, combined, lo64, hi_sh]);
                        MappedVal::Ssa(combined, SpirvTy::U64)
                    }
                    _ => {
                        return Err(format!(
                            "unsupported local frame load type {ty:?} in SPIR-V kernel"
                        ));
                    }
                };
                vals.insert(r, mapped);
                return Ok(());
            }
            let (buf_idx, elem_idx_id) = match vals.get(address).copied() {
                Some(MappedVal::BufferBase(buf_idx)) => (buf_idx, e.const_u32(0)),
                Some(MappedVal::BufferAddr {
                    buf_idx,
                    byte_offset,
                    elem_index,
                }) => {
                    let idx_id = if let Some(eid) = elem_index {
                        eid
                    } else {
                        let stride = all_buffers[buf_idx].element.byte_stride();
                        if stride == 1 {
                            byte_offset
                        } else {
                            let u32_ty = e.ty(SpirvTy::U32);
                            let c_stride = e.const_u32(stride);
                            let div = e.fresh();
                            Emitter::emit_inst(
                                out,
                                OP_U_DIV,
                                &[u32_ty, div, byte_offset, c_stride],
                            );
                            div
                        }
                    };
                    (buf_idx, idx_id)
                }
                _ => return Err("load from non-buffer address in SPIR-V kernel".to_string()),
            };
            let buf = all_buffers[buf_idx];
            let buf_var = buffer_vars[buf_idx];
            let ptr_elem_ty = e.ty(SpirvTy::PtrStorageElem(buf.element));
            let elem_ty_id = e.ty(elem_spirv_ty(buf.element));
            let c0 = e.const_u32(0);
            let ptr = e.fresh();
            Emitter::emit_inst(
                out,
                OP_ACCESS_CHAIN,
                &[ptr_elem_ty, ptr, buf_var, c0, elem_idx_id],
            );
            let loaded = e.fresh();
            Emitter::emit_inst(out, OP_LOAD, &[elem_ty_id, loaded, ptr]);
            let loaded_sty = elem_spirv_ty(buf.element);
            // Normalize i32 buffer loads to internal U32 representation and f16 loads to F32.
            let mapped = if loaded_sty == SpirvTy::I32 {
                let u32_ty = e.ty(SpirvTy::U32);
                let cast = e.fresh();
                Emitter::emit_inst(out, OP_BITCAST, &[u32_ty, cast, loaded]);
                MappedVal::Ssa(cast, SpirvTy::U32)
            } else if loaded_sty == SpirvTy::F16 {
                let f32_ty = e.ty(SpirvTy::F32);
                let widened = e.fresh();
                Emitter::emit_inst(out, OP_F_CONVERT, &[f32_ty, widened, loaded]);
                MappedVal::Ssa(widened, SpirvTy::F32)
            } else {
                MappedVal::Ssa(loaded, loaded_sty)
            };
            vals.insert(r, mapped);
        }
        Op::Call { function, args }
            if matches!(
                *function,
                GPU_INTRINSIC_EXP | GPU_INTRINSIC_LN | GPU_INTRINSIC_SIN | GPU_INTRINSIC_COS
            ) =>
        {
            if args.is_empty() || inst.results.is_empty() {
                return Err("malformed GPU math intrinsic call in SPIR-V kernel".to_string());
            }
            let r = inst.results[0];
            let dst_sty = scalar_to_spirv_ty(func.types[r.0])?;
            let ty_id = e.ty(dst_sty);
            let glsl = e.ensure_glsl();
            let (vid, _) = expect_ssa(vals, args[0])?;
            let ext_op = match *function {
                GPU_INTRINSIC_EXP => GLSL_EXP,
                GPU_INTRINSIC_LN => GLSL_LOG,
                GPU_INTRINSIC_SIN => GLSL_SIN,
                GPU_INTRINSIC_COS => GLSL_COS,
                _ => unreachable!(),
            };
            let res = e.fresh();
            Emitter::emit_inst(out, OP_EXT_INST, &[ty_id, res, glsl, ext_op, vid]);
            vals.insert(r, MappedVal::Ssa(res, dst_sty));
        }
        other => {
            return Err(format!(
                "unsupported scalar IR instruction in SPIR-V kernel: {other:?}"
            ));
        }
    }
    Ok(())
}

/// Validates a SPIR-V 1.3 binary module structurally according to the SPIR-V 1.3
/// specification: header, logical section ordering, required capability/memory
/// model/entry point/execution mode, SSA ID uniqueness and bounds, basic block
/// termination, structured merge instructions, and storage buffer decorations.
pub fn validate_spirv(words: &[u32]) -> Result<SpirvSummary, String> {
    if words.len() < 5 {
        return Err(format!("SPIR-V binary too short: {} words", words.len()));
    }
    if words[0] != SPIRV_MAGIC {
        return Err(format!(
            "invalid SPIR-V magic: expected 0x{SPIRV_MAGIC:08x}, got 0x{:08x}",
            words[0]
        ));
    }
    let version = words[1];
    if version != SPIRV_VERSION_1_3 {
        return Err(format!(
            "expected SPIR-V 1.3 (0x{SPIRV_VERSION_1_3:08x}), got 0x{version:08x}"
        ));
    }
    let bound = words[3];
    if bound < 2 {
        return Err(format!("invalid SPIR-V ID bound: {bound}"));
    }
    if words[4] != 0 {
        return Err(format!(
            "reserved SPIR-V schema word must be 0, got {}",
            words[4]
        ));
    }

    // Section ordering state per SPIR-V 1.3 §2.4.
    let mut section: u8 = 0;
    let mut capabilities = Vec::new();
    let mut has_memory_model = false;
    let mut entry_point_id: Option<u32> = None;
    let mut entry_point_name = String::new();
    let mut local_size: Option<[u32; 3]> = None;

    let mut defined_ids: HashSet<u32> = HashSet::new();
    let mut descriptor_sets: HashMap<u32, u32> = HashMap::new();
    let mut bindings: HashMap<u32, u32> = HashMap::new();
    let mut block_structs: HashSet<u32> = HashSet::new();
    let mut offset_structs: HashSet<u32> = HashSet::new();
    let mut array_strides: HashSet<u32> = HashSet::new();
    let mut storage_vars: Vec<(u32, u32)> = Vec::new(); // (var_id, ptr_ty_id)
    let mut ptr_to_pointee: HashMap<u32, (u32, u32)> = HashMap::new(); // ptr_ty -> (storage_class, pointee)
    let mut struct_member0: HashMap<u32, u32> = HashMap::new();
    let mut merge_targets: HashSet<u32> = HashSet::new();
    let mut execution_model: Option<ExecutionModel> = None;
    let mut has_origin_upper_left = false;
    let mut has_position_builtin = false;
    let mut has_workgroup_memory = false;
    let mut has_control_barrier = false;
    let mut locations: HashMap<u32, u32> = HashMap::new();
    let mut input_vars: Vec<u32> = Vec::new();
    let mut output_vars: Vec<u32> = Vec::new();
    let mut uniform_vars: Vec<(u32, u32)> = Vec::new();

    let mut in_function = false;
    let mut in_block = false;
    let mut instruction_count = 0usize;

    let mut i = 5;
    while i < words.len() {
        let header = words[i];
        let wc = (header >> 16) as usize;
        let op = (header & 0xFFFF) as u16;
        if wc == 0 || i + wc > words.len() {
            return Err(format!(
                "truncated instruction at word {i}: word_count={wc}, len={}",
                words.len()
            ));
        }
        let ops = &words[i + 1..i + wc];
        instruction_count += 1;

        let inst_section = match op {
            OP_CAPABILITY => 1,
            OP_EXTENSION => 2,
            OP_EXT_INST_IMPORT => 3,
            OP_MEMORY_MODEL => 4,
            OP_ENTRY_POINT => 5,
            OP_EXECUTION_MODE => 6,
            OP_NAME => 7,
            OP_DECORATE | OP_MEMBER_DECORATE => 8,
            OP_TYPE_VOID
            | OP_TYPE_BOOL
            | OP_TYPE_INT
            | OP_TYPE_FLOAT
            | OP_TYPE_VECTOR
            | OP_TYPE_ARRAY
            | OP_TYPE_RUNTIME_ARRAY
            | OP_TYPE_STRUCT
            | OP_TYPE_POINTER
            | OP_TYPE_FUNCTION
            | OP_CONSTANT_TRUE
            | OP_CONSTANT_FALSE
            | OP_CONSTANT => 9,
            OP_VARIABLE if !in_function => 9,
            _ => 10,
        };
        if inst_section < section {
            return Err(format!(
                "SPIR-V section order violation at word {i}: op {op} (section {inst_section}) after section {section}"
            ));
        }
        section = inst_section;

        // Check result IDs for SSA uniqueness and `< bound`.
        let result_id = match op {
            OP_EXT_INST_IMPORT
            | OP_TYPE_VOID
            | OP_TYPE_BOOL
            | OP_TYPE_INT
            | OP_TYPE_FLOAT
            | OP_TYPE_VECTOR
            | OP_TYPE_ARRAY
            | OP_TYPE_RUNTIME_ARRAY
            | OP_TYPE_STRUCT
            | OP_TYPE_POINTER
            | OP_TYPE_FUNCTION
            | OP_LABEL => ops.first().copied(),
            OP_CONSTANT_TRUE
            | OP_CONSTANT_FALSE
            | OP_CONSTANT
            | OP_FUNCTION
            | OP_VARIABLE
            | OP_LOAD
            | OP_ACCESS_CHAIN
            | OP_VECTOR_SHUFFLE
            | OP_COMPOSITE_CONSTRUCT
            | OP_COMPOSITE_EXTRACT
            | OP_EXT_INST
            | OP_PHI
            | OP_LOGICAL_AND
            | OP_SELECT
            | OP_BITCAST
            | OP_F_NEGATE
            | OP_I_ADD
            | OP_F_ADD
            | OP_I_SUB
            | OP_F_SUB
            | OP_I_MUL
            | OP_F_MUL
            | OP_U_DIV
            | OP_S_DIV
            | OP_F_DIV
            | OP_U_MOD
            | OP_S_REM
            | OP_I_EQUAL
            | OP_I_NOT_EQUAL
            | OP_U_GREATER_THAN
            | OP_S_GREATER_THAN
            | OP_U_GREATER_THAN_EQUAL
            | OP_S_GREATER_THAN_EQUAL
            | OP_U_LESS_THAN
            | OP_S_LESS_THAN
            | OP_U_LESS_THAN_EQUAL
            | OP_S_LESS_THAN_EQUAL
            | OP_F_ORD_EQUAL
            | OP_F_UNORD_NOT_EQUAL
            | OP_F_ORD_LESS_THAN
            | OP_F_ORD_GREATER_THAN
            | OP_F_ORD_LESS_THAN_EQUAL
            | OP_F_ORD_GREATER_THAN_EQUAL
            | OP_SHIFT_RIGHT_LOGICAL
            | OP_SHIFT_RIGHT_ARITHMETIC
            | OP_SHIFT_LEFT_LOGICAL
            | OP_BITWISE_OR
            | OP_BITWISE_XOR
            | OP_BITWISE_AND
            | OP_CONVERT_F_TO_U
            | OP_CONVERT_F_TO_S
            | OP_CONVERT_S_TO_F
            | OP_CONVERT_U_TO_F
            | OP_U_CONVERT
            | OP_S_CONVERT
            | OP_F_CONVERT => ops.get(1).copied(),
            _ => None,
        };
        if let Some(rid) = result_id {
            if rid == 0 || rid >= bound {
                return Err(format!(
                    "result ID {rid} out of bounds (bound={bound}) at word {i}"
                ));
            }
            if !defined_ids.insert(rid) {
                return Err(format!("duplicate SSA definition of ID %{rid} at word {i}"));
            }
        }

        match op {
            OP_CAPABILITY => {
                if ops.len() != 1 {
                    return Err("OpCapability must have 1 operand".to_string());
                }
                capabilities.push(ops[0]);
            }
            OP_MEMORY_MODEL => {
                if ops != [ADDR_MODEL_LOGICAL, MEM_MODEL_GLSL450] {
                    return Err(format!(
                        "expected Logical GLSL450 memory model, got {ops:?}"
                    ));
                }
                has_memory_model = true;
            }
            OP_ENTRY_POINT => {
                if ops.len() < 3 {
                    return Err("OpEntryPoint too short".to_string());
                }
                let model = match ops[0] {
                    EXEC_MODEL_VERTEX => ExecutionModel::Vertex,
                    EXEC_MODEL_FRAGMENT => ExecutionModel::Fragment,
                    EXEC_MODEL_GL_COMPUTE => ExecutionModel::GLCompute,
                    other => {
                        return Err(format!("unsupported OpEntryPoint execution model {other}"));
                    }
                };
                execution_model = Some(model);
                entry_point_id = Some(ops[1]);
                entry_point_name = decode_string(&ops[2..]);
            }
            OP_EXECUTION_MODE => {
                if ops.len() == 5 && ops[1] == EXEC_MODE_LOCAL_SIZE {
                    local_size = Some([ops[2], ops[3], ops[4]]);
                } else if ops.len() >= 2 && ops[1] == EXEC_MODE_ORIGIN_UPPER_LEFT {
                    has_origin_upper_left = true;
                }
            }
            OP_DECORATE => {
                if ops.len() >= 2 {
                    match ops[1] {
                        DEC_BLOCK => {
                            block_structs.insert(ops[0]);
                        }
                        DEC_ARRAY_STRIDE => {
                            array_strides.insert(ops[0]);
                        }
                        DEC_DESCRIPTOR_SET if ops.len() >= 3 => {
                            descriptor_sets.insert(ops[0], ops[2]);
                        }
                        DEC_BINDING if ops.len() >= 3 => {
                            bindings.insert(ops[0], ops[2]);
                        }
                        DEC_LOCATION if ops.len() >= 3 => {
                            locations.insert(ops[0], ops[2]);
                        }
                        DEC_BUILT_IN if ops.len() >= 3 && ops[2] == BUILTIN_POSITION => {
                            has_position_builtin = true;
                        }
                        _ => {}
                    }
                }
            }
            OP_MEMBER_DECORATE => {
                if ops.len() >= 4 && ops[1] == 0 && ops[2] == DEC_OFFSET {
                    offset_structs.insert(ops[0]);
                } else if ops.len() >= 4 && ops[2] == DEC_BUILT_IN && ops[3] == BUILTIN_POSITION {
                    has_position_builtin = true;
                }
            }
            OP_TYPE_POINTER => {
                if ops.len() == 3 {
                    ptr_to_pointee.insert(ops[0], (ops[1], ops[2]));
                }
            }
            OP_TYPE_STRUCT => {
                if ops.len() >= 2 {
                    struct_member0.insert(ops[0], ops[1]);
                }
            }
            OP_VARIABLE if !in_function => {
                if ops.len() >= 3 {
                    match ops[2] {
                        STORAGE_STORAGE_BUFFER => storage_vars.push((ops[1], ops[0])),
                        STORAGE_UNIFORM => uniform_vars.push((ops[1], ops[0])),
                        STORAGE_INPUT => input_vars.push(ops[1]),
                        STORAGE_OUTPUT => output_vars.push(ops[1]),
                        STORAGE_WORKGROUP => has_workgroup_memory = true,
                        _ => {}
                    }
                }
            }
            OP_CONTROL_BARRIER => {
                has_control_barrier = true;
            }
            OP_FUNCTION => {
                if in_function {
                    return Err("nested OpFunction".to_string());
                }
                in_function = true;
                in_block = false;
            }
            OP_FUNCTION_END => {
                if !in_function {
                    return Err("OpFunctionEnd outside function".to_string());
                }
                if in_block {
                    return Err("unterminated basic block before OpFunctionEnd".to_string());
                }
                in_function = false;
            }
            OP_LABEL => {
                if !in_function {
                    return Err("OpLabel outside function".to_string());
                }
                if in_block {
                    return Err("unterminated basic block before OpLabel".to_string());
                }
                in_block = true;
            }
            OP_SELECTION_MERGE | OP_LOOP_MERGE => {
                if let Some(&merge_lbl) = ops.first()
                    && !merge_targets.insert(merge_lbl)
                {
                    return Err(format!(
                        "duplicate merge block target %{merge_lbl} violates SPIR-V 1.3 §2.11.1"
                    ));
                }
            }
            OP_BRANCH | OP_BRANCH_CONDITIONAL | OP_SWITCH | OP_RETURN => {
                if !in_block {
                    return Err(format!("terminator op {op} outside basic block"));
                }
                in_block = false;
            }
            _ => {}
        }

        i += wc;
    }

    if in_function {
        return Err("missing OpFunctionEnd".to_string());
    }
    if !capabilities.contains(&CAP_SHADER) {
        return Err("missing OpCapability Shader".to_string());
    }
    if !has_memory_model {
        return Err("missing OpMemoryModel Logical GLSL450".to_string());
    }
    let Some(ep_id) = entry_point_id else {
        return Err("missing OpEntryPoint".to_string());
    };
    let Some(exec_model) = execution_model else {
        return Err("missing OpEntryPoint execution model".to_string());
    };
    if !defined_ids.contains(&ep_id) {
        return Err(format!("entry point function %{ep_id} is not defined"));
    }

    let ls = match exec_model {
        ExecutionModel::GLCompute => {
            let Some(ls) = local_size else {
                return Err("missing OpExecutionMode LocalSize".to_string());
            };
            ls
        }
        ExecutionModel::Vertex => {
            if !has_position_builtin {
                return Err("vertex shader missing BuiltIn Position decoration".to_string());
            }
            [0, 0, 0]
        }
        ExecutionModel::Fragment => {
            if !has_origin_upper_left {
                return Err("fragment shader missing OpExecutionMode OriginUpperLeft".to_string());
            }
            [0, 0, 0]
        }
    };

    // Validate every StorageBuffer variable has DescriptorSet, Binding, Block, Offset, ArrayStride.
    let mut storage_bindings = Vec::new();
    for (var_id, ptr_ty) in storage_vars {
        let Some(&set) = descriptor_sets.get(&var_id) else {
            return Err(format!(
                "StorageBuffer %{var_id} missing DescriptorSet decoration"
            ));
        };
        let Some(&binding) = bindings.get(&var_id) else {
            return Err(format!(
                "StorageBuffer %{var_id} missing Binding decoration"
            ));
        };
        if let Some(&(_, struct_ty)) = ptr_to_pointee.get(&ptr_ty) {
            if !block_structs.contains(&struct_ty) {
                return Err(format!(
                    "StorageBuffer struct %{struct_ty} missing Block decoration"
                ));
            }
            if !offset_structs.contains(&struct_ty) {
                return Err(format!(
                    "StorageBuffer struct %{struct_ty} missing member 0 Offset decoration"
                ));
            }
            if let Some(&arr_ty) = struct_member0.get(&struct_ty)
                && !array_strides.contains(&arr_ty)
            {
                return Err(format!(
                    "StorageBuffer runtime array %{arr_ty} missing ArrayStride decoration"
                ));
            }
        }
        storage_bindings.push((set, binding));
    }

    // Validate every Uniform buffer variable has DescriptorSet, Binding, Block, and Offset.
    let mut uniform_bindings = Vec::new();
    for (var_id, ptr_ty) in uniform_vars {
        let Some(&set) = descriptor_sets.get(&var_id) else {
            return Err(format!(
                "Uniform %{var_id} missing DescriptorSet decoration"
            ));
        };
        let Some(&binding) = bindings.get(&var_id) else {
            return Err(format!("Uniform %{var_id} missing Binding decoration"));
        };
        if let Some(&(_, struct_ty)) = ptr_to_pointee.get(&ptr_ty) {
            if !block_structs.contains(&struct_ty) {
                return Err(format!(
                    "Uniform struct %{struct_ty} missing Block decoration"
                ));
            }
            if !offset_structs.contains(&struct_ty) {
                return Err(format!(
                    "Uniform struct %{struct_ty} missing member 0 Offset decoration"
                ));
            }
        }
        uniform_bindings.push((set, binding));
    }

    let mut input_locations: Vec<u32> = input_vars
        .iter()
        .filter_map(|id| locations.get(id).copied())
        .collect();
    input_locations.sort_unstable();
    let mut output_locations: Vec<u32> = output_vars
        .iter()
        .filter_map(|id| locations.get(id).copied())
        .collect();
    output_locations.sort_unstable();

    Ok(SpirvSummary {
        version,
        bound,
        capabilities,
        execution_model: exec_model,
        entry_point: entry_point_name,
        local_size: ls,
        storage_bindings,
        uniform_bindings,
        input_locations,
        output_locations,
        has_origin_upper_left,
        has_position_builtin,
        has_workgroup_memory,
        has_control_barrier,
        instruction_count,
    })
}

fn decode_string(words: &[u32]) -> String {
    let mut bytes = Vec::new();
    for &w in words {
        for shift in [0, 8, 16, 24] {
            let b = ((w >> shift) & 0xFF) as u8;
            if b == 0 {
                return String::from_utf8_lossy(&bytes).into_owned();
            }
            bytes.push(b);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
