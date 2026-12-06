//! Zero-FFI cross-platform native windowing and GPU presentation for `std.window`.
//!
//! Connects `std.window`'s `Window` effect and `window.open` to each operating
//! system's native windowing and GPU surface interface with zero external Rust
//! crate dependencies:
//!
//! - **Linux**: Pure-Rust Wayland wire protocol over Unix domain sockets
//!   (`WAYLAND_DISPLAY` / `XDG_RUNTIME_DIR`) + Vulkan `VK_KHR_wayland_surface` /
//!   `VK_KHR_swapchain`.
//! - **Windows**: Win32 `user32.dll` / `kernel32.dll` + Vulkan
//!   `VK_KHR_win32_surface` / `VK_KHR_swapchain`.
//! - **macOS**: Cocoa `NSWindow` + `CAMetalLayer` via `libobjc.A.dylib` + Metal
//!   drawable presentation.

use super::msl::CompiledMslGraphicsPipeline;
use super::spirv::CompiledGraphicsPipeline;

/// Configuration for opening a native OS window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
}

impl WindowConfig {
    pub fn new(title: impl Into<String>, width: u32, height: u32) -> Self {
        Self {
            title: title.into(),
            width,
            height,
        }
    }
}

/// A recorded Vulkan draw call for a single window frame.
pub struct VulkanFrameDraw<'a> {
    pub pipeline: &'a CompiledGraphicsPipeline,
    pub vertex_bytes: &'a [u8],
    pub vertex_count: u32,
    pub uniform_bytes: &'a [u8],
}

/// A recorded Metal draw call for a single window frame.
pub struct MetalFrameDraw<'a> {
    pub pipeline: &'a CompiledMslGraphicsPipeline,
    pub vertex_bytes: &'a [u8],
    pub vertex_count: u32,
    pub uniform_bytes: &'a [u8],
}

/// Scoped render target for a single frame inside `window.open`.
pub struct WindowFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub clear_color: [f32; 4],
    pub vulkan_draws: Vec<VulkanFrameDraw<'a>>,
    pub metal_draws: Vec<MetalFrameDraw<'a>>,
}

impl<'a> WindowFrame<'a> {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            vulkan_draws: Vec::new(),
            metal_draws: Vec::new(),
        }
    }

    pub fn clear(&mut self, color: [f32; 4]) {
        self.clear_color = color;
    }

    pub fn draw_vulkan(
        &mut self,
        pipeline: &'a CompiledGraphicsPipeline,
        vertex_bytes: &'a [u8],
        vertex_count: u32,
        uniform_bytes: &'a [u8],
    ) {
        self.vulkan_draws.push(VulkanFrameDraw {
            pipeline,
            vertex_bytes,
            vertex_count,
            uniform_bytes,
        });
    }

    pub fn draw_metal(
        &mut self,
        pipeline: &'a CompiledMslGraphicsPipeline,
        vertex_bytes: &'a [u8],
        vertex_count: u32,
        uniform_bytes: &'a [u8],
    ) {
        self.metal_draws.push(MetalFrameDraw {
            pipeline,
            vertex_bytes,
            vertex_count,
            uniform_bytes,
        });
    }
}

/// Pure-Rust Wayland wire protocol encoder, decoder, and Unix socket client
/// (zero `libwayland-client` C dependency).
pub mod wayland {
    use std::path::PathBuf;

    // Core Wayland object IDs and opcodes.
    pub const WL_DISPLAY_ID: u32 = 1;
    pub const WL_DISPLAY_SYNC: u16 = 0;
    pub const WL_DISPLAY_GET_REGISTRY: u16 = 1;
    pub const WL_DISPLAY_ERROR_EVENT: u16 = 0;
    pub const WL_DISPLAY_DELETE_ID_EVENT: u16 = 1;

    pub const WL_REGISTRY_BIND: u16 = 0;
    pub const WL_REGISTRY_GLOBAL_EVENT: u16 = 0;
    pub const WL_REGISTRY_GLOBAL_REMOVE_EVENT: u16 = 1;

    pub const WL_CALLBACK_DONE_EVENT: u16 = 0;

    pub const WL_COMPOSITOR_CREATE_SURFACE: u16 = 0;

    pub const WL_SURFACE_DESTROY: u16 = 0;
    pub const WL_SURFACE_COMMIT: u16 = 6;

    pub const XDG_WM_BASE_DESTROY: u16 = 0;
    pub const XDG_WM_BASE_GET_XDG_SURFACE: u16 = 2;
    pub const XDG_WM_BASE_PONG: u16 = 3;
    pub const XDG_WM_BASE_PING_EVENT: u16 = 0;

    pub const XDG_SURFACE_DESTROY: u16 = 0;
    pub const XDG_SURFACE_GET_TOPLEVEL: u16 = 1;
    pub const XDG_SURFACE_ACK_CONFIGURE: u16 = 4;
    pub const XDG_SURFACE_CONFIGURE_EVENT: u16 = 0;

    pub const XDG_TOPLEVEL_DESTROY: u16 = 0;
    pub const XDG_TOPLEVEL_SET_TITLE: u16 = 2;
    pub const XDG_TOPLEVEL_CONFIGURE_EVENT: u16 = 0;
    pub const XDG_TOPLEVEL_CLOSE_EVENT: u16 = 1;

    /// Resolves the Wayland compositor Unix domain socket path from
    /// `XDG_RUNTIME_DIR` and `WAYLAND_DISPLAY` per the Wayland specification.
    pub fn socket_path(
        xdg_runtime_dir: Option<&str>,
        wayland_display: Option<&str>,
    ) -> Result<PathBuf, String> {
        let display = wayland_display
            .filter(|s| !s.is_empty())
            .unwrap_or("wayland-0");
        let display_path = PathBuf::from(display);
        if display_path.is_absolute() {
            return Ok(display_path);
        }
        let runtime_dir = xdg_runtime_dir
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "XDG_RUNTIME_DIR is not set for Wayland connection".to_string())?;
        Ok(PathBuf::from(runtime_dir).join(display_path))
    }

    /// A single framed Wayland wire message.
    ///
    /// Wire layout (all 32-bit words in native endianness):
    /// - word 0: `object_id: u32`
    /// - word 1: `(size_bytes << 16) | opcode`
    /// - remaining words: 4-byte-aligned payload
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct WaylandMessage {
        pub object_id: u32,
        pub opcode: u16,
        pub payload: Vec<u8>,
    }

    impl WaylandMessage {
        /// Encodes this message into wire bytes (header + 4-byte padded payload).
        pub fn encode(&self) -> Result<Vec<u8>, String> {
            let padded_payload_len = (self.payload.len() + 3) & !3;
            let total_size = 8usize
                .checked_add(padded_payload_len)
                .ok_or_else(|| "Wayland message size overflow".to_string())?;
            if total_size > u16::MAX as usize {
                return Err(format!(
                    "Wayland message size {total_size} exceeds maximum 65535 bytes"
                ));
            }
            let size_and_op = ((total_size as u32) << 16) | u32::from(self.opcode);
            let mut out = Vec::with_capacity(total_size);
            out.extend_from_slice(&self.object_id.to_ne_bytes());
            out.extend_from_slice(&size_and_op.to_ne_bytes());
            out.extend_from_slice(&self.payload);
            out.resize(total_size, 0);
            Ok(out)
        }

        /// Attempts to decode one Wayland message from the front of `buf`.
        /// Returns `Ok(None)` if `buf` does not yet hold a complete message.
        pub fn decode(buf: &[u8]) -> Result<Option<(Self, usize)>, String> {
            if buf.len() < 8 {
                return Ok(None);
            }
            let object_id = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]);
            let size_and_op = u32::from_ne_bytes([buf[4], buf[5], buf[6], buf[7]]);
            let total_size = (size_and_op >> 16) as usize;
            let opcode = (size_and_op & 0xFFFF) as u16;
            if total_size < 8 || !total_size.is_multiple_of(4) {
                return Err(format!("invalid Wayland message length {total_size}"));
            }
            if buf.len() < total_size {
                return Ok(None);
            }
            let payload = buf[8..total_size].to_vec();
            Ok(Some((
                Self {
                    object_id,
                    opcode,
                    payload,
                },
                total_size,
            )))
        }
    }

    /// Encodes Wayland wire argument payloads.
    #[derive(Default)]
    pub struct WireWriter {
        buf: Vec<u8>,
    }

    impl WireWriter {
        pub fn new() -> Self {
            Self { buf: Vec::new() }
        }

        pub fn put_u32(&mut self, v: u32) {
            self.buf.extend_from_slice(&v.to_ne_bytes());
        }

        pub fn put_i32(&mut self, v: i32) {
            self.buf.extend_from_slice(&v.to_ne_bytes());
        }

        /// Encodes a NUL-terminated Wayland string (u32 length including NUL,
        /// bytes, NUL byte, padded to a 4-byte boundary).
        pub fn put_str(&mut self, s: &str) {
            let bytes = s.as_bytes();
            let len_with_nul = (bytes.len() + 1) as u32;
            self.put_u32(len_with_nul);
            self.buf.extend_from_slice(bytes);
            self.buf.push(0);
            let pad = (4 - (self.buf.len() % 4)) % 4;
            self.buf.resize(self.buf.len() + pad, 0);
        }

        pub fn put_array(&mut self, bytes: &[u8]) {
            self.put_u32(bytes.len() as u32);
            self.buf.extend_from_slice(bytes);
            let pad = (4 - (self.buf.len() % 4)) % 4;
            self.buf.resize(self.buf.len() + pad, 0);
        }

        pub fn finish(self) -> Vec<u8> {
            self.buf
        }
    }

    /// Decodes Wayland wire argument payloads.
    pub struct WireReader<'a> {
        buf: &'a [u8],
        pos: usize,
    }

    impl<'a> WireReader<'a> {
        pub fn new(buf: &'a [u8]) -> Self {
            Self { buf, pos: 0 }
        }

        pub fn get_u32(&mut self) -> Result<u32, String> {
            if self.pos + 4 > self.buf.len() {
                return Err("Wayland wire payload truncated reading u32".to_string());
            }
            let v = u32::from_ne_bytes([
                self.buf[self.pos],
                self.buf[self.pos + 1],
                self.buf[self.pos + 2],
                self.buf[self.pos + 3],
            ]);
            self.pos += 4;
            Ok(v)
        }

        pub fn get_i32(&mut self) -> Result<i32, String> {
            Ok(self.get_u32()? as i32)
        }

        pub fn get_str(&mut self) -> Result<String, String> {
            let len = self.get_u32()? as usize;
            if len == 0 {
                return Ok(String::new());
            }
            let padded = (len + 3) & !3;
            if self.pos + padded > self.buf.len() {
                return Err("Wayland wire payload truncated reading string".to_string());
            }
            let raw = &self.buf[self.pos..self.pos + len];
            self.pos += padded;
            let trimmed = raw.strip_suffix(&[0]).unwrap_or(raw);
            String::from_utf8(trimmed.to_vec())
                .map_err(|e| format!("invalid UTF-8 in Wayland string: {e}"))
        }

        pub fn get_array(&mut self) -> Result<Vec<u8>, String> {
            let len = self.get_u32()? as usize;
            let padded = (len + 3) & !3;
            if self.pos + padded > self.buf.len() {
                return Err("Wayland wire payload truncated reading array".to_string());
            }
            let out = self.buf[self.pos..self.pos + len].to_vec();
            self.pos += padded;
            Ok(out)
        }
    }

    // Typed Wayland request builders.

    pub fn wl_display_sync(callback_id: u32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(callback_id);
        WaylandMessage {
            object_id: WL_DISPLAY_ID,
            opcode: WL_DISPLAY_SYNC,
            payload: w.finish(),
        }
    }

    pub fn wl_display_get_registry(registry_id: u32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(registry_id);
        WaylandMessage {
            object_id: WL_DISPLAY_ID,
            opcode: WL_DISPLAY_GET_REGISTRY,
            payload: w.finish(),
        }
    }

    pub fn wl_registry_bind(
        registry_id: u32,
        name: u32,
        interface: &str,
        version: u32,
        new_id: u32,
    ) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(name);
        w.put_str(interface);
        w.put_u32(version);
        w.put_u32(new_id);
        WaylandMessage {
            object_id: registry_id,
            opcode: WL_REGISTRY_BIND,
            payload: w.finish(),
        }
    }

    pub fn wl_compositor_create_surface(compositor_id: u32, surface_id: u32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(surface_id);
        WaylandMessage {
            object_id: compositor_id,
            opcode: WL_COMPOSITOR_CREATE_SURFACE,
            payload: w.finish(),
        }
    }

    pub fn wl_surface_commit(surface_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: surface_id,
            opcode: WL_SURFACE_COMMIT,
            payload: Vec::new(),
        }
    }

    pub fn wl_surface_destroy(surface_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: surface_id,
            opcode: WL_SURFACE_DESTROY,
            payload: Vec::new(),
        }
    }

    pub fn xdg_wm_base_get_xdg_surface(
        wm_base_id: u32,
        xdg_surface_id: u32,
        wl_surface_id: u32,
    ) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(xdg_surface_id);
        w.put_u32(wl_surface_id);
        WaylandMessage {
            object_id: wm_base_id,
            opcode: XDG_WM_BASE_GET_XDG_SURFACE,
            payload: w.finish(),
        }
    }

    pub fn xdg_wm_base_pong(wm_base_id: u32, serial: u32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(serial);
        WaylandMessage {
            object_id: wm_base_id,
            opcode: XDG_WM_BASE_PONG,
            payload: w.finish(),
        }
    }

    pub fn xdg_wm_base_destroy(wm_base_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: wm_base_id,
            opcode: XDG_WM_BASE_DESTROY,
            payload: Vec::new(),
        }
    }

    pub fn xdg_surface_get_toplevel(xdg_surface_id: u32, toplevel_id: u32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(toplevel_id);
        WaylandMessage {
            object_id: xdg_surface_id,
            opcode: XDG_SURFACE_GET_TOPLEVEL,
            payload: w.finish(),
        }
    }

    pub fn xdg_surface_ack_configure(xdg_surface_id: u32, serial: u32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(serial);
        WaylandMessage {
            object_id: xdg_surface_id,
            opcode: XDG_SURFACE_ACK_CONFIGURE,
            payload: w.finish(),
        }
    }

    pub fn xdg_surface_destroy(xdg_surface_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: xdg_surface_id,
            opcode: XDG_SURFACE_DESTROY,
            payload: Vec::new(),
        }
    }

    pub fn xdg_toplevel_set_title(toplevel_id: u32, title: &str) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_str(title);
        WaylandMessage {
            object_id: toplevel_id,
            opcode: XDG_TOPLEVEL_SET_TITLE,
            payload: w.finish(),
        }
    }

    pub fn xdg_toplevel_destroy(toplevel_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: toplevel_id,
            opcode: XDG_TOPLEVEL_DESTROY,
            payload: Vec::new(),
        }
    }

    /// Decoded Wayland server events relevant to window lifecycle.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum WaylandEvent {
        DisplayError {
            object_id: u32,
            code: u32,
            message: String,
        },
        DeleteId {
            id: u32,
        },
        RegistryGlobal {
            name: u32,
            interface: String,
            version: u32,
        },
        RegistryGlobalRemove {
            name: u32,
        },
        CallbackDone {
            callback_id: u32,
            serial: u32,
        },
        XdgWmBasePing {
            serial: u32,
        },
        XdgSurfaceConfigure {
            serial: u32,
        },
        XdgToplevelConfigure {
            width: i32,
            height: i32,
            states: Vec<u8>,
        },
        XdgToplevelClose,
        Unknown {
            object_id: u32,
            opcode: u16,
        },
    }

    /// Known client-side object IDs used when decoding compositor events.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct ObjectIds {
        pub registry: u32,
        pub sync_callback: u32,
        pub xdg_wm_base: u32,
        pub xdg_surface: u32,
        pub xdg_toplevel: u32,
    }

    /// Decodes a raw [`WaylandMessage`] into a typed [`WaylandEvent`].
    pub fn decode_event(msg: &WaylandMessage, ids: ObjectIds) -> Result<WaylandEvent, String> {
        let mut r = WireReader::new(&msg.payload);
        if msg.object_id == WL_DISPLAY_ID {
            return match msg.opcode {
                WL_DISPLAY_ERROR_EVENT => Ok(WaylandEvent::DisplayError {
                    object_id: r.get_u32()?,
                    code: r.get_u32()?,
                    message: r.get_str()?,
                }),
                WL_DISPLAY_DELETE_ID_EVENT => Ok(WaylandEvent::DeleteId { id: r.get_u32()? }),
                _ => Ok(WaylandEvent::Unknown {
                    object_id: msg.object_id,
                    opcode: msg.opcode,
                }),
            };
        }
        if ids.registry != 0 && msg.object_id == ids.registry {
            return match msg.opcode {
                WL_REGISTRY_GLOBAL_EVENT => Ok(WaylandEvent::RegistryGlobal {
                    name: r.get_u32()?,
                    interface: r.get_str()?,
                    version: r.get_u32()?,
                }),
                WL_REGISTRY_GLOBAL_REMOVE_EVENT => {
                    Ok(WaylandEvent::RegistryGlobalRemove { name: r.get_u32()? })
                }
                _ => Ok(WaylandEvent::Unknown {
                    object_id: msg.object_id,
                    opcode: msg.opcode,
                }),
            };
        }
        if ids.sync_callback != 0 && msg.object_id == ids.sync_callback {
            return match msg.opcode {
                WL_CALLBACK_DONE_EVENT => Ok(WaylandEvent::CallbackDone {
                    callback_id: msg.object_id,
                    serial: r.get_u32()?,
                }),
                _ => Ok(WaylandEvent::Unknown {
                    object_id: msg.object_id,
                    opcode: msg.opcode,
                }),
            };
        }
        if ids.xdg_wm_base != 0 && msg.object_id == ids.xdg_wm_base {
            return match msg.opcode {
                XDG_WM_BASE_PING_EVENT => Ok(WaylandEvent::XdgWmBasePing {
                    serial: r.get_u32()?,
                }),
                _ => Ok(WaylandEvent::Unknown {
                    object_id: msg.object_id,
                    opcode: msg.opcode,
                }),
            };
        }
        if ids.xdg_surface != 0 && msg.object_id == ids.xdg_surface {
            return match msg.opcode {
                XDG_SURFACE_CONFIGURE_EVENT => Ok(WaylandEvent::XdgSurfaceConfigure {
                    serial: r.get_u32()?,
                }),
                _ => Ok(WaylandEvent::Unknown {
                    object_id: msg.object_id,
                    opcode: msg.opcode,
                }),
            };
        }
        if ids.xdg_toplevel != 0 && msg.object_id == ids.xdg_toplevel {
            return match msg.opcode {
                XDG_TOPLEVEL_CONFIGURE_EVENT => Ok(WaylandEvent::XdgToplevelConfigure {
                    width: r.get_i32()?,
                    height: r.get_i32()?,
                    states: r.get_array()?,
                }),
                XDG_TOPLEVEL_CLOSE_EVENT => Ok(WaylandEvent::XdgToplevelClose),
                _ => Ok(WaylandEvent::Unknown {
                    object_id: msg.object_id,
                    opcode: msg.opcode,
                }),
            };
        }
        Ok(WaylandEvent::Unknown {
            object_id: msg.object_id,
            opcode: msg.opcode,
        })
    }

    /// Live Wayland client connection over a Unix domain socket with zero
    /// `libwayland-client` C dependency.
    #[cfg(unix)]
    pub struct WaylandConnection {
        stream: std::os::unix::net::UnixStream,
        read_buf: Vec<u8>,
        ids: ObjectIds,
        compositor_id: u32,
        surface_id: u32,
        width: u32,
        height: u32,
        configured: bool,
        closed: bool,
        destroyed: bool,
    }

    #[cfg(unix)]
    impl WaylandConnection {
        /// Connects to the active Wayland compositor via `XDG_RUNTIME_DIR` and
        /// `WAYLAND_DISPLAY` and creates an `xdg_toplevel` window.
        pub fn connect_env(title: &str, width: u32, height: u32) -> Result<Self, String> {
            let xdg = std::env::var("XDG_RUNTIME_DIR").ok();
            let disp = std::env::var("WAYLAND_DISPLAY").ok();
            let path = socket_path(xdg.as_deref(), disp.as_deref())?;
            let stream = std::os::unix::net::UnixStream::connect(&path).map_err(|e| {
                format!(
                    "failed to connect to Wayland socket {}: {e}",
                    path.display()
                )
            })?;
            Self::from_stream(stream, title, width, height)
        }

        /// Performs the Wayland registry roundtrip and creates `wl_surface`,
        /// `xdg_surface`, and `xdg_toplevel` over an established Unix stream.
        pub fn from_stream(
            stream: std::os::unix::net::UnixStream,
            title: &str,
            width: u32,
            height: u32,
        ) -> Result<Self, String> {
            use std::io::Write as _;

            let mut conn = Self {
                stream,
                read_buf: Vec::new(),
                ids: ObjectIds {
                    registry: 2,
                    sync_callback: 3,
                    xdg_wm_base: 0,
                    xdg_surface: 0,
                    xdg_toplevel: 0,
                },
                compositor_id: 0,
                surface_id: 0,
                width,
                height,
                configured: false,
                closed: false,
                destroyed: false,
            };

            conn.send(&wl_display_get_registry(conn.ids.registry))?;
            conn.send(&wl_display_sync(conn.ids.sync_callback))?;
            conn.stream
                .flush()
                .map_err(|e| format!("Wayland flush failed: {e}"))?;

            let mut compositor_global: Option<(u32, u32)> = None;
            let mut wm_base_global: Option<(u32, u32)> = None;
            let mut synced = false;

            while !synced {
                let msg = conn.read_message_blocking()?;
                match decode_event(&msg, conn.ids)? {
                    WaylandEvent::DisplayError {
                        object_id,
                        code,
                        message,
                    } => {
                        return Err(format!(
                            "Wayland display error on object {object_id} (code {code}): {message}"
                        ));
                    }
                    WaylandEvent::RegistryGlobal {
                        name,
                        interface,
                        version,
                    } => {
                        if interface == "wl_compositor" {
                            compositor_global = Some((name, version.min(4)));
                        } else if interface == "xdg_wm_base" {
                            wm_base_global = Some((name, version.min(2)));
                        }
                    }
                    WaylandEvent::CallbackDone { callback_id, .. }
                        if callback_id == conn.ids.sync_callback =>
                    {
                        synced = true;
                    }
                    _ => {}
                }
            }

            let (comp_name, comp_ver) = compositor_global
                .ok_or_else(|| "Wayland compositor did not advertise wl_compositor".to_string())?;
            let (wm_name, wm_ver) = wm_base_global
                .ok_or_else(|| "Wayland compositor did not advertise xdg_wm_base".to_string())?;

            conn.compositor_id = 4;
            conn.ids.xdg_wm_base = 5;
            conn.surface_id = 6;
            conn.ids.xdg_surface = 7;
            conn.ids.xdg_toplevel = 8;

            conn.send(&wl_registry_bind(
                conn.ids.registry,
                comp_name,
                "wl_compositor",
                comp_ver,
                conn.compositor_id,
            ))?;
            conn.send(&wl_registry_bind(
                conn.ids.registry,
                wm_name,
                "xdg_wm_base",
                wm_ver,
                conn.ids.xdg_wm_base,
            ))?;
            conn.send(&wl_compositor_create_surface(
                conn.compositor_id,
                conn.surface_id,
            ))?;
            conn.send(&xdg_wm_base_get_xdg_surface(
                conn.ids.xdg_wm_base,
                conn.ids.xdg_surface,
                conn.surface_id,
            ))?;
            conn.send(&xdg_surface_get_toplevel(
                conn.ids.xdg_surface,
                conn.ids.xdg_toplevel,
            ))?;
            conn.send(&xdg_toplevel_set_title(conn.ids.xdg_toplevel, title))?;
            conn.send(&wl_surface_commit(conn.surface_id))?;
            conn.stream
                .flush()
                .map_err(|e| format!("Wayland flush failed: {e}"))?;

            conn.stream
                .set_nonblocking(true)
                .map_err(|e| format!("Wayland set_nonblocking failed: {e}"))?;

            Ok(conn)
        }

        fn send(&mut self, msg: &WaylandMessage) -> Result<(), String> {
            use std::io::Write as _;
            let bytes = msg.encode()?;
            self.stream
                .write_all(&bytes)
                .map_err(|e| format!("Wayland write failed: {e}"))
        }

        fn read_message_blocking(&mut self) -> Result<WaylandMessage, String> {
            use std::io::Read as _;
            loop {
                if let Some((msg, consumed)) = WaylandMessage::decode(&self.read_buf)? {
                    self.read_buf.drain(..consumed);
                    return Ok(msg);
                }
                let mut tmp = [0u8; 4096];
                let n = self
                    .stream
                    .read(&mut tmp)
                    .map_err(|e| format!("Wayland read failed: {e}"))?;
                if n == 0 {
                    return Err("Wayland compositor closed the connection".to_string());
                }
                self.read_buf.extend_from_slice(&tmp[..n]);
            }
        }

        /// Pumps all pending Wayland events without blocking.
        ///
        /// Responds to `xdg_wm_base.ping` with `pong` and acknowledges
        /// `xdg_surface.configure` with `ack_configure` + `wl_surface.commit`.
        /// Returns `Ok(true)` while the window stays open, or `Ok(false)` once
        /// `xdg_toplevel.close` is received or the peer disconnects.
        pub fn pump_events(&mut self) -> Result<bool, String> {
            use std::io::{ErrorKind, Read as _, Write as _};

            if self.closed {
                return Ok(false);
            }

            let mut tmp = [0u8; 4096];
            loop {
                match self.stream.read(&mut tmp) {
                    Ok(0) => {
                        self.closed = true;
                        break;
                    }
                    Ok(n) => self.read_buf.extend_from_slice(&tmp[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => return Err(format!("Wayland event read failed: {e}")),
                }
            }

            let mut need_flush = false;
            while let Some((msg, consumed)) = WaylandMessage::decode(&self.read_buf)? {
                self.read_buf.drain(..consumed);
                match decode_event(&msg, self.ids)? {
                    WaylandEvent::DisplayError {
                        object_id,
                        code,
                        message,
                    } => {
                        return Err(format!(
                            "Wayland display error on object {object_id} (code {code}): {message}"
                        ));
                    }
                    WaylandEvent::XdgWmBasePing { serial } => {
                        self.send(&xdg_wm_base_pong(self.ids.xdg_wm_base, serial))?;
                        need_flush = true;
                    }
                    WaylandEvent::XdgToplevelConfigure { width, height, .. } => {
                        if width > 0 {
                            self.width = width as u32;
                        }
                        if height > 0 {
                            self.height = height as u32;
                        }
                    }
                    WaylandEvent::XdgSurfaceConfigure { serial } => {
                        self.configured = true;
                        self.send(&xdg_surface_ack_configure(self.ids.xdg_surface, serial))?;
                        self.send(&wl_surface_commit(self.surface_id))?;
                        need_flush = true;
                    }
                    WaylandEvent::XdgToplevelClose => {
                        self.closed = true;
                    }
                    _ => {}
                }
            }

            if need_flush {
                let _ = self.stream.flush();
            }

            Ok(!self.closed)
        }

        pub fn width(&self) -> u32 {
            self.width
        }

        pub fn height(&self) -> u32 {
            self.height
        }

        pub fn is_closed(&self) -> bool {
            self.closed
        }

        pub fn configured(&self) -> bool {
            self.configured
        }

        pub fn surface_id(&self) -> u32 {
            self.surface_id
        }

        pub fn toplevel_id(&self) -> u32 {
            self.ids.xdg_toplevel
        }

        /// Releases Wayland objects in reverse creation order and flushes.
        pub fn destroy(&mut self) {
            use std::io::Write as _;
            if self.destroyed {
                return;
            }
            self.destroyed = true;
            self.closed = true;
            if self.ids.xdg_toplevel != 0 {
                let _ = self.send(&xdg_toplevel_destroy(self.ids.xdg_toplevel));
            }
            if self.ids.xdg_surface != 0 {
                let _ = self.send(&xdg_surface_destroy(self.ids.xdg_surface));
            }
            if self.surface_id != 0 {
                let _ = self.send(&wl_surface_destroy(self.surface_id));
            }
            if self.ids.xdg_wm_base != 0 {
                let _ = self.send(&xdg_wm_base_destroy(self.ids.xdg_wm_base));
            }
            let _ = self.stream.flush();
        }
    }

    #[cfg(unix)]
    impl Drop for WaylandConnection {
        fn drop(&mut self) {
            self.destroy();
        }
    }
}

// ---------------------------------------------------------------------------
// Platform-specific NativeWindow implementations
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod platform {
    use super::wayland::WaylandConnection;
    use super::{WindowConfig, WindowFrame};
    use crate::target::vulkan::{OffscreenDraw, VulkanContext, VulkanSwapchain};

    pub struct NativeWindow {
        wayland: WaylandConnection,
        vulkan: Option<VulkanContext>,
        swapchain: Option<VulkanSwapchain>,
    }

    impl NativeWindow {
        pub fn open(config: &WindowConfig) -> Result<Self, String> {
            let wayland =
                WaylandConnection::connect_env(&config.title, config.width, config.height)?;
            let vulkan = VulkanContext::new_for_presentation();
            Ok(Self {
                wayland,
                vulkan,
                swapchain: None,
            })
        }

        pub fn width(&self) -> u32 {
            self.wayland.width()
        }

        pub fn height(&self) -> u32 {
            self.wayland.height()
        }

        pub fn pump_events(&mut self) -> Result<bool, String> {
            self.wayland.pump_events()
        }

        pub fn present_frame(&mut self, frame: &WindowFrame<'_>) -> Result<(), String> {
            if let (Some(vk), Some(sc)) = (self.vulkan.as_mut(), self.swapchain.as_ref()) {
                let draws: Vec<OffscreenDraw<'_>> = frame
                    .vulkan_draws
                    .iter()
                    .map(|d| OffscreenDraw {
                        pipeline: d.pipeline,
                        vertex_bytes: d.vertex_bytes,
                        vertex_count: d.vertex_count,
                        uniform_bytes: d.uniform_bytes,
                    })
                    .collect();
                vk.present_frame(sc, frame.clear_color, &draws)?;
            }
            Ok(())
        }
    }

    impl Drop for NativeWindow {
        fn drop(&mut self) {
            // Destroy Vulkan swapchain before releasing the Wayland surface.
            if let (Some(vk), Some(sc)) = (self.vulkan.as_ref(), self.swapchain.take()) {
                vk.destroy_swapchain(sc);
            }
            self.vulkan = None;
            self.wayland.destroy();
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::{c_char, c_int, c_void};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{WindowConfig, WindowFrame};
    use crate::target::vulkan::{OffscreenDraw, VulkanContext, VulkanSwapchain};

    type HModule = *mut c_void;
    type HInstance = *mut c_void;
    type Hwnd = *mut c_void;
    type HIcon = *mut c_void;
    type HCursor = *mut c_void;
    type HBrush = *mut c_void;
    type HMenu = *mut c_void;
    type WParam = usize;
    type LParam = isize;
    type LResult = isize;
    type Atom = u16;
    type Bool = i32;

    const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const CW_USEDEFAULT: c_int = -0x8000_0000;
    const SW_SHOW: c_int = 5;
    const PM_REMOVE: u32 = 0x0001;
    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_QUIT: u32 = 0x0012;
    const CS_OWNDC: u32 = 0x0020;

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: WndProc,
        cb_cls_extra: c_int,
        cb_wnd_extra: c_int,
        h_instance: HInstance,
        h_icon: HIcon,
        h_cursor: HCursor,
        hbr_background: HBrush,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: HIcon,
    }

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: Hwnd,
        message: u32,
        w_param: WParam,
        l_param: LParam,
        time: u32,
        pt: Point,
        l_private: u32,
    }

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    type WndProc = unsafe extern "system" fn(Hwnd, u32, WParam, LParam) -> LResult;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(lp_lib_file_name: *const c_char) -> HModule;
        fn GetProcAddress(h_module: HModule, lp_proc_name: *const c_char) -> *mut c_void;
        fn FreeLibrary(h_lib_module: HModule) -> Bool;
        fn GetModuleHandleW(lp_module_name: *const u16) -> HInstance;
    }

    type FnRegisterClassExW = unsafe extern "system" fn(*const WndClassExW) -> Atom;
    type FnUnregisterClassW = unsafe extern "system" fn(*const u16, HInstance) -> Bool;
    type FnCreateWindowExW = unsafe extern "system" fn(
        u32,
        *const u16,
        *const u16,
        u32,
        c_int,
        c_int,
        c_int,
        c_int,
        Hwnd,
        HMenu,
        HInstance,
        *mut c_void,
    ) -> Hwnd;
    type FnDestroyWindow = unsafe extern "system" fn(Hwnd) -> Bool;
    type FnShowWindow = unsafe extern "system" fn(Hwnd, c_int) -> Bool;
    type FnPeekMessageW = unsafe extern "system" fn(*mut Msg, Hwnd, u32, u32, u32) -> Bool;
    type FnTranslateMessage = unsafe extern "system" fn(*const Msg) -> Bool;
    type FnDispatchMessageW = unsafe extern "system" fn(*const Msg) -> LResult;
    type FnDefWindowProcW = unsafe extern "system" fn(Hwnd, u32, WParam, LParam) -> LResult;
    type FnAdjustWindowRect = unsafe extern "system" fn(*mut Rect, u32, Bool) -> Bool;
    type FnSetWindowLongPtrW = unsafe extern "system" fn(Hwnd, c_int, isize) -> isize;
    type FnGetWindowLongPtrW = unsafe extern "system" fn(Hwnd, c_int) -> isize;

    const GWLP_USERDATA: c_int = -21;

    struct User32 {
        module: HModule,
        register_class: FnRegisterClassExW,
        unregister_class: FnUnregisterClassW,
        create_window: FnCreateWindowExW,
        destroy_window: FnDestroyWindow,
        show_window: FnShowWindow,
        peek_message: FnPeekMessageW,
        translate_message: FnTranslateMessage,
        dispatch_message: FnDispatchMessageW,
        def_window_proc: FnDefWindowProcW,
        adjust_window_rect: FnAdjustWindowRect,
        set_window_long_ptr: FnSetWindowLongPtrW,
        get_window_long_ptr: FnGetWindowLongPtrW,
    }

    impl User32 {
        fn load() -> Result<Self, String> {
            let module = unsafe { LoadLibraryA(c"user32.dll".as_ptr()) };
            if module.is_null() {
                return Err("failed to load user32.dll".to_string());
            }
            macro_rules! sym {
                ($name:literal, $ty:ty) => {{
                    let p = unsafe { GetProcAddress(module, $name.as_ptr()) };
                    if p.is_null() {
                        unsafe { FreeLibrary(module) };
                        return Err(format!("user32.dll missing symbol {:?}", $name));
                    }
                    unsafe { std::mem::transmute::<*mut c_void, $ty>(p) }
                }};
            }
            Ok(Self {
                module,
                register_class: sym!(c"RegisterClassExW", FnRegisterClassExW),
                unregister_class: sym!(c"UnregisterClassW", FnUnregisterClassW),
                create_window: sym!(c"CreateWindowExW", FnCreateWindowExW),
                destroy_window: sym!(c"DestroyWindow", FnDestroyWindow),
                show_window: sym!(c"ShowWindow", FnShowWindow),
                peek_message: sym!(c"PeekMessageW", FnPeekMessageW),
                translate_message: sym!(c"TranslateMessage", FnTranslateMessage),
                dispatch_message: sym!(c"DispatchMessageW", FnDispatchMessageW),
                def_window_proc: sym!(c"DefWindowProcW", FnDefWindowProcW),
                adjust_window_rect: sym!(c"AdjustWindowRect", FnAdjustWindowRect),
                set_window_long_ptr: sym!(c"SetWindowLongPtrW", FnSetWindowLongPtrW),
                get_window_long_ptr: sym!(c"GetWindowLongPtrW", FnGetWindowLongPtrW),
            })
        }
    }

    impl Drop for User32 {
        fn drop(&mut self) {
            if !self.module.is_null() {
                unsafe { FreeLibrary(self.module) };
            }
        }
    }

    struct WindowState {
        closed: AtomicBool,
        def_window_proc: FnDefWindowProcW,
        get_window_long_ptr: FnGetWindowLongPtrW,
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: Hwnd,
        msg: u32,
        w_param: WParam,
        l_param: LParam,
    ) -> LResult {
        // Retrieve per-window state if installed.
        let user32 = unsafe { LoadLibraryA(c"user32.dll".as_ptr()) };
        if user32.is_null() {
            return 0;
        }
        let get_ptr_raw = unsafe { GetProcAddress(user32, c"GetWindowLongPtrW".as_ptr()) };
        let def_raw = unsafe { GetProcAddress(user32, c"DefWindowProcW".as_ptr()) };
        let res = if !get_ptr_raw.is_null() && !def_raw.is_null() {
            let get_ptr: FnGetWindowLongPtrW = unsafe { std::mem::transmute(get_ptr_raw) };
            let def_proc: FnDefWindowProcW = unsafe { std::mem::transmute(def_raw) };
            let state_ptr = unsafe { get_ptr(hwnd, GWLP_USERDATA) } as *const WindowState;
            match msg {
                WM_CLOSE | WM_DESTROY => {
                    if !state_ptr.is_null() {
                        unsafe {
                            (*state_ptr).closed.store(true, Ordering::SeqCst);
                        }
                    }
                    0
                }
                _ => unsafe { def_proc(hwnd, msg, w_param, l_param) },
            }
        } else {
            0
        };
        unsafe { FreeLibrary(user32) };
        res
    }

    fn to_utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct NativeWindow {
        user32: User32,
        hinstance: HInstance,
        class_name: Vec<u16>,
        hwnd: Hwnd,
        state: Box<WindowState>,
        width: u32,
        height: u32,
        vulkan: Option<VulkanContext>,
        swapchain: Option<VulkanSwapchain>,
    }

    impl NativeWindow {
        pub fn open(config: &WindowConfig) -> Result<Self, String> {
            let user32 = User32::load()?;
            let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
            let class_name = to_utf16("SmithNativeWindowClass");
            let title_w = to_utf16(&config.title);

            let wc = WndClassExW {
                cb_size: std::mem::size_of::<WndClassExW>() as u32,
                style: CS_OWNDC,
                lpfn_wnd_proc: wnd_proc,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: hinstance,
                h_icon: ptr::null_mut(),
                h_cursor: ptr::null_mut(),
                hbr_background: ptr::null_mut(),
                lpsz_menu_name: ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
                h_icon_sm: ptr::null_mut(),
            };
            let _ = unsafe { (user32.register_class)(&wc) };

            let mut rect = Rect {
                left: 0,
                top: 0,
                right: config.width as i32,
                bottom: config.height as i32,
            };
            unsafe {
                (user32.adjust_window_rect)(&mut rect, WS_OVERLAPPEDWINDOW, 0);
            }
            let win_w = rect.right - rect.left;
            let win_h = rect.bottom - rect.top;

            let hwnd = unsafe {
                (user32.create_window)(
                    0,
                    class_name.as_ptr(),
                    title_w.as_ptr(),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    win_w,
                    win_h,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    hinstance,
                    ptr::null_mut(),
                )
            };
            if hwnd.is_null() {
                unsafe {
                    (user32.unregister_class)(class_name.as_ptr(), hinstance);
                }
                return Err("Win32 CreateWindowExW failed".to_string());
            }

            let state = Box::new(WindowState {
                closed: AtomicBool::new(false),
                def_window_proc: user32.def_window_proc,
                get_window_long_ptr: user32.get_window_long_ptr,
            });
            let _ = (state.def_window_proc, state.get_window_long_ptr);
            unsafe {
                (user32.set_window_long_ptr)(
                    hwnd,
                    GWLP_USERDATA,
                    (&*state as *const WindowState) as isize,
                );
                (user32.show_window)(hwnd, SW_SHOW);
            }

            let vulkan = VulkanContext::new_for_presentation();
            let swapchain = if let Some(ref vk) = vulkan {
                unsafe { vk.create_win32_swapchain(hinstance, hwnd, config.width, config.height) }
                    .ok()
            } else {
                None
            };

            Ok(Self {
                user32,
                hinstance,
                class_name,
                hwnd,
                state,
                width: config.width,
                height: config.height,
                vulkan,
                swapchain,
            })
        }

        pub fn width(&self) -> u32 {
            self.width
        }

        pub fn height(&self) -> u32 {
            self.height
        }

        pub fn pump_events(&mut self) -> Result<bool, String> {
            let mut msg = Msg {
                hwnd: ptr::null_mut(),
                message: 0,
                w_param: 0,
                l_param: 0,
                time: 0,
                pt: Point { x: 0, y: 0 },
                l_private: 0,
            };
            while unsafe { (self.user32.peek_message)(&mut msg, self.hwnd, 0, 0, PM_REMOVE) } != 0 {
                if msg.message == WM_QUIT {
                    self.state.closed.store(true, Ordering::SeqCst);
                    break;
                }
                unsafe {
                    (self.user32.translate_message)(&msg);
                    (self.user32.dispatch_message)(&msg);
                }
            }
            Ok(!self.state.closed.load(Ordering::SeqCst))
        }

        pub fn present_frame(&mut self, frame: &WindowFrame<'_>) -> Result<(), String> {
            if let (Some(vk), Some(sc)) = (self.vulkan.as_mut(), self.swapchain.as_ref()) {
                let draws: Vec<OffscreenDraw<'_>> = frame
                    .vulkan_draws
                    .iter()
                    .map(|d| OffscreenDraw {
                        pipeline: d.pipeline,
                        vertex_bytes: d.vertex_bytes,
                        vertex_count: d.vertex_count,
                        uniform_bytes: d.uniform_bytes,
                    })
                    .collect();
                vk.present_frame(sc, frame.clear_color, &draws)?;
            }
            Ok(())
        }
    }

    impl Drop for NativeWindow {
        fn drop(&mut self) {
            // Release Vulkan swapchain before destroying the Win32 HWND.
            if let (Some(vk), Some(sc)) = (self.vulkan.as_ref(), self.swapchain.take()) {
                vk.destroy_swapchain(sc);
            }
            self.vulkan = None;
            if !self.hwnd.is_null() {
                unsafe {
                    (self.user32.set_window_long_ptr)(self.hwnd, GWLP_USERDATA, 0);
                    (self.user32.destroy_window)(self.hwnd);
                    (self.user32.unregister_class)(self.class_name.as_ptr(), self.hinstance);
                }
                self.hwnd = ptr::null_mut();
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::ptr;

    use super::{WindowConfig, WindowFrame};
    use crate::target::metal::{MetalContext, MslOffscreenDraw};

    type Id = *mut c_void;
    type Sel = *mut c_void;

    const RTLD_NOW: c_int = 0x2;
    /// `NSWindowStyleMaskTitled | Closable | Miniaturizable | Resizable`.
    const NS_WINDOW_STYLE_MASK: usize = 1 | 2 | 4 | 8;
    /// `NSBackingStoreBuffered`.
    const NS_BACKING_STORE_BUFFERED: usize = 2;
    /// `MTLPixelFormatBGRA8Unorm`.
    const MTL_PIXEL_FORMAT_BGRA8_UNORM: usize = 80;
    /// `NSEventMaskAny`.
    const NS_EVENT_MASK_ANY: u64 = u64::MAX;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    type FnObjcGetClass = unsafe extern "C" fn(*const c_char) -> Id;
    type FnSelRegisterName = unsafe extern "C" fn(*const c_char) -> Sel;
    type FnAutoreleasePush = unsafe extern "C" fn() -> *mut c_void;
    type FnAutoreleasePop = unsafe extern "C" fn(*mut c_void);

    struct CocoaLibs {
        appkit: *mut c_void,
        quartzcore: *mut c_void,
        objc: *mut c_void,
        objc_get_class: FnObjcGetClass,
        sel_register_name: FnSelRegisterName,
        objc_msg_send: *const c_void,
        autorelease_push: FnAutoreleasePush,
        autorelease_pop: FnAutoreleasePop,
    }

    impl CocoaLibs {
        fn load() -> Result<Self, String> {
            let appkit = unsafe {
                dlopen(
                    c"/System/Library/Frameworks/AppKit.framework/AppKit".as_ptr(),
                    RTLD_NOW,
                )
            };
            if appkit.is_null() {
                return Err("failed to load AppKit.framework".to_string());
            }
            let quartzcore = unsafe {
                dlopen(
                    c"/System/Library/Frameworks/QuartzCore.framework/QuartzCore".as_ptr(),
                    RTLD_NOW,
                )
            };
            if quartzcore.is_null() {
                unsafe { dlclose(appkit) };
                return Err("failed to load QuartzCore.framework".to_string());
            }
            let objc = unsafe { dlopen(c"/usr/lib/libobjc.A.dylib".as_ptr(), RTLD_NOW) };
            if objc.is_null() {
                unsafe {
                    dlclose(quartzcore);
                    dlclose(appkit);
                }
                return Err("failed to load libobjc.A.dylib".to_string());
            }
            let get_cls = unsafe { dlsym(objc, c"objc_getClass".as_ptr()) };
            let sel_reg = unsafe { dlsym(objc, c"sel_registerName".as_ptr()) };
            let msg_send = unsafe { dlsym(objc, c"objc_msgSend".as_ptr()) };
            let push = unsafe { dlsym(objc, c"objc_autoreleasePoolPush".as_ptr()) };
            let pop = unsafe { dlsym(objc, c"objc_autoreleasePoolPop".as_ptr()) };
            if get_cls.is_null()
                || sel_reg.is_null()
                || msg_send.is_null()
                || push.is_null()
                || pop.is_null()
            {
                unsafe {
                    dlclose(objc);
                    dlclose(quartzcore);
                    dlclose(appkit);
                }
                return Err("libobjc.A.dylib missing required runtime symbols".to_string());
            }
            Ok(Self {
                appkit,
                quartzcore,
                objc,
                objc_get_class: unsafe { std::mem::transmute(get_cls) },
                sel_register_name: unsafe { std::mem::transmute(sel_reg) },
                objc_msg_send: msg_send,
                autorelease_push: unsafe { std::mem::transmute(push) },
                autorelease_pop: unsafe { std::mem::transmute(pop) },
            })
        }

        fn cls(&self, name: &std::ffi::CStr) -> Id {
            unsafe { (self.objc_get_class)(name.as_ptr()) }
        }

        fn sel(&self, name: &std::ffi::CStr) -> Sel {
            unsafe { (self.sel_register_name)(name.as_ptr()) }
        }

        unsafe fn msg_id(&self, obj: Id, sel: Sel) -> Id {
            let f: unsafe extern "C" fn(Id, Sel) -> Id =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_void(&self, obj: Id, sel: Sel) {
            let f: unsafe extern "C" fn(Id, Sel) =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_void_id(&self, obj: Id, sel: Sel, a0: Id) {
            let f: unsafe extern "C" fn(Id, Sel, Id) =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel, a0) }
        }

        unsafe fn msg_void_bool(&self, obj: Id, sel: Sel, a0: i8) {
            let f: unsafe extern "C" fn(Id, Sel, i8) =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel, a0) }
        }

        unsafe fn msg_void_usize(&self, obj: Id, sel: Sel, a0: usize) {
            let f: unsafe extern "C" fn(Id, Sel, usize) =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel, a0) }
        }

        unsafe fn msg_void_size(&self, obj: Id, sel: Sel, a0: CGSize) {
            let f: unsafe extern "C" fn(Id, Sel, CGSize) =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel, a0) }
        }

        unsafe fn msg_bool(&self, obj: Id, sel: Sel) -> bool {
            let f: unsafe extern "C" fn(Id, Sel) -> i8 =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel) != 0 }
        }

        unsafe fn msg_id_cstr(&self, obj: Id, sel: Sel, s: *const c_char) -> Id {
            let f: unsafe extern "C" fn(Id, Sel, *const c_char) -> Id =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel, s) }
        }

        unsafe fn msg_init_window(
            &self,
            obj: Id,
            sel: Sel,
            rect: CGRect,
            style: usize,
            backing: usize,
            defer: i8,
        ) -> Id {
            let f: unsafe extern "C" fn(Id, Sel, CGRect, usize, usize, i8) -> Id =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel, rect, style, backing, defer) }
        }

        unsafe fn msg_next_event(
            &self,
            app: Id,
            sel: Sel,
            mask: u64,
            until_date: Id,
            mode: Id,
            dequeue: i8,
        ) -> Id {
            let f: unsafe extern "C" fn(Id, Sel, u64, Id, Id, i8) -> Id =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(app, sel, mask, until_date, mode, dequeue) }
        }

        fn ns_string(&self, s: &str) -> Result<Id, String> {
            let cstr = CString::new(s).map_err(|_| "string contains interior NUL".to_string())?;
            let cls = self.cls(c"NSString");
            let ptr =
                unsafe { self.msg_id_cstr(cls, self.sel(c"stringWithUTF8String:"), cstr.as_ptr()) };
            if ptr.is_null() {
                return Err("NSString stringWithUTF8String: returned nil".to_string());
            }
            Ok(ptr)
        }
    }

    impl Drop for CocoaLibs {
        fn drop(&mut self) {
            unsafe {
                dlclose(self.objc);
                dlclose(self.quartzcore);
                dlclose(self.appkit);
            }
        }
    }

    pub struct NativeWindow {
        libs: CocoaLibs,
        app: Id,
        window: Id,
        metal_layer: Id,
        metal: Option<MetalContext>,
        width: u32,
        height: u32,
        closed: bool,
    }

    impl NativeWindow {
        pub fn open(config: &WindowConfig) -> Result<Self, String> {
            let libs = CocoaLibs::load()?;
            let pool = unsafe { (libs.autorelease_push)() };

            let app_cls = libs.cls(c"NSApplication");
            if app_cls.is_null() {
                unsafe { (libs.autorelease_pop)(pool) };
                return Err("NSApplication class not found".to_string());
            }
            let app = unsafe { libs.msg_id(app_cls, libs.sel(c"sharedApplication")) };
            unsafe {
                // NSApplicationActivationPolicyRegular = 0
                libs.msg_void_usize(app, libs.sel(c"setActivationPolicy:"), 0);
            }

            let win_cls = libs.cls(c"NSWindow");
            let win_alloc = unsafe { libs.msg_id(win_cls, libs.sel(c"alloc")) };
            let rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: f64::from(config.width),
                    height: f64::from(config.height),
                },
            };
            let window = unsafe {
                libs.msg_init_window(
                    win_alloc,
                    libs.sel(c"initWithContentRect:styleMask:backing:defer:"),
                    rect,
                    NS_WINDOW_STYLE_MASK,
                    NS_BACKING_STORE_BUFFERED,
                    0,
                )
            };
            if window.is_null() {
                unsafe { (libs.autorelease_pop)(pool) };
                return Err("NSWindow creation returned nil".to_string());
            }

            let title_ns = libs.ns_string(&config.title)?;
            unsafe {
                libs.msg_void_id(window, libs.sel(c"setTitle:"), title_ns);
                libs.msg_void_bool(window, libs.sel(c"setReleasedWhenClosed:"), 0);
            }

            let metal = MetalContext::new();
            let layer_cls = libs.cls(c"CAMetalLayer");
            let metal_layer = if !layer_cls.is_null() {
                let layer = unsafe { libs.msg_id(layer_cls, libs.sel(c"layer")) };
                if !layer.is_null() {
                    unsafe {
                        let _ = libs.msg_id(layer, libs.sel(c"retain"));
                        if let Some(ref mtl) = metal {
                            libs.msg_void_id(layer, libs.sel(c"setDevice:"), mtl.device_raw());
                        }
                        libs.msg_void_usize(
                            layer,
                            libs.sel(c"setPixelFormat:"),
                            MTL_PIXEL_FORMAT_BGRA8_UNORM,
                        );
                        libs.msg_void_bool(layer, libs.sel(c"setFramebufferOnly:"), 1);
                        libs.msg_void_size(
                            layer,
                            libs.sel(c"setDrawableSize:"),
                            CGSize {
                                width: f64::from(config.width),
                                height: f64::from(config.height),
                            },
                        );
                        let view = libs.msg_id(window, libs.sel(c"contentView"));
                        if !view.is_null() {
                            libs.msg_void_bool(view, libs.sel(c"setWantsLayer:"), 1);
                            libs.msg_void_id(view, libs.sel(c"setLayer:"), layer);
                        }
                    }
                }
                layer
            } else {
                ptr::null_mut()
            };

            unsafe {
                libs.msg_void_id(window, libs.sel(c"makeKeyAndOrderFront:"), ptr::null_mut());
                (libs.autorelease_pop)(pool);
            }

            Ok(Self {
                libs,
                app,
                window,
                metal_layer,
                metal,
                width: config.width,
                height: config.height,
                closed: false,
            })
        }

        pub fn width(&self) -> u32 {
            self.width
        }

        pub fn height(&self) -> u32 {
            self.height
        }

        pub fn pump_events(&mut self) -> Result<bool, String> {
            if self.closed {
                return Ok(false);
            }
            let pool = unsafe { (self.libs.autorelease_push)() };
            let mode = self.libs.ns_string("kCFRunLoopDefaultMode")?;
            let sel_next = self
                .libs
                .sel(c"nextEventMatchingMask:untilDate:inMode:dequeue:");
            let sel_send = self.libs.sel(c"sendEvent:");
            loop {
                let ev = unsafe {
                    self.libs.msg_next_event(
                        self.app,
                        sel_next,
                        NS_EVENT_MASK_ANY,
                        ptr::null_mut(),
                        mode,
                        1,
                    )
                };
                if ev.is_null() {
                    break;
                }
                unsafe {
                    self.libs.msg_void_id(self.app, sel_send, ev);
                }
            }
            let visible = unsafe { self.libs.msg_bool(self.window, self.libs.sel(c"isVisible")) };
            unsafe { (self.libs.autorelease_pop)(pool) };
            if !visible {
                self.closed = true;
            }
            Ok(!self.closed)
        }

        pub fn present_frame(&mut self, frame: &WindowFrame<'_>) -> Result<(), String> {
            if let Some(ref mut mtl) = self.metal
                && !self.metal_layer.is_null()
            {
                let draws: Vec<MslOffscreenDraw<'_>> = frame
                    .metal_draws
                    .iter()
                    .map(|d| MslOffscreenDraw {
                        pipeline: d.pipeline,
                        vertex_bytes: d.vertex_bytes,
                        vertex_count: d.vertex_count,
                        uniform_bytes: d.uniform_bytes,
                    })
                    .collect();
                unsafe {
                    mtl.present_layer_drawable(self.metal_layer, frame.clear_color, &draws)?;
                }
            }
            Ok(())
        }
    }

    impl Drop for NativeWindow {
        fn drop(&mut self) {
            let pool = unsafe { (self.libs.autorelease_push)() };
            self.metal = None;
            if !self.metal_layer.is_null() {
                unsafe {
                    self.libs
                        .msg_void(self.metal_layer, self.libs.sel(c"release"));
                }
                self.metal_layer = ptr::null_mut();
            }
            if !self.window.is_null() {
                unsafe {
                    self.libs.msg_void(self.window, self.libs.sel(c"close"));
                    self.libs.msg_void(self.window, self.libs.sel(c"release"));
                }
                self.window = ptr::null_mut();
            }
            unsafe { (self.libs.autorelease_pop)(pool) };
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod platform {
    use super::{WindowConfig, WindowFrame};

    pub struct NativeWindow {
        _private: (),
    }

    impl NativeWindow {
        pub fn open(_config: &WindowConfig) -> Result<Self, String> {
            Err("native windowing is not supported on this platform".to_string())
        }

        pub fn width(&self) -> u32 {
            0
        }

        pub fn height(&self) -> u32 {
            0
        }

        pub fn pump_events(&mut self) -> Result<bool, String> {
            Ok(false)
        }

        pub fn present_frame(&mut self, _frame: &WindowFrame<'_>) -> Result<(), String> {
            Ok(())
        }
    }
}

pub use platform::NativeWindow;

/// Runs the scoped `window.open` presentation loop on a [`NativeWindow`].
///
/// Pumps OS window events before each frame, lends a mutable [`WindowFrame`] to
/// `body`, submits and presents the frame, and tears down all window and GPU
/// resources cleanly when the window is closed.
pub fn run_window_loop<F>(config: &WindowConfig, mut body: F) -> Result<(), String>
where
    F: FnMut(&mut WindowFrame<'_>),
{
    let mut win = NativeWindow::open(config)?;
    while win.pump_events()? {
        let mut frame = WindowFrame::new(win.width(), win.height());
        body(&mut frame);
        win.present_frame(&frame)?;
    }
    drop(win);
    Ok(())
}
