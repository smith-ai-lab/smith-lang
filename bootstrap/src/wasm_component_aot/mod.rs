//! WebAssembly Component Model AOT decoder and Canonical ABI lowering.
//!
//! Decodes Wasm Component binaries (`\0asm\x0d\x00\x01\x00`), resolves core
//! instances, aliases, indirect-table trampolines, resource handle tables, and
//! Canonical ABI lift/lower adapters, and lowers them directly into Smith's
//! `scalar::Program` IR for native AOT compilation without `wasmtime` or Node.js.

pub mod abi;
pub mod decode;
pub mod lower;

pub use abi::{
    CabiEmitCtx, ComponentValue, MAX_FLAT_PARAMS, MAX_FLAT_RESULTS, ResolvedFuncType, ResolvedType,
    align_to, cabi_join, decode_wire_value, discriminant_size, flags_u32_count, record_layout,
    valtype_to_scalar, variant_layout,
};
pub use decode::{
    Alias, AliasTarget, COMPONENT_HEADER, Canon, CanonOpt, CanonOptions, ComponentDecl,
    ComponentDecodeError, ComponentEvent, ComponentExport, ComponentFuncResults, ComponentFuncType,
    ComponentImport, ComponentInstanceExpr, ComponentStart, ComponentTypeDef, ComponentValType,
    CoreInstanceExpr, CoreSort, CoreTypeDef, ExternDesc, InstanceDecl, PrimValType, Sort,
    StringEncoding, TypeBound, VariantCase, WasmComponent, decode_component, is_component_binary,
    validate_component_structure,
};
pub use lower::{
    ComponentHostBuilder, ComponentHostContext, ComponentHostImports, ComponentLowerError,
    LoweredComponent, LoweredComponentExport, LoweredComponentImport, lower_component,
    lower_component_embeddable, lower_component_with_hosts,
};

use crate::scalar::Program;
use crate::wasm_lower::{EmbedOptions, EmbeddableProgram};

/// Decodes and lowers a raw WebAssembly Component binary directly into a
/// well-formed `scalar::Program` using built-in host imports.
pub fn lower_component_bytes(bytes: &[u8]) -> Result<LoweredComponent, String> {
    let comp = decode_component(bytes).map_err(|e| e.to_string())?;
    lower_component(&comp).map_err(|e| e.to_string())
}

/// Decodes and lowers a raw WebAssembly Component binary directly into a
/// `scalar::Program` using custom component host imports.
pub fn lower_component_bytes_with_hosts(
    bytes: &[u8],
    hosts: &ComponentHostImports,
) -> Result<LoweredComponent, String> {
    let comp = decode_component(bytes).map_err(|e| e.to_string())?;
    lower_component_with_hosts(&comp, hosts).map_err(|e| e.to_string())
}

/// Decodes and lowers a raw WebAssembly Component binary into an embeddable
/// C-ABI static library (`EmbeddableProgram`).
pub fn lower_component_bytes_embeddable(
    bytes: &[u8],
    opts: &EmbedOptions,
) -> Result<EmbeddableProgram, String> {
    let comp = decode_component(bytes).map_err(|e| e.to_string())?;
    lower_component_embeddable(&comp, opts).map_err(|e| e.to_string())
}

/// Decodes and lowers a raw WebAssembly Component binary into its `scalar::Program`.
pub fn component_bytes_to_program(bytes: &[u8]) -> Result<Program, String> {
    Ok(lower_component_bytes(bytes)?.into_program())
}
