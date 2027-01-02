//! Optional backend hooks registered by the outer compiler driver so
//! `smith-check` remains strictly decoupled from target code generators.

use std::sync::OnceLock;

use smith_scalar::scalar::Program;

use crate::gpu::{GraphicsPipelineSpec, KernelSpec};

/// Backend hooks for GPU shader validation/blob encoding and WebAssembly
/// built-in import discovery. When `smith-check` is used standalone without
/// backends, a default no-op implementation is active.
pub trait TargetHooks: Send + Sync {
    /// Validates a compute kernel against GPU shader backends, returning
    /// diagnostic messages for any backend that cannot emit it.
    fn validate_gpu_kernel(&self, _spec: &KernelSpec) -> Vec<String> {
        Vec::new()
    }

    /// Encodes a GPU compute kernel into an embedded backend shader blob.
    fn encode_compute_kernel(
        &self,
        _kernel_id: u32,
        _spec: &KernelSpec,
        _is_msl: bool,
    ) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }

    /// Encodes a GPU graphics pipeline into an embedded backend shader blob.
    fn encode_graphics_pipeline(
        &self,
        _spec: &GraphicsPipelineSpec,
        _is_msl: bool,
    ) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }

    /// Lists the built-in core WebAssembly imports required by `program`.
    fn wasm_builtin_imports(&self, _program: &Program) -> Vec<(&'static str, &'static str)> {
        Vec::new()
    }
}

struct NoopTargetHooks;

impl TargetHooks for NoopTargetHooks {}

static NOOP_HOOKS: NoopTargetHooks = NoopTargetHooks;
static HOOKS: OnceLock<&'static dyn TargetHooks> = OnceLock::new();

/// Registers the process-wide backend hooks (no-op if already registered).
#[inline]
pub fn register(hooks: &'static dyn TargetHooks) {
    let _ = HOOKS.set(hooks);
}

/// Returns the active backend hooks (or the default no-op hooks when standalone).
#[inline]
pub(crate) fn get() -> &'static dyn TargetHooks {
    HOOKS.get().copied().unwrap_or(&NOOP_HOOKS)
}
