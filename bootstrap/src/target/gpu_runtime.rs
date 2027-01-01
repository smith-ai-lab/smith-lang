//! Native GPU compute dispatch runtime and binary wire protocol.
//!
//! Connects compiled native Smith executables (`with device(gpu)` and
//! `std.gpu` persistent `Buffer[T]`) to the host machine's real GPU compute
//! backend with zero external crate dependencies:
//!
//! - **macOS**: Metal (`MetalContext` / `MetalBuffer` with
//!   `MTLResourceStorageModeShared` unified memory via `Metal.framework` +
//!   `libobjc.A.dylib`).
//! - **Linux / Windows**: Vulkan (`VulkanContext` / `VulkanBuffer` via
//!   `libvulkan.so.1` / `vulkan-1.dll`).
//! - **Headless / no-GPU fallback**: when no GPU/driver is available (or
//!   `SMITH_GPU_DISABLE=1`), no channel is opened and the native executable
//!   falls back cleanly to its compiled native CPU loops.

use std::io::{self, Read, Write};

use super::msl;
use super::spirv::{self, KernelSpec};
use super::vulkan::TransferStats;

/// File descriptor used on Unix to connect a native Smith executable to the
/// GPU compute server started by `smith run` (only touched when `SMITH_GPU_FD=1`
/// is set in the child environment).
pub const GPU_FD: i32 = 100;

/// Binary protocol opcodes (little-endian `u32`).
pub const OP_UPLOAD: u32 = 1;
pub const OP_DOWNLOAD: u32 = 2;
pub const OP_DOWNLOAD_PEEK: u32 = 3;
pub const OP_FREE: u32 = 4;
pub const OP_CHECK_KERNEL: u32 = 5;
pub const OP_REGISTER_KERNEL: u32 = 6;
pub const OP_DISPATCH: u32 = 7;

/// Shader payload kind embedded inside a compiled native executable.
pub const SHADER_KIND_SPIRV: u32 = 0;
pub const SHADER_KIND_MSL: u32 = 1;

/// Binding kind in `OP_DISPATCH`.
pub const BINDING_INLINE: u32 = 0;
pub const BINDING_RESIDENT: u32 = 1;
/// Resident GPU buffer bound at a static 64-bit byte offset stored in the
/// binding entry's `+16` word (used by the unified static workspace planner).
pub const BINDING_RESIDENT_OFFSET: u32 = 2;

/// Output mode in `OP_DISPATCH`.
pub const OUT_INLINE: u32 = 0;
pub const OUT_RESIDENT: u32 = 1;
/// Output written into a pre-allocated workspace GPU buffer at a compile-time
/// static byte offset. `out_ptr` points to a 16-byte `[ws_handle: u64, byte_offset: u64]`
/// pair, avoiding any per-dispatch GPU buffer allocation.
pub const OUT_WORKSPACE: u32 = 2;

/// Encodes a compiled GPU compute kernel (`KernelSpec`) into the exact
/// `OP_REGISTER_KERNEL` payload embedded into a native executable's read-only
/// data section.
///
/// Format (all little-endian):
/// `[op: u32 = OP_REGISTER_KERNEL]`
/// `[kernel_id: u32]`
/// `[shader_kind: u32 (0 = SPIR-V, 1 = MSL)]`
/// `[binding_count: u32]`
/// `[dispatch_x: u32][dispatch_y: u32][dispatch_z: u32]`
/// `[local_x: u32][local_y: u32][local_z: u32]`
/// `[entry_len: u32][shader_len: u32]`
/// `[entry_bytes: entry_len]`
/// `[shader_bytes: shader_len]`
pub fn encode_kernel_blob(
    kernel_id: u32,
    spec: &KernelSpec,
    is_msl: bool,
) -> Result<Vec<u8>, String> {
    let (shader_kind, binding_count, dispatch, local, entry, shader_bytes) = if is_msl {
        let compiled = msl::emit_kernel(spec)?;
        (
            SHADER_KIND_MSL,
            compiled.binding_count(),
            compiled.dispatch_groups(),
            compiled.threads_per_threadgroup(),
            compiled.entry_point().as_bytes().to_vec(),
            compiled.source().as_bytes().to_vec(),
        )
    } else {
        let compiled = spirv::emit_kernel(spec)?;
        let local = if spec.gemm.is_some() {
            (spirv::GEMM_TILE, spirv::GEMM_TILE, 1)
        } else {
            (
                spec.local_size[0].max(1),
                spec.local_size[1].max(1),
                spec.local_size[2].max(1),
            )
        };
        (
            SHADER_KIND_SPIRV,
            compiled.binding_count(),
            compiled.dispatch_groups(),
            local,
            b"main".to_vec(),
            compiled.bytes(),
        )
    };

    let mut out = Vec::with_capacity(48 + entry.len() + shader_bytes.len());
    out.extend_from_slice(&OP_REGISTER_KERNEL.to_le_bytes());
    out.extend_from_slice(&kernel_id.to_le_bytes());
    out.extend_from_slice(&shader_kind.to_le_bytes());
    out.extend_from_slice(&binding_count.to_le_bytes());
    out.extend_from_slice(&dispatch.0.to_le_bytes());
    out.extend_from_slice(&dispatch.1.to_le_bytes());
    out.extend_from_slice(&dispatch.2.to_le_bytes());
    out.extend_from_slice(&local.0.to_le_bytes());
    out.extend_from_slice(&local.1.to_le_bytes());
    out.extend_from_slice(&local.2.to_le_bytes());
    out.extend_from_slice(&(entry.len() as u32).to_le_bytes());
    out.extend_from_slice(&(shader_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&entry);
    out.extend_from_slice(&shader_bytes);
    Ok(out)
}

#[cfg(target_os = "macos")]
mod backend_impl {
    use std::collections::HashMap;

    use super::super::metal::{MetalBuffer, MetalContext, MetalPipeline};
    use super::super::vulkan::TransferStats;
    use super::SHADER_KIND_MSL;

    struct CachedPipeline {
        pipeline: MetalPipeline,
        dispatch: (u32, u32, u32),
        local: (u32, u32, u32),
    }

    pub struct GpuBackend {
        ctx: MetalContext,
        buffers: HashMap<u64, MetalBuffer>,
        pipelines: HashMap<u32, CachedPipeline>,
        next_id: u64,
    }

    impl GpuBackend {
        pub fn new() -> Option<Self> {
            let ctx = MetalContext::new()?;
            Some(Self {
                ctx,
                buffers: HashMap::new(),
                pipelines: HashMap::new(),
                next_id: 1,
            })
        }

        pub fn stats(&self) -> TransferStats {
            self.ctx.stats()
        }

        pub fn has_kernel(&self, kernel_id: u32) -> bool {
            self.pipelines.contains_key(&kernel_id)
        }

        pub fn upload(&mut self, bytes: &[u8]) -> Result<u64, String> {
            let buf = self.ctx.upload(bytes)?;
            let id = self.next_id;
            self.next_id += 1;
            self.buffers.insert(id, buf);
            Ok(id)
        }

        pub fn download(&mut self, id: u64, free_after: bool) -> Result<Vec<u8>, String> {
            let bytes = {
                let buf = self
                    .buffers
                    .get(&id)
                    .ok_or_else(|| format!("unknown GPU buffer handle {id}"))?;
                self.ctx.download(buf)?
            };
            if free_after && let Some(buf) = self.buffers.remove(&id) {
                self.ctx.destroy_buffer(buf);
            }
            Ok(bytes)
        }

        pub fn free(&mut self, id: u64) {
            if let Some(buf) = self.buffers.remove(&id) {
                self.ctx.destroy_buffer(buf);
            }
        }

        #[allow(clippy::too_many_arguments)]
        pub fn register_kernel(
            &mut self,
            kernel_id: u32,
            shader_kind: u32,
            binding_count: u32,
            dispatch: (u32, u32, u32),
            local: (u32, u32, u32),
            entry: &[u8],
            shader_bytes: &[u8],
        ) -> Result<(), String> {
            if shader_kind != SHADER_KIND_MSL {
                return Err("Metal backend requires MSL shader payload".to_string());
            }
            let entry_str = std::str::from_utf8(entry)
                .map_err(|e| format!("invalid MSL entry point UTF-8: {e}"))?;
            let src_str = std::str::from_utf8(shader_bytes)
                .map_err(|e| format!("invalid MSL source UTF-8: {e}"))?;
            let pipeline = self
                .ctx
                .compile_pipeline_raw(src_str, entry_str, binding_count)?;
            if let Some(old) = self.pipelines.insert(
                kernel_id,
                CachedPipeline {
                    pipeline,
                    dispatch,
                    local,
                },
            ) {
                self.ctx.destroy_pipeline(old.pipeline);
            }
            Ok(())
        }

        pub fn dispatch_inline_or_resident(
            &mut self,
            kernel_id: u32,
            bindings: &[super::DispatchBinding],
            out_bytes: usize,
            keep_resident: bool,
        ) -> Result<super::DispatchOutput, String> {
            if !self.pipelines.contains_key(&kernel_id) {
                return Err(format!("unregistered GPU kernel {kernel_id}"));
            }
            for b in bindings {
                if let super::DispatchBinding::Resident(id) = b
                    && !self.buffers.contains_key(id)
                {
                    return Err(format!("unknown resident GPU buffer {id}"));
                }
            }
            let mut temps: Vec<MetalBuffer> = Vec::new();
            let mut out_buf: Option<MetalBuffer> = None;
            enum RefKind {
                Resident(u64),
                Temp(usize),
            }
            let res = (|| -> Result<super::DispatchOutput, String> {
                let mut order: Vec<RefKind> = Vec::with_capacity(bindings.len());
                for b in bindings {
                    match b {
                        super::DispatchBinding::Inline(data) => {
                            let buf = self.ctx.upload(data)?;
                            order.push(RefKind::Temp(temps.len()));
                            temps.push(buf);
                        }
                        super::DispatchBinding::Resident(id) => {
                            order.push(RefKind::Resident(*id));
                        }
                    }
                }

                let buf = self.ctx.alloc_buffer(out_bytes)?;
                out_buf = Some(buf);
                let cached = &self.pipelines[&kernel_id];
                let mut in_refs: Vec<&MetalBuffer> = Vec::with_capacity(order.len());
                for r in &order {
                    match r {
                        RefKind::Resident(id) => in_refs.push(&self.buffers[id]),
                        RefKind::Temp(idx) => in_refs.push(&temps[*idx]),
                    }
                }
                if keep_resident {
                    self.ctx.dispatch_batched(
                        &cached.pipeline,
                        &in_refs,
                        out_buf.as_mut().expect("allocated"),
                        cached.dispatch,
                        cached.local,
                    )?;
                } else {
                    self.ctx.dispatch(
                        &cached.pipeline,
                        &in_refs,
                        out_buf.as_mut().expect("allocated"),
                        cached.dispatch,
                        cached.local,
                    )?;
                }

                if keep_resident {
                    let id = self.next_id;
                    self.next_id += 1;
                    self.buffers.insert(id, out_buf.take().expect("allocated"));
                    Ok(super::DispatchOutput::Resident(id))
                } else {
                    let bytes = self.ctx.download(out_buf.as_ref().expect("allocated"))?;
                    Ok(super::DispatchOutput::Inline(bytes))
                }
            })();

            for t in temps {
                self.ctx.destroy_buffer(t);
            }
            if let Some(buf) = out_buf {
                self.ctx.destroy_buffer(buf);
            }
            res
        }
    }

    impl Drop for GpuBackend {
        fn drop(&mut self) {
            for (_, b) in self.buffers.drain() {
                self.ctx.destroy_buffer(b);
            }
            for (_, p) in self.pipelines.drain() {
                self.ctx.destroy_pipeline(p.pipeline);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod backend_impl {
    use std::collections::HashMap;

    use super::super::vulkan::{TransferStats, VulkanBuffer, VulkanContext, VulkanPipeline};
    use super::SHADER_KIND_SPIRV;

    struct CachedPipeline {
        pipeline: VulkanPipeline,
        dispatch: (u32, u32, u32),
    }

    pub struct GpuBackend {
        ctx: VulkanContext,
        buffers: HashMap<u64, VulkanBuffer>,
        pipelines: HashMap<u32, CachedPipeline>,
        next_id: u64,
    }

    impl GpuBackend {
        pub fn new() -> Option<Self> {
            let ctx = VulkanContext::new()?;
            Some(Self {
                ctx,
                buffers: HashMap::new(),
                pipelines: HashMap::new(),
                next_id: 1,
            })
        }

        pub fn stats(&self) -> TransferStats {
            self.ctx.stats()
        }

        pub fn has_kernel(&self, kernel_id: u32) -> bool {
            self.pipelines.contains_key(&kernel_id)
        }

        pub fn upload(&mut self, bytes: &[u8]) -> Result<u64, String> {
            let buf = self.ctx.upload(bytes)?;
            let id = self.next_id;
            self.next_id += 1;
            self.buffers.insert(id, buf);
            Ok(id)
        }

        pub fn download(&mut self, id: u64, free_after: bool) -> Result<Vec<u8>, String> {
            let bytes = {
                let buf = self
                    .buffers
                    .get(&id)
                    .ok_or_else(|| format!("unknown GPU buffer handle {id}"))?;
                self.ctx.download(buf)?
            };
            if free_after && let Some(buf) = self.buffers.remove(&id) {
                self.ctx.destroy_buffer(buf);
            }
            Ok(bytes)
        }

        pub fn free(&mut self, id: u64) {
            if let Some(buf) = self.buffers.remove(&id) {
                self.ctx.destroy_buffer(buf);
            }
        }

        #[allow(clippy::too_many_arguments)]
        pub fn register_kernel(
            &mut self,
            kernel_id: u32,
            shader_kind: u32,
            binding_count: u32,
            dispatch: (u32, u32, u32),
            _local: (u32, u32, u32),
            _entry: &[u8],
            shader_bytes: &[u8],
        ) -> Result<(), String> {
            if shader_kind != SHADER_KIND_SPIRV {
                return Err("Vulkan backend requires SPIR-V shader payload".to_string());
            }
            if !shader_bytes.len().is_multiple_of(4) {
                return Err("SPIR-V byte length is not a multiple of 4".to_string());
            }
            let words: Vec<u32> = shader_bytes
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            let pipeline = self.ctx.compile_pipeline_raw(&words, binding_count)?;
            if let Some(old) = self
                .pipelines
                .insert(kernel_id, CachedPipeline { pipeline, dispatch })
            {
                self.ctx.destroy_pipeline(old.pipeline);
            }
            Ok(())
        }

        pub fn dispatch_inline_or_resident(
            &mut self,
            kernel_id: u32,
            bindings: &[super::DispatchBinding],
            out_bytes: usize,
            keep_resident: bool,
        ) -> Result<super::DispatchOutput, String> {
            if !self.pipelines.contains_key(&kernel_id) {
                return Err(format!("unregistered GPU kernel {kernel_id}"));
            }
            for b in bindings {
                if let super::DispatchBinding::Resident(id) = b
                    && !self.buffers.contains_key(id)
                {
                    return Err(format!("unknown resident GPU buffer {id}"));
                }
            }
            let mut temps: Vec<VulkanBuffer> = Vec::new();
            let mut out_buf: Option<VulkanBuffer> = None;
            enum RefKind {
                Resident(u64),
                Temp(usize),
            }
            let res = (|| -> Result<super::DispatchOutput, String> {
                let mut order: Vec<RefKind> = Vec::with_capacity(bindings.len());
                for b in bindings {
                    match b {
                        super::DispatchBinding::Inline(data) => {
                            let buf = self.ctx.upload(data)?;
                            order.push(RefKind::Temp(temps.len()));
                            temps.push(buf);
                        }
                        super::DispatchBinding::Resident(id) => {
                            order.push(RefKind::Resident(*id));
                        }
                    }
                }

                let buf = self.ctx.alloc_buffer(out_bytes)?;
                out_buf = Some(buf);
                let cached = &self.pipelines[&kernel_id];
                let mut all_refs: Vec<&VulkanBuffer> = Vec::with_capacity(order.len() + 1);
                for r in &order {
                    match r {
                        RefKind::Resident(id) => all_refs.push(&self.buffers[id]),
                        RefKind::Temp(idx) => all_refs.push(&temps[*idx]),
                    }
                }
                all_refs.push(out_buf.as_ref().expect("allocated"));
                self.ctx
                    .dispatch(&cached.pipeline, &all_refs, cached.dispatch)?;

                if keep_resident {
                    let id = self.next_id;
                    self.next_id += 1;
                    self.buffers.insert(id, out_buf.take().expect("allocated"));
                    Ok(super::DispatchOutput::Resident(id))
                } else {
                    let bytes = self.ctx.download(out_buf.as_ref().expect("allocated"))?;
                    Ok(super::DispatchOutput::Inline(bytes))
                }
            })();

            for t in temps {
                self.ctx.destroy_buffer(t);
            }
            if let Some(buf) = out_buf {
                self.ctx.destroy_buffer(buf);
            }
            res
        }
    }

    impl Drop for GpuBackend {
        fn drop(&mut self) {
            for (_, b) in self.buffers.drain() {
                self.ctx.destroy_buffer(b);
            }
            for (_, p) in self.pipelines.drain() {
                self.ctx.destroy_pipeline(p.pipeline);
            }
        }
    }
}

pub use backend_impl::GpuBackend;

pub enum DispatchBinding {
    Inline(Vec<u8>),
    Resident(u64),
}

pub enum DispatchOutput {
    Inline(Vec<u8>),
    Resident(u64),
}

fn read_u32<R: Read>(r: &mut R) -> io::Result<u32> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64<R: Read>(r: &mut R) -> io::Result<u64> {
    let mut buf = [0u8; 8];
    r.read_exact(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

fn write_u32<W: Write>(w: &mut W, v: u32) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn write_u64<W: Write>(w: &mut W, v: u64) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

/// Serves GPU compute requests over `stream` until EOF or I/O error, returning
/// the accumulated [`TransferStats`].
pub fn serve_stream<S: Read + Write>(mut stream: S, mut backend: GpuBackend) -> TransferStats {
    while let Ok(op) = read_u32(&mut stream) {
        let res: io::Result<()> = match op {
            OP_UPLOAD => (|| {
                let byte_len = read_u32(&mut stream)? as usize;
                let mut data = vec![0u8; byte_len];
                stream.read_exact(&mut data)?;
                match backend.upload(&data) {
                    Ok(id) => {
                        write_u32(&mut stream, 1)?;
                        write_u64(&mut stream, id)?;
                    }
                    Err(_) => {
                        write_u32(&mut stream, 0)?;
                        write_u64(&mut stream, 0)?;
                    }
                }
                stream.flush()
            })(),
            OP_DOWNLOAD | OP_DOWNLOAD_PEEK => (|| {
                let id = read_u64(&mut stream)?;
                let expected_len = read_u32(&mut stream)? as usize;
                let free_after = op == OP_DOWNLOAD;
                match backend.download(id, free_after) {
                    Ok(bytes) if bytes.len() >= expected_len => {
                        write_u32(&mut stream, 1)?;
                        stream.write_all(&bytes[..expected_len])?;
                    }
                    _ => {
                        write_u32(&mut stream, 0)?;
                    }
                }
                stream.flush()
            })(),
            OP_FREE => (|| {
                let id = read_u64(&mut stream)?;
                backend.free(id);
                write_u32(&mut stream, 1)?;
                stream.flush()
            })(),
            OP_CHECK_KERNEL => (|| {
                let kernel_id = read_u32(&mut stream)?;
                let cached = u32::from(backend.has_kernel(kernel_id));
                write_u32(&mut stream, cached)?;
                stream.flush()
            })(),
            OP_REGISTER_KERNEL => (|| {
                let kernel_id = read_u32(&mut stream)?;
                let shader_kind = read_u32(&mut stream)?;
                let binding_count = read_u32(&mut stream)?;
                let dx = read_u32(&mut stream)?;
                let dy = read_u32(&mut stream)?;
                let dz = read_u32(&mut stream)?;
                let lx = read_u32(&mut stream)?;
                let ly = read_u32(&mut stream)?;
                let lz = read_u32(&mut stream)?;
                let entry_len = read_u32(&mut stream)? as usize;
                let shader_len = read_u32(&mut stream)? as usize;
                let mut entry = vec![0u8; entry_len];
                stream.read_exact(&mut entry)?;
                let mut shader = vec![0u8; shader_len];
                stream.read_exact(&mut shader)?;
                let ok = backend
                    .register_kernel(
                        kernel_id,
                        shader_kind,
                        binding_count,
                        (dx, dy, dz),
                        (lx, ly, lz),
                        &entry,
                        &shader,
                    )
                    .is_ok();
                write_u32(&mut stream, u32::from(ok))?;
                stream.flush()
            })(),
            OP_DISPATCH => (|| {
                let kernel_id = read_u32(&mut stream)?;
                let input_count = read_u32(&mut stream)? as usize;
                let out_mode = read_u32(&mut stream)?;
                let out_bytes = read_u32(&mut stream)? as usize;
                let mut bindings = Vec::with_capacity(input_count);
                for _ in 0..input_count {
                    let kind = read_u32(&mut stream)?;
                    let len_or_id = read_u64(&mut stream)?;
                    if kind == BINDING_RESIDENT {
                        bindings.push(DispatchBinding::Resident(len_or_id));
                    } else {
                        let mut data = vec![0u8; len_or_id as usize];
                        stream.read_exact(&mut data)?;
                        bindings.push(DispatchBinding::Inline(data));
                    }
                }
                let keep_resident = out_mode == OUT_RESIDENT;
                match backend.dispatch_inline_or_resident(
                    kernel_id,
                    &bindings,
                    out_bytes,
                    keep_resident,
                ) {
                    Ok(DispatchOutput::Inline(bytes)) if bytes.len() >= out_bytes => {
                        write_u32(&mut stream, 1)?;
                        stream.write_all(&bytes[..out_bytes])?;
                    }
                    Ok(DispatchOutput::Resident(id)) => {
                        write_u32(&mut stream, 1)?;
                        write_u64(&mut stream, id)?;
                    }
                    _ => {
                        write_u32(&mut stream, 0)?;
                    }
                }
                stream.flush()
            })(),
            _ => break,
        };
        if res.is_err() {
            break;
        }
    }
    backend.stats()
}

/// Starts a background GPU compute server thread connected to a Unix domain
/// socketpair, returning the client end (to pass to the child executable at
/// [`GPU_FD`]) and the server thread join handle.
///
/// Returns `None` cleanly when `SMITH_GPU_DISABLE=1` is set or when no GPU /
/// Vulkan ICD / Metal device is available on this machine.
#[cfg(unix)]
pub fn try_start_unix() -> Option<(
    std::os::unix::net::UnixStream,
    std::thread::JoinHandle<TransferStats>,
)> {
    if std::env::var_os("SMITH_GPU_DISABLE").is_some_and(|v| v == "1" || v == "true") {
        return None;
    }
    let (client, server) = std::os::unix::net::UnixStream::pair().ok()?;
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<bool>(1);
    let handle = std::thread::spawn(move || {
        let Some(backend) = GpuBackend::new() else {
            let _ = ready_tx.send(false);
            return TransferStats::default();
        };
        let _ = ready_tx.send(true);
        serve_stream(server, backend)
    });
    match ready_rx.recv() {
        Ok(true) => Some((client, handle)),
        _ => {
            drop(client);
            let _ = handle.join();
            None
        }
    }
}
