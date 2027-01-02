//! Zero-FFI cross-platform native windowing and GPU presentation for `std.window`.
//!
//! Connects `std.window`'s `Window` effect (`open`, `next_event`,
//! `request_redraw`, `render`) to each operating system's native windowing and
//! GPU surface interface with zero external Rust crate dependencies:
//!
//! - **Linux**: Pure-Rust Wayland wire protocol over Unix domain sockets
//!   (`WAYLAND_DISPLAY` / `XDG_RUNTIME_DIR`) with `poll(POLLIN)` blocking wait
//!   and `wl_seat`/`wl_keyboard`/`wl_pointer` input + Vulkan offscreen
//!   rendering presented via Wayland `wl_shm` shared-memory buffers.
//! - **Windows**: Win32 `user32.dll` / `kernel32.dll` (`GetMessageW` blocking
//!   wait + `InvalidateRect`) + Vulkan `VK_KHR_win32_surface` /
//!   `VK_KHR_swapchain`.
//! - **macOS**: Cocoa `NSWindow` + `CAMetalLayer` via `libobjc.A.dylib`
//!   (`distantFuture` blocking wait) + Metal drawable presentation.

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

/// Keyboard key mirroring `std.window.Key`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKey {
    Escape,
    Enter,
    Space,
    Backspace,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Char(u32),
    Code(u32),
}

/// Maps a Win32 virtual-key code (`VK_*`) to [`WindowKey`].
///
/// Digits `'0'..'9'` (`0x30..=0x39`) and letters `'A'..'Z'` (`0x41..=0x5A`)
/// are normalized to lowercase ASCII [`WindowKey::Char`] codes.
pub fn win32_vk_to_key(vk: u32) -> WindowKey {
    const VK_BACK: u32 = 0x08;
    const VK_TAB: u32 = 0x09;
    const VK_RETURN: u32 = 0x0D;
    const VK_ESCAPE: u32 = 0x1B;
    const VK_SPACE: u32 = 0x20;
    const VK_LEFT: u32 = 0x25;
    const VK_UP: u32 = 0x26;
    const VK_RIGHT: u32 = 0x27;
    const VK_DOWN: u32 = 0x28;

    match vk {
        VK_ESCAPE => WindowKey::Escape,
        VK_RETURN => WindowKey::Enter,
        VK_SPACE => WindowKey::Space,
        VK_BACK => WindowKey::Backspace,
        VK_TAB => WindowKey::Tab,
        VK_LEFT => WindowKey::Left,
        VK_RIGHT => WindowKey::Right,
        VK_UP => WindowKey::Up,
        VK_DOWN => WindowKey::Down,
        0x30..=0x39 => WindowKey::Char(vk),
        0x41..=0x5A => WindowKey::Char(vk + 0x20),
        other => WindowKey::Code(other),
    }
}

/// Maps a macOS AppKit / Carbon ANSI virtual keycode (`kVK_*`) to [`WindowKey`].
///
/// Digits `'0'..'9'` and letters `'a'..'z'` are mapped to lowercase ASCII
/// [`WindowKey::Char`] codes.
pub fn macos_keycode_to_key(code: u16) -> WindowKey {
    match code {
        53 => WindowKey::Escape,
        36 | 76 => WindowKey::Enter,
        49 => WindowKey::Space,
        51 => WindowKey::Backspace,
        48 => WindowKey::Tab,
        123 => WindowKey::Left,
        124 => WindowKey::Right,
        125 => WindowKey::Down,
        126 => WindowKey::Up,
        // ANSI digits 0..9
        0x1D => WindowKey::Char(u32::from(b'0')),
        0x12 => WindowKey::Char(u32::from(b'1')),
        0x13 => WindowKey::Char(u32::from(b'2')),
        0x14 => WindowKey::Char(u32::from(b'3')),
        0x15 => WindowKey::Char(u32::from(b'4')),
        0x17 => WindowKey::Char(u32::from(b'5')),
        0x16 => WindowKey::Char(u32::from(b'6')),
        0x1A => WindowKey::Char(u32::from(b'7')),
        0x1C => WindowKey::Char(u32::from(b'8')),
        0x19 => WindowKey::Char(u32::from(b'9')),
        // ANSI letters a..z
        0x00 => WindowKey::Char(u32::from(b'a')),
        0x0B => WindowKey::Char(u32::from(b'b')),
        0x08 => WindowKey::Char(u32::from(b'c')),
        0x02 => WindowKey::Char(u32::from(b'd')),
        0x0E => WindowKey::Char(u32::from(b'e')),
        0x03 => WindowKey::Char(u32::from(b'f')),
        0x05 => WindowKey::Char(u32::from(b'g')),
        0x04 => WindowKey::Char(u32::from(b'h')),
        0x22 => WindowKey::Char(u32::from(b'i')),
        0x26 => WindowKey::Char(u32::from(b'j')),
        0x28 => WindowKey::Char(u32::from(b'k')),
        0x25 => WindowKey::Char(u32::from(b'l')),
        0x2E => WindowKey::Char(u32::from(b'm')),
        0x2D => WindowKey::Char(u32::from(b'n')),
        0x1F => WindowKey::Char(u32::from(b'o')),
        0x23 => WindowKey::Char(u32::from(b'p')),
        0x0C => WindowKey::Char(u32::from(b'q')),
        0x0F => WindowKey::Char(u32::from(b'r')),
        0x01 => WindowKey::Char(u32::from(b's')),
        0x11 => WindowKey::Char(u32::from(b't')),
        0x20 => WindowKey::Char(u32::from(b'u')),
        0x09 => WindowKey::Char(u32::from(b'v')),
        0x0D => WindowKey::Char(u32::from(b'w')),
        0x07 => WindowKey::Char(u32::from(b'x')),
        0x10 => WindowKey::Char(u32::from(b'y')),
        0x06 => WindowKey::Char(u32::from(b'z')),
        other => WindowKey::Code(u32::from(other)),
    }
}

/// Pointer button mirroring `std.window.Button`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Right,
    Middle,
    Other(u32),
}

/// Operating-system window event mirroring `std.window.Event`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowEvent {
    Close,
    Resize {
        width: u32,
        height: u32,
    },
    KeyDown(WindowKey),
    KeyUp(WindowKey),
    PointerMove {
        x: f32,
        y: f32,
    },
    PointerButton {
        button: PointerButton,
        pressed: bool,
    },
    Redraw,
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

/// A recorded 2D textured-quad draw call for a single window frame.
pub struct TextureFrameDraw<'a> {
    pub tex_id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba8: &'a [u8],
    pub min: [f32; 2],
    pub max: [f32; 2],
}

/// Scoped render target for a single frame inside `window.render`.
pub struct WindowFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub clear_color: [f32; 4],
    pub vulkan_draws: Vec<VulkanFrameDraw<'a>>,
    pub metal_draws: Vec<MetalFrameDraw<'a>>,
    pub texture_draws: Vec<TextureFrameDraw<'a>>,
    /// Ordered list of `(is_texture, index_in_vec)` preserving draw order
    /// between mesh draws and 2D textured-quad draws.
    pub draw_order: Vec<(bool, usize)>,
}

impl<'a> WindowFrame<'a> {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            vulkan_draws: Vec::new(),
            metal_draws: Vec::new(),
            texture_draws: Vec::new(),
            draw_order: Vec::new(),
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
        let idx = self.vulkan_draws.len();
        self.vulkan_draws.push(VulkanFrameDraw {
            pipeline,
            vertex_bytes,
            vertex_count,
            uniform_bytes,
        });
        self.draw_order.push((false, idx));
    }

    pub fn draw_metal(
        &mut self,
        pipeline: &'a CompiledMslGraphicsPipeline,
        vertex_bytes: &'a [u8],
        vertex_count: u32,
        uniform_bytes: &'a [u8],
    ) {
        let idx = self.metal_draws.len();
        self.metal_draws.push(MetalFrameDraw {
            pipeline,
            vertex_bytes,
            vertex_count,
            uniform_bytes,
        });
        self.draw_order.push((false, idx));
    }

    pub fn draw_texture(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        rgba8: &'a [u8],
        min: [f32; 2],
        max: [f32; 2],
    ) {
        let idx = self.texture_draws.len();
        self.texture_draws.push(TextureFrameDraw {
            tex_id,
            width,
            height,
            rgba8,
            min,
            max,
        });
        self.draw_order.push((true, idx));
    }
}

struct SharedSurfaceSlot<T> {
    surface_id: u32,
    width: u32,
    height: u32,
    texture: T,
}

struct SharedSurfacePair<T> {
    slots: [Option<SharedSurfaceSlot<T>>; 2],
    active: usize,
    next_evict: usize,
}

impl<T> SharedSurfacePair<T> {
    fn new() -> Self {
        Self {
            slots: [None, None],
            active: 0,
            next_evict: 0,
        }
    }

    /// Binds `(width, height, surface_id)` in O(1) if already cached in either
    /// ping-pong slot; otherwise invokes `create` and stores the imported
    /// texture in the inactive slot (clearing both slots on dimension change).
    /// Returns `Ok(true)` on cache hit, `Ok(false)` on cache miss/import.
    fn bind<E, F>(&mut self, width: u32, height: u32, surface_id: u32, create: F) -> Result<bool, E>
    where
        F: FnOnce() -> Result<T, E>,
    {
        for idx in 0..2 {
            if let Some(slot) = &self.slots[idx]
                && slot.surface_id == surface_id
                && slot.width == width
                && slot.height == height
            {
                self.active = idx;
                self.next_evict = 1 - idx;
                return Ok(true);
            }
        }
        // Clear stale dimensions before importing into a fresh double-buffered pair.
        let dims_changed = self
            .slots
            .iter()
            .flatten()
            .any(|s| s.width != width || s.height != height);
        if dims_changed {
            self.slots = [None, None];
            self.active = 0;
            self.next_evict = 0;
        }
        let target = if self.slots[0].is_none() {
            0
        } else if self.slots[1].is_none() {
            1
        } else {
            self.next_evict
        };
        let texture = create()?;
        self.slots[target] = Some(SharedSurfaceSlot {
            surface_id,
            width,
            height,
            texture,
        });
        self.active = target;
        self.next_evict = 1 - target;
        Ok(false)
    }

    fn active_texture(&self) -> Option<&T> {
        self.slots[self.active].as_ref().map(|s| &s.texture)
    }

    fn active_surface_id(&self) -> Option<u32> {
        self.slots[self.active].as_ref().map(|s| s.surface_id)
    }

    fn cached_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }
}

/// Per-`tex_id` double-buffered cache for imported cross-process shared
/// surfaces (such as macOS `IOSurface`-backed `MTLTexture`s).
///
/// Caches up to 2 imported textures per `tex_id` keyed by `(tex_id, surface_id)`
/// so alternating between surface A and surface B on consecutive frames is O(1)
/// with zero `IOSurfaceLookup` / texture-import churn.
pub struct SharedSurfaceCache<T> {
    entries: std::collections::HashMap<u64, SharedSurfacePair<T>>,
}

impl<T> Default for SharedSurfaceCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SharedSurfaceCache<T> {
    pub fn new() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
        }
    }

    /// Binds `(tex_id, surface_id)` as the active texture for `tex_id`.
    /// Returns `Ok(true)` on cache hit (no import performed) and `Ok(false)`
    /// when `create` was invoked to import a new surface.
    pub fn bind<E, F>(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        surface_id: u32,
        create: F,
    ) -> Result<bool, E>
    where
        F: FnOnce() -> Result<T, E>,
    {
        let pair = self
            .entries
            .entry(tex_id)
            .or_insert_with(SharedSurfacePair::new);
        pair.bind(width, height, surface_id, create)
    }

    /// Returns the currently active imported texture for `tex_id`, if any.
    pub fn active_texture(&self, tex_id: u64) -> Option<&T> {
        self.entries.get(&tex_id).and_then(|p| p.active_texture())
    }

    /// Returns the currently active `surface_id` for `tex_id`, if any.
    pub fn active_surface_id(&self, tex_id: u64) -> Option<u32> {
        self.entries
            .get(&tex_id)
            .and_then(|p| p.active_surface_id())
    }

    /// Returns how many surfaces (`0..=2`) are currently cached for `tex_id`.
    pub fn cached_slots(&self, tex_id: u64) -> usize {
        self.entries.get(&tex_id).map_or(0, |p| p.cached_count())
    }

    /// Returns `true` if `tex_id` currently has an active shared surface.
    pub fn contains_key(&self, tex_id: u64) -> bool {
        self.active_texture(tex_id).is_some()
    }

    /// Removes all cached shared surfaces for `tex_id`.
    pub fn remove(&mut self, tex_id: u64) {
        self.entries.remove(&tex_id);
    }

    /// Releases all cached shared surfaces.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Pure-Rust Wayland wire protocol encoder, decoder, and Unix socket client
/// (zero `libwayland-client` C dependency).
pub mod wayland {
    use std::collections::VecDeque;
    use std::path::PathBuf;

    use super::{PointerButton, WindowEvent, WindowKey};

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
    pub const WL_SURFACE_ATTACH: u16 = 1;
    pub const WL_SURFACE_DAMAGE: u16 = 2;
    pub const WL_SURFACE_COMMIT: u16 = 6;
    pub const WL_SURFACE_DAMAGE_BUFFER: u16 = 9;

    pub const WL_SHM_CREATE_POOL: u16 = 0;
    pub const WL_SHM_FORMAT_ARGB8888: u32 = 0;
    pub const WL_SHM_FORMAT_XRGB8888: u32 = 1;

    pub const WL_SHM_POOL_CREATE_BUFFER: u16 = 0;
    pub const WL_SHM_POOL_DESTROY: u16 = 1;

    pub const WL_BUFFER_DESTROY: u16 = 0;

    pub const WL_SEAT_GET_POINTER: u16 = 0;
    pub const WL_SEAT_GET_KEYBOARD: u16 = 1;
    pub const WL_SEAT_RELEASE: u16 = 3;
    pub const WL_SEAT_CAPABILITIES_EVENT: u16 = 0;
    pub const WL_SEAT_NAME_EVENT: u16 = 1;
    pub const WL_SEAT_CAPABILITY_POINTER: u32 = 1;
    pub const WL_SEAT_CAPABILITY_KEYBOARD: u32 = 2;

    pub const WL_POINTER_RELEASE: u16 = 1;
    pub const WL_POINTER_ENTER_EVENT: u16 = 0;
    pub const WL_POINTER_LEAVE_EVENT: u16 = 1;
    pub const WL_POINTER_MOTION_EVENT: u16 = 2;
    pub const WL_POINTER_BUTTON_EVENT: u16 = 3;
    pub const WL_POINTER_AXIS_EVENT: u16 = 4;
    pub const WL_POINTER_FRAME_EVENT: u16 = 5;
    pub const WL_POINTER_BUTTON_STATE_RELEASED: u32 = 0;
    pub const WL_POINTER_BUTTON_STATE_PRESSED: u32 = 1;

    pub const WL_KEYBOARD_RELEASE: u16 = 0;
    pub const WL_KEYBOARD_KEYMAP_EVENT: u16 = 0;
    pub const WL_KEYBOARD_ENTER_EVENT: u16 = 1;
    pub const WL_KEYBOARD_LEAVE_EVENT: u16 = 2;
    pub const WL_KEYBOARD_KEY_EVENT: u16 = 3;
    pub const WL_KEYBOARD_MODIFIERS_EVENT: u16 = 4;
    pub const WL_KEYBOARD_KEY_STATE_RELEASED: u32 = 0;
    pub const WL_KEYBOARD_KEY_STATE_PRESSED: u32 = 1;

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

    // Linux input-event-codes constants for Wayland keyboard & pointer events.
    pub const EVDEV_KEY_ESC: u32 = 1;
    pub const EVDEV_KEY_BACKSPACE: u32 = 14;
    pub const EVDEV_KEY_TAB: u32 = 15;
    pub const EVDEV_KEY_ENTER: u32 = 28;
    pub const EVDEV_KEY_SPACE: u32 = 57;
    pub const EVDEV_KEY_UP: u32 = 103;
    pub const EVDEV_KEY_LEFT: u32 = 105;
    pub const EVDEV_KEY_RIGHT: u32 = 106;
    pub const EVDEV_KEY_DOWN: u32 = 108;

    pub const LINUX_BTN_LEFT: u32 = 0x110;
    pub const LINUX_BTN_RIGHT: u32 = 0x111;
    pub const LINUX_BTN_MIDDLE: u32 = 0x112;

    /// Converts a Wayland `wl_fixed_t` (24.8 signed fixed-point) value to `f32`.
    pub fn fixed_to_f32(v: i32) -> f32 {
        (v as f32) / 256.0
    }

    /// Maps a Linux evdev keycode (as sent by `wl_keyboard.key`) to [`WindowKey`].
    ///
    /// Digits `'0'..'9'` (`KEY_1 = 2..=KEY_0 = 11`) and letters `'a'..'z'`
    /// (`KEY_Q = 16..=KEY_P = 25`, `KEY_A = 30..=KEY_L = 38`,
    /// `KEY_Z = 44..=KEY_M = 50`) are mapped to lowercase ASCII
    /// [`WindowKey::Char`] codes.
    pub fn evdev_to_key(code: u32) -> WindowKey {
        match code {
            EVDEV_KEY_ESC => WindowKey::Escape,
            EVDEV_KEY_BACKSPACE => WindowKey::Backspace,
            EVDEV_KEY_TAB => WindowKey::Tab,
            EVDEV_KEY_ENTER => WindowKey::Enter,
            EVDEV_KEY_SPACE => WindowKey::Space,
            EVDEV_KEY_UP => WindowKey::Up,
            EVDEV_KEY_LEFT => WindowKey::Left,
            EVDEV_KEY_RIGHT => WindowKey::Right,
            EVDEV_KEY_DOWN => WindowKey::Down,
            // Digits 1..9 (KEY_1 = 2 .. KEY_9 = 10) and 0 (KEY_0 = 11)
            2..=10 => WindowKey::Char(u32::from(b'1') + (code - 2)),
            11 => WindowKey::Char(u32::from(b'0')),
            // Top letter row: Q W E R T Y U I O P (16..=25)
            16 => WindowKey::Char(u32::from(b'q')),
            17 => WindowKey::Char(u32::from(b'w')),
            18 => WindowKey::Char(u32::from(b'e')),
            19 => WindowKey::Char(u32::from(b'r')),
            20 => WindowKey::Char(u32::from(b't')),
            21 => WindowKey::Char(u32::from(b'y')),
            22 => WindowKey::Char(u32::from(b'u')),
            23 => WindowKey::Char(u32::from(b'i')),
            24 => WindowKey::Char(u32::from(b'o')),
            25 => WindowKey::Char(u32::from(b'p')),
            // Middle letter row: A S D F G H J K L (30..=38)
            30 => WindowKey::Char(u32::from(b'a')),
            31 => WindowKey::Char(u32::from(b's')),
            32 => WindowKey::Char(u32::from(b'd')),
            33 => WindowKey::Char(u32::from(b'f')),
            34 => WindowKey::Char(u32::from(b'g')),
            35 => WindowKey::Char(u32::from(b'h')),
            36 => WindowKey::Char(u32::from(b'j')),
            37 => WindowKey::Char(u32::from(b'k')),
            38 => WindowKey::Char(u32::from(b'l')),
            // Bottom letter row: Z X C V B N M (44..=50)
            44 => WindowKey::Char(u32::from(b'z')),
            45 => WindowKey::Char(u32::from(b'x')),
            46 => WindowKey::Char(u32::from(b'c')),
            47 => WindowKey::Char(u32::from(b'v')),
            48 => WindowKey::Char(u32::from(b'b')),
            49 => WindowKey::Char(u32::from(b'n')),
            50 => WindowKey::Char(u32::from(b'm')),
            other => WindowKey::Code(other),
        }
    }

    /// Maps a Linux `BTN_*` button code (as sent by `wl_pointer.button`) to [`PointerButton`].
    pub fn linux_button_to_pointer_button(code: u32) -> PointerButton {
        match code {
            LINUX_BTN_LEFT => PointerButton::Left,
            LINUX_BTN_RIGHT => PointerButton::Right,
            LINUX_BTN_MIDDLE => PointerButton::Middle,
            other => PointerButton::Other(other),
        }
    }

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

    pub fn wl_surface_attach(surface_id: u32, buffer_id: u32, x: i32, y: i32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(buffer_id);
        w.put_i32(x);
        w.put_i32(y);
        WaylandMessage {
            object_id: surface_id,
            opcode: WL_SURFACE_ATTACH,
            payload: w.finish(),
        }
    }

    pub fn wl_surface_damage(
        surface_id: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_i32(x);
        w.put_i32(y);
        w.put_i32(width);
        w.put_i32(height);
        WaylandMessage {
            object_id: surface_id,
            opcode: WL_SURFACE_DAMAGE,
            payload: w.finish(),
        }
    }

    pub fn wl_surface_damage_buffer(
        surface_id: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_i32(x);
        w.put_i32(y);
        w.put_i32(width);
        w.put_i32(height);
        WaylandMessage {
            object_id: surface_id,
            opcode: WL_SURFACE_DAMAGE_BUFFER,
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

    /// Encodes `wl_shm.create_pool(id, fd, size)`. The file descriptor `fd` is
    /// transmitted out-of-band as `SCM_RIGHTS` ancillary data on the socket.
    pub fn wl_shm_create_pool(shm_id: u32, pool_id: u32, size: i32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(pool_id);
        w.put_i32(size);
        WaylandMessage {
            object_id: shm_id,
            opcode: WL_SHM_CREATE_POOL,
            payload: w.finish(),
        }
    }

    pub fn wl_shm_pool_create_buffer(
        pool_id: u32,
        buffer_id: u32,
        offset: i32,
        width: i32,
        height: i32,
        stride: i32,
        format: u32,
    ) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(buffer_id);
        w.put_i32(offset);
        w.put_i32(width);
        w.put_i32(height);
        w.put_i32(stride);
        w.put_u32(format);
        WaylandMessage {
            object_id: pool_id,
            opcode: WL_SHM_POOL_CREATE_BUFFER,
            payload: w.finish(),
        }
    }

    pub fn wl_shm_pool_destroy(pool_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: pool_id,
            opcode: WL_SHM_POOL_DESTROY,
            payload: Vec::new(),
        }
    }

    pub fn wl_buffer_destroy(buffer_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: buffer_id,
            opcode: WL_BUFFER_DESTROY,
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

    pub fn wl_seat_get_pointer(seat_id: u32, pointer_id: u32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(pointer_id);
        WaylandMessage {
            object_id: seat_id,
            opcode: WL_SEAT_GET_POINTER,
            payload: w.finish(),
        }
    }

    pub fn wl_seat_get_keyboard(seat_id: u32, keyboard_id: u32) -> WaylandMessage {
        let mut w = WireWriter::new();
        w.put_u32(keyboard_id);
        WaylandMessage {
            object_id: seat_id,
            opcode: WL_SEAT_GET_KEYBOARD,
            payload: w.finish(),
        }
    }

    pub fn wl_seat_release(seat_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: seat_id,
            opcode: WL_SEAT_RELEASE,
            payload: Vec::new(),
        }
    }

    pub fn wl_pointer_release(pointer_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: pointer_id,
            opcode: WL_POINTER_RELEASE,
            payload: Vec::new(),
        }
    }

    pub fn wl_keyboard_release(keyboard_id: u32) -> WaylandMessage {
        WaylandMessage {
            object_id: keyboard_id,
            opcode: WL_KEYBOARD_RELEASE,
            payload: Vec::new(),
        }
    }

    /// Decoded Wayland server events relevant to window lifecycle and input.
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
        WlSeatCapabilities {
            capabilities: u32,
        },
        WlSeatName {
            name: String,
        },
        WlPointerMotion {
            time: u32,
            surface_x: i32,
            surface_y: i32,
        },
        WlPointerButton {
            serial: u32,
            time: u32,
            button: u32,
            state: u32,
        },
        WlKeyboardKey {
            serial: u32,
            time: u32,
            key: u32,
            state: u32,
        },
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
        pub wl_seat: u32,
        pub wl_pointer: u32,
        pub wl_keyboard: u32,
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
        if ids.wl_seat != 0 && msg.object_id == ids.wl_seat {
            return match msg.opcode {
                WL_SEAT_CAPABILITIES_EVENT => Ok(WaylandEvent::WlSeatCapabilities {
                    capabilities: r.get_u32()?,
                }),
                WL_SEAT_NAME_EVENT => Ok(WaylandEvent::WlSeatName { name: r.get_str()? }),
                _ => Ok(WaylandEvent::Unknown {
                    object_id: msg.object_id,
                    opcode: msg.opcode,
                }),
            };
        }
        if ids.wl_pointer != 0 && msg.object_id == ids.wl_pointer {
            return match msg.opcode {
                WL_POINTER_MOTION_EVENT => Ok(WaylandEvent::WlPointerMotion {
                    time: r.get_u32()?,
                    surface_x: r.get_i32()?,
                    surface_y: r.get_i32()?,
                }),
                WL_POINTER_BUTTON_EVENT => Ok(WaylandEvent::WlPointerButton {
                    serial: r.get_u32()?,
                    time: r.get_u32()?,
                    button: r.get_u32()?,
                    state: r.get_u32()?,
                }),
                _ => Ok(WaylandEvent::Unknown {
                    object_id: msg.object_id,
                    opcode: msg.opcode,
                }),
            };
        }
        if ids.wl_keyboard != 0 && msg.object_id == ids.wl_keyboard {
            return match msg.opcode {
                WL_KEYBOARD_KEY_EVENT => Ok(WaylandEvent::WlKeyboardKey {
                    serial: r.get_u32()?,
                    time: r.get_u32()?,
                    key: r.get_u32()?,
                    state: r.get_u32()?,
                }),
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

    #[cfg(unix)]
    mod unix_sys {
        use std::ffi::{c_char, c_int, c_void};
        use std::io::ErrorKind;
        use std::ptr;

        const POLLIN: i16 = 0x0001;
        const POLLOUT: i16 = 0x0004;
        const PROT_READ: c_int = 0x1;
        const PROT_WRITE: c_int = 0x2;
        const MAP_SHARED: c_int = 0x1;

        #[cfg(target_os = "linux")]
        const SOL_SOCKET: c_int = 1;
        #[cfg(target_os = "macos")]
        const SOL_SOCKET: c_int = 0xffff;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        const SOL_SOCKET: c_int = 1;

        const SCM_RIGHTS: c_int = 1;

        #[cfg(target_os = "linux")]
        const MSG_NOSIGNAL: c_int = 0x4000;
        #[cfg(not(target_os = "linux"))]
        const MSG_NOSIGNAL: c_int = 0;

        #[repr(C)]
        struct PollFd {
            fd: c_int,
            events: i16,
            revents: i16,
        }

        #[repr(C)]
        struct IoVec {
            iov_base: *mut c_void,
            iov_len: usize,
        }

        #[cfg(target_os = "linux")]
        #[repr(C)]
        struct MsgHdr {
            msg_name: *mut c_void,
            msg_namelen: u32,
            msg_iov: *mut IoVec,
            msg_iovlen: usize,
            msg_control: *mut c_void,
            msg_controllen: usize,
            msg_flags: c_int,
        }

        #[cfg(not(target_os = "linux"))]
        #[repr(C)]
        struct MsgHdr {
            msg_name: *mut c_void,
            msg_namelen: u32,
            msg_iov: *mut IoVec,
            msg_iovlen: c_int,
            msg_control: *mut c_void,
            msg_controllen: u32,
            msg_flags: c_int,
        }

        #[cfg(target_os = "linux")]
        #[repr(C)]
        struct CMsgHdr {
            cmsg_len: usize,
            cmsg_level: c_int,
            cmsg_type: c_int,
        }

        #[cfg(not(target_os = "linux"))]
        #[repr(C)]
        struct CMsgHdr {
            cmsg_len: u32,
            cmsg_level: c_int,
            cmsg_type: c_int,
        }

        #[cfg(target_os = "linux")]
        const fn cmsg_align(len: usize) -> usize {
            let align = std::mem::size_of::<usize>();
            (len + align - 1) & !(align - 1)
        }

        #[cfg(not(target_os = "linux"))]
        const fn cmsg_align(len: usize) -> usize {
            let align = std::mem::size_of::<u32>();
            (len + align - 1) & !(align - 1)
        }

        unsafe extern "C" {
            fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
            fn sendmsg(socket: c_int, msg: *const MsgHdr, flags: c_int) -> isize;
            fn ftruncate(fd: c_int, length: i64) -> c_int;
            fn mmap(
                addr: *mut c_void,
                len: usize,
                prot: c_int,
                flags: c_int,
                fd: c_int,
                offset: i64,
            ) -> *mut c_void;
            fn munmap(addr: *mut c_void, len: usize) -> c_int;
            fn close(fd: c_int) -> c_int;
            #[cfg(target_os = "linux")]
            fn memfd_create(name: *const c_char, flags: u32) -> c_int;
            #[cfg(not(target_os = "linux"))]
            fn shm_open(name: *const c_char, oflag: c_int, ...) -> c_int;
            #[cfg(not(target_os = "linux"))]
            fn shm_unlink(name: *const c_char) -> c_int;
        }

        /// Blocks until `fd` is readable (or hung up / errored) with zero
        /// busy-spinning, retrying on `EINTR`.
        pub fn wait_readable(fd: c_int) -> Result<(), String> {
            loop {
                let mut pfd = PollFd {
                    fd,
                    events: POLLIN,
                    revents: 0,
                };
                let rc = unsafe { poll(&mut pfd, 1, -1) };
                if rc > 0 {
                    return Ok(());
                }
                if rc == 0 {
                    continue;
                }
                let err = std::io::Error::last_os_error();
                if err.kind() == ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("Wayland poll(POLLIN) failed: {err}"));
            }
        }

        pub fn wait_writable(fd: c_int) -> Result<(), String> {
            loop {
                let mut pfd = PollFd {
                    fd,
                    events: POLLOUT,
                    revents: 0,
                };
                let rc = unsafe { poll(&mut pfd, 1, 5000) };
                if rc > 0 {
                    return Ok(());
                }
                if rc == 0 {
                    return Err("Wayland socket write timed out".to_string());
                }
                let err = std::io::Error::last_os_error();
                if err.kind() == ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("Wayland poll failed: {err}"));
            }
        }

        pub fn send_with_fd(sock_fd: c_int, bytes: &[u8], pass_fd: c_int) -> Result<usize, String> {
            let mut iov = IoVec {
                iov_base: bytes.as_ptr() as *mut c_void,
                iov_len: bytes.len(),
            };
            let cmsg_hdr_aligned = cmsg_align(std::mem::size_of::<CMsgHdr>());
            let cmsg_len = cmsg_hdr_aligned + std::mem::size_of::<c_int>();
            let cmsg_space = cmsg_hdr_aligned + cmsg_align(std::mem::size_of::<c_int>());
            let mut ctrl = [0usize; 8];
            debug_assert!(cmsg_space <= std::mem::size_of_val(&ctrl));

            unsafe {
                let ctrl_ptr = ctrl.as_mut_ptr().cast::<u8>();
                #[cfg(target_os = "linux")]
                let hdr = CMsgHdr {
                    cmsg_len,
                    cmsg_level: SOL_SOCKET,
                    cmsg_type: SCM_RIGHTS,
                };
                #[cfg(not(target_os = "linux"))]
                let hdr = CMsgHdr {
                    cmsg_len: cmsg_len as u32,
                    cmsg_level: SOL_SOCKET,
                    cmsg_type: SCM_RIGHTS,
                };
                ptr::write(ctrl_ptr.cast::<CMsgHdr>(), hdr);
                ptr::write_unaligned(ctrl_ptr.add(cmsg_hdr_aligned).cast::<c_int>(), pass_fd);
            }

            #[cfg(target_os = "linux")]
            let msg = MsgHdr {
                msg_name: ptr::null_mut(),
                msg_namelen: 0,
                msg_iov: &mut iov,
                msg_iovlen: 1,
                msg_control: ctrl.as_mut_ptr().cast::<c_void>(),
                msg_controllen: cmsg_space,
                msg_flags: 0,
            };
            #[cfg(not(target_os = "linux"))]
            let msg = MsgHdr {
                msg_name: ptr::null_mut(),
                msg_namelen: 0,
                msg_iov: &mut iov,
                msg_iovlen: 1,
                msg_control: ctrl.as_mut_ptr().cast::<c_void>(),
                msg_controllen: cmsg_space as u32,
                msg_flags: 0,
            };

            loop {
                let n = unsafe { sendmsg(sock_fd, &msg, MSG_NOSIGNAL) };
                if n > 0 {
                    return Ok(n as usize);
                }
                if n == 0 {
                    return Err("Wayland socket closed during sendmsg".to_string());
                }
                let err = std::io::Error::last_os_error();
                match err.kind() {
                    ErrorKind::Interrupted => continue,
                    ErrorKind::WouldBlock => {
                        wait_writable(sock_fd)?;
                    }
                    _ => return Err(format!("Wayland sendmsg failed: {err}")),
                }
            }
        }

        pub struct ShmFrameBuffer {
            fd: c_int,
            ptr: *mut u8,
            byte_len: usize,
            pub width: u32,
            pub height: u32,
            pub pool_id: u32,
            pub buffer_id: u32,
        }

        impl ShmFrameBuffer {
            pub fn create(
                width: u32,
                height: u32,
                pool_id: u32,
                buffer_id: u32,
            ) -> Result<Self, String> {
                let byte_len = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or_else(|| "Wayland shm buffer size overflow".to_string())?;
                if byte_len == 0 || byte_len > i32::MAX as usize {
                    return Err(format!("invalid Wayland shm buffer size {byte_len}"));
                }

                #[cfg(target_os = "linux")]
                let fd = {
                    const MFD_CLOEXEC: u32 = 0x0001;
                    unsafe { memfd_create(c"smith-wl-shm".as_ptr(), MFD_CLOEXEC) }
                };
                #[cfg(not(target_os = "linux"))]
                let fd = {
                    use std::ffi::CString;
                    use std::sync::atomic::{AtomicU64, Ordering};
                    static SHM_SEQ: AtomicU64 = AtomicU64::new(1);
                    const O_RDWR: c_int = 0x0002;
                    const O_CREAT: c_int = 0x0200;
                    const O_EXCL: c_int = 0x0800;
                    let seq = SHM_SEQ.fetch_add(1, Ordering::Relaxed);
                    let name = CString::new(format!("/smith_wl_{}_{seq}", std::process::id()))
                        .map_err(|_| "invalid shm name".to_string())?;
                    let fd = unsafe {
                        shm_open(
                            name.as_ptr(),
                            O_RDWR | O_CREAT | O_EXCL,
                            0o600 as std::ffi::c_uint,
                        )
                    };
                    if fd >= 0 {
                        unsafe { shm_unlink(name.as_ptr()) };
                    }
                    fd
                };

                if fd < 0 {
                    return Err(format!(
                        "failed to create Wayland shm fd: {}",
                        std::io::Error::last_os_error()
                    ));
                }

                if unsafe { ftruncate(fd, byte_len as i64) } != 0 {
                    let err = std::io::Error::last_os_error();
                    unsafe { close(fd) };
                    return Err(format!("ftruncate on Wayland shm fd failed: {err}"));
                }

                let mapped = unsafe {
                    mmap(
                        ptr::null_mut(),
                        byte_len,
                        PROT_READ | PROT_WRITE,
                        MAP_SHARED,
                        fd,
                        0,
                    )
                };
                if mapped == (!0usize as *mut c_void) || mapped.is_null() {
                    let err = std::io::Error::last_os_error();
                    unsafe { close(fd) };
                    return Err(format!("mmap on Wayland shm fd failed: {err}"));
                }

                Ok(Self {
                    fd,
                    ptr: mapped.cast::<u8>(),
                    byte_len,
                    width,
                    height,
                    pool_id,
                    buffer_id,
                })
            }

            pub fn fd(&self) -> c_int {
                self.fd
            }

            pub fn byte_len(&self) -> usize {
                self.byte_len
            }

            /// Copies RGBA8 pixels into the mapped shared-memory buffer as
            /// `WL_SHM_FORMAT_ARGB8888`.
            pub fn write_rgba(&mut self, rgba: &[u8]) {
                let dst = unsafe { std::slice::from_raw_parts_mut(self.ptr, self.byte_len) };
                for (src_px, dst_px) in rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                    let argb = (u32::from(src_px[3]) << 24)
                        | (u32::from(src_px[0]) << 16)
                        | (u32::from(src_px[1]) << 8)
                        | u32::from(src_px[2]);
                    dst_px.copy_from_slice(&argb.to_ne_bytes());
                }
            }
        }

        impl Drop for ShmFrameBuffer {
            fn drop(&mut self) {
                unsafe {
                    munmap(self.ptr.cast::<c_void>(), self.byte_len);
                    close(self.fd);
                }
            }
        }
    }

    /// Live Wayland client connection over a Unix domain socket with zero
    /// `libwayland-client` C dependency.
    #[cfg(unix)]
    pub struct WaylandConnection {
        stream: std::os::unix::net::UnixStream,
        read_buf: Vec<u8>,
        ids: ObjectIds,
        compositor_id: u32,
        compositor_version: u32,
        seat_version: u32,
        shm_id: u32,
        surface_id: u32,
        next_id: u32,
        shm_buf: Option<unix_sys::ShmFrameBuffer>,
        width: u32,
        height: u32,
        pending_resize: Option<(u32, u32)>,
        events: VecDeque<WindowEvent>,
        redraw_requested: bool,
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

        /// Performs the Wayland registry roundtrip, creates `wl_surface`,
        /// `xdg_surface`, and `xdg_toplevel`, binds `wl_seat` if advertised,
        /// and waits for and acknowledges the initial `xdg_surface.configure`
        /// event per the `xdg_shell` protocol before switching the socket to
        /// non-blocking mode.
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
                    wl_seat: 0,
                    wl_pointer: 0,
                    wl_keyboard: 0,
                },
                compositor_id: 0,
                compositor_version: 0,
                seat_version: 0,
                shm_id: 0,
                surface_id: 0,
                next_id: 10,
                shm_buf: None,
                width,
                height,
                pending_resize: None,
                events: VecDeque::new(),
                redraw_requested: false,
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
            let mut shm_global: Option<(u32, u32)> = None;
            let mut seat_global: Option<(u32, u32)> = None;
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
                        } else if interface == "wl_shm" {
                            shm_global = Some((name, version.min(1)));
                        } else if interface == "wl_seat" {
                            seat_global = Some((name, version.min(5)));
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
            conn.compositor_version = comp_ver;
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
            if let Some((shm_name, shm_ver)) = shm_global {
                conn.shm_id = 9;
                conn.send(&wl_registry_bind(
                    conn.ids.registry,
                    shm_name,
                    "wl_shm",
                    shm_ver,
                    conn.shm_id,
                ))?;
            }
            if let Some((seat_name, seat_ver)) = seat_global {
                let seat_id = conn.alloc_id();
                conn.ids.wl_seat = seat_id;
                conn.seat_version = seat_ver;
                conn.send(&wl_registry_bind(
                    conn.ids.registry,
                    seat_name,
                    "wl_seat",
                    seat_ver,
                    seat_id,
                ))?;
            }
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

            // Per `xdg_shell`, a client must wait for and acknowledge the
            // initial `xdg_surface.configure` before attaching any buffer.
            while !conn.configured && !conn.closed {
                let msg = conn.read_message_blocking()?;
                conn.handle_event(&msg)?;
            }
            if !conn.closed {
                conn.redraw_requested = true;
            }
            conn.stream
                .flush()
                .map_err(|e| format!("Wayland flush failed: {e}"))?;

            conn.stream
                .set_nonblocking(true)
                .map_err(|e| format!("Wayland set_nonblocking failed: {e}"))?;

            Ok(conn)
        }

        fn alloc_id(&mut self) -> u32 {
            let id = self.next_id;
            self.next_id += 1;
            id
        }

        fn send_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
            use std::io::{ErrorKind, Write as _};
            use std::os::fd::AsRawFd as _;

            let sock_fd = self.stream.as_raw_fd();
            let mut written = 0usize;
            while written < bytes.len() {
                match self.stream.write(&bytes[written..]) {
                    Ok(0) => return Err("Wayland socket closed during write".to_string()),
                    Ok(n) => written += n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        unix_sys::wait_writable(sock_fd)?;
                    }
                    Err(e) => return Err(format!("Wayland write failed: {e}")),
                }
            }
            Ok(())
        }

        fn send(&mut self, msg: &WaylandMessage) -> Result<(), String> {
            let bytes = msg.encode()?;
            self.send_bytes(&bytes)
        }

        fn send_with_fd(
            &mut self,
            msg: &WaylandMessage,
            fd: std::ffi::c_int,
        ) -> Result<(), String> {
            use std::os::fd::AsRawFd as _;

            let bytes = msg.encode()?;
            let sock_fd = self.stream.as_raw_fd();
            let n = unix_sys::send_with_fd(sock_fd, &bytes, fd)?;
            if n < bytes.len() {
                self.send_bytes(&bytes[n..])?;
            }
            Ok(())
        }

        fn read_message_blocking(&mut self) -> Result<WaylandMessage, String> {
            use std::io::{ErrorKind, Read as _};
            loop {
                if let Some((msg, consumed)) = WaylandMessage::decode(&self.read_buf)? {
                    self.read_buf.drain(..consumed);
                    return Ok(msg);
                }
                let mut tmp = [0u8; 4096];
                let n = match self.stream.read(&mut tmp) {
                    Ok(n) => n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(format!("Wayland read failed: {e}")),
                };
                if n == 0 {
                    return Err("Wayland compositor closed the connection".to_string());
                }
                self.read_buf.extend_from_slice(&tmp[..n]);
            }
        }

        fn handle_event(&mut self, msg: &WaylandMessage) -> Result<bool, String> {
            match decode_event(msg, self.ids)? {
                WaylandEvent::DisplayError {
                    object_id,
                    code,
                    message,
                } => Err(format!(
                    "Wayland display error on object {object_id} (code {code}): {message}"
                )),
                WaylandEvent::XdgWmBasePing { serial } => {
                    self.send(&xdg_wm_base_pong(self.ids.xdg_wm_base, serial))?;
                    Ok(true)
                }
                WaylandEvent::XdgToplevelConfigure { width, height, .. } => {
                    let new_w = if width > 0 { width as u32 } else { self.width };
                    let new_h = if height > 0 {
                        height as u32
                    } else {
                        self.height
                    };
                    if new_w != self.width || new_h != self.height {
                        self.width = new_w;
                        self.height = new_h;
                        self.pending_resize = Some((new_w, new_h));
                    }
                    Ok(false)
                }
                WaylandEvent::XdgSurfaceConfigure { serial } => {
                    let was_configured = self.configured;
                    self.configured = true;
                    self.send(&xdg_surface_ack_configure(self.ids.xdg_surface, serial))?;
                    self.send(&wl_surface_commit(self.surface_id))?;
                    if was_configured && let Some((width, height)) = self.pending_resize.take() {
                        self.events.push_back(WindowEvent::Resize { width, height });
                        self.redraw_requested = true;
                    }
                    Ok(true)
                }
                WaylandEvent::XdgToplevelClose => {
                    self.closed = true;
                    self.events.push_back(WindowEvent::Close);
                    Ok(false)
                }
                WaylandEvent::WlSeatCapabilities { capabilities } => {
                    let mut sent = false;
                    if (capabilities & WL_SEAT_CAPABILITY_POINTER) != 0 && self.ids.wl_pointer == 0
                    {
                        let pid = self.alloc_id();
                        self.ids.wl_pointer = pid;
                        self.send(&wl_seat_get_pointer(self.ids.wl_seat, pid))?;
                        sent = true;
                    }
                    if (capabilities & WL_SEAT_CAPABILITY_KEYBOARD) != 0
                        && self.ids.wl_keyboard == 0
                    {
                        let kid = self.alloc_id();
                        self.ids.wl_keyboard = kid;
                        self.send(&wl_seat_get_keyboard(self.ids.wl_seat, kid))?;
                        sent = true;
                    }
                    Ok(sent)
                }
                WaylandEvent::WlKeyboardKey { key, state, .. } => {
                    if state == WL_KEYBOARD_KEY_STATE_PRESSED {
                        self.events
                            .push_back(WindowEvent::KeyDown(evdev_to_key(key)));
                    } else if state == WL_KEYBOARD_KEY_STATE_RELEASED {
                        self.events.push_back(WindowEvent::KeyUp(evdev_to_key(key)));
                    }
                    Ok(false)
                }
                WaylandEvent::WlPointerMotion {
                    surface_x,
                    surface_y,
                    ..
                } => {
                    self.events.push_back(WindowEvent::PointerMove {
                        x: fixed_to_f32(surface_x),
                        y: fixed_to_f32(surface_y),
                    });
                    Ok(false)
                }
                WaylandEvent::WlPointerButton { button, state, .. } => {
                    self.events.push_back(WindowEvent::PointerButton {
                        button: linux_button_to_pointer_button(button),
                        pressed: state == WL_POINTER_BUTTON_STATE_PRESSED,
                    });
                    Ok(false)
                }
                _ => Ok(false),
            }
        }

        fn drain_socket_nonblocking(&mut self) -> Result<(), String> {
            use std::io::{ErrorKind, Read as _, Write as _};

            let mut tmp = [0u8; 4096];
            loop {
                match self.stream.read(&mut tmp) {
                    Ok(0) => {
                        if !self.closed {
                            self.closed = true;
                            self.events.push_back(WindowEvent::Close);
                        }
                        break;
                    }
                    Ok(n) => self.read_buf.extend_from_slice(&tmp[..n]),
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => return Err(format!("Wayland event read failed: {e}")),
                }
            }

            let mut need_flush = false;
            while let Some((msg, consumed)) = WaylandMessage::decode(&self.read_buf)? {
                self.read_buf.drain(..consumed);
                if self.handle_event(&msg)? {
                    need_flush = true;
                }
            }

            if need_flush {
                let _ = self.stream.flush();
            }
            Ok(())
        }

        /// Schedules a [`WindowEvent::Redraw`] event to be returned by
        /// [`Self::next_event`].
        pub fn request_redraw(&mut self) {
            self.redraw_requested = true;
        }

        /// Returns the next [`WindowEvent`], blocking in `poll(POLLIN)` on the
        /// Wayland socket with 0% CPU usage whenever no event or redraw is
        /// pending.
        pub fn next_event(&mut self) -> Result<WindowEvent, String> {
            use std::os::fd::AsRawFd as _;

            loop {
                if !self.closed {
                    self.drain_socket_nonblocking()?;
                }
                if let Some(ev) = self.events.pop_front() {
                    return Ok(ev);
                }
                if self.redraw_requested {
                    self.redraw_requested = false;
                    return Ok(WindowEvent::Redraw);
                }
                if self.closed {
                    return Ok(WindowEvent::Close);
                }
                unix_sys::wait_readable(self.stream.as_raw_fd())?;
            }
        }

        /// Presents an RGBA8 framebuffer (`width * height * 4` bytes) to the
        /// Wayland surface over `wl_shm` (`wl_shm.create_pool`,
        /// `wl_shm_pool.create_buffer`, `wl_surface.attach`,
        /// `wl_surface.damage_buffer`/`damage`, `wl_surface.commit`).
        pub fn present_rgba(&mut self, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
            use std::io::Write as _;

            if self.shm_id == 0 {
                return Err("Wayland compositor did not advertise wl_shm".to_string());
            }
            let expected = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(|| "Wayland frame dimensions overflow".to_string())?;
            if expected == 0 || rgba.len() != expected {
                return Err(format!(
                    "Wayland frame pixel buffer size mismatch: got {}, expected {} ({width}x{height}x4)",
                    rgba.len(),
                    expected
                ));
            }

            let need_realloc = match self.shm_buf.as_ref() {
                Some(buf) => buf.width != width || buf.height != height,
                None => true,
            };
            if need_realloc {
                if let Some(old) = self.shm_buf.take() {
                    self.send(&wl_buffer_destroy(old.buffer_id))?;
                    self.send(&wl_shm_pool_destroy(old.pool_id))?;
                }
                let pool_id = self.alloc_id();
                let buffer_id = self.alloc_id();
                let buf = unix_sys::ShmFrameBuffer::create(width, height, pool_id, buffer_id)?;
                self.send_with_fd(
                    &wl_shm_create_pool(self.shm_id, pool_id, buf.byte_len() as i32),
                    buf.fd(),
                )?;
                self.send(&wl_shm_pool_create_buffer(
                    pool_id,
                    buffer_id,
                    0,
                    width as i32,
                    height as i32,
                    (width * 4) as i32,
                    WL_SHM_FORMAT_ARGB8888,
                ))?;
                self.shm_buf = Some(buf);
            }

            let buffer_id = {
                let buf = self.shm_buf.as_mut().expect("shm_buf initialized above");
                buf.write_rgba(rgba);
                buf.buffer_id
            };

            self.send(&wl_surface_attach(self.surface_id, buffer_id, 0, 0))?;
            if self.compositor_version >= 4 {
                self.send(&wl_surface_damage_buffer(
                    self.surface_id,
                    0,
                    0,
                    width as i32,
                    height as i32,
                ))?;
            } else {
                self.send(&wl_surface_damage(
                    self.surface_id,
                    0,
                    0,
                    width as i32,
                    height as i32,
                ))?;
            }
            self.send(&wl_surface_commit(self.surface_id))?;
            let _ = self.stream.flush();
            Ok(())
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

        pub fn seat_id(&self) -> u32 {
            self.ids.wl_seat
        }

        pub fn pointer_id(&self) -> u32 {
            self.ids.wl_pointer
        }

        pub fn keyboard_id(&self) -> u32 {
            self.ids.wl_keyboard
        }

        /// Releases Wayland objects in reverse creation order and flushes.
        pub fn destroy(&mut self) {
            use std::io::Write as _;
            if self.destroyed {
                return;
            }
            self.destroyed = true;
            self.closed = true;
            if let Some(buf) = self.shm_buf.take() {
                let _ = self.send(&wl_buffer_destroy(buf.buffer_id));
                let _ = self.send(&wl_shm_pool_destroy(buf.pool_id));
            }
            if self.ids.wl_keyboard != 0 && self.seat_version >= 3 {
                let _ = self.send(&wl_keyboard_release(self.ids.wl_keyboard));
            }
            if self.ids.wl_pointer != 0 && self.seat_version >= 3 {
                let _ = self.send(&wl_pointer_release(self.ids.wl_pointer));
            }
            if self.ids.wl_seat != 0 && self.seat_version >= 5 {
                let _ = self.send(&wl_seat_release(self.ids.wl_seat));
            }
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
    use std::collections::HashMap;

    use super::wayland::WaylandConnection;
    use super::{WindowConfig, WindowEvent, WindowFrame};
    use crate::target::vulkan::{
        OffscreenDraw, VulkanBuffer, VulkanContext, VulkanFrameOp, VulkanTexture, VulkanTextureDraw,
    };

    pub struct NativeWindow {
        wayland: WaylandConnection,
        vulkan: VulkanContext,
        textures: HashMap<u64, VulkanTexture>,
        blit_staging: HashMap<u64, VulkanBuffer>,
    }

    impl NativeWindow {
        pub fn open(config: &WindowConfig) -> Result<Self, String> {
            let wayland =
                WaylandConnection::connect_env(&config.title, config.width, config.height)?;
            let vulkan = VulkanContext::new().ok_or_else(|| {
                "Vulkan graphics device is not available for Linux window presentation".to_string()
            })?;
            Ok(Self {
                wayland,
                vulkan,
                textures: HashMap::new(),
                blit_staging: HashMap::new(),
            })
        }

        pub fn width(&self) -> u32 {
            self.wayland.width()
        }

        pub fn height(&self) -> u32 {
            self.wayland.height()
        }

        pub fn next_event(&mut self) -> Result<WindowEvent, String> {
            self.wayland.next_event()
        }

        pub fn request_redraw(&mut self) {
            self.wayland.request_redraw();
        }

        pub fn sync_texture_rgba8(
            &mut self,
            tex_id: u64,
            width: u32,
            height: u32,
            rgba8: &[u8],
        ) -> Result<(), String> {
            if let Some(existing) = self.textures.get_mut(&tex_id)
                && existing.width() == width
                && existing.height() == height
            {
                return self.vulkan.update_texture_rgba8(existing, rgba8);
            }
            if let Some(old) = self.textures.remove(&tex_id) {
                self.vulkan.destroy_texture(old);
            }
            let tex = self.vulkan.create_texture_rgba8(width, height, rgba8)?;
            self.textures.insert(tex_id, tex);
            Ok(())
        }

        pub fn blit_buffer_to_texture(
            &mut self,
            tex_id: u64,
            width: u32,
            height: u32,
            rgb_f32: &[u8],
        ) -> Result<(), String> {
            let needs_create = match self.textures.get(&tex_id) {
                Some(existing) => existing.width() != width || existing.height() != height,
                None => true,
            };
            if needs_create {
                if let Some(old) = self.textures.remove(&tex_id) {
                    self.vulkan.destroy_texture(old);
                }
                let rgba_bytes = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or_else(|| "texture dimensions overflow".to_string())?;
                let zeros = vec![0u8; rgba_bytes];
                let tex = self.vulkan.create_texture_rgba8(width, height, &zeros)?;
                self.textures.insert(tex_id, tex);
            }
            let needs_staging = match self.blit_staging.get(&tex_id) {
                Some(existing) => existing.byte_len() != rgb_f32.len(),
                None => true,
            };
            if needs_staging {
                if let Some(old) = self.blit_staging.remove(&tex_id) {
                    self.vulkan.destroy_buffer(old);
                }
                let buf = self.vulkan.upload(rgb_f32)?;
                self.blit_staging.insert(tex_id, buf);
            } else if let Some(buf) = self.blit_staging.get(&tex_id) {
                self.vulkan.update_buffer(buf, rgb_f32)?;
            }
            let buf = self.blit_staging.get(&tex_id).expect("inserted above");
            let tex = self.textures.get_mut(&tex_id).expect("inserted above");
            self.vulkan.blit_buffer_to_texture(tex, buf)
        }

        pub fn bind_shared_surface(
            &mut self,
            _tex_id: u64,
            _width: u32,
            _height: u32,
            _surface_kind: u32,
            _surface_id: u32,
        ) -> Result<bool, String> {
            Ok(false)
        }

        pub fn render<F>(&mut self, body: F) -> Result<(), String>
        where
            F: FnOnce(&mut WindowFrame<'_>),
        {
            let mut frame = WindowFrame::new(self.width(), self.height());
            body(&mut frame);
            self.present_frame(&frame)
        }

        pub fn present_frame(&mut self, frame: &WindowFrame<'_>) -> Result<(), String> {
            for td in &frame.texture_draws {
                if !self.textures.contains_key(&td.tex_id) {
                    let tex = self
                        .vulkan
                        .create_texture_rgba8(td.width, td.height, td.rgba8)?;
                    self.textures.insert(td.tex_id, tex);
                }
            }
            let mut ops: Vec<VulkanFrameOp<'_>> =
                Vec::with_capacity(frame.vulkan_draws.len() + frame.texture_draws.len());
            if frame.draw_order.is_empty() {
                for d in &frame.vulkan_draws {
                    ops.push(VulkanFrameOp::Mesh(OffscreenDraw {
                        pipeline: d.pipeline,
                        vertex_bytes: d.vertex_bytes,
                        vertex_count: d.vertex_count,
                        uniform_bytes: d.uniform_bytes,
                    }));
                }
                for td in &frame.texture_draws {
                    if let Some(tex) = self.textures.get(&td.tex_id) {
                        ops.push(VulkanFrameOp::Texture(VulkanTextureDraw {
                            texture: tex,
                            min: td.min,
                            max: td.max,
                        }));
                    }
                }
            } else {
                for &(is_tex, idx) in &frame.draw_order {
                    if is_tex {
                        if let Some(td) = frame.texture_draws.get(idx)
                            && let Some(tex) = self.textures.get(&td.tex_id)
                        {
                            ops.push(VulkanFrameOp::Texture(VulkanTextureDraw {
                                texture: tex,
                                min: td.min,
                                max: td.max,
                            }));
                        }
                    } else if let Some(d) = frame.vulkan_draws.get(idx) {
                        ops.push(VulkanFrameOp::Mesh(OffscreenDraw {
                            pipeline: d.pipeline,
                            vertex_bytes: d.vertex_bytes,
                            vertex_count: d.vertex_count,
                            uniform_bytes: d.uniform_bytes,
                        }));
                    }
                }
            }
            let width = frame.width.max(1);
            let height = frame.height.max(1);
            let rgba = self
                .vulkan
                .render_offscreen_ops(width, height, frame.clear_color, &ops)?;
            self.wayland.present_rgba(width, height, &rgba)
        }
    }

    impl Drop for NativeWindow {
        fn drop(&mut self) {
            for (_, buf) in self.blit_staging.drain() {
                self.vulkan.destroy_buffer(buf);
            }
            for (_, tex) in self.textures.drain() {
                self.vulkan.destroy_texture(tex);
            }
            self.wayland.destroy();
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::collections::{HashMap, VecDeque};
    use std::ffi::{c_char, c_int, c_void};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};

    use super::{PointerButton, WindowConfig, WindowEvent, WindowFrame, WindowKey};
    use crate::target::vulkan::{
        OffscreenDraw, VulkanBuffer, VulkanContext, VulkanFrameOp, VulkanSwapchain, VulkanTexture,
        VulkanTextureDraw,
    };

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
    const WM_DESTROY: u32 = 0x0002;
    const WM_SIZE: u32 = 0x0005;
    const WM_PAINT: u32 = 0x000F;
    const WM_CLOSE: u32 = 0x0010;
    const WM_QUIT: u32 = 0x0012;
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONDOWN: u32 = 0x0204;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_MBUTTONDOWN: u32 = 0x0207;
    const WM_MBUTTONUP: u32 = 0x0208;
    const CS_OWNDC: u32 = 0x0020;

    fn vk_to_key(vk: u32) -> WindowKey {
        super::win32_vk_to_key(vk)
    }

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
    type FnGetMessageW = unsafe extern "system" fn(*mut Msg, Hwnd, u32, u32) -> Bool;
    type FnTranslateMessage = unsafe extern "system" fn(*const Msg) -> Bool;
    type FnDispatchMessageW = unsafe extern "system" fn(*const Msg) -> LResult;
    type FnDefWindowProcW = unsafe extern "system" fn(Hwnd, u32, WParam, LParam) -> LResult;
    type FnAdjustWindowRect = unsafe extern "system" fn(*mut Rect, u32, Bool) -> Bool;
    type FnSetWindowLongPtrW = unsafe extern "system" fn(Hwnd, c_int, isize) -> isize;
    type FnGetWindowLongPtrW = unsafe extern "system" fn(Hwnd, c_int) -> isize;
    type FnInvalidateRect = unsafe extern "system" fn(Hwnd, *const Rect, Bool) -> Bool;
    type FnValidateRect = unsafe extern "system" fn(Hwnd, *const Rect) -> Bool;

    const GWLP_USERDATA: c_int = -21;

    struct User32 {
        module: HModule,
        register_class: FnRegisterClassExW,
        unregister_class: FnUnregisterClassW,
        create_window: FnCreateWindowExW,
        destroy_window: FnDestroyWindow,
        show_window: FnShowWindow,
        get_message: FnGetMessageW,
        translate_message: FnTranslateMessage,
        dispatch_message: FnDispatchMessageW,
        def_window_proc: FnDefWindowProcW,
        adjust_window_rect: FnAdjustWindowRect,
        set_window_long_ptr: FnSetWindowLongPtrW,
        get_window_long_ptr: FnGetWindowLongPtrW,
        invalidate_rect: FnInvalidateRect,
        validate_rect: FnValidateRect,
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
                get_message: sym!(c"GetMessageW", FnGetMessageW),
                translate_message: sym!(c"TranslateMessage", FnTranslateMessage),
                dispatch_message: sym!(c"DispatchMessageW", FnDispatchMessageW),
                def_window_proc: sym!(c"DefWindowProcW", FnDefWindowProcW),
                adjust_window_rect: sym!(c"AdjustWindowRect", FnAdjustWindowRect),
                set_window_long_ptr: sym!(c"SetWindowLongPtrW", FnSetWindowLongPtrW),
                get_window_long_ptr: sym!(c"GetWindowLongPtrW", FnGetWindowLongPtrW),
                invalidate_rect: sym!(c"InvalidateRect", FnInvalidateRect),
                validate_rect: sym!(c"ValidateRect", FnValidateRect),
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

    struct WndProcFns {
        def_window_proc: FnDefWindowProcW,
        get_window_long_ptr: FnGetWindowLongPtrW,
        validate_rect: FnValidateRect,
    }

    /// Cached `user32.dll` callbacks initialized once before creating any
    /// window so `wnd_proc` never calls `LoadLibraryA`/`FreeLibrary`.
    static WND_PROC_FNS: OnceLock<WndProcFns> = OnceLock::new();
    static NEXT_CLASS_ID: AtomicU64 = AtomicU64::new(1);

    struct WindowState {
        closed: AtomicBool,
        width: AtomicU32,
        height: AtomicU32,
        events: Mutex<VecDeque<WindowEvent>>,
    }

    impl WindowState {
        fn push(&self, ev: WindowEvent) {
            if let Ok(mut q) = self.events.lock() {
                q.push_back(ev);
            }
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: Hwnd,
        msg: u32,
        w_param: WParam,
        l_param: LParam,
    ) -> LResult {
        let Some(fns) = WND_PROC_FNS.get() else {
            return 0;
        };
        let state_ptr =
            unsafe { (fns.get_window_long_ptr)(hwnd, GWLP_USERDATA) } as *const WindowState;
        if state_ptr.is_null() {
            return unsafe { (fns.def_window_proc)(hwnd, msg, w_param, l_param) };
        }
        let state = unsafe { &*state_ptr };
        match msg {
            WM_CLOSE | WM_DESTROY => {
                state.closed.store(true, Ordering::SeqCst);
                state.push(WindowEvent::Close);
                0
            }
            WM_SIZE => {
                let width = (l_param as usize & 0xFFFF) as u32;
                let height = ((l_param as usize >> 16) & 0xFFFF) as u32;
                state.width.store(width, Ordering::Relaxed);
                state.height.store(height, Ordering::Relaxed);
                state.push(WindowEvent::Resize { width, height });
                0
            }
            WM_PAINT => {
                unsafe {
                    (fns.validate_rect)(hwnd, ptr::null());
                }
                state.push(WindowEvent::Redraw);
                0
            }
            WM_KEYDOWN => {
                state.push(WindowEvent::KeyDown(vk_to_key(w_param as u32)));
                0
            }
            WM_KEYUP => {
                state.push(WindowEvent::KeyUp(vk_to_key(w_param as u32)));
                0
            }
            WM_MOUSEMOVE => {
                let x = (l_param as usize & 0xFFFF) as i16 as f32;
                let y = ((l_param as usize >> 16) & 0xFFFF) as i16 as f32;
                state.push(WindowEvent::PointerMove { x, y });
                0
            }
            WM_LBUTTONDOWN => {
                state.push(WindowEvent::PointerButton {
                    button: PointerButton::Left,
                    pressed: true,
                });
                0
            }
            WM_LBUTTONUP => {
                state.push(WindowEvent::PointerButton {
                    button: PointerButton::Left,
                    pressed: false,
                });
                0
            }
            WM_RBUTTONDOWN => {
                state.push(WindowEvent::PointerButton {
                    button: PointerButton::Right,
                    pressed: true,
                });
                0
            }
            WM_RBUTTONUP => {
                state.push(WindowEvent::PointerButton {
                    button: PointerButton::Right,
                    pressed: false,
                });
                0
            }
            WM_MBUTTONDOWN => {
                state.push(WindowEvent::PointerButton {
                    button: PointerButton::Middle,
                    pressed: true,
                });
                0
            }
            WM_MBUTTONUP => {
                state.push(WindowEvent::PointerButton {
                    button: PointerButton::Middle,
                    pressed: false,
                });
                0
            }
            _ => unsafe { (fns.def_window_proc)(hwnd, msg, w_param, l_param) },
        }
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
        vulkan: VulkanContext,
        swapchain: Option<VulkanSwapchain>,
        textures: HashMap<u64, VulkanTexture>,
        blit_staging: HashMap<u64, VulkanBuffer>,
    }

    impl NativeWindow {
        pub fn open(config: &WindowConfig) -> Result<Self, String> {
            let user32 = User32::load()?;
            let _ = WND_PROC_FNS.get_or_init(|| WndProcFns {
                def_window_proc: user32.def_window_proc,
                get_window_long_ptr: user32.get_window_long_ptr,
                validate_rect: user32.validate_rect,
            });
            let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
            let class_id = NEXT_CLASS_ID.fetch_add(1, Ordering::Relaxed);
            let class_name = to_utf16(&format!("SmithNativeWindowClass_{class_id}"));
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
            if unsafe { (user32.register_class)(&wc) } == 0 {
                return Err("Win32 RegisterClassExW failed".to_string());
            }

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
                width: AtomicU32::new(config.width),
                height: AtomicU32::new(config.height),
                events: Mutex::new(VecDeque::new()),
            });
            unsafe {
                (user32.set_window_long_ptr)(
                    hwnd,
                    GWLP_USERDATA,
                    (&*state as *const WindowState) as isize,
                );
                (user32.show_window)(hwnd, SW_SHOW);
            }

            let cleanup_window = || unsafe {
                (user32.set_window_long_ptr)(hwnd, GWLP_USERDATA, 0);
                (user32.destroy_window)(hwnd);
                (user32.unregister_class)(class_name.as_ptr(), hinstance);
            };

            let Some(vulkan) = VulkanContext::new_for_presentation() else {
                cleanup_window();
                return Err(
                    "Vulkan WSI presentation context is not available on Windows".to_string(),
                );
            };
            let swapchain = match unsafe {
                vulkan.create_win32_swapchain(hinstance, hwnd, config.width, config.height)
            } {
                Ok(sc) => sc,
                Err(e) => {
                    drop(vulkan);
                    cleanup_window();
                    return Err(e);
                }
            };

            Ok(Self {
                user32,
                hinstance,
                class_name,
                hwnd,
                state,
                vulkan,
                swapchain: Some(swapchain),
                textures: HashMap::new(),
                blit_staging: HashMap::new(),
            })
        }

        pub fn width(&self) -> u32 {
            self.state.width.load(Ordering::Relaxed)
        }

        pub fn height(&self) -> u32 {
            self.state.height.load(Ordering::Relaxed)
        }

        /// Requests a redraw by invalidating the client area so Win32 posts
        /// `WM_PAINT` and wakes [`Self::next_event`].
        pub fn request_redraw(&mut self) {
            if !self.hwnd.is_null() {
                unsafe {
                    (self.user32.invalidate_rect)(self.hwnd, ptr::null(), 0);
                }
            }
        }

        /// Blocks in `GetMessageW` until the next window event arrives.
        pub fn next_event(&mut self) -> Result<WindowEvent, String> {
            let mut msg = Msg {
                hwnd: ptr::null_mut(),
                message: 0,
                w_param: 0,
                l_param: 0,
                time: 0,
                pt: Point { x: 0, y: 0 },
                l_private: 0,
            };
            loop {
                if let Ok(mut q) = self.state.events.lock()
                    && let Some(ev) = q.pop_front()
                {
                    return Ok(ev);
                }
                if self.state.closed.load(Ordering::SeqCst) {
                    return Ok(WindowEvent::Close);
                }
                let rc = unsafe { (self.user32.get_message)(&mut msg, ptr::null_mut(), 0, 0) };
                if rc <= 0 || msg.message == WM_QUIT {
                    self.state.closed.store(true, Ordering::SeqCst);
                    return Ok(WindowEvent::Close);
                }
                unsafe {
                    (self.user32.translate_message)(&msg);
                    (self.user32.dispatch_message)(&msg);
                }
            }
        }

        pub fn render<F>(&mut self, body: F) -> Result<(), String>
        where
            F: FnOnce(&mut WindowFrame<'_>),
        {
            let mut frame = WindowFrame::new(self.width(), self.height());
            body(&mut frame);
            self.present_frame(&frame)
        }

        pub fn sync_texture_rgba8(
            &mut self,
            tex_id: u64,
            width: u32,
            height: u32,
            rgba8: &[u8],
        ) -> Result<(), String> {
            if let Some(existing) = self.textures.get_mut(&tex_id)
                && existing.width() == width
                && existing.height() == height
            {
                return self.vulkan.update_texture_rgba8(existing, rgba8);
            }
            if let Some(old) = self.textures.remove(&tex_id) {
                self.vulkan.destroy_texture(old);
            }
            let tex = self.vulkan.create_texture_rgba8(width, height, rgba8)?;
            self.textures.insert(tex_id, tex);
            Ok(())
        }

        pub fn blit_buffer_to_texture(
            &mut self,
            tex_id: u64,
            width: u32,
            height: u32,
            rgb_f32: &[u8],
        ) -> Result<(), String> {
            let needs_create = match self.textures.get(&tex_id) {
                Some(existing) => existing.width() != width || existing.height() != height,
                None => true,
            };
            if needs_create {
                if let Some(old) = self.textures.remove(&tex_id) {
                    self.vulkan.destroy_texture(old);
                }
                let rgba_bytes = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or_else(|| "texture dimensions overflow".to_string())?;
                let zeros = vec![0u8; rgba_bytes];
                let tex = self.vulkan.create_texture_rgba8(width, height, &zeros)?;
                self.textures.insert(tex_id, tex);
            }
            let needs_staging = match self.blit_staging.get(&tex_id) {
                Some(existing) => existing.byte_len() != rgb_f32.len(),
                None => true,
            };
            if needs_staging {
                if let Some(old) = self.blit_staging.remove(&tex_id) {
                    self.vulkan.destroy_buffer(old);
                }
                let buf = self.vulkan.upload(rgb_f32)?;
                self.blit_staging.insert(tex_id, buf);
            } else if let Some(buf) = self.blit_staging.get(&tex_id) {
                self.vulkan.update_buffer(buf, rgb_f32)?;
            }
            let buf = self.blit_staging.get(&tex_id).expect("inserted above");
            let tex = self.textures.get_mut(&tex_id).expect("inserted above");
            self.vulkan.blit_buffer_to_texture(tex, buf)
        }

        pub fn bind_shared_surface(
            &mut self,
            _tex_id: u64,
            _width: u32,
            _height: u32,
            _surface_kind: u32,
            _surface_id: u32,
        ) -> Result<bool, String> {
            Ok(false)
        }

        pub fn present_frame(&mut self, frame: &WindowFrame<'_>) -> Result<(), String> {
            for td in &frame.texture_draws {
                if !self.textures.contains_key(&td.tex_id) {
                    let tex = self
                        .vulkan
                        .create_texture_rgba8(td.width, td.height, td.rgba8)?;
                    self.textures.insert(td.tex_id, tex);
                }
            }
            let Some(sc) = self.swapchain.as_ref() else {
                return Err("Win32 Vulkan swapchain is not initialized".to_string());
            };
            let mut ops: Vec<VulkanFrameOp<'_>> =
                Vec::with_capacity(frame.vulkan_draws.len() + frame.texture_draws.len());
            if frame.draw_order.is_empty() {
                for d in &frame.vulkan_draws {
                    ops.push(VulkanFrameOp::Mesh(OffscreenDraw {
                        pipeline: d.pipeline,
                        vertex_bytes: d.vertex_bytes,
                        vertex_count: d.vertex_count,
                        uniform_bytes: d.uniform_bytes,
                    }));
                }
                for td in &frame.texture_draws {
                    if let Some(tex) = self.textures.get(&td.tex_id) {
                        ops.push(VulkanFrameOp::Texture(VulkanTextureDraw {
                            texture: tex,
                            min: td.min,
                            max: td.max,
                        }));
                    }
                }
            } else {
                for &(is_tex, idx) in &frame.draw_order {
                    if is_tex {
                        if let Some(td) = frame.texture_draws.get(idx)
                            && let Some(tex) = self.textures.get(&td.tex_id)
                        {
                            ops.push(VulkanFrameOp::Texture(VulkanTextureDraw {
                                texture: tex,
                                min: td.min,
                                max: td.max,
                            }));
                        }
                    } else if let Some(d) = frame.vulkan_draws.get(idx) {
                        ops.push(VulkanFrameOp::Mesh(OffscreenDraw {
                            pipeline: d.pipeline,
                            vertex_bytes: d.vertex_bytes,
                            vertex_count: d.vertex_count,
                            uniform_bytes: d.uniform_bytes,
                        }));
                    }
                }
            }
            self.vulkan.present_frame_ops(sc, frame.clear_color, &ops)
        }
    }

    impl Drop for NativeWindow {
        fn drop(&mut self) {
            for (_, buf) in self.blit_staging.drain() {
                self.vulkan.destroy_buffer(buf);
            }
            for (_, tex) in self.textures.drain() {
                self.vulkan.destroy_texture(tex);
            }
            // Release Vulkan swapchain before destroying the Win32 HWND.
            if let Some(sc) = self.swapchain.take() {
                self.vulkan.destroy_swapchain(sc);
            }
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
    use std::collections::{HashMap, VecDeque};
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::ptr;

    use super::{
        EventPump, PointerButton, SharedSurfaceCache, WindowConfig, WindowEvent, WindowFrame,
        WindowKey, pump_next_event,
    };
    use crate::target::metal::{
        MAX_IN_FLIGHT_PRESENTS, MetalContext, MetalTexture, MslFrameOp, MslOffscreenDraw,
        MslTextureDraw,
    };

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

    // NSEventType constants.
    const NS_EVENT_LEFT_MOUSE_DOWN: usize = 1;
    const NS_EVENT_LEFT_MOUSE_UP: usize = 2;
    const NS_EVENT_RIGHT_MOUSE_DOWN: usize = 3;
    const NS_EVENT_RIGHT_MOUSE_UP: usize = 4;
    const NS_EVENT_MOUSE_MOVED: usize = 5;
    const NS_EVENT_LEFT_MOUSE_DRAGGED: usize = 6;
    const NS_EVENT_RIGHT_MOUSE_DRAGGED: usize = 7;
    const NS_EVENT_KEY_DOWN: usize = 10;
    const NS_EVENT_KEY_UP: usize = 11;
    const NS_EVENT_OTHER_MOUSE_DOWN: usize = 25;
    const NS_EVENT_OTHER_MOUSE_UP: usize = 26;
    const NS_EVENT_OTHER_MOUSE_DRAGGED: usize = 27;

    fn macos_keycode_to_key(code: u16) -> WindowKey {
        super::macos_keycode_to_key(code)
    }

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
        #[cfg(target_arch = "x86_64")]
        objc_msg_send_stret: *const c_void,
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
            #[cfg(target_arch = "x86_64")]
            let msg_send_stret = unsafe { dlsym(objc, c"objc_msgSend_stret".as_ptr()) };
            let push = unsafe { dlsym(objc, c"objc_autoreleasePoolPush".as_ptr()) };
            let pop = unsafe { dlsym(objc, c"objc_autoreleasePoolPop".as_ptr()) };
            let missing_stret = {
                #[cfg(target_arch = "x86_64")]
                {
                    msg_send_stret.is_null()
                }
                #[cfg(not(target_arch = "x86_64"))]
                {
                    false
                }
            };
            if get_cls.is_null()
                || sel_reg.is_null()
                || msg_send.is_null()
                || missing_stret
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
                #[cfg(target_arch = "x86_64")]
                objc_msg_send_stret: msg_send_stret,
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

        unsafe fn msg_usize(&self, obj: Id, sel: Sel) -> usize {
            let f: unsafe extern "C" fn(Id, Sel) -> usize =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_u16(&self, obj: Id, sel: Sel) -> u16 {
            let f: unsafe extern "C" fn(Id, Sel) -> u16 =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_isize(&self, obj: Id, sel: Sel) -> isize {
            let f: unsafe extern "C" fn(Id, Sel) -> isize =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_point(&self, obj: Id, sel: Sel) -> CGPoint {
            let f: unsafe extern "C" fn(Id, Sel) -> CGPoint =
                unsafe { std::mem::transmute(self.objc_msg_send) };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_rect(&self, obj: Id, sel: Sel) -> CGRect {
            #[cfg(target_arch = "x86_64")]
            {
                let mut out = CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: 0.0,
                        height: 0.0,
                    },
                };
                let f: unsafe extern "C" fn(*mut CGRect, Id, Sel) =
                    unsafe { std::mem::transmute(self.objc_msg_send_stret) };
                unsafe { f(&mut out, obj, sel) };
                out
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                let f: unsafe extern "C" fn(Id, Sel) -> CGRect =
                    unsafe { std::mem::transmute(self.objc_msg_send) };
                unsafe { f(obj, sel) }
            }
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

    struct AutoreleasePool {
        pop: FnAutoreleasePop,
        token: *mut c_void,
    }

    impl AutoreleasePool {
        fn new(libs: &CocoaLibs) -> Self {
            let token = unsafe { (libs.autorelease_push)() };
            Self {
                pop: libs.autorelease_pop,
                token,
            }
        }
    }

    impl Drop for AutoreleasePool {
        fn drop(&mut self) {
            unsafe { (self.pop)(self.token) };
        }
    }

    pub struct NativeWindow {
        libs: CocoaLibs,
        app: Id,
        window: Id,
        metal_layer: Id,
        metal: Option<MetalContext>,
        textures: HashMap<u64, MetalTexture>,
        shared_surfaces: SharedSurfaceCache<MetalTexture>,
        width: u32,
        height: u32,
        events: VecDeque<WindowEvent>,
        redraw_requested: bool,
        closed: bool,
    }

    impl NativeWindow {
        pub fn open(config: &WindowConfig) -> Result<Self, String> {
            let libs = CocoaLibs::load()?;
            let (app, window, metal_layer, metal) = {
                let _pool = AutoreleasePool::new(&libs);

                let app_cls = libs.cls(c"NSApplication");
                if app_cls.is_null() {
                    return Err("NSApplication class not found".to_string());
                }
                let app = unsafe { libs.msg_id(app_cls, libs.sel(c"sharedApplication")) };
                unsafe {
                    // NSApplicationActivationPolicyRegular = 0
                    libs.msg_void_usize(app, libs.sel(c"setActivationPolicy:"), 0);
                    libs.msg_void(app, libs.sel(c"finishLaunching"));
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
                    return Err("NSWindow creation returned nil".to_string());
                }

                let title_ns = match libs.ns_string(&config.title) {
                    Ok(s) => s,
                    Err(e) => {
                        unsafe {
                            libs.msg_void(window, libs.sel(c"release"));
                        }
                        return Err(e);
                    }
                };
                unsafe {
                    libs.msg_void_id(window, libs.sel(c"setTitle:"), title_ns);
                    libs.msg_void_bool(window, libs.sel(c"setReleasedWhenClosed:"), 0);
                    libs.msg_void_bool(window, libs.sel(c"setAcceptsMouseMovedEvents:"), 1);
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
                            libs.msg_void_usize(
                                layer,
                                libs.sel(c"setMaximumDrawableCount:"),
                                MAX_IN_FLIGHT_PRESENTS,
                            );
                            libs.msg_void_bool(layer, libs.sel(c"setPresentsWithTransaction:"), 0);
                            libs.msg_void_bool(layer, libs.sel(c"setDisplaySyncEnabled:"), 1);
                            libs.msg_void_bool(
                                layer,
                                libs.sel(c"setAllowsNextDrawableTimeout:"),
                                1,
                            );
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
                }

                (app, window, metal_layer, metal)
            };

            Ok(Self {
                libs,
                app,
                window,
                metal_layer,
                metal,
                textures: HashMap::new(),
                shared_surfaces: SharedSurfaceCache::new(),
                width: config.width,
                height: config.height,
                events: VecDeque::new(),
                redraw_requested: true,
                closed: false,
            })
        }

        pub fn width(&self) -> u32 {
            self.width
        }

        pub fn height(&self) -> u32 {
            self.height
        }

        pub fn request_redraw(&mut self) {
            self.redraw_requested = true;
        }

        fn translate_ns_event(&mut self, ev: Id) {
            let ev_type = unsafe { self.libs.msg_usize(ev, self.libs.sel(c"type")) };
            match ev_type {
                NS_EVENT_KEY_DOWN => {
                    let code = unsafe { self.libs.msg_u16(ev, self.libs.sel(c"keyCode")) };
                    self.events
                        .push_back(WindowEvent::KeyDown(macos_keycode_to_key(code)));
                }
                NS_EVENT_KEY_UP => {
                    let code = unsafe { self.libs.msg_u16(ev, self.libs.sel(c"keyCode")) };
                    self.events
                        .push_back(WindowEvent::KeyUp(macos_keycode_to_key(code)));
                }
                NS_EVENT_MOUSE_MOVED
                | NS_EVENT_LEFT_MOUSE_DRAGGED
                | NS_EVENT_RIGHT_MOUSE_DRAGGED
                | NS_EVENT_OTHER_MOUSE_DRAGGED => {
                    let pt = unsafe { self.libs.msg_point(ev, self.libs.sel(c"locationInWindow")) };
                    let y = f64::from(self.height) - pt.y;
                    self.events.push_back(WindowEvent::PointerMove {
                        x: pt.x as f32,
                        y: y as f32,
                    });
                }
                NS_EVENT_LEFT_MOUSE_DOWN => {
                    self.events.push_back(WindowEvent::PointerButton {
                        button: PointerButton::Left,
                        pressed: true,
                    });
                }
                NS_EVENT_LEFT_MOUSE_UP => {
                    self.events.push_back(WindowEvent::PointerButton {
                        button: PointerButton::Left,
                        pressed: false,
                    });
                }
                NS_EVENT_RIGHT_MOUSE_DOWN => {
                    self.events.push_back(WindowEvent::PointerButton {
                        button: PointerButton::Right,
                        pressed: true,
                    });
                }
                NS_EVENT_RIGHT_MOUSE_UP => {
                    self.events.push_back(WindowEvent::PointerButton {
                        button: PointerButton::Right,
                        pressed: false,
                    });
                }
                NS_EVENT_OTHER_MOUSE_DOWN | NS_EVENT_OTHER_MOUSE_UP => {
                    let num = unsafe { self.libs.msg_isize(ev, self.libs.sel(c"buttonNumber")) };
                    let button = if num == 2 {
                        PointerButton::Middle
                    } else {
                        PointerButton::Other(num.max(0) as u32)
                    };
                    self.events.push_back(WindowEvent::PointerButton {
                        button,
                        pressed: ev_type == NS_EVENT_OTHER_MOUSE_DOWN,
                    });
                }
                _ => {}
            }
        }

        fn sync_window_state(&mut self) {
            let visible = unsafe { self.libs.msg_bool(self.window, self.libs.sel(c"isVisible")) };
            if !visible {
                if !self.closed {
                    self.closed = true;
                    self.events.push_back(WindowEvent::Close);
                }
                return;
            }
            let view = unsafe { self.libs.msg_id(self.window, self.libs.sel(c"contentView")) };
            if !view.is_null() {
                let frame = unsafe { self.libs.msg_rect(view, self.libs.sel(c"frame")) };
                let w = frame.size.width.max(0.0).round() as u32;
                let h = frame.size.height.max(0.0).round() as u32;
                if w > 0 && h > 0 && (w != self.width || h != self.height) {
                    self.width = w;
                    self.height = h;
                    if !self.metal_layer.is_null() {
                        unsafe {
                            self.libs.msg_void_size(
                                self.metal_layer,
                                self.libs.sel(c"setDrawableSize:"),
                                CGSize {
                                    width: f64::from(w),
                                    height: f64::from(h),
                                },
                            );
                        }
                    }
                    self.events.push_back(WindowEvent::Resize {
                        width: w,
                        height: h,
                    });
                    self.redraw_requested = true;
                }
            }
        }

        /// Drains all already-queued Cocoa events without blocking
        /// (`NSDate.distantPast`), dispatching each to AppKit and synchronizing
        /// window visibility and size state.
        fn drain_pending_events(&mut self) -> Result<(), String> {
            const MAX_DRAIN_PER_TICK: usize = 256;

            let _pool = AutoreleasePool::new(&self.libs);
            let mode = self.libs.ns_string("kCFRunLoopDefaultMode")?;
            let date_cls = self.libs.cls(c"NSDate");
            let distant_past = unsafe { self.libs.msg_id(date_cls, self.libs.sel(c"distantPast")) };
            let sel_next = self
                .libs
                .sel(c"nextEventMatchingMask:untilDate:inMode:dequeue:");
            let sel_send = self.libs.sel(c"sendEvent:");

            for _ in 0..MAX_DRAIN_PER_TICK {
                let ev = unsafe {
                    self.libs.msg_next_event(
                        self.app,
                        sel_next,
                        NS_EVENT_MASK_ANY,
                        distant_past,
                        mode,
                        1,
                    )
                };
                if ev.is_null() {
                    break;
                }
                self.translate_ns_event(ev);
                unsafe {
                    self.libs.msg_void_id(self.app, sel_send, ev);
                }
            }
            self.sync_window_state();
            Ok(())
        }

        /// Blocks in Cocoa's run loop (`NSDate.distantFuture`) until an event
        /// arrives (0% CPU while idle), dispatches it, and synchronizes window
        /// state.
        fn wait_for_event(&mut self) -> Result<(), String> {
            let _pool = AutoreleasePool::new(&self.libs);
            let mode = self.libs.ns_string("kCFRunLoopDefaultMode")?;
            let date_cls = self.libs.cls(c"NSDate");
            let distant_future =
                unsafe { self.libs.msg_id(date_cls, self.libs.sel(c"distantFuture")) };
            let sel_next = self
                .libs
                .sel(c"nextEventMatchingMask:untilDate:inMode:dequeue:");
            let sel_send = self.libs.sel(c"sendEvent:");
            let ev = unsafe {
                self.libs.msg_next_event(
                    self.app,
                    sel_next,
                    NS_EVENT_MASK_ANY,
                    distant_future,
                    mode,
                    1,
                )
            };
            if !ev.is_null() {
                self.translate_ns_event(ev);
                unsafe {
                    self.libs.msg_void_id(self.app, sel_send, ev);
                }
            }
            self.sync_window_state();
            Ok(())
        }

        /// Returns the next [`WindowEvent`], draining pending Cocoa events with
        /// `NSDate.distantPast` before returning a requested redraw, and
        /// blocking via `NSDate.distantFuture` with 0% CPU usage whenever no
        /// event or redraw is pending.
        pub fn next_event(&mut self) -> Result<WindowEvent, String> {
            pump_next_event(self)
        }

        pub fn render<F>(&mut self, body: F) -> Result<(), String>
        where
            F: FnOnce(&mut WindowFrame<'_>),
        {
            let mut frame = WindowFrame::new(self.width(), self.height());
            body(&mut frame);
            self.present_frame(&frame)
        }

        pub fn sync_texture_rgba8(
            &mut self,
            tex_id: u64,
            width: u32,
            height: u32,
            rgba8: &[u8],
        ) -> Result<(), String> {
            let _pool = AutoreleasePool::new(&self.libs);
            let Some(ref mut mtl) = self.metal else {
                return Ok(());
            };
            self.shared_surfaces.remove(tex_id);
            if let Some(existing) = self.textures.get_mut(&tex_id)
                && existing.width() == width
                && existing.height() == height
                && existing.iosurface_id().is_none()
            {
                return mtl.update_texture_rgba8(existing, rgba8);
            }
            self.textures.remove(&tex_id);
            let tex = mtl.create_texture_rgba8(width, height, rgba8)?;
            self.textures.insert(tex_id, tex);
            Ok(())
        }

        pub fn blit_buffer_to_texture(
            &mut self,
            tex_id: u64,
            width: u32,
            height: u32,
            rgb_f32: &[u8],
        ) -> Result<(), String> {
            let _pool = AutoreleasePool::new(&self.libs);
            let Some(ref mut mtl) = self.metal else {
                return Ok(());
            };
            self.shared_surfaces.remove(tex_id);
            let needs_create = match self.textures.get(&tex_id) {
                Some(existing) => {
                    existing.width() != width
                        || existing.height() != height
                        || existing.iosurface_id().is_some()
                }
                None => true,
            };
            if needs_create {
                self.textures.remove(&tex_id);
                let rgba_bytes = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or_else(|| "texture dimensions overflow".to_string())?;
                let zeros = vec![0u8; rgba_bytes];
                let tex = mtl.create_texture_rgba8(width, height, &zeros)?;
                self.textures.insert(tex_id, tex);
            }
            let buf = mtl.upload(rgb_f32)?;
            let tex = self.textures.get_mut(&tex_id).expect("inserted above");
            let res = mtl.blit_buffer_to_texture(tex, &buf);
            mtl.destroy_buffer(buf);
            res
        }

        pub fn bind_shared_surface(
            &mut self,
            tex_id: u64,
            width: u32,
            height: u32,
            surface_kind: u32,
            surface_id: u32,
        ) -> Result<bool, String> {
            let _pool = AutoreleasePool::new(&self.libs);
            if surface_kind != crate::target::window_runtime::SHARED_SURFACE_IOSURFACE
                || surface_id == 0
                || width == 0
                || height == 0
            {
                return Ok(false);
            }
            let Some(ref mut mtl) = self.metal else {
                return Ok(false);
            };
            self.textures.remove(&tex_id);
            let _hit = self
                .shared_surfaces
                .bind(tex_id, width, height, surface_id, || {
                    mtl.create_texture_from_iosurface(width, height, surface_id)
                })?;
            Ok(true)
        }

        pub fn present_frame(&mut self, frame: &WindowFrame<'_>) -> Result<(), String> {
            let _pool = AutoreleasePool::new(&self.libs);
            if let Some(ref mut mtl) = self.metal
                && !self.metal_layer.is_null()
            {
                for td in &frame.texture_draws {
                    if !self.shared_surfaces.contains_key(td.tex_id)
                        && !self.textures.contains_key(&td.tex_id)
                    {
                        let tex = mtl.create_texture_rgba8(td.width, td.height, td.rgba8)?;
                        self.textures.insert(td.tex_id, tex);
                    }
                }
                let mut ops: Vec<MslFrameOp<'_>> =
                    Vec::with_capacity(frame.metal_draws.len() + frame.texture_draws.len());
                if frame.draw_order.is_empty() {
                    for d in &frame.metal_draws {
                        ops.push(MslFrameOp::Mesh(MslOffscreenDraw {
                            pipeline: d.pipeline,
                            vertex_bytes: d.vertex_bytes,
                            vertex_count: d.vertex_count,
                            uniform_bytes: d.uniform_bytes,
                        }));
                    }
                    for td in &frame.texture_draws {
                        if let Some(tex) = self
                            .shared_surfaces
                            .active_texture(td.tex_id)
                            .or_else(|| self.textures.get(&td.tex_id))
                        {
                            ops.push(MslFrameOp::Texture(MslTextureDraw {
                                texture: tex,
                                min: td.min,
                                max: td.max,
                            }));
                        }
                    }
                } else {
                    for &(is_tex, idx) in &frame.draw_order {
                        if is_tex {
                            if let Some(td) = frame.texture_draws.get(idx)
                                && let Some(tex) = self
                                    .shared_surfaces
                                    .active_texture(td.tex_id)
                                    .or_else(|| self.textures.get(&td.tex_id))
                            {
                                ops.push(MslFrameOp::Texture(MslTextureDraw {
                                    texture: tex,
                                    min: td.min,
                                    max: td.max,
                                }));
                            }
                        } else if let Some(d) = frame.metal_draws.get(idx) {
                            ops.push(MslFrameOp::Mesh(MslOffscreenDraw {
                                pipeline: d.pipeline,
                                vertex_bytes: d.vertex_bytes,
                                vertex_count: d.vertex_count,
                                uniform_bytes: d.uniform_bytes,
                            }));
                        }
                    }
                }
                unsafe {
                    mtl.present_layer_drawable_ops(self.metal_layer, frame.clear_color, &ops)?;
                }
            }
            Ok(())
        }
    }

    impl EventPump for NativeWindow {
        fn pop_queued(&mut self) -> Option<WindowEvent> {
            self.events.pop_front()
        }

        fn is_closed(&self) -> bool {
            self.closed
        }

        fn redraw_requested(&self) -> bool {
            self.redraw_requested
        }

        fn clear_redraw_requested(&mut self) {
            self.redraw_requested = false;
        }

        fn drain_nonblocking(&mut self) -> Result<(), String> {
            self.drain_pending_events()
        }

        fn wait_blocking(&mut self) -> Result<(), String> {
            self.wait_for_event()
        }
    }

    impl Drop for NativeWindow {
        fn drop(&mut self) {
            let _pool = AutoreleasePool::new(&self.libs);
            // Flush and wait for any in-flight present command buffers before
            // releasing textures and the `CAMetalLayer`.
            self.metal = None;
            self.shared_surfaces.clear();
            self.textures.clear();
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
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod platform {
    use super::{WindowConfig, WindowEvent, WindowFrame};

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

        pub fn next_event(&mut self) -> Result<WindowEvent, String> {
            Ok(WindowEvent::Close)
        }

        pub fn request_redraw(&mut self) {}

        pub fn sync_texture_rgba8(
            &mut self,
            _tex_id: u64,
            _width: u32,
            _height: u32,
            _rgba8: &[u8],
        ) -> Result<(), String> {
            Ok(())
        }

        pub fn blit_buffer_to_texture(
            &mut self,
            _tex_id: u64,
            _width: u32,
            _height: u32,
            _rgb_f32: &[u8],
        ) -> Result<(), String> {
            Ok(())
        }

        pub fn bind_shared_surface(
            &mut self,
            _tex_id: u64,
            _width: u32,
            _height: u32,
            _surface_kind: u32,
            _surface_id: u32,
        ) -> Result<bool, String> {
            Ok(false)
        }

        pub fn render<F>(&mut self, body: F) -> Result<(), String>
        where
            F: FnOnce(&mut WindowFrame<'_>),
        {
            let mut frame = WindowFrame::new(0, 0);
            body(&mut frame);
            Ok(())
        }

        pub fn present_frame(&mut self, _frame: &WindowFrame<'_>) -> Result<(), String> {
            Ok(())
        }
    }
}

pub use platform::NativeWindow;

/// Opens a scoped [`NativeWindow`], lends it mutably to `body` to pull
/// [`WindowEvent`]s and render frames on demand, and releases all OS and GPU
/// resources cleanly when `body` returns.
pub fn open_window<F>(config: &WindowConfig, body: F) -> Result<(), String>
where
    F: FnOnce(&mut NativeWindow) -> Result<(), String>,
{
    let mut win = NativeWindow::open(config)?;
    let res = body(&mut win);
    drop(win);
    res
}

#[cfg(any(target_os = "macos", test))]
trait EventPump {
    fn pop_queued(&mut self) -> Option<WindowEvent>;
    fn is_closed(&self) -> bool;
    fn redraw_requested(&self) -> bool;
    fn clear_redraw_requested(&mut self);
    fn drain_nonblocking(&mut self) -> Result<(), String>;
    fn wait_blocking(&mut self) -> Result<(), String>;
}

/// Shared drain-before-redraw scheduling loop used by the macOS backend and
/// verified cross-platform by unit tests.
///
/// Priority order:
/// 1. Already-queued OS events (`pop_queued`).
/// 2. `WindowEvent::Close` if the window is already closed.
/// 3. When `redraw_requested` is set: drain pending OS events non-blockingly
///    first, return any newly queued event (keeping `redraw_requested` intact)
///    or `WindowEvent::Close`, and only if nothing else is pending clear
///    `redraw_requested` and return `WindowEvent::Redraw`.
/// 4. Blocking wait (`wait_blocking`) when idle (`redraw_requested == false`).
#[cfg(any(target_os = "macos", test))]
fn pump_next_event<P: EventPump>(pump: &mut P) -> Result<WindowEvent, String> {
    loop {
        if let Some(ev) = pump.pop_queued() {
            return Ok(ev);
        }
        if pump.is_closed() {
            return Ok(WindowEvent::Close);
        }
        if pump.redraw_requested() {
            pump.drain_nonblocking()?;
            if let Some(ev) = pump.pop_queued() {
                return Ok(ev);
            }
            if pump.is_closed() {
                return Ok(WindowEvent::Close);
            }
            pump.clear_redraw_requested();
            return Ok(WindowEvent::Redraw);
        }
        pump.wait_blocking()?;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::{EventPump, WindowEvent, WindowKey, pump_next_event};

    struct FakePump {
        events: VecDeque<WindowEvent>,
        redraw_requested: bool,
        closed: bool,
        os_pending: VecDeque<Vec<WindowEvent>>,
        os_close_on_drain: bool,
        blocking_events: VecDeque<Option<WindowEvent>>,
        drain_calls: usize,
        wait_calls: usize,
    }

    impl FakePump {
        fn new(redraw_requested: bool) -> Self {
            Self {
                events: VecDeque::new(),
                redraw_requested,
                closed: false,
                os_pending: VecDeque::new(),
                os_close_on_drain: false,
                blocking_events: VecDeque::new(),
                drain_calls: 0,
                wait_calls: 0,
            }
        }
    }

    impl EventPump for FakePump {
        fn pop_queued(&mut self) -> Option<WindowEvent> {
            self.events.pop_front()
        }

        fn is_closed(&self) -> bool {
            self.closed
        }

        fn redraw_requested(&self) -> bool {
            self.redraw_requested
        }

        fn clear_redraw_requested(&mut self) {
            self.redraw_requested = false;
        }

        fn drain_nonblocking(&mut self) -> Result<(), String> {
            self.drain_calls += 1;
            if let Some(batch) = self.os_pending.pop_front() {
                self.events.extend(batch);
            }
            if self.os_close_on_drain {
                self.os_close_on_drain = false;
                self.closed = true;
                self.events.push_back(WindowEvent::Close);
            }
            Ok(())
        }

        fn wait_blocking(&mut self) -> Result<(), String> {
            self.wait_calls += 1;
            match self.blocking_events.pop_front() {
                Some(Some(ev)) => {
                    if matches!(ev, WindowEvent::Close) {
                        self.closed = true;
                    }
                    self.events.push_back(ev);
                    Ok(())
                }
                Some(None) => Ok(()),
                None => Err("unexpected blocking wait with empty test queue".to_string()),
            }
        }
    }

    #[test]
    fn drains_pending_os_events_before_redraw_and_preserves_redraw_flag() {
        let mut pump = FakePump::new(true);
        pump.os_pending.push_back(vec![
            WindowEvent::KeyDown(WindowKey::Escape),
            WindowEvent::Resize {
                width: 800,
                height: 600,
            },
        ]);

        assert_eq!(
            pump_next_event(&mut pump).unwrap(),
            WindowEvent::KeyDown(WindowKey::Escape)
        );
        assert!(pump.redraw_requested);
        assert_eq!(pump.drain_calls, 1);
        assert_eq!(pump.wait_calls, 0);

        assert_eq!(
            pump_next_event(&mut pump).unwrap(),
            WindowEvent::Resize {
                width: 800,
                height: 600,
            }
        );
        assert!(pump.redraw_requested);
        assert_eq!(pump.drain_calls, 1);

        assert_eq!(pump_next_event(&mut pump).unwrap(), WindowEvent::Redraw);
        assert!(!pump.redraw_requested);
        assert_eq!(pump.drain_calls, 2);
        assert_eq!(pump.wait_calls, 0);
    }

    #[test]
    fn close_is_prioritized_over_redraw() {
        let mut pump = FakePump::new(true);
        pump.os_close_on_drain = true;

        assert_eq!(pump_next_event(&mut pump).unwrap(), WindowEvent::Close);
        assert!(pump.closed);
        assert_eq!(pump.wait_calls, 0);

        // Even if redraw_requested is still true after close, subsequent calls
        // return Close immediately without polling or delivering Redraw.
        let drains_after_close = pump.drain_calls;
        assert_eq!(pump_next_event(&mut pump).unwrap(), WindowEvent::Close);
        assert_eq!(pump.drain_calls, drains_after_close);
        assert_eq!(pump.wait_calls, 0);
    }

    #[test]
    fn continuous_animation_never_starves_input_events() {
        let mut pump = FakePump::new(true);
        // Frame 1: no OS events yet -> delivers Redraw.
        assert_eq!(pump_next_event(&mut pump).unwrap(), WindowEvent::Redraw);
        // App schedules another redraw inside its .redraw handler.
        pump.redraw_requested = true;
        // User presses Space during the frame.
        pump.os_pending
            .push_back(vec![WindowEvent::KeyDown(WindowKey::Space)]);

        // Next call drains Space before returning Redraw.
        assert_eq!(
            pump_next_event(&mut pump).unwrap(),
            WindowEvent::KeyDown(WindowKey::Space)
        );
        assert_eq!(pump_next_event(&mut pump).unwrap(), WindowEvent::Redraw);
        assert_eq!(pump.wait_calls, 0);
    }

    #[test]
    fn idle_window_blocks_when_redraw_not_requested() {
        let mut pump = FakePump::new(false);
        // First wakeup delivers an unhandled OS event (None), second delivers Enter.
        pump.blocking_events.push_back(None);
        pump.blocking_events
            .push_back(Some(WindowEvent::KeyDown(WindowKey::Enter)));

        assert_eq!(
            pump_next_event(&mut pump).unwrap(),
            WindowEvent::KeyDown(WindowKey::Enter)
        );
        assert_eq!(pump.drain_calls, 0);
        assert_eq!(pump.wait_calls, 2);
    }

    #[test]
    fn evdev_translates_digits_letters_and_fallback() {
        use super::wayland::evdev_to_key;

        let digits: [(u32, u8); 10] = [
            (11, b'0'),
            (2, b'1'),
            (3, b'2'),
            (4, b'3'),
            (5, b'4'),
            (6, b'5'),
            (7, b'6'),
            (8, b'7'),
            (9, b'8'),
            (10, b'9'),
        ];
        for (code, ch) in digits {
            assert_eq!(
                evdev_to_key(code),
                WindowKey::Char(u32::from(ch)),
                "evdev digit {code}"
            );
        }

        let letters: [(u32, u8); 26] = [
            (30, b'a'),
            (48, b'b'),
            (46, b'c'),
            (32, b'd'),
            (18, b'e'),
            (33, b'f'),
            (34, b'g'),
            (35, b'h'),
            (23, b'i'),
            (36, b'j'),
            (37, b'k'),
            (38, b'l'),
            (50, b'm'),
            (49, b'n'),
            (24, b'o'),
            (25, b'p'),
            (16, b'q'),
            (19, b'r'),
            (31, b's'),
            (20, b't'),
            (22, b'u'),
            (47, b'v'),
            (17, b'w'),
            (45, b'x'),
            (21, b'y'),
            (44, b'z'),
        ];
        for (code, ch) in letters {
            assert_eq!(
                evdev_to_key(code),
                WindowKey::Char(u32::from(ch)),
                "evdev letter {code}"
            );
        }

        // Unmapped hardware keys fall back to WindowKey::Code.
        assert_eq!(evdev_to_key(42), WindowKey::Code(42)); // KEY_LEFTSHIFT
        assert_eq!(evdev_to_key(59), WindowKey::Code(59)); // KEY_F1
    }

    #[test]
    fn win32_vk_translates_digits_letters_and_fallback() {
        use super::win32_vk_to_key;

        for (i, ch) in (b'0'..=b'9').enumerate() {
            let vk = 0x30 + i as u32;
            assert_eq!(
                win32_vk_to_key(vk),
                WindowKey::Char(u32::from(ch)),
                "win32 digit {vk:#x}"
            );
        }
        for (i, ch) in (b'a'..=b'z').enumerate() {
            let vk = 0x41 + i as u32;
            assert_eq!(
                win32_vk_to_key(vk),
                WindowKey::Char(u32::from(ch)),
                "win32 letter {vk:#x}"
            );
        }

        assert_eq!(win32_vk_to_key(0x1B), WindowKey::Escape);
        assert_eq!(win32_vk_to_key(0x0D), WindowKey::Enter);
        assert_eq!(win32_vk_to_key(0x20), WindowKey::Space);
        assert_eq!(win32_vk_to_key(0x70), WindowKey::Code(0x70)); // VK_F1
        assert_eq!(win32_vk_to_key(0x10), WindowKey::Code(0x10)); // VK_SHIFT
    }

    #[test]
    fn macos_keycode_translates_digits_letters_and_fallback() {
        use super::macos_keycode_to_key;

        let digits: [(u16, u8); 10] = [
            (0x1D, b'0'),
            (0x12, b'1'),
            (0x13, b'2'),
            (0x14, b'3'),
            (0x15, b'4'),
            (0x17, b'5'),
            (0x16, b'6'),
            (0x1A, b'7'),
            (0x1C, b'8'),
            (0x19, b'9'),
        ];
        for (code, ch) in digits {
            assert_eq!(
                macos_keycode_to_key(code),
                WindowKey::Char(u32::from(ch)),
                "macos digit {code:#x}"
            );
        }

        let letters: [(u16, u8); 26] = [
            (0x00, b'a'),
            (0x0B, b'b'),
            (0x08, b'c'),
            (0x02, b'd'),
            (0x0E, b'e'),
            (0x03, b'f'),
            (0x05, b'g'),
            (0x04, b'h'),
            (0x22, b'i'),
            (0x26, b'j'),
            (0x28, b'k'),
            (0x25, b'l'),
            (0x2E, b'm'),
            (0x2D, b'n'),
            (0x1F, b'o'),
            (0x23, b'p'),
            (0x0C, b'q'),
            (0x0F, b'r'),
            (0x01, b's'),
            (0x11, b't'),
            (0x20, b'u'),
            (0x09, b'v'),
            (0x0D, b'w'),
            (0x07, b'x'),
            (0x10, b'y'),
            (0x06, b'z'),
        ];
        for (code, ch) in letters {
            assert_eq!(
                macos_keycode_to_key(code),
                WindowKey::Char(u32::from(ch)),
                "macos letter {code:#x}"
            );
        }

        assert_eq!(macos_keycode_to_key(53), WindowKey::Escape);
        assert_eq!(macos_keycode_to_key(36), WindowKey::Enter);
        assert_eq!(macos_keycode_to_key(49), WindowKey::Space);
        assert_eq!(macos_keycode_to_key(0x7A), WindowKey::Code(0x7A)); // kVK_F1
        assert_eq!(macos_keycode_to_key(0x38), WindowKey::Code(0x38)); // kVK_Shift
    }
}
