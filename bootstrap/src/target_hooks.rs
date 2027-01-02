//! Bridges `smith-check`'s target-independent GPU/component hooks to the
//! backends in `crate::target` without adding a dependency from `smith-check`
//! onto `target/`.

use smith_check::component as check_component;
use smith_check::gpu as check_gpu;
use smith_check::hooks::TargetHooks;

use crate::scalar::Program;
use crate::target::{gpu_runtime, msl, spirv, wasm, wasm_component, window_runtime};

struct BootstrapTargetHooks;

static BOOTSTRAP_HOOKS: BootstrapTargetHooks = BootstrapTargetHooks;

/// Registers the full compiler's `SMITH_BUILD_ID` and backend hooks with
/// `smith-check` (idempotent, cheap atomic check after first call).
#[inline]
pub(crate) fn ensure_registered() {
    smith_check::cache::set_build_id(env!("SMITH_BUILD_ID"));
    smith_check::hooks::register(&BOOTSTRAP_HOOKS);
}

impl TargetHooks for BootstrapTargetHooks {
    fn validate_gpu_kernel(&self, spec: &check_gpu::KernelSpec) -> Vec<String> {
        let target_spec = to_target_kernel(spec);
        let mut errors = Vec::new();
        if let Err(msg) = spirv::emit_kernel(&target_spec) {
            errors.push(format!("cannot compile GPU kernel to SPIR-V: {msg}"));
        }
        if let Err(msg) = msl::emit_kernel(&target_spec) {
            errors.push(format!("cannot compile GPU kernel to MSL: {msg}"));
        }
        errors
    }

    fn encode_compute_kernel(
        &self,
        kernel_id: u32,
        spec: &check_gpu::KernelSpec,
        is_msl: bool,
    ) -> Result<Vec<u8>, String> {
        let target_spec = to_target_kernel(spec);
        gpu_runtime::encode_kernel_blob(kernel_id, &target_spec, is_msl)
    }

    fn encode_graphics_pipeline(
        &self,
        spec: &check_gpu::GraphicsPipelineSpec,
        is_msl: bool,
    ) -> Result<Vec<u8>, String> {
        let target_spec = to_target_graphics_pipeline(spec);
        window_runtime::encode_graphics_pipeline_blob(&target_spec, is_msl)
    }

    fn wasm_builtin_imports(&self, program: &Program) -> Vec<(&'static str, &'static str)> {
        wasm::imports(program)
    }
}

pub(crate) fn to_target_kernel(spec: &check_gpu::KernelSpec) -> spirv::KernelSpec {
    spirv::KernelSpec {
        name: spec.name.clone(),
        shape: spec.shape.clone(),
        total_elements: spec.total_elements,
        dynamic_total_binding: spec.dynamic_total_binding,
        local_size: spec.local_size,
        inputs: spec.inputs.iter().map(to_target_binding).collect(),
        output: to_target_binding(&spec.output),
        reduction: match spec.reduction {
            check_gpu::ReductionKind::None => spirv::ReductionKind::None,
            check_gpu::ReductionKind::Sum => spirv::ReductionKind::Sum,
            check_gpu::ReductionKind::Mean => spirv::ReductionKind::Mean,
        },
        gemm: spec.gemm.as_ref().map(|g| spirv::GemmSpec {
            batch: g.batch,
            m: g.m,
            n: g.n,
            k: g.k,
            a_input: g.a_input,
            b_input: g.b_input,
            a_trans: g.a_trans,
            b_trans: g.b_trans,
            a_batch_stride: g.a_batch_stride,
            b_batch_stride: g.b_batch_stride,
            bias_input: g.bias_input,
        }),
        body: spec.body.clone(),
    }
}

fn to_target_binding(b: &check_gpu::BufferBinding) -> spirv::BufferBinding {
    spirv::BufferBinding {
        binding: b.binding,
        name: b.name.clone(),
        element: match b.element {
            check_gpu::ElementType::F16 => spirv::ElementType::F16,
            check_gpu::ElementType::F32 => spirv::ElementType::F32,
            check_gpu::ElementType::F64 => spirv::ElementType::F64,
            check_gpu::ElementType::I32 => spirv::ElementType::I32,
            check_gpu::ElementType::U32 => spirv::ElementType::U32,
            check_gpu::ElementType::I64 => spirv::ElementType::I64,
            check_gpu::ElementType::U64 => spirv::ElementType::U64,
        },
        len: b.len,
        shape: b.shape.clone(),
        writable: b.writable,
    }
}

pub(crate) fn to_target_graphics_pipeline(
    spec: &check_gpu::GraphicsPipelineSpec,
) -> spirv::GraphicsPipelineSpec {
    spirv::GraphicsPipelineSpec {
        name: spec.name.clone(),
        vertex_fields: spec
            .vertex_fields
            .iter()
            .map(to_target_shader_field)
            .collect(),
        vertex_stride: spec.vertex_stride,
        uniform_fields: spec
            .uniform_fields
            .iter()
            .map(to_target_shader_field)
            .collect(),
        uniform_size: spec.uniform_size,
        interpolant_fields: spec
            .interpolant_fields
            .iter()
            .map(to_target_shader_field)
            .collect(),
        vertex_body: spec.vertex_body.clone(),
        fragment_body: spec.fragment_body.clone(),
    }
}

fn to_target_shader_field(f: &check_gpu::ShaderField) -> spirv::ShaderField {
    spirv::ShaderField {
        name: f.name.clone(),
        ty: match f.ty {
            check_gpu::ShaderType::F32 => spirv::ShaderType::F32,
            check_gpu::ShaderType::Vec2 => spirv::ShaderType::Vec2,
            check_gpu::ShaderType::Vec3 => spirv::ShaderType::Vec3,
            check_gpu::ShaderType::Vec4 => spirv::ShaderType::Vec4,
            check_gpu::ShaderType::I32 => spirv::ShaderType::I32,
            check_gpu::ShaderType::U32 => spirv::ShaderType::U32,
        },
        location: f.location,
        offset: f.offset,
    }
}

pub(crate) fn to_target_component_spec(
    spec: check_component::ComponentSpec,
) -> wasm_component::ComponentSpec {
    wasm_component::ComponentSpec {
        package: spec.package,
        world: spec.world,
        imports: spec
            .imports
            .into_iter()
            .map(|i| wasm_component::WitInterface {
                smith_name: i.smith_name,
                wit_name: i.wit_name,
                funcs: i.funcs.into_iter().map(to_target_wit_func).collect(),
            })
            .collect(),
        builtin_imports: spec.builtin_imports,
        exports: spec.exports.into_iter().map(to_target_wit_func).collect(),
        export_start_as_main: spec.export_start_as_main,
    }
}

fn to_target_wit_func(f: check_component::WitFunc) -> wasm_component::WitFunc {
    wasm_component::WitFunc {
        smith_name: f.smith_name,
        wit_name: f.wit_name,
        params: f
            .params
            .into_iter()
            .map(|(n, t)| (n, to_target_wit_type(t)))
            .collect(),
        result: f.result.map(to_target_wit_type),
        index: f.index,
    }
}

fn to_target_wit_type(t: check_component::WitType) -> wasm_component::WitType {
    match t {
        check_component::WitType::Bool => wasm_component::WitType::Bool,
        check_component::WitType::U8 => wasm_component::WitType::U8,
        check_component::WitType::S8 => wasm_component::WitType::S8,
        check_component::WitType::U16 => wasm_component::WitType::U16,
        check_component::WitType::S16 => wasm_component::WitType::S16,
        check_component::WitType::U32 => wasm_component::WitType::U32,
        check_component::WitType::S32 => wasm_component::WitType::S32,
        check_component::WitType::U64 => wasm_component::WitType::U64,
        check_component::WitType::S64 => wasm_component::WitType::S64,
        check_component::WitType::F32 => wasm_component::WitType::F32,
        check_component::WitType::F64 => wasm_component::WitType::F64,
        check_component::WitType::Char => wasm_component::WitType::Char,
        check_component::WitType::String => wasm_component::WitType::String,
        check_component::WitType::List(inner) => {
            wasm_component::WitType::List(Box::new(to_target_wit_type(*inner)))
        }
        check_component::WitType::Record { name, fields } => wasm_component::WitType::Record {
            name,
            fields: fields
                .into_iter()
                .map(|(n, ft)| (n, to_target_wit_type(ft)))
                .collect(),
        },
        check_component::WitType::Variant { name, cases } => wasm_component::WitType::Variant {
            name,
            cases: cases
                .into_iter()
                .map(|(n, ct)| (n, ct.map(to_target_wit_type)))
                .collect(),
        },
        check_component::WitType::Option(inner) => {
            wasm_component::WitType::Option(Box::new(to_target_wit_type(*inner)))
        }
        check_component::WitType::Result { ok, err } => wasm_component::WitType::Result {
            ok: ok.map(|t| Box::new(to_target_wit_type(*t))),
            err: err.map(|t| Box::new(to_target_wit_type(*t))),
        },
        check_component::WitType::Range { base, min, max } => wasm_component::WitType::Range {
            base: Box::new(to_target_wit_type(*base)),
            min,
            max,
        },
    }
}
