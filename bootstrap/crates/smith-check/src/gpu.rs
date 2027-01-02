//! Target-independent GPU compute kernel and graphics pipeline IR specs
//! produced during `to_scalar` lowering and consumed by GPU backends.

use smith_scalar::scalar::{Bits, FloatBits, Function, Type};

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

/// Binding kind in `OP_DISPATCH`.
pub const BINDING_INLINE: u32 = 0;
/// Output mode in `OP_DISPATCH`.
pub const OUT_INLINE: u32 = 0;

pub use smith_scalar::scalar::gpu::{
    BINDING_RESIDENT, BINDING_RESIDENT_OFFSET, OUT_RESIDENT, OUT_WORKSPACE,
};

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
    #[inline]
    pub fn byte_stride(self) -> u32 {
        match self {
            ElementType::F16 => 2,
            ElementType::F32 | ElementType::I32 | ElementType::U32 => 4,
            ElementType::F64 | ElementType::I64 | ElementType::U64 => 8,
        }
    }

    /// Corresponding Smith scalar IR type.
    #[inline]
    pub fn scalar_type(self) -> Type {
        match self {
            ElementType::F16 | ElementType::F32 => Type::Float(FloatBits::F32),
            ElementType::F64 => Type::Float(FloatBits::F64),
            ElementType::I32 | ElementType::U32 => Type::Int(Bits::B32),
            ElementType::I64 | ElementType::U64 => Type::Int(Bits::B64),
        }
    }

    /// Whether this element type is floating-point.
    #[inline]
    pub fn is_float(self) -> bool {
        matches!(self, ElementType::F16 | ElementType::F32 | ElementType::F64)
    }

    /// Whether this element type requires `OpCapability Float16` and 16-bit storage.
    #[inline]
    pub fn needs_f16(self) -> bool {
        matches!(self, ElementType::F16)
    }

    /// Whether this element type requires `OpCapability Float64`.
    #[inline]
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
    /// Whether this kernel is a multi-output parallel tree reduction.
    #[inline]
    pub fn is_multi_output_reduction(&self) -> bool {
        self.reduction != ReductionKind::None
            && self
                .body
                .blocks
                .first()
                .is_some_and(|b| b.params.len() == self.inputs.len() + 2)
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
    #[inline]
    pub fn scalar_count(self) -> usize {
        match self {
            ShaderType::F32 | ShaderType::I32 | ShaderType::U32 => 1,
            ShaderType::Vec2 => 2,
            ShaderType::Vec3 => 3,
            ShaderType::Vec4 => 4,
        }
    }

    /// Byte size in a packed vertex buffer or uniform struct.
    #[inline]
    pub fn byte_size(self) -> u32 {
        match self {
            ShaderType::F32 | ShaderType::I32 | ShaderType::U32 => 4,
            ShaderType::Vec2 => 8,
            ShaderType::Vec3 => 12,
            ShaderType::Vec4 => 16,
        }
    }

    /// Alignment in bytes under std140 (Vulkan UBO) and MSL `constant` structs.
    #[inline]
    pub fn std140_align(self) -> u32 {
        match self {
            ShaderType::F32 | ShaderType::I32 | ShaderType::U32 => 4,
            ShaderType::Vec2 => 8,
            ShaderType::Vec3 => 16,
            ShaderType::Vec4 => 16,
        }
    }

    /// Whether this shader type is an integer type (requires `Flat` interpolation).
    #[inline]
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
