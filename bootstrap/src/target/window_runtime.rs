//! Native windowing & GPU presentation host runtime and binary wire protocol.
//!
//! Connects compiled native Smith executables (`std.window` and `std.gpu`
//! graphics pipelines/meshes/frames) to [`super::window::NativeWindow`] with
//! zero external crate dependencies:
//!
//! - **macOS**: Cocoa `NSWindow` + `CAMetalLayer` + Metal drawable presentation
//!   (served on `smith`'s main thread so AppKit's main-thread invariant holds).
//! - **Linux**: Pure-Rust Wayland wire protocol + Vulkan offscreen presented
//!   via `wl_shm`.
//! - **Windows**: Win32 + Vulkan swapchain.
//! - **Headless / CI fallback**: when no display server is available (or
//!   `SMITH_WINDOW_DISABLE=1`), no channel is attached and the executable
//!   returns `.close` cleanly without hanging or crashing.

use std::collections::HashMap;
use std::io::{self, Read, Write};

use super::msl::{self, CompiledMslGraphicsPipeline};
use super::spirv::{self, CompiledGraphicsPipeline, GraphicsPipelineSpec, ShaderField, ShaderType};
use super::window::{
    NativeWindow, PointerButton, WindowConfig, WindowEvent, WindowFrame, WindowKey,
};

/// File descriptor used on Unix to connect a native Smith executable to the
/// windowing & presentation server started by `smith run` (only touched when
/// `SMITH_WINDOW_FD=1` is set in the child environment).
pub const WINDOW_FD: i32 = 101;

/// Binary protocol opcodes (little-endian `u32`).
pub const OP_WIN_CREATE: u32 = 1;
pub const OP_WIN_CLOSE: u32 = 2;
pub const OP_WIN_NEXT_EVENT: u32 = 3;
pub const OP_WIN_REQUEST_REDRAW: u32 = 4;
pub const OP_WIN_BEGIN_FRAME: u32 = 5;
pub const OP_WIN_END_FRAME: u32 = 6;
pub const OP_WIN_UPLOAD_MESH: u32 = 7;
pub const OP_WIN_REGISTER_PIPELINE: u32 = 8;
pub const OP_WIN_DRAW: u32 = 9;
pub const OP_WIN_CLEAR: u32 = 10;
pub const OP_WIN_UPLOAD_TEXTURE: u32 = 11;
pub const OP_WIN_UPDATE_TEXTURE: u32 = 12;
pub const OP_WIN_DRAW_TEXTURE: u32 = 13;
pub const OP_WIN_BLIT_BUFFER_TO_TEXTURE: u32 = 14;
pub const OP_WIN_BLIT_SHARED_SURFACE: u32 = 15;
pub const OP_WIN_FREE_MESH: u32 = 16;

/// Shared GPU surface kinds for `OP_WIN_BLIT_SHARED_SURFACE`.
pub const SHARED_SURFACE_IOSURFACE: u32 = 1;

/// Shader payload kind embedded inside a compiled native executable for
/// `OP_WIN_REGISTER_PIPELINE`.
pub const GRAPHICS_SHADER_SPIRV: u32 = 0;
pub const GRAPHICS_SHADER_MSL: u32 = 1;

/// Maximum untrusted wire lengths accepted by [`serve_stream_with_backend`].
pub const MAX_TITLE_BYTES: usize = 4 * 1024;
pub const MAX_VERTEX_FIELDS: usize = 256;
pub const MAX_SHADER_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_ENTRY_BYTES: usize = 1024;
pub const MAX_MESH_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_TEXTURE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_UNIFORM_BYTES: usize = 64 * 1024;
/// Host-side mesh cache byte budget before least-recently-used unreferenced
/// meshes are evicted.
pub const MAX_CACHED_MESH_BYTES: usize = 32 * 1024 * 1024;

fn shader_type_to_u32(ty: ShaderType) -> u32 {
    match ty {
        ShaderType::F32 => 0,
        ShaderType::I32 => 1,
        ShaderType::U32 => 2,
        ShaderType::Vec2 => 3,
        ShaderType::Vec3 => 4,
        ShaderType::Vec4 => 5,
    }
}

fn u32_to_shader_type(v: u32) -> Option<ShaderType> {
    match v {
        0 => Some(ShaderType::F32),
        1 => Some(ShaderType::I32),
        2 => Some(ShaderType::U32),
        3 => Some(ShaderType::Vec2),
        4 => Some(ShaderType::Vec3),
        5 => Some(ShaderType::Vec4),
        _ => None,
    }
}

/// Encodes a compiled graphics pipeline (`GraphicsPipelineSpec`) into the
/// exact `OP_WIN_REGISTER_PIPELINE` request payload embedded into a native
/// executable's read-only data section.
///
/// Format (all little-endian):
/// `[op: u32 = OP_WIN_REGISTER_PIPELINE]`
/// `[shader_kind: u32 (0 = SPIR-V, 1 = MSL)]`
/// `[vertex_stride: u32]`
/// `[uniform_size: u32]`
/// `[has_uniforms: u32 (0/1)]`
/// `[vertex_field_count: u32]`
/// For each vertex field: `[ty: u32][location: u32][offset: u32]`
/// If `shader_kind == GRAPHICS_SHADER_SPIRV`:
///   `[vs_len: u32][fs_len: u32][vs_bytes][fs_bytes]`
/// If `shader_kind == GRAPHICS_SHADER_MSL`:
///   `[vs_entry_len: u32][fs_entry_len: u32][src_len: u32][vs_entry][fs_entry][src_bytes]`
pub fn encode_graphics_pipeline_blob(
    spec: &GraphicsPipelineSpec,
    is_msl: bool,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    out.extend_from_slice(&OP_WIN_REGISTER_PIPELINE.to_le_bytes());
    out.extend_from_slice(
        &(if is_msl {
            GRAPHICS_SHADER_MSL
        } else {
            GRAPHICS_SHADER_SPIRV
        })
        .to_le_bytes(),
    );
    out.extend_from_slice(&spec.vertex_stride.to_le_bytes());
    out.extend_from_slice(&spec.uniform_size.to_le_bytes());
    out.extend_from_slice(&u32::from(!spec.uniform_fields.is_empty()).to_le_bytes());
    out.extend_from_slice(&(spec.vertex_fields.len() as u32).to_le_bytes());
    for field in &spec.vertex_fields {
        out.extend_from_slice(&shader_type_to_u32(field.ty).to_le_bytes());
        out.extend_from_slice(&field.location.to_le_bytes());
        out.extend_from_slice(&field.offset.to_le_bytes());
    }
    if is_msl {
        let compiled = msl::emit_graphics_pipeline(spec)?;
        let vs_entry = compiled.vertex_entry().as_bytes();
        let fs_entry = compiled.fragment_entry().as_bytes();
        let src = compiled.source().as_bytes();
        out.extend_from_slice(&(vs_entry.len() as u32).to_le_bytes());
        out.extend_from_slice(&(fs_entry.len() as u32).to_le_bytes());
        out.extend_from_slice(&(src.len() as u32).to_le_bytes());
        out.extend_from_slice(vs_entry);
        out.extend_from_slice(fs_entry);
        out.extend_from_slice(src);
    } else {
        let compiled = spirv::emit_graphics_pipeline(spec)?;
        let vs = compiled.vertex_bytes();
        let fs = compiled.fragment_bytes();
        out.extend_from_slice(&(vs.len() as u32).to_le_bytes());
        out.extend_from_slice(&(fs.len() as u32).to_le_bytes());
        out.extend_from_slice(&vs);
        out.extend_from_slice(&fs);
    }
    Ok(out)
}

/// Encodes a [`WindowEvent`] into the fixed 5-word (`[tag, a, b, c, d]`)
/// little-endian wire payload returned by `OP_WIN_NEXT_EVENT`.
pub fn encode_window_event(ev: WindowEvent) -> [u32; 5] {
    match ev {
        WindowEvent::Close => [0, 0, 0, 0, 0],
        WindowEvent::Resize { width, height } => [1, width, height, 0, 0],
        WindowEvent::KeyDown(key) => {
            let (ktag, kcode) = encode_key(key);
            [2, ktag, kcode, 0, 0]
        }
        WindowEvent::KeyUp(key) => {
            let (ktag, kcode) = encode_key(key);
            [3, ktag, kcode, 0, 0]
        }
        WindowEvent::PointerMove { x, y } => [4, x.to_bits(), y.to_bits(), 0, 0],
        WindowEvent::PointerButton { button, pressed } => {
            let (btag, bother) = encode_button(button);
            [5, btag, bother, u32::from(pressed), 0]
        }
        WindowEvent::Redraw => [6, 0, 0, 0, 0],
    }
}

/// Decodes a 5-word wire payload back into a [`WindowEvent`].
pub fn decode_window_event(words: [u32; 5]) -> WindowEvent {
    match words[0] {
        0 => WindowEvent::Close,
        1 => WindowEvent::Resize {
            width: words[1],
            height: words[2],
        },
        2 => WindowEvent::KeyDown(decode_key(words[1], words[2])),
        3 => WindowEvent::KeyUp(decode_key(words[1], words[2])),
        4 => WindowEvent::PointerMove {
            x: f32::from_bits(words[1]),
            y: f32::from_bits(words[2]),
        },
        5 => WindowEvent::PointerButton {
            button: decode_button(words[1], words[2]),
            pressed: words[3] != 0,
        },
        6 => WindowEvent::Redraw,
        _ => WindowEvent::Close,
    }
}

fn encode_key(key: WindowKey) -> (u32, u32) {
    match key {
        WindowKey::Escape => (0, 0),
        WindowKey::Enter => (1, 0),
        WindowKey::Space => (2, 0),
        WindowKey::Backspace => (3, 0),
        WindowKey::Tab => (4, 0),
        WindowKey::Left => (5, 0),
        WindowKey::Right => (6, 0),
        WindowKey::Up => (7, 0),
        WindowKey::Down => (8, 0),
        WindowKey::Char(c) => (9, c),
        WindowKey::Code(c) => (10, c),
    }
}

fn decode_key(tag: u32, code: u32) -> WindowKey {
    match tag {
        0 => WindowKey::Escape,
        1 => WindowKey::Enter,
        2 => WindowKey::Space,
        3 => WindowKey::Backspace,
        4 => WindowKey::Tab,
        5 => WindowKey::Left,
        6 => WindowKey::Right,
        7 => WindowKey::Up,
        8 => WindowKey::Down,
        9 => WindowKey::Char(code),
        _ => WindowKey::Code(code),
    }
}

fn encode_button(btn: PointerButton) -> (u32, u32) {
    match btn {
        PointerButton::Left => (0, 0),
        PointerButton::Right => (1, 0),
        PointerButton::Middle => (2, 0),
        PointerButton::Other(n) => (3, n),
    }
}

fn decode_button(tag: u32, other: u32) -> PointerButton {
    match tag {
        0 => PointerButton::Left,
        1 => PointerButton::Right,
        2 => PointerButton::Middle,
        _ => PointerButton::Other(other),
    }
}

/// A registered graphics pipeline held on the host side of the window runtime.
#[derive(Clone, Debug)]
pub enum StoredPipeline {
    Spirv(CompiledGraphicsPipeline),
    Msl(CompiledMslGraphicsPipeline),
}

/// A single recorded mesh draw call passed to [`WindowBackend::present_frame`].
pub struct HostDraw<'a> {
    pub pipeline: &'a StoredPipeline,
    pub vertex_bytes: &'a [u8],
    pub vertex_count: u32,
    pub uniform_bytes: &'a [u8],
}

/// A single recorded 2D textured-quad draw call passed to
/// [`WindowBackend::present_frame_ops`].
pub struct HostTextureDraw<'a> {
    pub tex_id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba8: &'a [u8],
    pub min: [f32; 2],
    pub max: [f32; 2],
}

/// Ordered frame draw operation (mesh or 2D textured quad).
pub enum HostFrameOp<'a> {
    Mesh(HostDraw<'a>),
    Texture(HostTextureDraw<'a>),
}

/// Converts packed little-endian `f32` RGB pixels (`width * height * 12` bytes)
/// to clamped RGBA8 bytes (`width * height * 4` bytes, `alpha = 255`).
pub fn rgb_f32_bytes_to_rgba8(rgb_bytes: &[u8]) -> Vec<u8> {
    let n_pixels = rgb_bytes.len() / 12;
    let mut out = Vec::with_capacity(n_pixels * 4);
    let to_u8 = |x: f32| -> u8 {
        let c = if x > 0.0 {
            if x < 1.0 { x } else { 1.0 }
        } else {
            0.0
        };
        (c * 255.0 + 0.5) as u8
    };
    for p in rgb_bytes.chunks_exact(12) {
        let r = f32::from_le_bytes([p[0], p[1], p[2], p[3]]);
        let g = f32::from_le_bytes([p[4], p[5], p[6], p[7]]);
        let b = f32::from_le_bytes([p[8], p[9], p[10], p[11]]);
        out.push(to_u8(r));
        out.push(to_u8(g));
        out.push(to_u8(b));
        out.push(255);
    }
    out
}

/// Host windowing & presentation backend served by [`serve_stream_with_backend`].
pub trait WindowBackend {
    fn create(&mut self, config: &WindowConfig) -> Result<u64, String>;
    fn close(&mut self, win_id: u64);
    fn next_event(&mut self, win_id: u64) -> Result<WindowEvent, String>;
    fn request_redraw(&mut self, win_id: u64);
    fn window_size(&self, win_id: u64) -> Option<(u32, u32)>;
    fn present_frame(
        &mut self,
        win_id: u64,
        clear_color: [f32; 4],
        draws: &[HostDraw<'_>],
    ) -> Result<(), String>;

    fn upload_texture(
        &mut self,
        _tex_id: u64,
        _width: u32,
        _height: u32,
        _rgba8: &[u8],
    ) -> Result<(), String> {
        Ok(())
    }

    fn update_texture(
        &mut self,
        _tex_id: u64,
        _width: u32,
        _height: u32,
        _rgba8: &[u8],
    ) -> Result<(), String> {
        Ok(())
    }

    fn blit_buffer_to_texture(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        rgb_f32: &[u8],
    ) -> Result<(), String> {
        let rgba8 = rgb_f32_bytes_to_rgba8(rgb_f32);
        self.update_texture(tex_id, width, height, &rgba8)
    }

    /// Binds a cross-process GPU surface (such as a macOS `IOSurface`) directly
    /// to `tex_id` without copying any pixels over IPC. Returns `Ok(true)` when
    /// handled directly on the GPU, or `Ok(false)` to fall back to
    /// `OP_WIN_BLIT_BUFFER_TO_TEXTURE`.
    fn blit_shared_surface(
        &mut self,
        _tex_id: u64,
        _width: u32,
        _height: u32,
        _surface_kind: u32,
        _surface_id: u32,
    ) -> Result<bool, String> {
        Ok(false)
    }

    /// Returns `true` when `blit_buffer_to_texture` already updated the GPU
    /// texture directly and `serve_stream_with_backend` does not need to run
    /// CPU `rgb_f32_bytes_to_rgba8` conversion to keep `StoredTexture::rgba8`
    /// synchronized.
    fn gpu_blit_skips_cpu_rgba8(&self) -> bool {
        false
    }

    fn present_frame_ops(
        &mut self,
        win_id: u64,
        clear_color: [f32; 4],
        ops: &[HostFrameOp<'_>],
    ) -> Result<(), String> {
        let draws: Vec<HostDraw<'_>> = ops
            .iter()
            .filter_map(|op| match op {
                HostFrameOp::Mesh(d) => Some(HostDraw {
                    pipeline: d.pipeline,
                    vertex_bytes: d.vertex_bytes,
                    vertex_count: d.vertex_count,
                    uniform_bytes: d.uniform_bytes,
                }),
                HostFrameOp::Texture(_) => None,
            })
            .collect();
        self.present_frame(win_id, clear_color, &draws)
    }
}

/// Production [`WindowBackend`] backed by [`NativeWindow`] (Cocoa + Metal on
/// macOS, Wayland + Vulkan on Linux, Win32 + Vulkan on Windows).
pub struct NativeWindowBackend {
    windows: HashMap<u64, NativeWindow>,
    next_id: u64,
}

impl Default for NativeWindowBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeWindowBackend {
    pub fn new() -> Self {
        Self {
            windows: HashMap::new(),
            next_id: 1,
        }
    }
}

impl WindowBackend for NativeWindowBackend {
    fn create(&mut self, config: &WindowConfig) -> Result<u64, String> {
        let win = NativeWindow::open(config)?;
        let id = self.next_id;
        self.next_id += 1;
        self.windows.insert(id, win);
        Ok(id)
    }

    fn close(&mut self, win_id: u64) {
        self.windows.remove(&win_id);
    }

    fn next_event(&mut self, win_id: u64) -> Result<WindowEvent, String> {
        let Some(win) = self.windows.get_mut(&win_id) else {
            return Ok(WindowEvent::Close);
        };
        win.next_event()
    }

    fn request_redraw(&mut self, win_id: u64) {
        if let Some(win) = self.windows.get_mut(&win_id) {
            win.request_redraw();
        }
    }

    fn window_size(&self, win_id: u64) -> Option<(u32, u32)> {
        let win = self.windows.get(&win_id)?;
        Some((win.width(), win.height()))
    }

    fn upload_texture(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        rgba8: &[u8],
    ) -> Result<(), String> {
        for win in self.windows.values_mut() {
            win.sync_texture_rgba8(tex_id, width, height, rgba8)?;
        }
        Ok(())
    }

    fn update_texture(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        rgba8: &[u8],
    ) -> Result<(), String> {
        for win in self.windows.values_mut() {
            win.sync_texture_rgba8(tex_id, width, height, rgba8)?;
        }
        Ok(())
    }

    fn blit_buffer_to_texture(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        rgb_f32: &[u8],
    ) -> Result<(), String> {
        for win in self.windows.values_mut() {
            win.blit_buffer_to_texture(tex_id, width, height, rgb_f32)?;
        }
        Ok(())
    }

    fn blit_shared_surface(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        surface_kind: u32,
        surface_id: u32,
    ) -> Result<bool, String> {
        if self.windows.is_empty() {
            return Ok(false);
        }
        for win in self.windows.values_mut() {
            if !win.bind_shared_surface(tex_id, width, height, surface_kind, surface_id)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn gpu_blit_skips_cpu_rgba8(&self) -> bool {
        !self.windows.is_empty()
    }

    fn present_frame(
        &mut self,
        win_id: u64,
        clear_color: [f32; 4],
        draws: &[HostDraw<'_>],
    ) -> Result<(), String> {
        let ops: Vec<HostFrameOp<'_>> = draws
            .iter()
            .map(|d| {
                HostFrameOp::Mesh(HostDraw {
                    pipeline: d.pipeline,
                    vertex_bytes: d.vertex_bytes,
                    vertex_count: d.vertex_count,
                    uniform_bytes: d.uniform_bytes,
                })
            })
            .collect();
        self.present_frame_ops(win_id, clear_color, &ops)
    }

    fn present_frame_ops(
        &mut self,
        win_id: u64,
        clear_color: [f32; 4],
        ops: &[HostFrameOp<'_>],
    ) -> Result<(), String> {
        let Some(win) = self.windows.get_mut(&win_id) else {
            return Err(format!("unknown window handle {win_id}"));
        };
        let mut frame = WindowFrame::new(win.width(), win.height());
        frame.clear(clear_color);
        for op in ops {
            match op {
                HostFrameOp::Mesh(d) => match d.pipeline {
                    StoredPipeline::Spirv(p) => {
                        frame.draw_vulkan(p, d.vertex_bytes, d.vertex_count, d.uniform_bytes);
                    }
                    StoredPipeline::Msl(p) => {
                        frame.draw_metal(p, d.vertex_bytes, d.vertex_count, d.uniform_bytes);
                    }
                },
                HostFrameOp::Texture(td) => {
                    frame.draw_texture(td.tex_id, td.width, td.height, td.rgba8, td.min, td.max);
                }
            }
        }
        win.present_frame(&frame)
    }
}

struct StoredMesh {
    vertex_bytes: Vec<u8>,
    vertex_count: u32,
    last_used_frame: u64,
}

struct StoredTexture {
    width: u32,
    height: u32,
    rgba8: Vec<u8>,
}

enum PendingDraw {
    Mesh {
        pipeline_id: u64,
        mesh_id: u64,
        uniform_bytes: Vec<u8>,
    },
    Texture {
        tex_id: u64,
        min: [f32; 2],
        max: [f32; 2],
    },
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

fn read_bytes_capped<R: Read>(r: &mut R, len: usize, max: usize) -> io::Result<Vec<u8>> {
    if len > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("wire length {len} exceeds cap {max}"),
        ));
    }
    let mut buf = Vec::new();
    r.by_ref().take(len as u64).read_to_end(&mut buf)?;
    if buf.len() != len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated wire payload",
        ));
    }
    Ok(buf)
}

fn write_u32<W: Write>(w: &mut W, v: u32) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn write_u64<W: Write>(w: &mut W, v: u64) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn empty_shader_fn() -> crate::scalar::Function {
    crate::scalar::Function {
        name: String::new(),
        blocks: Vec::new(),
        types: Vec::new(),
        results: Vec::new(),
        cold: false,
    }
}

fn read_graphics_pipeline<R: Read>(r: &mut R) -> io::Result<Result<StoredPipeline, String>> {
    let shader_kind = read_u32(r)?;
    let vertex_stride = read_u32(r)?;
    let uniform_size = read_u32(r)?;
    let has_uniforms = read_u32(r)? != 0;
    let field_count = read_u32(r)? as usize;
    if field_count > MAX_VERTEX_FIELDS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("vertex field count {field_count} exceeds cap {MAX_VERTEX_FIELDS}"),
        ));
    }

    let mut vertex_fields = Vec::with_capacity(field_count);
    let mut bad_type = false;
    for i in 0..field_count {
        let ty_code = read_u32(r)?;
        let location = read_u32(r)?;
        let offset = read_u32(r)?;
        if let Some(ty) = u32_to_shader_type(ty_code) {
            vertex_fields.push(ShaderField {
                name: format!("v{i}"),
                ty,
                location,
                offset,
            });
        } else {
            bad_type = true;
        }
    }

    let uniform_fields = if has_uniforms {
        vec![ShaderField {
            name: "u0".to_string(),
            ty: ShaderType::F32,
            location: 0,
            offset: 0,
        }]
    } else {
        Vec::new()
    };

    let spec = GraphicsPipelineSpec {
        name: "runtime_pipeline".to_string(),
        vertex_fields,
        vertex_stride,
        uniform_fields,
        uniform_size,
        interpolant_fields: Vec::new(),
        vertex_body: empty_shader_fn(),
        fragment_body: empty_shader_fn(),
    };

    match shader_kind {
        GRAPHICS_SHADER_SPIRV => {
            let vs_len = read_u32(r)? as usize;
            let fs_len = read_u32(r)? as usize;
            if vs_len > MAX_SHADER_BYTES || fs_len > MAX_SHADER_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "SPIR-V shader length exceeds cap",
                ));
            }
            let vs_bytes = read_bytes_capped(r, vs_len, MAX_SHADER_BYTES)?;
            let fs_bytes = read_bytes_capped(r, fs_len, MAX_SHADER_BYTES)?;
            if bad_type {
                return Ok(Err("unknown vertex shader field type".to_string()));
            }
            if !vs_bytes.len().is_multiple_of(4) || !fs_bytes.len().is_multiple_of(4) {
                return Ok(Err(
                    "SPIR-V shader length is not a multiple of 4".to_string()
                ));
            }
            let vertex_words = vs_bytes
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            let fragment_words = fs_bytes
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            Ok(Ok(StoredPipeline::Spirv(CompiledGraphicsPipeline {
                spec,
                vertex_words,
                fragment_words,
            })))
        }
        GRAPHICS_SHADER_MSL => {
            let vs_entry_len = read_u32(r)? as usize;
            let fs_entry_len = read_u32(r)? as usize;
            let src_len = read_u32(r)? as usize;
            if vs_entry_len > MAX_ENTRY_BYTES
                || fs_entry_len > MAX_ENTRY_BYTES
                || src_len > MAX_SHADER_BYTES
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "MSL shader length exceeds cap",
                ));
            }
            let vs_entry_bytes = read_bytes_capped(r, vs_entry_len, MAX_ENTRY_BYTES)?;
            let fs_entry_bytes = read_bytes_capped(r, fs_entry_len, MAX_ENTRY_BYTES)?;
            let src_bytes = read_bytes_capped(r, src_len, MAX_SHADER_BYTES)?;
            if bad_type {
                return Ok(Err("unknown vertex shader field type".to_string()));
            }
            let Ok(vertex_entry) = String::from_utf8(vs_entry_bytes) else {
                return Ok(Err("invalid MSL vertex entry UTF-8".to_string()));
            };
            let Ok(fragment_entry) = String::from_utf8(fs_entry_bytes) else {
                return Ok(Err("invalid MSL fragment entry UTF-8".to_string()));
            };
            let Ok(source) = String::from_utf8(src_bytes) else {
                return Ok(Err("invalid MSL source UTF-8".to_string()));
            };
            Ok(Ok(StoredPipeline::Msl(CompiledMslGraphicsPipeline {
                spec,
                vertex_entry,
                fragment_entry,
                source,
            })))
        }
        _ => Ok(Err(format!("unknown graphics shader kind {shader_kind}"))),
    }
}

/// Serves windowing & graphics presentation requests over `stream` until EOF
/// or I/O error, returning the `backend` (useful for assertions in tests).
pub fn serve_stream_with_backend<S: Read + Write, B: WindowBackend>(
    mut stream: S,
    mut backend: B,
) -> B {
    let mut meshes: HashMap<u64, StoredMesh> = HashMap::new();
    let mut total_mesh_bytes: usize = 0;
    let mut frame_seq: u64 = 0;
    let mut pending_free_meshes: Vec<u64> = Vec::new();
    let mut pipelines: HashMap<u64, StoredPipeline> = HashMap::new();
    let mut textures: HashMap<u64, StoredTexture> = HashMap::new();
    let mut next_mesh_id: u64 = 1;
    let mut next_pipeline_id: u64 = 1;
    let mut next_texture_id: u64 = 1;

    let mut active_frame_win: Option<u64> = None;
    let mut frame_clear_color: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    let mut frame_draws: Vec<PendingDraw> = Vec::new();

    while let Ok(op) = read_u32(&mut stream) {
        let res: io::Result<()> = match op {
            OP_WIN_CREATE => (|| {
                let width = read_u32(&mut stream)?;
                let height = read_u32(&mut stream)?;
                let title_len = read_u32(&mut stream)? as usize;
                let title_bytes = read_bytes_capped(&mut stream, title_len, MAX_TITLE_BYTES)?;
                let title = String::from_utf8_lossy(&title_bytes).into_owned();
                let cfg = WindowConfig::new(title, width, height);
                match backend.create(&cfg) {
                    Ok(win_id) => {
                        write_u32(&mut stream, 1)?;
                        write_u64(&mut stream, win_id)?;
                    }
                    Err(_) => {
                        write_u32(&mut stream, 0)?;
                        write_u64(&mut stream, 0)?;
                    }
                }
                stream.flush()
            })(),
            OP_WIN_CLOSE => (|| {
                let win_id = read_u64(&mut stream)?;
                if active_frame_win == Some(win_id) {
                    active_frame_win = None;
                    frame_draws.clear();
                    for mid in pending_free_meshes.drain(..) {
                        if let Some(removed) = meshes.remove(&mid) {
                            total_mesh_bytes =
                                total_mesh_bytes.saturating_sub(removed.vertex_bytes.len());
                        }
                    }
                }
                backend.close(win_id);
                write_u32(&mut stream, 1)?;
                stream.flush()
            })(),
            OP_WIN_NEXT_EVENT => (|| {
                let win_id = read_u64(&mut stream)?;
                let ev = backend.next_event(win_id).unwrap_or(WindowEvent::Close);
                let words = encode_window_event(ev);
                for w in words {
                    write_u32(&mut stream, w)?;
                }
                stream.flush()
            })(),
            OP_WIN_REQUEST_REDRAW => (|| {
                let win_id = read_u64(&mut stream)?;
                backend.request_redraw(win_id);
                write_u32(&mut stream, 1)?;
                stream.flush()
            })(),
            OP_WIN_BEGIN_FRAME => (|| {
                let win_id = read_u64(&mut stream)?;
                if let Some((w, h)) = backend.window_size(win_id) {
                    active_frame_win = Some(win_id);
                    frame_clear_color = [0.0, 0.0, 0.0, 1.0];
                    frame_draws.clear();
                    write_u32(&mut stream, 1)?;
                    write_u32(&mut stream, w)?;
                    write_u32(&mut stream, h)?;
                } else {
                    active_frame_win = None;
                    frame_draws.clear();
                    write_u32(&mut stream, 0)?;
                    write_u32(&mut stream, 0)?;
                    write_u32(&mut stream, 0)?;
                }
                stream.flush()
            })(),
            OP_WIN_END_FRAME => (|| {
                let win_id = read_u64(&mut stream)?;
                let ok = if active_frame_win == Some(win_id) {
                    active_frame_win = None;
                    let mut ops: Vec<HostFrameOp<'_>> = Vec::with_capacity(frame_draws.len());
                    for d in &frame_draws {
                        match d {
                            PendingDraw::Mesh {
                                pipeline_id,
                                mesh_id,
                                uniform_bytes,
                            } => {
                                if let (Some(pipeline), Some(mesh)) =
                                    (pipelines.get(pipeline_id), meshes.get(mesh_id))
                                {
                                    ops.push(HostFrameOp::Mesh(HostDraw {
                                        pipeline,
                                        vertex_bytes: &mesh.vertex_bytes,
                                        vertex_count: mesh.vertex_count,
                                        uniform_bytes,
                                    }));
                                }
                            }
                            PendingDraw::Texture { tex_id, min, max } => {
                                if let Some(tex) = textures.get(tex_id) {
                                    ops.push(HostFrameOp::Texture(HostTextureDraw {
                                        tex_id: *tex_id,
                                        width: tex.width,
                                        height: tex.height,
                                        rgba8: &tex.rgba8,
                                        min: *min,
                                        max: *max,
                                    }));
                                }
                            }
                        }
                    }
                    let res = backend.present_frame_ops(win_id, frame_clear_color, &ops);
                    frame_draws.clear();
                    frame_seq = frame_seq.wrapping_add(1);
                    for mid in pending_free_meshes.drain(..) {
                        if let Some(removed) = meshes.remove(&mid) {
                            total_mesh_bytes =
                                total_mesh_bytes.saturating_sub(removed.vertex_bytes.len());
                        }
                    }
                    res.is_ok()
                } else {
                    false
                };
                write_u32(&mut stream, u32::from(ok))?;
                stream.flush()
            })(),
            OP_WIN_CLEAR => (|| {
                let r = f32::from_bits(read_u32(&mut stream)?);
                let g = f32::from_bits(read_u32(&mut stream)?);
                let b = f32::from_bits(read_u32(&mut stream)?);
                let a = f32::from_bits(read_u32(&mut stream)?);
                if active_frame_win.is_some() {
                    frame_clear_color = [r, g, b, a];
                }
                write_u32(&mut stream, 1)?;
                stream.flush()
            })(),
            OP_WIN_UPLOAD_MESH => (|| {
                let vertex_count = read_u32(&mut stream)?;
                let byte_len = read_u32(&mut stream)? as usize;
                let vertex_bytes = read_bytes_capped(&mut stream, byte_len, MAX_MESH_BYTES)?;
                let id = next_mesh_id;
                next_mesh_id += 1;
                total_mesh_bytes = total_mesh_bytes.saturating_add(vertex_bytes.len());
                meshes.insert(
                    id,
                    StoredMesh {
                        vertex_bytes,
                        vertex_count,
                        last_used_frame: frame_seq,
                    },
                );
                // Safety-net LRU eviction so host memory stays bounded even if
                // a client uploads per-frame meshes without sending OP_WIN_FREE_MESH.
                while total_mesh_bytes > MAX_CACHED_MESH_BYTES {
                    let evict_id = meshes
                        .iter()
                        .filter(|(mid, _)| {
                            **mid != id
                                && !frame_draws.iter().any(|d| {
                                    matches!(d, PendingDraw::Mesh { mesh_id, .. } if *mesh_id == **mid)
                                })
                        })
                        .min_by_key(|(mid, m)| (m.last_used_frame, **mid))
                        .map(|(&mid, _)| mid);
                    let Some(mid) = evict_id else {
                        break;
                    };
                    if let Some(removed) = meshes.remove(&mid) {
                        total_mesh_bytes =
                            total_mesh_bytes.saturating_sub(removed.vertex_bytes.len());
                    }
                }
                write_u32(&mut stream, 1)?;
                write_u64(&mut stream, id)?;
                stream.flush()
            })(),
            OP_WIN_FREE_MESH => (|| {
                let mesh_id = read_u64(&mut stream)?;
                let in_active_frame = active_frame_win.is_some()
                    && frame_draws.iter().any(
                        |d| matches!(d, PendingDraw::Mesh { mesh_id: mid, .. } if *mid == mesh_id),
                    );
                if in_active_frame {
                    pending_free_meshes.push(mesh_id);
                } else if let Some(removed) = meshes.remove(&mesh_id) {
                    total_mesh_bytes = total_mesh_bytes.saturating_sub(removed.vertex_bytes.len());
                }
                write_u32(&mut stream, 1)?;
                stream.flush()
            })(),
            OP_WIN_REGISTER_PIPELINE => (|| {
                match read_graphics_pipeline(&mut stream)? {
                    Ok(pipe) => {
                        let id = next_pipeline_id;
                        next_pipeline_id += 1;
                        pipelines.insert(id, pipe);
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
            OP_WIN_DRAW => (|| {
                let pipeline_id = read_u64(&mut stream)?;
                let mesh_id = read_u64(&mut stream)?;
                let uniform_len = read_u32(&mut stream)? as usize;
                let uniform_bytes = read_bytes_capped(&mut stream, uniform_len, MAX_UNIFORM_BYTES)?;
                if let Some(m) = meshes.get_mut(&mesh_id) {
                    m.last_used_frame = frame_seq;
                }
                if active_frame_win.is_some() {
                    frame_draws.push(PendingDraw::Mesh {
                        pipeline_id,
                        mesh_id,
                        uniform_bytes,
                    });
                }
                write_u32(&mut stream, 1)?;
                stream.flush()
            })(),
            OP_WIN_UPLOAD_TEXTURE => (|| {
                let width = read_u32(&mut stream)?;
                let height = read_u32(&mut stream)?;
                let byte_len = read_u32(&mut stream)? as usize;
                let rgb_bytes = read_bytes_capped(&mut stream, byte_len, MAX_TEXTURE_BYTES)?;
                let expected = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|n| n.checked_mul(12));
                if width > 0 && height > 0 && expected == Some(rgb_bytes.len()) {
                    let rgba8 = rgb_f32_bytes_to_rgba8(&rgb_bytes);
                    let id = next_texture_id;
                    next_texture_id += 1;
                    let ok = backend.upload_texture(id, width, height, &rgba8).is_ok();
                    if ok {
                        textures.insert(
                            id,
                            StoredTexture {
                                width,
                                height,
                                rgba8,
                            },
                        );
                        write_u32(&mut stream, 1)?;
                        write_u64(&mut stream, id)?;
                    } else {
                        write_u32(&mut stream, 0)?;
                        write_u64(&mut stream, 0)?;
                    }
                } else {
                    write_u32(&mut stream, 0)?;
                    write_u64(&mut stream, 0)?;
                }
                stream.flush()
            })(),
            OP_WIN_UPDATE_TEXTURE => (|| {
                let tex_id = read_u64(&mut stream)?;
                let width = read_u32(&mut stream)?;
                let height = read_u32(&mut stream)?;
                let byte_len = read_u32(&mut stream)? as usize;
                let rgb_bytes = read_bytes_capped(&mut stream, byte_len, MAX_TEXTURE_BYTES)?;
                let expected = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|n| n.checked_mul(12));
                let ok = if let Some(stored) = textures.get_mut(&tex_id)
                    && stored.width == width
                    && stored.height == height
                    && expected == Some(rgb_bytes.len())
                {
                    let rgba8 = rgb_f32_bytes_to_rgba8(&rgb_bytes);
                    let updated = backend
                        .update_texture(tex_id, width, height, &rgba8)
                        .is_ok();
                    if updated {
                        stored.rgba8 = rgba8;
                    }
                    updated
                } else {
                    false
                };
                write_u32(&mut stream, u32::from(ok))?;
                stream.flush()
            })(),
            OP_WIN_BLIT_BUFFER_TO_TEXTURE => (|| {
                let tex_id = read_u64(&mut stream)?;
                let width = read_u32(&mut stream)?;
                let height = read_u32(&mut stream)?;
                let byte_len = read_u32(&mut stream)? as usize;
                let rgb_bytes = read_bytes_capped(&mut stream, byte_len, MAX_TEXTURE_BYTES)?;
                let expected = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|n| n.checked_mul(12));
                let skip_cpu_rgba8 = backend.gpu_blit_skips_cpu_rgba8();
                let ok = if let Some(stored) = textures.get_mut(&tex_id)
                    && stored.width == width
                    && stored.height == height
                    && expected == Some(rgb_bytes.len())
                {
                    let blitted = backend
                        .blit_buffer_to_texture(tex_id, width, height, &rgb_bytes)
                        .is_ok();
                    if blitted && !skip_cpu_rgba8 {
                        stored.rgba8 = rgb_f32_bytes_to_rgba8(&rgb_bytes);
                    }
                    blitted
                } else {
                    false
                };
                write_u32(&mut stream, u32::from(ok))?;
                stream.flush()
            })(),
            OP_WIN_BLIT_SHARED_SURFACE => (|| {
                let tex_id = read_u64(&mut stream)?;
                let width = read_u32(&mut stream)?;
                let height = read_u32(&mut stream)?;
                let surface_kind = read_u32(&mut stream)?;
                let surface_id = read_u32(&mut stream)?;
                let ok = if let Some(stored) = textures.get(&tex_id)
                    && stored.width == width
                    && stored.height == height
                {
                    backend
                        .blit_shared_surface(tex_id, width, height, surface_kind, surface_id)
                        .unwrap_or(false)
                } else {
                    false
                };
                write_u32(&mut stream, u32::from(ok))?;
                stream.flush()
            })(),
            OP_WIN_DRAW_TEXTURE => (|| {
                let tex_id = read_u64(&mut stream)?;
                let min_x = f32::from_bits(read_u32(&mut stream)?);
                let min_y = f32::from_bits(read_u32(&mut stream)?);
                let max_x = f32::from_bits(read_u32(&mut stream)?);
                let max_y = f32::from_bits(read_u32(&mut stream)?);
                if active_frame_win.is_some() {
                    frame_draws.push(PendingDraw::Texture {
                        tex_id,
                        min: [min_x, min_y],
                        max: [max_x, max_y],
                    });
                }
                write_u32(&mut stream, 1)?;
                stream.flush()
            })(),
            _ => break,
        };
        if res.is_err() {
            break;
        }
    }
    backend
}

/// Serves windowing & GPU presentation requests using [`NativeWindowBackend`].
///
/// On macOS this MUST be called on the process's main thread so Cocoa
/// (`NSApplication` / `NSWindow`) runs on the main thread.
pub fn serve_stream_native<S: Read + Write>(stream: S) {
    let _ = serve_stream_with_backend(stream, NativeWindowBackend::new());
}

/// Returns whether a native display session is likely available on this host.
#[cfg(unix)]
fn display_available() -> bool {
    if std::env::var_os("SMITH_WINDOW_DISABLE").is_some_and(|v| v == "1" || v == "true") {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let xdg = std::env::var("XDG_RUNTIME_DIR").ok();
        let disp = std::env::var("WAYLAND_DISPLAY").ok();
        let Ok(path) = super::window::wayland::socket_path(xdg.as_deref(), disp.as_deref()) else {
            return false;
        };
        path.exists()
    }
    #[cfg(target_os = "macos")]
    {
        true
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        false
    }
}

/// Creates a Unix domain socketpair `(client, server)` for attaching the host
/// windowing server to a child native Smith executable at [`WINDOW_FD`].
///
/// Returns `None` cleanly when `SMITH_WINDOW_DISABLE=1` is set or when no
/// display server is available (e.g. headless Linux CI).
#[cfg(unix)]
pub fn try_pair_unix() -> Option<(
    std::os::unix::net::UnixStream,
    std::os::unix::net::UnixStream,
)> {
    if !display_available() {
        return None;
    }
    std::os::unix::net::UnixStream::pair().ok()
}
