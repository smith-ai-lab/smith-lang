//! Metal compute runtime with zero external Rust crate dependencies.
//!
//! On macOS, dynamically loads `Metal.framework` (`MTLCreateSystemDefaultDevice`)
//! and `libobjc.A.dylib` (`objc_getClass`, `sel_registerName`, `objc_msgSend`,
//! `objc_autoreleasePoolPush`, `objc_autoreleasePoolPop`) at runtime and
//! allocates buffers in `MTLResourceStorageModeShared` (0) for zero-copy
//! unified memory on Apple Silicon.
//!
//! On Linux, Windows, or macOS machines without a Metal device (such as headless
//! Intel VMs), [`MetalContext::new`] returns `None` so callers fall back cleanly
//! to CPU execution.

use super::msl::CompiledMslGraphicsPipeline;
use super::spirv::ShaderType;
pub use super::vulkan::TransferStats;

/// Cache key for a compiled Metal mesh `MTLRenderPipelineState`.
///
/// Includes every input that affects the compiled render pipeline state:
/// MSL source, vertex and fragment entry names, vertex buffer stride,
/// vertex attribute `(location, type, offset)` descriptors, and color
/// attachment pixel format.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MeshPipelineKey {
    source: String,
    vertex_entry: String,
    fragment_entry: String,
    vertex_stride: u32,
    vertex_fields: Vec<(u32, ShaderType, u32)>,
    pixel_format: usize,
}

impl MeshPipelineKey {
    /// Builds a cache key from a compiled MSL graphics pipeline and target
    /// `MTLPixelFormat`.
    pub fn from_pipeline(pipeline: &CompiledMslGraphicsPipeline, pixel_format: usize) -> Self {
        Self {
            source: pipeline.source.clone(),
            vertex_entry: pipeline.vertex_entry.clone(),
            fragment_entry: pipeline.fragment_entry.clone(),
            vertex_stride: pipeline.spec.vertex_stride,
            vertex_fields: pipeline
                .spec
                .vertex_fields
                .iter()
                .map(|f| (f.location, f.ty, f.offset))
                .collect(),
            pixel_format,
        }
    }
}

/// One draw call submitted to [`MetalContext::render_offscreen`].
pub struct MslOffscreenDraw<'a> {
    pub pipeline: &'a CompiledMslGraphicsPipeline,
    pub vertex_bytes: &'a [u8],
    pub vertex_count: u32,
    pub uniform_bytes: &'a [u8],
}

/// One textured 2D quad draw call submitted to [`MetalContext`].
pub struct MslTextureDraw<'a> {
    pub texture: &'a MetalTexture,
    pub min: [f32; 2],
    pub max: [f32; 2],
}

/// An ordered draw operation inside a Metal render pass.
pub enum MslFrameOp<'a> {
    Mesh(MslOffscreenDraw<'a>),
    Texture(MslTextureDraw<'a>),
}

/// Built-in MSL shader for drawing a 2-triangle textured quad from a 2D texture.
pub const TEXTURED_QUAD_MSL_SOURCE: &str = r#"#include <metal_stdlib>
using namespace metal;
struct SmithTexQuadVert {
  float2 pos [[attribute(0)]];
  float2 uv  [[attribute(1)]];
};
struct SmithTexQuadOut {
  float4 position [[position]];
  float2 uv;
};
vertex SmithTexQuadOut smith_tex_quad_vs(SmithTexQuadVert in [[stage_in]]) {
  SmithTexQuadOut out;
  out.position = float4(in.pos, 0.0, 1.0);
  out.uv = in.uv;
  return out;
}
fragment float4 smith_tex_quad_fs(
  SmithTexQuadOut in [[stage_in]],
  texture2d<float> tex [[texture(0)]]
) {
  constexpr sampler s(mag_filter::nearest, min_filter::nearest, address::clamp_to_edge);
  float4 c = tex.sample(s, in.uv);
  return float4(c.rgb, 1.0);
}
"#;

/// Built-in MSL compute kernel that converts a GPU-resident `[h, w, 3]f32`
/// row-major RGB buffer directly into a 2D `RGBA8Unorm` `MTLTexture` with
/// NaN-safe `[0.0, 1.0]` clamping and exact CPU-matching quantization.
pub const BLIT_RGB_F32_TO_RGBA8_MSL_SOURCE: &str = r#"#include <metal_stdlib>
using namespace metal;
struct SmithBlitDims {
  uint width;
  uint height;
};
static inline float smith_clamp01(float c) {
  if ((as_type<uint>(c) & 0x7FFFFFFFu) > 0x7F800000u) return 0.0f;
  return (c > 0.0f) ? ((c < 1.0f) ? c : 1.0f) : 0.0f;
}
kernel void smith_blit_rgb_f32_to_rgba8(
  device const float *src [[buffer(0)]],
  constant SmithBlitDims &dims [[buffer(1)]],
  texture2d<float, access::write> dst [[texture(0)]],
  uint2 gid [[thread_position_in_grid]]
) {
  if (gid.x >= dims.width || gid.y >= dims.height) {
    return;
  }
  uint base = (gid.y * dims.width + gid.x) * 3u;
  float r = smith_clamp01(src[base + 0u]);
  float g = smith_clamp01(src[base + 1u]);
  float b = smith_clamp01(src[base + 2u]);
  float qr = floor(r * 255.0f + 0.5f) / 255.0f;
  float qg = floor(g * 255.0f + 0.5f) / 255.0f;
  float qb = floor(b * 255.0f + 0.5f) / 255.0f;
  dst.write(float4(qr, qg, qb, 1.0f), gid);
}
"#;

/// Builds the 6 vertices (2 triangles, 96 bytes: `[pos.x, pos.y, u, v]` each)
/// for a clip-space rectangle `[min, max]`, mapping top-left `(min.x, max.y)` to
/// UV `(0, 0)` and bottom-right `(max.x, min.y)` to UV `(1, 1)`.
pub fn textured_quad_vertex_bytes(min: [f32; 2], max: [f32; 2]) -> [u8; 96] {
    let verts: [f32; 24] = [
        min[0], max[1], 0.0, 0.0, // top-left
        max[0], max[1], 1.0, 0.0, // top-right
        max[0], min[1], 1.0, 1.0, // bottom-right
        min[0], max[1], 0.0, 0.0, // top-left
        max[0], min[1], 1.0, 1.0, // bottom-right
        min[0], min[1], 0.0, 1.0, // bottom-left
    ];
    let mut bytes = [0u8; 96];
    for (i, v) in verts.iter().enumerate() {
        bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    bytes
}

/// Maximum number of concurrent in-flight presentation command buffers
/// (matches `CAMetalLayer.maximumDrawableCount = 3` for triple-buffered
/// 120 Hz pacing without stalling frame N+1 encoding on frame N completion).
pub const MAX_IN_FLIGHT_PRESENTS: usize = 3;

/// Bounded FIFO queue of in-flight presentation frames.
///
/// Reaps already-completed frames non-blockingly at the start of each frame
/// and only blocks on the oldest frame when `len >= max_in_flight`, allowing
/// up to [`MAX_IN_FLIGHT_PRESENTS`] frames to overlap across CPU and GPU.
pub struct PresentPipeline<T> {
    in_flight: std::collections::VecDeque<T>,
    max_in_flight: usize,
}

impl<T> PresentPipeline<T> {
    /// Creates an empty pipeline with the given maximum in-flight depth (at least 1).
    pub fn new(max_in_flight: usize) -> Self {
        let cap = max_in_flight.max(1);
        Self {
            in_flight: std::collections::VecDeque::with_capacity(cap),
            max_in_flight: cap,
        }
    }

    /// Number of currently in-flight frames.
    pub fn len(&self) -> usize {
        self.in_flight.len()
    }

    /// Returns `true` when no frames are currently in flight.
    pub fn is_empty(&self) -> bool {
        self.in_flight.is_empty()
    }

    /// Maximum number of frames allowed in flight simultaneously.
    pub fn max_in_flight(&self) -> usize {
        self.max_in_flight
    }

    /// Non-blockingly pops and passes all leading completed frames to `on_reap`,
    /// stopping at the first frame that is still executing on the GPU.
    pub fn reap_completed<F, R>(&mut self, mut is_complete: F, mut on_reap: R)
    where
        F: FnMut(&T) -> bool,
        R: FnMut(T),
    {
        while let Some(front) = self.in_flight.front() {
            if !is_complete(front) {
                break;
            }
            if let Some(done) = self.in_flight.pop_front() {
                on_reap(done);
            }
        }
    }

    /// If the pipeline is at capacity (`len >= max_in_flight`), pops and
    /// returns the oldest in-flight frame so the caller can wait on it before
    /// encoding a new frame. Otherwise returns `None` without blocking.
    pub fn pop_if_full(&mut self) -> Option<T> {
        if self.in_flight.len() >= self.max_in_flight {
            self.in_flight.pop_front()
        } else {
            None
        }
    }

    /// Records a newly committed in-flight frame at the tail of the FIFO queue.
    pub fn push(&mut self, item: T) {
        self.in_flight.push_back(item);
    }

    /// Drains all in-flight frames in FIFO submission order.
    pub fn drain_all<R>(&mut self, mut on_drain: R)
    where
        R: FnMut(T),
    {
        while let Some(item) = self.in_flight.pop_front() {
            on_drain(item);
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::ptr;
    use std::sync::Arc;

    use super::super::msl::CompiledMslKernel;
    use super::super::spirv::ShaderType;
    use super::{
        BLIT_RGB_F32_TO_RGBA8_MSL_SOURCE, MAX_IN_FLIGHT_PRESENTS, MeshPipelineKey, MslFrameOp,
        MslOffscreenDraw, PresentPipeline, TEXTURED_QUAD_MSL_SOURCE, TransferStats,
        textured_quad_vertex_bytes,
    };

    type Id = *mut c_void;
    type Sel = *mut c_void;

    const RTLD_NOW: c_int = 0x2;
    /// `MTLResourceStorageModeShared` (0 << 4 = 0): CPU and GPU share unified memory.
    const MTL_RESOURCE_STORAGE_MODE_SHARED: usize = 0;
    /// `MTLCommandBufferStatusCompleted`.
    const MTL_COMMAND_BUFFER_STATUS_COMPLETED: usize = 4;
    /// `MTLCommandBufferStatusError`.
    const MTL_COMMAND_BUFFER_STATUS_ERROR: usize = 5;
    /// `MTLPixelFormatRGBA8Unorm`.
    const MTL_PIXEL_FORMAT_RGBA8_UNORM: usize = 70;
    /// `MTLPixelFormatBGRA8Unorm` (native `CAMetalLayer` presentation format).
    const MTL_PIXEL_FORMAT_BGRA8_UNORM: usize = 80;
    /// `MTLTextureUsageShaderRead`.
    const MTL_TEXTURE_USAGE_SHADER_READ: usize = 0x0001;
    /// `MTLTextureUsageShaderWrite`.
    const MTL_TEXTURE_USAGE_SHADER_WRITE: usize = 0x0002;
    /// `MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite`.
    const MTL_TEXTURE_USAGE_SHADER_READ_WRITE: usize =
        MTL_TEXTURE_USAGE_SHADER_READ | MTL_TEXTURE_USAGE_SHADER_WRITE;
    /// `MTLTextureUsageShaderRead | MTLTextureUsageRenderTarget`.
    const MTL_TEXTURE_USAGE_RENDER_AND_READ: usize = 0x0001 | 0x0004;
    /// `MTLStorageModeShared` (CPU-accessible via `replaceRegion` on Apple Silicon and Intel).
    const MTL_STORAGE_MODE_SHARED: usize = 0;
    /// `MTLStorageModePrivate` (valid for render targets on both Apple Silicon and Intel macOS).
    const MTL_STORAGE_MODE_PRIVATE: usize = 2;
    /// `MTLLoadActionClear`.
    const MTL_LOAD_ACTION_CLEAR: usize = 2;
    /// `MTLStoreActionStore`.
    const MTL_STORE_ACTION_STORE: usize = 1;
    /// `MTLPrimitiveTypeTriangle`.
    const MTL_PRIMITIVE_TYPE_TRIANGLE: usize = 3;
    /// Metal vertex formats.
    const MTL_VERTEX_FORMAT_FLOAT: usize = 28;
    const MTL_VERTEX_FORMAT_FLOAT2: usize = 29;
    const MTL_VERTEX_FORMAT_FLOAT3: usize = 30;
    const MTL_VERTEX_FORMAT_FLOAT4: usize = 31;
    const MTL_VERTEX_FORMAT_INT: usize = 32;
    const MTL_VERTEX_FORMAT_UINT: usize = 36;

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct MtlOrigin {
        x: usize,
        y: usize,
        z: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct MtlSize {
        width: usize,
        height: usize,
        depth: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct MtlRegion {
        origin: MtlOrigin,
        size: MtlSize,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct MtlClearColor {
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    }

    fn shader_type_mtl_vertex_format(st: ShaderType) -> usize {
        match st {
            ShaderType::F32 => MTL_VERTEX_FORMAT_FLOAT,
            ShaderType::Vec2 => MTL_VERTEX_FORMAT_FLOAT2,
            ShaderType::Vec3 => MTL_VERTEX_FORMAT_FLOAT3,
            ShaderType::Vec4 => MTL_VERTEX_FORMAT_FLOAT4,
            ShaderType::I32 => MTL_VERTEX_FORMAT_INT,
            ShaderType::U32 => MTL_VERTEX_FORMAT_UINT,
        }
    }

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    type FnCreateSystemDefaultDevice = unsafe extern "C" fn() -> Id;
    type FnObjcGetClass = unsafe extern "C" fn(*const c_char) -> Id;
    type FnSelRegisterName = unsafe extern "C" fn(*const c_char) -> Sel;
    type FnAutoreleasePush = unsafe extern "C" fn() -> *mut c_void;
    type FnAutoreleasePop = unsafe extern "C" fn(*mut c_void);
    type FnIoSurfaceLookup = unsafe extern "C" fn(u32) -> *mut c_void;
    type FnCfRelease = unsafe extern "C" fn(*mut c_void);

    struct MetalLibs {
        metal_handle: *mut c_void,
        objc_handle: *mut c_void,
        iosurface_handle: *mut c_void,
        cf_handle: *mut c_void,
        create_system_default_device: FnCreateSystemDefaultDevice,
        objc_get_class: FnObjcGetClass,
        sel_register_name: FnSelRegisterName,
        objc_msg_send: *const c_void,
        autorelease_push: FnAutoreleasePush,
        autorelease_pop: FnAutoreleasePop,
        iosurface_lookup: Option<FnIoSurfaceLookup>,
        cf_release: Option<FnCfRelease>,
        sel_release: Sel,
    }

    impl MetalLibs {
        fn load() -> Option<Arc<Self>> {
            let metal_handle = unsafe {
                dlopen(
                    c"/System/Library/Frameworks/Metal.framework/Metal".as_ptr(),
                    RTLD_NOW,
                )
            };
            if metal_handle.is_null() {
                return None;
            }
            let objc_handle = unsafe { dlopen(c"/usr/lib/libobjc.A.dylib".as_ptr(), RTLD_NOW) };
            if objc_handle.is_null() {
                unsafe { dlclose(metal_handle) };
                return None;
            }

            let create_raw =
                unsafe { dlsym(metal_handle, c"MTLCreateSystemDefaultDevice".as_ptr()) };
            let get_class_raw = unsafe { dlsym(objc_handle, c"objc_getClass".as_ptr()) };
            let sel_reg_raw = unsafe { dlsym(objc_handle, c"sel_registerName".as_ptr()) };
            let msg_send_raw = unsafe { dlsym(objc_handle, c"objc_msgSend".as_ptr()) };
            let push_raw = unsafe { dlsym(objc_handle, c"objc_autoreleasePoolPush".as_ptr()) };
            let pop_raw = unsafe { dlsym(objc_handle, c"objc_autoreleasePoolPop".as_ptr()) };

            if create_raw.is_null()
                || get_class_raw.is_null()
                || sel_reg_raw.is_null()
                || msg_send_raw.is_null()
                || push_raw.is_null()
                || pop_raw.is_null()
            {
                unsafe {
                    dlclose(objc_handle);
                    dlclose(metal_handle);
                }
                return None;
            }

            let iosurface_handle = unsafe {
                dlopen(
                    c"/System/Library/Frameworks/IOSurface.framework/IOSurface".as_ptr(),
                    RTLD_NOW,
                )
            };
            let cf_handle = unsafe {
                dlopen(
                    c"/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation".as_ptr(),
                    RTLD_NOW,
                )
            };
            let iosurface_lookup = if !iosurface_handle.is_null() {
                let raw = unsafe { dlsym(iosurface_handle, c"IOSurfaceLookup".as_ptr()) };
                if raw.is_null() {
                    None
                } else {
                    Some(unsafe { std::mem::transmute::<*mut c_void, FnIoSurfaceLookup>(raw) })
                }
            } else {
                None
            };
            let cf_release = if !cf_handle.is_null() {
                let raw = unsafe { dlsym(cf_handle, c"CFRelease".as_ptr()) };
                if raw.is_null() {
                    None
                } else {
                    Some(unsafe { std::mem::transmute::<*mut c_void, FnCfRelease>(raw) })
                }
            } else {
                None
            };

            let sel_register_name =
                unsafe { std::mem::transmute::<*mut c_void, FnSelRegisterName>(sel_reg_raw) };
            let sel_release = unsafe { sel_register_name(c"release".as_ptr()) };

            Some(Arc::new(Self {
                metal_handle,
                objc_handle,
                iosurface_handle,
                cf_handle,
                create_system_default_device: unsafe {
                    std::mem::transmute::<*mut c_void, FnCreateSystemDefaultDevice>(create_raw)
                },
                objc_get_class: unsafe {
                    std::mem::transmute::<*mut c_void, FnObjcGetClass>(get_class_raw)
                },
                sel_register_name,
                objc_msg_send: msg_send_raw.cast_const(),
                autorelease_push: unsafe {
                    std::mem::transmute::<*mut c_void, FnAutoreleasePush>(push_raw)
                },
                autorelease_pop: unsafe {
                    std::mem::transmute::<*mut c_void, FnAutoreleasePop>(pop_raw)
                },
                iosurface_lookup,
                cf_release,
                sel_release,
            }))
        }

        fn sel(&self, name: &CStr) -> Sel {
            unsafe { (self.sel_register_name)(name.as_ptr()) }
        }

        fn class(&self, name: &CStr) -> Id {
            unsafe { (self.objc_get_class)(name.as_ptr()) }
        }

        unsafe fn release(&self, obj: Id) {
            if !obj.is_null() {
                let f = unsafe {
                    std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel)>(
                        self.objc_msg_send,
                    )
                };
                unsafe { f(obj, self.sel_release) };
            }
        }

        unsafe fn msg_void(&self, obj: Id, sel: Sel) {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel)>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel) };
        }

        unsafe fn msg_id(&self, obj: Id, sel: Sel) -> Id {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel) -> Id>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_ptr(&self, obj: Id, sel: Sel) -> *mut c_void {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel) -> *mut c_void>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_cstr(&self, obj: Id, sel: Sel) -> *const c_char {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel) -> *const c_char>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_usize(&self, obj: Id, sel: Sel) -> usize {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel) -> usize>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel) }
        }

        unsafe fn msg_bool_isize(&self, obj: Id, sel: Sel, arg: isize) -> bool {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, isize) -> u8>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel, arg) != 0 }
        }

        unsafe fn msg_id_cstr(&self, obj: Id, sel: Sel, arg: *const c_char) -> Id {
            let f = unsafe {
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(Id, Sel, *const c_char) -> Id,
                >(self.objc_msg_send)
            };
            unsafe { f(obj, sel, arg) }
        }

        unsafe fn msg_id_id(&self, obj: Id, sel: Sel, arg: Id) -> Id {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, Id) -> Id>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel, arg) }
        }

        unsafe fn msg_void_id(&self, obj: Id, sel: Sel, arg: Id) {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, Id)>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel, arg) };
        }

        unsafe fn msg_new_buffer(&self, device: Id, sel: Sel, len: usize, opts: usize) -> Id {
            let f = unsafe {
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(Id, Sel, usize, usize) -> Id,
                >(self.objc_msg_send)
            };
            unsafe { f(device, sel, len, opts) }
        }

        unsafe fn msg_new_library(
            &self,
            device: Id,
            sel: Sel,
            source: Id,
            options: Id,
            error: *mut Id,
        ) -> Id {
            let f = unsafe {
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(Id, Sel, Id, Id, *mut Id) -> Id,
                >(self.objc_msg_send)
            };
            unsafe { f(device, sel, source, options, error) }
        }

        unsafe fn msg_new_pipeline(&self, device: Id, sel: Sel, func: Id, error: *mut Id) -> Id {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, Id, *mut Id) -> Id>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(device, sel, func, error) }
        }

        unsafe fn msg_set_buffer(
            &self,
            encoder: Id,
            sel: Sel,
            buffer: Id,
            offset: usize,
            index: usize,
        ) {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, Id, usize, usize)>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(encoder, sel, buffer, offset, index) };
        }

        unsafe fn msg_set_bytes(
            &self,
            encoder: Id,
            sel: Sel,
            bytes: *const c_void,
            length: usize,
            index: usize,
        ) {
            let f = unsafe {
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(Id, Sel, *const c_void, usize, usize),
                >(self.objc_msg_send)
            };
            unsafe { f(encoder, sel, bytes, length, index) };
        }

        unsafe fn msg_dispatch_threadgroups(
            &self,
            encoder: Id,
            sel: Sel,
            grid: MtlSize,
            tg: MtlSize,
        ) {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, MtlSize, MtlSize)>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(encoder, sel, grid, tg) };
        }

        unsafe fn msg_void_usize(&self, obj: Id, sel: Sel, arg: usize) {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, usize)>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel, arg) };
        }

        unsafe fn msg_id_usize(&self, obj: Id, sel: Sel, arg: usize) -> Id {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, usize) -> Id>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel, arg) }
        }

        unsafe fn msg_tex2d_desc(
            &self,
            cls: Id,
            sel: Sel,
            pixel_format: usize,
            width: usize,
            height: usize,
            mipmapped: i8,
        ) -> Id {
            let f = unsafe {
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(Id, Sel, usize, usize, usize, i8) -> Id,
                >(self.objc_msg_send)
            };
            unsafe { f(cls, sel, pixel_format, width, height, mipmapped) }
        }

        unsafe fn msg_new_tex_iosurface(
            &self,
            device: Id,
            sel: Sel,
            desc: Id,
            iosurface: *mut c_void,
            plane: usize,
        ) -> Id {
            let f = unsafe {
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(Id, Sel, Id, *mut c_void, usize) -> Id,
                >(self.objc_msg_send)
            };
            unsafe { f(device, sel, desc, iosurface, plane) }
        }

        unsafe fn msg_set_clear_color(&self, obj: Id, sel: Sel, color: MtlClearColor) {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, MtlClearColor)>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(obj, sel, color) };
        }

        unsafe fn msg_draw_primitives(
            &self,
            encoder: Id,
            sel: Sel,
            prim_type: usize,
            vertex_start: usize,
            vertex_count: usize,
        ) {
            let f = unsafe {
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(Id, Sel, usize, usize, usize),
                >(self.objc_msg_send)
            };
            unsafe { f(encoder, sel, prim_type, vertex_start, vertex_count) };
        }

        #[allow(clippy::too_many_arguments)]
        unsafe fn msg_blit_copy_tex_to_buf(
            &self,
            blit: Id,
            sel: Sel,
            src_tex: Id,
            src_slice: usize,
            src_level: usize,
            src_origin: MtlOrigin,
            src_size: MtlSize,
            dst_buf: Id,
            dst_offset: usize,
            dst_bytes_per_row: usize,
            dst_bytes_per_image: usize,
        ) {
            let f = unsafe {
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(
                        Id,
                        Sel,
                        Id,
                        usize,
                        usize,
                        MtlOrigin,
                        MtlSize,
                        Id,
                        usize,
                        usize,
                        usize,
                    ),
                >(self.objc_msg_send)
            };
            unsafe {
                f(
                    blit,
                    sel,
                    src_tex,
                    src_slice,
                    src_level,
                    src_origin,
                    src_size,
                    dst_buf,
                    dst_offset,
                    dst_bytes_per_row,
                    dst_bytes_per_image,
                )
            };
        }

        unsafe fn msg_replace_region(
            &self,
            tex: Id,
            sel: Sel,
            region: MtlRegion,
            mipmap_level: usize,
            bytes: *const c_void,
            bytes_per_row: usize,
        ) {
            let f = unsafe {
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(Id, Sel, MtlRegion, usize, *const c_void, usize),
                >(self.objc_msg_send)
            };
            unsafe { f(tex, sel, region, mipmap_level, bytes, bytes_per_row) };
        }

        unsafe fn msg_set_fragment_texture(&self, encoder: Id, sel: Sel, tex: Id, index: usize) {
            let f = unsafe {
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(Id, Sel, Id, usize)>(
                    self.objc_msg_send,
                )
            };
            unsafe { f(encoder, sel, tex, index) };
        }

        fn ns_string(&self, s: &str) -> Result<Id, String> {
            let cstr =
                CString::new(s).map_err(|_| "string contains interior NUL byte".to_string())?;
            let cls = self.class(c"NSString");
            if cls.is_null() {
                return Err("NSString class not found".to_string());
            }
            let sel = self.sel(c"stringWithUTF8String:");
            let ns = unsafe { self.msg_id_cstr(cls, sel, cstr.as_ptr()) };
            if ns.is_null() {
                return Err("NSString stringWithUTF8String: returned nil".to_string());
            }
            Ok(ns)
        }

        fn ns_string_to_rust(&self, ns: Id) -> String {
            if ns.is_null() {
                return String::new();
            }
            let sel = self.sel(c"UTF8String");
            let ptr = unsafe { self.msg_cstr(ns, sel) };
            if ptr.is_null() {
                return String::new();
            }
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        }

        fn error_description(&self, err: Id) -> String {
            if err.is_null() {
                return "unknown Metal error".to_string();
            }
            let sel = self.sel(c"localizedDescription");
            let desc = unsafe { self.msg_id(err, sel) };
            let text = self.ns_string_to_rust(desc);
            if text.is_empty() {
                "unknown Metal error".to_string()
            } else {
                text
            }
        }
    }

    impl Drop for MetalLibs {
        fn drop(&mut self) {
            unsafe {
                if !self.cf_handle.is_null() {
                    dlclose(self.cf_handle);
                }
                if !self.iosurface_handle.is_null() {
                    dlclose(self.iosurface_handle);
                }
                dlclose(self.objc_handle);
                dlclose(self.metal_handle);
            }
        }
    }

    struct AutoreleasePool<'a> {
        libs: &'a MetalLibs,
        token: *mut c_void,
    }

    impl<'a> AutoreleasePool<'a> {
        fn new(libs: &'a MetalLibs) -> Self {
            let token = unsafe { (libs.autorelease_push)() };
            Self { libs, token }
        }
    }

    impl Drop for AutoreleasePool<'_> {
        fn drop(&mut self) {
            unsafe { (self.libs.autorelease_pop)(self.token) };
        }
    }

    /// RAII guard for a `+1` owned Objective-C object.
    struct OwnedObjc {
        libs: Arc<MetalLibs>,
        ptr: Id,
    }

    impl OwnedObjc {
        fn new(libs: Arc<MetalLibs>, ptr: Id) -> Self {
            Self { libs, ptr }
        }

        fn raw(&self) -> Id {
            self.ptr
        }

        fn into_raw(mut self) -> Id {
            let p = self.ptr;
            self.ptr = ptr::null_mut();
            p
        }
    }

    impl Drop for OwnedObjc {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                unsafe { self.libs.release(self.ptr) };
                self.ptr = ptr::null_mut();
            }
        }
    }

    /// A buffer residing in Metal shared unified memory (`MTLResourceStorageModeShared`).
    pub struct MetalBuffer {
        libs: Arc<MetalLibs>,
        buffer: Id,
        contents: *mut u8,
        size: usize,
        alloc_len: usize,
    }

    impl MetalBuffer {
        /// Logical size of the buffer in bytes.
        pub fn byte_len(&self) -> usize {
            self.size
        }

        /// Zero-copy read-only view of the shared unified memory buffer.
        pub fn as_slice(&self) -> &[u8] {
            if self.size == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(self.contents, self.size) }
            }
        }

        /// Zero-copy mutable view of the shared unified memory buffer.
        pub fn as_mut_slice(&mut self) -> &mut [u8] {
            if self.size == 0 {
                &mut []
            } else {
                unsafe { std::slice::from_raw_parts_mut(self.contents, self.size) }
            }
        }
    }

    impl Drop for MetalBuffer {
        fn drop(&mut self) {
            if !self.buffer.is_null() {
                unsafe { self.libs.release(self.buffer) };
                self.buffer = ptr::null_mut();
            }
        }
    }

    /// A compiled Metal compute pipeline state ready to dispatch.
    pub struct MetalPipeline {
        libs: Arc<MetalLibs>,
        state: Id,
        binding_count: u32,
    }

    impl Drop for MetalPipeline {
        fn drop(&mut self) {
            if !self.state.is_null() {
                unsafe { self.libs.release(self.state) };
                self.state = ptr::null_mut();
            }
        }
    }

    struct PooledMtlBuffer {
        buffer: Id,
        contents: *mut u8,
        alloc_len: usize,
    }

    const MTL_POOL_MIN_CLASS: usize = 256;
    const MTL_POOL_DEFAULT_CAP: usize = 128;
    const MTL_POOL_DEFAULT_MAX_BYTES: usize = 256 * 1024 * 1024;

    fn metal_size_class(size: usize) -> usize {
        size.max(MTL_POOL_MIN_CLASS)
            .checked_next_power_of_two()
            .unwrap_or(size)
    }

    struct MetalBufferPool {
        ready: Vec<PooledMtlBuffer>,
        ready_bytes: usize,
        pending_free: Vec<PooledMtlBuffer>,
        max_entries: usize,
        max_bytes: usize,
        driver_allocs: usize,
        pool_hits: usize,
    }

    impl Default for MetalBufferPool {
        fn default() -> Self {
            Self {
                ready: Vec::new(),
                ready_bytes: 0,
                pending_free: Vec::new(),
                max_entries: MTL_POOL_DEFAULT_CAP,
                max_bytes: MTL_POOL_DEFAULT_MAX_BYTES,
                driver_allocs: 0,
                pool_hits: 0,
            }
        }
    }

    impl MetalBufferPool {
        fn push_ready(&mut self, libs: &MetalLibs, entry: PooledMtlBuffer) {
            if entry.alloc_len > self.max_bytes || self.max_entries == 0 {
                unsafe { libs.release(entry.buffer) };
                return;
            }
            while !self.ready.is_empty()
                && (self.ready.len() >= self.max_entries
                    || self.ready_bytes.saturating_add(entry.alloc_len) > self.max_bytes)
            {
                let evicted = self.ready.remove(0);
                self.ready_bytes = self.ready_bytes.saturating_sub(evicted.alloc_len);
                unsafe { libs.release(evicted.buffer) };
            }
            self.ready_bytes += entry.alloc_len;
            self.ready.push(entry);
        }
    }

    /// A 2D RGBA8 texture residing in Metal memory (`MTLTexture`).
    pub struct MetalTexture {
        texture: Id,
        width: u32,
        height: u32,
        iosurface_id: Option<u32>,
        libs: Arc<MetalLibs>,
    }

    impl MetalTexture {
        pub fn width(&self) -> u32 {
            self.width
        }

        pub fn height(&self) -> u32 {
            self.height
        }

        pub fn iosurface_id(&self) -> Option<u32> {
            self.iosurface_id
        }
    }

    impl Drop for MetalTexture {
        fn drop(&mut self) {
            if !self.texture.is_null() {
                unsafe { self.libs.release(self.texture) };
                self.texture = ptr::null_mut();
            }
        }
    }

    /// Live Metal compute context backed by `Metal.framework` and `libobjc.A.dylib`.
    pub struct MetalContext {
        libs: Arc<MetalLibs>,
        device: Id,
        command_queue: Id,
        device_name: String,
        supports_simdgroup_matrix: bool,
        stats: TransferStats,
        // Cached hot Metal selectors (registered once at init).
        sel_new_buf_len: Sel,
        sel_contents: Sel,
        sel_cmd_buf: Sel,
        sel_cmd_buf_unretained: Sel,
        sel_comp_enc: Sel,
        sel_set_pso: Sel,
        sel_set_buf: Sel,
        sel_set_bytes: Sel,
        sel_set_tex: Sel,
        sel_dispatch: Sel,
        sel_end_enc: Sel,
        sel_commit: Sel,
        sel_wait: Sel,
        sel_wait_sched: Sel,
        sel_status: Sel,
        sel_error: Sel,
        sel_retain: Sel,
        // Active batched compute command buffer / encoder (retained).
        batch_cmd: Id,
        batch_enc: Id,
        batch_count: u32,
        // Triple-buffered queue of committed present command buffers (retained)
        // and their transient vertex/uniform buffers so `present_layer_drawable_ops`
        // can overlap up to `MAX_IN_FLIGHT_PRESENTS` (3) frames without stalling
        // frame N+1 encoding on frame N `waitUntilCompleted`.
        present_pipeline: PresentPipeline<InFlightPresent>,
        // Size-matched MTLBuffer recycling pool (deferred while `batch_cmd != null`).
        buffer_pool: RefCell<MetalBufferPool>,
        // Cached 2-triangle textured quad render pipeline states (lazily compiled).
        tex_quad_rps_rgba8: Id,
        tex_quad_rps_bgra8: Id,
        // Cached compute pipeline for zero-copy RGB f32 buffer -> RGBA8 texture blit.
        blit_rgb_pso: Id,
        // Cached mesh render pipeline states (lazily compiled, released on Drop).
        mesh_pipelines: HashMap<MeshPipelineKey, Id>,
        render_pipeline_compiles: usize,
    }

    struct InFlightPresent {
        cmd: Id,
        buffers: Vec<MetalBuffer>,
    }

    const MTL_BATCH_MAX: u32 = 32;

    impl MetalContext {
        /// Attempts to initialize the system default Metal GPU device.
        /// Returns `None` when no Metal device is available.
        pub fn new() -> Option<Self> {
            let libs = MetalLibs::load()?;
            let (device_raw, queue_raw, device_name, supports_simdgroup_matrix) = {
                let _pool = AutoreleasePool::new(&libs);

                let device_raw = unsafe { (libs.create_system_default_device)() };
                if device_raw.is_null() {
                    return None;
                }
                let device = OwnedObjc::new(Arc::clone(&libs), device_raw);

                let sel_name = libs.sel(c"name");
                let name_ns = unsafe { libs.msg_id(device.raw(), sel_name) };
                let device_name = libs.ns_string_to_rust(name_ns);

                // `MTLGPUFamilyApple7` (1007) = Apple Silicon M1+ with native hardware
                // `simdgroup_matrix` (`simdgroup_float8x8`) support.
                const MTL_GPU_FAMILY_APPLE7: isize = 1007;
                let sel_supports_family = libs.sel(c"supportsFamily:");
                let supports_simdgroup_matrix = unsafe {
                    libs.msg_bool_isize(device.raw(), sel_supports_family, MTL_GPU_FAMILY_APPLE7)
                };

                let sel_queue = libs.sel(c"newCommandQueue");
                let queue_raw = unsafe { libs.msg_id(device.raw(), sel_queue) };
                if queue_raw.is_null() {
                    return None;
                }
                let queue = OwnedObjc::new(Arc::clone(&libs), queue_raw);
                (
                    device.into_raw(),
                    queue.into_raw(),
                    device_name,
                    supports_simdgroup_matrix,
                )
            };

            let sel_new_buf_len = libs.sel(c"newBufferWithLength:options:");
            let sel_contents = libs.sel(c"contents");
            let sel_cmd_buf = libs.sel(c"commandBuffer");
            let sel_cmd_buf_unretained = libs.sel(c"commandBufferWithUnretainedReferences");
            let sel_comp_enc = libs.sel(c"computeCommandEncoder");
            let sel_set_pso = libs.sel(c"setComputePipelineState:");
            let sel_set_buf = libs.sel(c"setBuffer:offset:atIndex:");
            let sel_set_bytes = libs.sel(c"setBytes:length:atIndex:");
            let sel_set_tex = libs.sel(c"setTexture:atIndex:");
            let sel_dispatch = libs.sel(c"dispatchThreadgroups:threadsPerThreadgroup:");
            let sel_end_enc = libs.sel(c"endEncoding");
            let sel_commit = libs.sel(c"commit");
            let sel_wait = libs.sel(c"waitUntilCompleted");
            let sel_wait_sched = libs.sel(c"waitUntilScheduled");
            let sel_status = libs.sel(c"status");
            let sel_error = libs.sel(c"error");
            let sel_retain = libs.sel(c"retain");

            Some(Self {
                libs,
                device: device_raw,
                command_queue: queue_raw,
                device_name,
                supports_simdgroup_matrix,
                stats: TransferStats::default(),
                sel_new_buf_len,
                sel_contents,
                sel_cmd_buf,
                sel_cmd_buf_unretained,
                sel_comp_enc,
                sel_set_pso,
                sel_set_buf,
                sel_set_bytes,
                sel_set_tex,
                sel_dispatch,
                sel_end_enc,
                sel_commit,
                sel_wait,
                sel_wait_sched,
                sel_status,
                sel_error,
                sel_retain,
                batch_cmd: ptr::null_mut(),
                batch_enc: ptr::null_mut(),
                batch_count: 0,
                present_pipeline: PresentPipeline::new(MAX_IN_FLIGHT_PRESENTS),
                buffer_pool: RefCell::new(MetalBufferPool::default()),
                tex_quad_rps_rgba8: ptr::null_mut(),
                tex_quad_rps_bgra8: ptr::null_mut(),
                blit_rgb_pso: ptr::null_mut(),
                mesh_pipelines: HashMap::new(),
                render_pipeline_compiles: 0,
            })
        }

        /// Name of the active Metal GPU device.
        pub fn device_name(&self) -> &str {
            &self.device_name
        }

        /// Raw `id<MTLDevice>` pointer for attaching to a `CAMetalLayer`.
        pub fn device_raw(&self) -> *mut c_void {
            self.device
        }

        /// Returns upload, download, and dispatch counters.
        pub fn stats(&self) -> TransferStats {
            self.stats
        }

        /// Resets transfer and dispatch counters.
        pub fn reset_stats(&mut self) {
            self.stats = TransferStats::default();
        }

        /// Total number of mesh `MTLRenderPipelineState` compilations performed
        /// by this context (excludes cache hits).
        pub fn render_pipeline_compiles(&self) -> usize {
            self.render_pipeline_compiles
        }

        /// Number of idle `MTLBuffer`s currently held in the ready recycling pool.
        pub fn pooled_buffer_count(&self) -> usize {
            self.buffer_pool.borrow().ready.len()
        }

        /// Total bytes of idle `MTLBuffer`s currently held in the ready recycling pool.
        pub fn pooled_bytes(&self) -> usize {
            self.buffer_pool.borrow().ready_bytes
        }

        /// Total number of Metal driver `newBufferWithLength:options:` allocations performed.
        pub fn driver_alloc_count(&self) -> usize {
            self.buffer_pool.borrow().driver_allocs
        }

        /// Total number of buffer allocations satisfied from the recycling pool.
        pub fn pool_hit_count(&self) -> usize {
            self.buffer_pool.borrow().pool_hits
        }

        /// Updates the ready pool's maximum entry count and total byte budget,
        /// immediately evicting the oldest entries if the pool exceeds the new limits.
        pub fn set_pool_limits(&self, max_entries: usize, max_bytes: usize) {
            let mut pool = self.buffer_pool.borrow_mut();
            pool.max_entries = max_entries;
            pool.max_bytes = max_bytes;
            while !pool.ready.is_empty()
                && (pool.ready.len() > pool.max_entries || pool.ready_bytes > pool.max_bytes)
            {
                let evicted = pool.ready.remove(0);
                pool.ready_bytes = pool.ready_bytes.saturating_sub(evicted.alloc_len);
                unsafe { self.libs.release(evicted.buffer) };
            }
        }

        /// Number of `MTLBuffer`s freed while a batched command buffer is open,
        /// awaiting `flush()` before host writes (and immediately reusable as
        /// GPU-written output buffers on the serial compute encoder).
        pub fn pending_free_count(&self) -> usize {
            self.buffer_pool.borrow().pending_free.len()
        }

        /// Allocates an uninitialized buffer in `MTLResourceStorageModeShared`
        /// unified memory for GPU-only writes on the active serial compute
        /// command encoder, reusing a size-class-matched buffer from `ready` first
        /// and then `pending_free` without requiring a CPU sync.
        pub fn alloc_gpu_output_buffer(&self, size: usize) -> Result<MetalBuffer, String> {
            let alloc_len = metal_size_class(size);
            {
                let mut pool = self.buffer_pool.borrow_mut();
                if let Some(pos) = pool.ready.iter().rposition(|e| e.alloc_len == alloc_len) {
                    let entry = pool.ready.remove(pos);
                    pool.ready_bytes = pool.ready_bytes.saturating_sub(entry.alloc_len);
                    pool.pool_hits += 1;
                    return Ok(MetalBuffer {
                        libs: Arc::clone(&self.libs),
                        buffer: entry.buffer,
                        contents: entry.contents,
                        size,
                        alloc_len: entry.alloc_len,
                    });
                }
                if let Some(pos) = pool
                    .pending_free
                    .iter()
                    .rposition(|e| e.alloc_len == alloc_len)
                {
                    let entry = pool.pending_free.swap_remove(pos);
                    pool.pool_hits += 1;
                    return Ok(MetalBuffer {
                        libs: Arc::clone(&self.libs),
                        buffer: entry.buffer,
                        contents: entry.contents,
                        size,
                        alloc_len: entry.alloc_len,
                    });
                }
            }
            self.alloc_buffer(size)
        }

        /// Allocates an uninitialized buffer in `MTLResourceStorageModeShared`
        /// unified memory, reusing an idle size-class-matched buffer from the ready
        /// pool when available.
        pub fn alloc_buffer(&self, size: usize) -> Result<MetalBuffer, String> {
            let alloc_len = metal_size_class(size);
            {
                let mut pool = self.buffer_pool.borrow_mut();
                if let Some(pos) = pool.ready.iter().rposition(|e| e.alloc_len == alloc_len) {
                    let entry = pool.ready.remove(pos);
                    pool.ready_bytes = pool.ready_bytes.saturating_sub(entry.alloc_len);
                    pool.pool_hits += 1;
                    return Ok(MetalBuffer {
                        libs: Arc::clone(&self.libs),
                        buffer: entry.buffer,
                        contents: entry.contents,
                        size,
                        alloc_len: entry.alloc_len,
                    });
                }
            }
            let raw = unsafe {
                self.libs.msg_new_buffer(
                    self.device,
                    self.sel_new_buf_len,
                    alloc_len,
                    MTL_RESOURCE_STORAGE_MODE_SHARED,
                )
            };
            if raw.is_null() {
                return Err(format!(
                    "MTLDevice newBufferWithLength:{alloc_len} options:Shared returned nil"
                ));
            }
            let owned = OwnedObjc::new(Arc::clone(&self.libs), raw);
            let contents =
                unsafe { self.libs.msg_ptr(owned.raw(), self.sel_contents) }.cast::<u8>();
            if contents.is_null() {
                return Err("MTLBuffer contents returned nil".to_string());
            }
            self.buffer_pool.borrow_mut().driver_allocs += 1;
            Ok(MetalBuffer {
                libs: Arc::clone(&self.libs),
                buffer: owned.into_raw(),
                contents,
                size,
                alloc_len,
            })
        }

        /// Allocates a shared unified memory buffer and writes `data` into it.
        pub fn upload(&mut self, data: &[u8]) -> Result<MetalBuffer, String> {
            let mut buf = self.alloc_buffer(data.len())?;
            if !data.is_empty() {
                buf.as_mut_slice().copy_from_slice(data);
            }
            self.stats.uploads += 1;
            Ok(buf)
        }

        /// Finalizes a single in-flight present command buffer (optionally
        /// blocking on `waitUntilCompleted`), checks its error status, releases
        /// the command buffer, and recycles its transient vertex/uniform buffers.
        fn finish_present_frame(&self, frame: InFlightPresent, wait: bool) -> Result<(), String> {
            let _pool = AutoreleasePool::new(&self.libs);
            if wait {
                unsafe {
                    self.libs.msg_void(frame.cmd, self.sel_wait);
                }
            }
            let status = unsafe { self.libs.msg_usize(frame.cmd, self.sel_status) };
            let res = if status == MTL_COMMAND_BUFFER_STATUS_ERROR {
                let err = unsafe { self.libs.msg_id(frame.cmd, self.sel_error) };
                Err(format!(
                    "Metal present command buffer failed: {}",
                    self.libs.error_description(err)
                ))
            } else {
                Ok(())
            };
            unsafe { self.libs.release(frame.cmd) };
            // GPU has finished executing `frame.cmd`, so its transient buffers are safe to recycle.
            for buf in frame.buffers {
                self.destroy_buffer(buf);
            }
            res
        }

        /// Non-blockingly reaps any leading in-flight present command buffers
        /// that have already completed on the GPU, recycling their transient
        /// vertex/uniform buffers without stalling the main thread.
        fn reap_completed_presents(&mut self) -> Result<(), String> {
            let mut completed: Vec<InFlightPresent> = Vec::new();
            let libs = &self.libs;
            let sel_status = self.sel_status;
            self.present_pipeline.reap_completed(
                |frame| {
                    let status = unsafe { libs.msg_usize(frame.cmd, sel_status) };
                    status >= MTL_COMMAND_BUFFER_STATUS_COMPLETED
                },
                |frame| completed.push(frame),
            );
            let mut first_err: Option<String> = None;
            for frame in completed {
                if let Err(e) = self.finish_present_frame(frame, false)
                    && first_err.is_none()
                {
                    first_err = Some(e);
                }
            }
            match first_err {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }

        /// If `MAX_IN_FLIGHT_PRESENTS` frames are already in flight, waits only
        /// for the oldest in-flight frame to complete before encoding the next.
        fn wait_oldest_present_if_full(&mut self) -> Result<(), String> {
            if let Some(oldest) = self.present_pipeline.pop_if_full() {
                self.finish_present_frame(oldest, true)?;
            }
            Ok(())
        }

        /// Waits for all previously committed present command buffers to
        /// complete, checks their error status, releases them, and recycles
        /// their transient vertex/uniform buffers.
        fn wait_for_present(&mut self) -> Result<(), String> {
            if self.present_pipeline.is_empty() {
                return Ok(());
            }
            let mut pending: Vec<InFlightPresent> = Vec::new();
            self.present_pipeline.drain_all(|frame| pending.push(frame));
            let mut first_err: Option<String> = None;
            for frame in pending {
                if let Err(e) = self.finish_present_frame(frame, true)
                    && first_err.is_none()
                {
                    first_err = Some(e);
                }
            }
            match first_err {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }

        /// Flushes any open batched compute command buffer without draining
        /// in-flight `CAMetalLayer` presentation frames.
        fn flush_compute_batch(&mut self) -> Result<(), String> {
            if self.batch_cmd.is_null() {
                return Ok(());
            }
            let _pool = AutoreleasePool::new(&self.libs);
            let cmd = self.batch_cmd;
            let enc = self.batch_enc;
            self.batch_cmd = ptr::null_mut();
            self.batch_enc = ptr::null_mut();
            self.batch_count = 0;

            unsafe {
                self.libs.msg_void(enc, self.sel_end_enc);
                self.libs.release(enc);
                self.libs.msg_void(cmd, self.sel_commit);
                self.libs.msg_void(cmd, self.sel_wait);
            }
            let status = unsafe { self.libs.msg_usize(cmd, self.sel_status) };
            let res = if status == MTL_COMMAND_BUFFER_STATUS_ERROR {
                let err = unsafe { self.libs.msg_id(cmd, self.sel_error) };
                Err(format!(
                    "Metal command buffer execution failed: {}",
                    self.libs.error_description(err)
                ))
            } else {
                Ok(())
            };
            unsafe { self.libs.release(cmd) };
            // GPU has finished executing `cmd`, so deferred frees are now hazard-free.
            let mut pool = self.buffer_pool.borrow_mut();
            let pending: Vec<PooledMtlBuffer> = pool.pending_free.drain(..).collect();
            for entry in pending {
                pool.push_ready(&self.libs, entry);
            }
            res
        }

        /// Flushes any pending batched compute dispatches and waits for all
        /// in-flight present command buffers to complete, draining autoreleased
        /// Objective-C objects and moving deferred buffers into the ready pool.
        pub fn flush(&mut self) -> Result<(), String> {
            let mut first_err: Option<String> = None;
            if let Err(e) = self.flush_compute_batch() {
                first_err = Some(e);
            }
            if let Err(e) = self.wait_for_present()
                && first_err.is_none()
            {
                first_err = Some(e);
            }
            match first_err {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }

        /// Reads bytes out of a shared unified memory buffer, flushing any
        /// pending batched compute dispatches first.
        pub fn download(&mut self, buf: &MetalBuffer) -> Result<Vec<u8>, String> {
            self.flush()?;
            let out = buf.as_slice().to_vec();
            self.stats.downloads += 1;
            Ok(out)
        }

        /// Recycles a Metal buffer into the size-class LRU pool (deferring reuse
        /// until `flush()` completes if a batched command buffer is open).
        pub fn destroy_buffer(&self, mut buf: MetalBuffer) {
            if buf.buffer.is_null() {
                return;
            }
            let entry = PooledMtlBuffer {
                buffer: buf.buffer,
                contents: buf.contents,
                alloc_len: buf.alloc_len,
            };
            buf.buffer = ptr::null_mut();
            let mut pool = self.buffer_pool.borrow_mut();
            if !self.batch_cmd.is_null() {
                pool.pending_free.push(entry);
            } else {
                pool.push_ready(&self.libs, entry);
            }
        }

        /// Compiles an MSL compute kernel into a `MetalPipeline`.
        pub fn compile_pipeline(
            &self,
            kernel: &CompiledMslKernel,
        ) -> Result<MetalPipeline, String> {
            self.compile_pipeline_raw(&kernel.source, &kernel.entry_point, kernel.binding_count())
        }

        /// Compiles raw MSL source and entry point name into a `MetalPipeline`.
        pub fn compile_pipeline_raw(
            &self,
            source: &str,
            entry_point: &str,
            binding_count: u32,
        ) -> Result<MetalPipeline, String> {
            let _pool = AutoreleasePool::new(&self.libs);

            let owned_source;
            let effective_source =
                if !self.supports_simdgroup_matrix && source.contains("metal_simdgroup_matrix") {
                    owned_source = format!("#define SMITH_NO_SIMDGROUP_MATRIX 1\n{source}");
                    owned_source.as_str()
                } else {
                    source
                };
            let src_ns = self.libs.ns_string(effective_source)?;
            let mut err: Id = ptr::null_mut();
            let sel_new_lib = self.libs.sel(c"newLibraryWithSource:options:error:");
            let lib_raw = unsafe {
                self.libs.msg_new_library(
                    self.device,
                    sel_new_lib,
                    src_ns,
                    ptr::null_mut(),
                    &mut err,
                )
            };
            if lib_raw.is_null() {
                return Err(format!(
                    "Metal MSL compilation failed for `{entry_point}`: {}",
                    self.libs.error_description(err)
                ));
            }
            let lib = OwnedObjc::new(Arc::clone(&self.libs), lib_raw);

            let fn_name_ns = self.libs.ns_string(entry_point)?;
            let sel_new_fn = self.libs.sel(c"newFunctionWithName:");
            let func_raw = unsafe { self.libs.msg_id_id(lib.raw(), sel_new_fn, fn_name_ns) };
            if func_raw.is_null() {
                return Err(format!(
                    "Metal entry point `{entry_point}` not found in compiled library"
                ));
            }
            let func = OwnedObjc::new(Arc::clone(&self.libs), func_raw);

            let mut pipe_err: Id = ptr::null_mut();
            let sel_new_pipe = self.libs.sel(c"newComputePipelineStateWithFunction:error:");
            let state_raw = unsafe {
                self.libs
                    .msg_new_pipeline(self.device, sel_new_pipe, func.raw(), &mut pipe_err)
            };
            if state_raw.is_null() {
                return Err(format!(
                    "Metal compute pipeline creation failed for `{entry_point}`: {}",
                    self.libs.error_description(pipe_err)
                ));
            }
            let state = OwnedObjc::new(Arc::clone(&self.libs), state_raw);

            Ok(MetalPipeline {
                libs: Arc::clone(&self.libs),
                state: state.into_raw(),
                binding_count,
            })
        }

        /// Compiles a single combined MSL library source once via
        /// `newLibraryWithSource:options:error:` and resolves each
        /// `(entry_point, binding_count)` pair via `newFunctionWithName:`.
        pub fn compile_pipelines_from_source(
            &self,
            source: &str,
            entries: &[(&str, u32)],
        ) -> Result<Vec<MetalPipeline>, String> {
            let _pool = AutoreleasePool::new(&self.libs);

            let owned_source;
            let effective_source =
                if !self.supports_simdgroup_matrix && source.contains("metal_simdgroup_matrix") {
                    owned_source = format!("#define SMITH_NO_SIMDGROUP_MATRIX 1\n{source}");
                    owned_source.as_str()
                } else {
                    source
                };
            let src_ns = self.libs.ns_string(effective_source)?;
            let mut err: Id = ptr::null_mut();
            let sel_new_lib = self.libs.sel(c"newLibraryWithSource:options:error:");
            let lib_raw = unsafe {
                self.libs.msg_new_library(
                    self.device,
                    sel_new_lib,
                    src_ns,
                    ptr::null_mut(),
                    &mut err,
                )
            };
            if lib_raw.is_null() {
                return Err(format!(
                    "Metal combined MSL compilation failed: {}",
                    self.libs.error_description(err)
                ));
            }
            let lib = OwnedObjc::new(Arc::clone(&self.libs), lib_raw);
            let sel_new_fn = self.libs.sel(c"newFunctionWithName:");
            let sel_new_pipe = self.libs.sel(c"newComputePipelineStateWithFunction:error:");

            let mut pipelines = Vec::with_capacity(entries.len());
            for &(entry_point, binding_count) in entries {
                let fn_name_ns = self.libs.ns_string(entry_point)?;
                let func_raw = unsafe { self.libs.msg_id_id(lib.raw(), sel_new_fn, fn_name_ns) };
                if func_raw.is_null() {
                    return Err(format!(
                        "Metal entry point `{entry_point}` not found in combined library"
                    ));
                }
                let func = OwnedObjc::new(Arc::clone(&self.libs), func_raw);

                let mut pipe_err: Id = ptr::null_mut();
                let state_raw = unsafe {
                    self.libs
                        .msg_new_pipeline(self.device, sel_new_pipe, func.raw(), &mut pipe_err)
                };
                if state_raw.is_null() {
                    return Err(format!(
                        "Metal compute pipeline creation failed for `{entry_point}`: {}",
                        self.libs.error_description(pipe_err)
                    ));
                }
                let state = OwnedObjc::new(Arc::clone(&self.libs), state_raw);
                pipelines.push(MetalPipeline {
                    libs: Arc::clone(&self.libs),
                    state: state.into_raw(),
                    binding_count,
                });
            }
            Ok(pipelines)
        }

        /// Releases a compiled Metal compute pipeline (equivalent to `drop(p)`).
        pub fn destroy_pipeline(&self, p: MetalPipeline) {
            drop(p);
        }

        /// Encodes a compute dispatch into the active batched command buffer
        /// without committing or waiting until [`Self::flush`], [`Self::download`],
        /// or [`Self::dispatch`] is called (or `MTL_BATCH_MAX` dispatches are queued).
        pub fn dispatch_batched(
            &mut self,
            pipeline: &MetalPipeline,
            inputs: &[&MetalBuffer],
            output: &mut MetalBuffer,
            groups: (u32, u32, u32),
            threads_per_group: (u32, u32, u32),
        ) -> Result<(), String> {
            let total_bindings = inputs.len() as u32 + 1;
            if total_bindings != pipeline.binding_count {
                return Err(format!(
                    "pipeline expects {} buffer bindings, got {}",
                    pipeline.binding_count, total_bindings
                ));
            }
            if groups.0 == 0 || groups.1 == 0 || groups.2 == 0 {
                return Err(format!(
                    "Metal dispatch groups must all be > 0, got {groups:?}"
                ));
            }
            if threads_per_group.0 == 0 || threads_per_group.1 == 0 || threads_per_group.2 == 0 {
                return Err(format!(
                    "Metal threads_per_group must all be > 0, got {threads_per_group:?}"
                ));
            }

            {
                let _pool = AutoreleasePool::new(&self.libs);
                if self.batch_cmd.is_null() {
                    let cmd_buf = unsafe { self.libs.msg_id(self.command_queue, self.sel_cmd_buf) };
                    if cmd_buf.is_null() {
                        return Err("MTLCommandQueue commandBuffer returned nil".to_string());
                    }
                    let encoder = unsafe { self.libs.msg_id(cmd_buf, self.sel_comp_enc) };
                    if encoder.is_null() {
                        return Err(
                            "MTLCommandBuffer computeCommandEncoder returned nil".to_string()
                        );
                    }
                    unsafe {
                        let _ = self.libs.msg_id(cmd_buf, self.sel_retain);
                        let _ = self.libs.msg_id(encoder, self.sel_retain);
                    }
                    self.batch_cmd = cmd_buf;
                    self.batch_enc = encoder;
                    self.batch_count = 0;
                }

                let encoder = self.batch_enc;
                unsafe {
                    self.libs
                        .msg_void_id(encoder, self.sel_set_pso, pipeline.state);
                    for (i, buf) in inputs.iter().enumerate() {
                        self.libs
                            .msg_set_buffer(encoder, self.sel_set_buf, buf.buffer, 0, i);
                    }
                    self.libs.msg_set_buffer(
                        encoder,
                        self.sel_set_buf,
                        output.buffer,
                        0,
                        inputs.len(),
                    );
                    self.libs.msg_dispatch_threadgroups(
                        encoder,
                        self.sel_dispatch,
                        MtlSize {
                            width: groups.0 as usize,
                            height: groups.1 as usize,
                            depth: groups.2 as usize,
                        },
                        MtlSize {
                            width: threads_per_group.0 as usize,
                            height: threads_per_group.1 as usize,
                            depth: threads_per_group.2 as usize,
                        },
                    );
                }
            }

            self.stats.dispatches += 1;
            self.batch_count += 1;
            if self.batch_count >= MTL_BATCH_MAX {
                self.flush()?;
            }
            Ok(())
        }

        /// Dispatches `pipeline` over read-only `inputs` (bound at `0..inputs.len()`)
        /// and writable `output` (bound at `inputs.len()`) in resident unified memory
        /// with zero host-device copies.
        ///
        /// Taking `output` as `&mut MetalBuffer` enforces Rust's aliasing rules so no
        /// CPU slice view of `output` can remain alive while the GPU writes to it.
        pub fn dispatch(
            &mut self,
            pipeline: &MetalPipeline,
            inputs: &[&MetalBuffer],
            output: &mut MetalBuffer,
            groups: (u32, u32, u32),
            threads_per_group: (u32, u32, u32),
        ) -> Result<(), String> {
            let total_bindings = inputs.len() as u32 + 1;
            if total_bindings != pipeline.binding_count {
                return Err(format!(
                    "pipeline expects {} buffer bindings, got {}",
                    pipeline.binding_count, total_bindings
                ));
            }
            if groups.0 == 0 || groups.1 == 0 || groups.2 == 0 {
                return Err(format!(
                    "Metal dispatch groups must all be > 0, got {groups:?}"
                ));
            }
            if threads_per_group.0 == 0 || threads_per_group.1 == 0 || threads_per_group.2 == 0 {
                return Err(format!(
                    "Metal threads_per_group must all be > 0, got {threads_per_group:?}"
                ));
            }
            self.flush()?;
            let _pool = AutoreleasePool::new(&self.libs);

            let cmd_buf = unsafe {
                self.libs
                    .msg_id(self.command_queue, self.sel_cmd_buf_unretained)
            };
            if cmd_buf.is_null() {
                return Err("MTLCommandQueue commandBuffer returned nil".to_string());
            }

            let encoder = unsafe { self.libs.msg_id(cmd_buf, self.sel_comp_enc) };
            if encoder.is_null() {
                return Err("MTLCommandBuffer computeCommandEncoder returned nil".to_string());
            }

            unsafe {
                self.libs
                    .msg_void_id(encoder, self.sel_set_pso, pipeline.state);
                for (i, buf) in inputs.iter().enumerate() {
                    self.libs
                        .msg_set_buffer(encoder, self.sel_set_buf, buf.buffer, 0, i);
                }
                self.libs
                    .msg_set_buffer(encoder, self.sel_set_buf, output.buffer, 0, inputs.len());
                self.libs.msg_dispatch_threadgroups(
                    encoder,
                    self.sel_dispatch,
                    MtlSize {
                        width: groups.0 as usize,
                        height: groups.1 as usize,
                        depth: groups.2 as usize,
                    },
                    MtlSize {
                        width: threads_per_group.0 as usize,
                        height: threads_per_group.1 as usize,
                        depth: threads_per_group.2 as usize,
                    },
                );
                self.libs.msg_void(encoder, self.sel_end_enc);
                self.libs.msg_void(cmd_buf, self.sel_commit);
                self.libs.msg_void(cmd_buf, self.sel_wait);
            }

            let status = unsafe { self.libs.msg_usize(cmd_buf, self.sel_status) };
            if status == MTL_COMMAND_BUFFER_STATUS_ERROR {
                let err = unsafe { self.libs.msg_id(cmd_buf, self.sel_error) };
                return Err(format!(
                    "Metal command buffer execution failed: {}",
                    self.libs.error_description(err)
                ));
            }

            self.stats.dispatches += 1;
            Ok(())
        }

        /// Dispatches `pipeline` binding each `(buffer, byte_offset)` pair at
        /// its binding index `0..buffers.len()`.
        ///
        /// Multiple bindings (including both inputs and output) may reference
        /// disjoint byte ranges of a single pre-allocated workspace `MTLBuffer`
        /// planned by `scalar::workspace::plan_workspace`.
        pub fn dispatch_with_offsets(
            &mut self,
            pipeline: &MetalPipeline,
            buffers: &[(&MetalBuffer, usize)],
            groups: (u32, u32, u32),
            threads_per_group: (u32, u32, u32),
        ) -> Result<(), String> {
            let total_bindings = buffers.len() as u32;
            if total_bindings != pipeline.binding_count {
                return Err(format!(
                    "pipeline expects {} buffer bindings, got {}",
                    pipeline.binding_count, total_bindings
                ));
            }
            if groups.0 == 0 || groups.1 == 0 || groups.2 == 0 {
                return Err(format!(
                    "Metal dispatch groups must all be > 0, got {groups:?}"
                ));
            }
            if threads_per_group.0 == 0 || threads_per_group.1 == 0 || threads_per_group.2 == 0 {
                return Err(format!(
                    "Metal threads_per_group must all be > 0, got {threads_per_group:?}"
                ));
            }
            self.flush()?;
            let _pool = AutoreleasePool::new(&self.libs);

            let cmd_buf = unsafe {
                self.libs
                    .msg_id(self.command_queue, self.sel_cmd_buf_unretained)
            };
            if cmd_buf.is_null() {
                return Err("MTLCommandQueue commandBuffer returned nil".to_string());
            }

            let encoder = unsafe { self.libs.msg_id(cmd_buf, self.sel_comp_enc) };
            if encoder.is_null() {
                return Err("MTLCommandBuffer computeCommandEncoder returned nil".to_string());
            }

            unsafe {
                self.libs
                    .msg_void_id(encoder, self.sel_set_pso, pipeline.state);
                for (i, &(buf, offset)) in buffers.iter().enumerate() {
                    self.libs
                        .msg_set_buffer(encoder, self.sel_set_buf, buf.buffer, offset, i);
                }
                self.libs.msg_dispatch_threadgroups(
                    encoder,
                    self.sel_dispatch,
                    MtlSize {
                        width: groups.0 as usize,
                        height: groups.1 as usize,
                        depth: groups.2 as usize,
                    },
                    MtlSize {
                        width: threads_per_group.0 as usize,
                        height: threads_per_group.1 as usize,
                        depth: threads_per_group.2 as usize,
                    },
                );
                self.libs.msg_void(encoder, self.sel_end_enc);
                self.libs.msg_void(cmd_buf, self.sel_commit);
                self.libs.msg_void(cmd_buf, self.sel_wait);
            }

            let status = unsafe { self.libs.msg_usize(cmd_buf, self.sel_status) };
            if status == MTL_COMMAND_BUFFER_STATUS_ERROR {
                let err = unsafe { self.libs.msg_id(cmd_buf, self.sel_error) };
                return Err(format!(
                    "Metal command buffer execution failed: {}",
                    self.libs.error_description(err)
                ));
            }

            self.stats.dispatches += 1;
            Ok(())
        }

        /// Convenience one-shot execution: populates shared input buffers, compiles
        /// and dispatches `kernel`, reads back the output buffer, and releases all
        /// temporary resources.
        pub fn run_kernel(
            &mut self,
            kernel: &CompiledMslKernel,
            inputs: &[&[u8]],
        ) -> Result<Vec<u8>, String> {
            let pipeline = self.compile_pipeline(kernel)?;
            let mut dev_inputs = Vec::with_capacity(inputs.len());
            for bytes in inputs {
                dev_inputs.push(self.upload(bytes)?);
            }
            let out_bytes = (kernel.spec.output.len as usize)
                * (kernel.spec.output.element.byte_stride() as usize);
            let mut dev_out = self.alloc_buffer(out_bytes)?;

            let refs: Vec<&MetalBuffer> = dev_inputs.iter().collect();
            let res = self
                .dispatch(
                    &pipeline,
                    &refs,
                    &mut dev_out,
                    kernel.dispatch_groups(),
                    kernel.threads_per_threadgroup(),
                )
                .and_then(|()| self.download(&dev_out));
            for b in dev_inputs {
                self.destroy_buffer(b);
            }
            self.destroy_buffer(dev_out);
            res
        }

        /// Creates a persistent 2D RGBA8 Metal texture (`MTLTexture`) initialized
        /// with `rgba8` (`width * height * 4` bytes, top-to-bottom row order).
        pub fn create_texture_rgba8(
            &mut self,
            width: u32,
            height: u32,
            rgba8: &[u8],
        ) -> Result<MetalTexture, String> {
            if width == 0 || height == 0 {
                return Err(format!("invalid texture dimensions {width}x{height}"));
            }
            let expected = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(|| "texture byte length overflow".to_string())?;
            if rgba8.len() != expected {
                return Err(format!(
                    "texture byte length {} does not match {}x{}x4",
                    rgba8.len(),
                    width,
                    height
                ));
            }
            let pool_libs = Arc::clone(&self.libs);
            let _pool = AutoreleasePool::new(&pool_libs);

            let tex_desc_cls = self.libs.class(c"MTLTextureDescriptor");
            if tex_desc_cls.is_null() {
                return Err("MTLTextureDescriptor class not found".to_string());
            }
            let sel_tex2d = self
                .libs
                .sel(c"texture2DDescriptorWithPixelFormat:width:height:mipmapped:");
            let tex_desc = unsafe {
                self.libs.msg_tex2d_desc(
                    tex_desc_cls,
                    sel_tex2d,
                    MTL_PIXEL_FORMAT_RGBA8_UNORM,
                    width as usize,
                    height as usize,
                    0,
                )
            };
            if tex_desc.is_null() {
                return Err("MTLTextureDescriptor creation returned nil".to_string());
            }
            unsafe {
                self.libs.msg_void_usize(
                    tex_desc,
                    self.libs.sel(c"setUsage:"),
                    MTL_TEXTURE_USAGE_SHADER_READ_WRITE,
                );
                self.libs.msg_void_usize(
                    tex_desc,
                    self.libs.sel(c"setStorageMode:"),
                    MTL_STORAGE_MODE_SHARED,
                );
            }
            let texture = unsafe {
                self.libs.msg_id_id(
                    self.device,
                    self.libs.sel(c"newTextureWithDescriptor:"),
                    tex_desc,
                )
            };
            if texture.is_null() {
                return Err("MTLDevice newTextureWithDescriptor: returned nil".to_string());
            }
            let mut tex = MetalTexture {
                texture,
                width,
                height,
                iosurface_id: None,
                libs: Arc::clone(&self.libs),
            };
            self.update_texture_rgba8(&mut tex, rgba8)?;
            Ok(tex)
        }

        /// Imports a cross-process `IOSurface` by global ID as a zero-copy 2D
        /// `RGBA8Unorm` `MTLTexture` (`MTLStorageModeShared`, shader-readable).
        pub fn create_texture_from_iosurface(
            &mut self,
            width: u32,
            height: u32,
            iosurface_id: u32,
        ) -> Result<MetalTexture, String> {
            if width == 0 || height == 0 || iosurface_id == 0 {
                return Err(
                    "IOSurface texture requires positive dimensions and non-zero ID".to_string(),
                );
            }
            let (Some(lookup), Some(cf_release)) =
                (self.libs.iosurface_lookup, self.libs.cf_release)
            else {
                return Err("IOSurfaceLookup/CFRelease unavailable".to_string());
            };
            let surface = unsafe { lookup(iosurface_id) };
            if surface.is_null() {
                return Err(format!("IOSurfaceLookup({iosurface_id}) returned null"));
            }
            let pool_libs = Arc::clone(&self.libs);
            let _pool = AutoreleasePool::new(&pool_libs);

            let tex_desc_cls = self.libs.class(c"MTLTextureDescriptor");
            if tex_desc_cls.is_null() {
                unsafe { cf_release(surface) };
                return Err("MTLTextureDescriptor class not found".to_string());
            }
            let sel_tex2d = self
                .libs
                .sel(c"texture2DDescriptorWithPixelFormat:width:height:mipmapped:");
            let tex_desc = unsafe {
                self.libs.msg_tex2d_desc(
                    tex_desc_cls,
                    sel_tex2d,
                    MTL_PIXEL_FORMAT_RGBA8_UNORM,
                    width as usize,
                    height as usize,
                    0,
                )
            };
            if tex_desc.is_null() {
                unsafe { cf_release(surface) };
                return Err("MTLTextureDescriptor creation returned nil".to_string());
            }
            unsafe {
                self.libs.msg_void_usize(
                    tex_desc,
                    self.libs.sel(c"setUsage:"),
                    MTL_TEXTURE_USAGE_SHADER_READ,
                );
                self.libs.msg_void_usize(
                    tex_desc,
                    self.libs.sel(c"setStorageMode:"),
                    MTL_STORAGE_MODE_SHARED,
                );
            }
            let texture = unsafe {
                self.libs.msg_new_tex_iosurface(
                    self.device,
                    self.libs.sel(c"newTextureWithDescriptor:iosurface:plane:"),
                    tex_desc,
                    surface,
                    0,
                )
            };
            unsafe { cf_release(surface) };
            if texture.is_null() {
                return Err(
                    "MTLDevice newTextureWithDescriptor:iosurface:plane: returned nil".to_string(),
                );
            }
            Ok(MetalTexture {
                texture,
                width,
                height,
                iosurface_id: Some(iosurface_id),
                libs: Arc::clone(&self.libs),
            })
        }

        /// Replaces the contents of an existing 2D RGBA8 `MTLTexture` in place.
        pub fn update_texture_rgba8(
            &mut self,
            tex: &mut MetalTexture,
            rgba8: &[u8],
        ) -> Result<(), String> {
            let expected = (tex.width as usize) * (tex.height as usize) * 4;
            if rgba8.len() != expected {
                return Err(format!(
                    "texture update byte length {} does not match {}x{}x4",
                    rgba8.len(),
                    tex.width,
                    tex.height
                ));
            }
            // Wait for any in-flight present or pending compute batch before
            // overwriting shared texture memory from the CPU.
            self.flush()?;
            let region = MtlRegion {
                origin: MtlOrigin { x: 0, y: 0, z: 0 },
                size: MtlSize {
                    width: tex.width as usize,
                    height: tex.height as usize,
                    depth: 1,
                },
            };
            let sel_replace = self
                .libs
                .sel(c"replaceRegion:mipmapLevel:withBytes:bytesPerRow:");
            unsafe {
                self.libs.msg_replace_region(
                    tex.texture,
                    sel_replace,
                    region,
                    0,
                    rgba8.as_ptr().cast::<c_void>(),
                    (tex.width as usize) * 4,
                );
            }
            Ok(())
        }

        fn blit_rgb_pipeline_state(&mut self) -> Result<Id, String> {
            if !self.blit_rgb_pso.is_null() {
                return Ok(self.blit_rgb_pso);
            }
            let pipeline = self.compile_pipeline_raw(
                BLIT_RGB_F32_TO_RGBA8_MSL_SOURCE,
                "smith_blit_rgb_f32_to_rgba8",
                2,
            )?;
            let state = pipeline.state;
            unsafe {
                let _ = self.libs.msg_id(state, self.sel_retain);
            }
            drop(pipeline);
            self.blit_rgb_pso = state;
            Ok(state)
        }

        /// Converts a GPU-resident `[h, w, 3]f32` `MetalBuffer` directly into a
        /// 2D `RGBA8Unorm` `MetalTexture` on the GPU with zero host readback and
        /// zero CPU re-upload.
        ///
        /// Encoded directly into the active batched compute encoder so it orders
        /// seamlessly after preceding compute dispatches and is flushed before
        /// subsequent render/present passes.
        pub fn blit_buffer_to_texture(
            &mut self,
            tex: &mut MetalTexture,
            buf: &MetalBuffer,
        ) -> Result<(), String> {
            let expected = (tex.width as usize)
                .checked_mul(tex.height as usize)
                .and_then(|n| n.checked_mul(12))
                .ok_or_else(|| "blit buffer byte length overflow".to_string())?;
            if buf.byte_len() != expected {
                return Err(format!(
                    "blit buffer byte length {} does not match {}x{}x3xf32 ({} bytes)",
                    buf.byte_len(),
                    tex.width,
                    tex.height,
                    expected
                ));
            }
            // Wait for any in-flight present command buffer that may still be
            // sampling `tex`, without flushing the active compute batch that may
            // have just produced `buf`.
            self.wait_for_present()?;
            let pso = self.blit_rgb_pipeline_state()?;

            if self.batch_cmd.is_null() {
                let _pool = AutoreleasePool::new(&self.libs);
                let cmd_buf = unsafe { self.libs.msg_id(self.command_queue, self.sel_cmd_buf) };
                if cmd_buf.is_null() {
                    return Err("MTLCommandQueue commandBuffer returned nil".to_string());
                }
                let encoder = unsafe { self.libs.msg_id(cmd_buf, self.sel_comp_enc) };
                if encoder.is_null() {
                    return Err("MTLCommandBuffer computeCommandEncoder returned nil".to_string());
                }
                unsafe {
                    let _ = self.libs.msg_id(cmd_buf, self.sel_retain);
                    let _ = self.libs.msg_id(encoder, self.sel_retain);
                }
                self.batch_cmd = cmd_buf;
                self.batch_enc = encoder;
                self.batch_count = 0;
            }

            let dims: [u32; 2] = [tex.width, tex.height];
            let groups_x = tex.width.div_ceil(16) as usize;
            let groups_y = tex.height.div_ceil(16) as usize;
            let encoder = self.batch_enc;
            unsafe {
                self.libs.msg_void_id(encoder, self.sel_set_pso, pso);
                self.libs
                    .msg_set_buffer(encoder, self.sel_set_buf, buf.buffer, 0, 0);
                self.libs.msg_set_bytes(
                    encoder,
                    self.sel_set_bytes,
                    dims.as_ptr().cast::<c_void>(),
                    std::mem::size_of::<[u32; 2]>(),
                    1,
                );
                self.libs
                    .msg_set_fragment_texture(encoder, self.sel_set_tex, tex.texture, 0);
                self.libs.msg_dispatch_threadgroups(
                    encoder,
                    self.sel_dispatch,
                    MtlSize {
                        width: groups_x,
                        height: groups_y,
                        depth: 1,
                    },
                    MtlSize {
                        width: 16,
                        height: 16,
                        depth: 1,
                    },
                );
            }

            self.stats.dispatches += 1;
            self.batch_count += 1;
            if self.batch_count >= MTL_BATCH_MAX {
                self.flush()?;
            }
            Ok(())
        }

        fn textured_quad_pipeline_state(&mut self, pixel_format: usize) -> Result<Id, String> {
            let cached = if pixel_format == MTL_PIXEL_FORMAT_BGRA8_UNORM {
                self.tex_quad_rps_bgra8
            } else {
                self.tex_quad_rps_rgba8
            };
            if !cached.is_null() {
                return Ok(cached);
            }
            let sel_new_lib = self.libs.sel(c"newLibraryWithSource:options:error:");
            let sel_new_fn = self.libs.sel(c"newFunctionWithName:");
            let sel_alloc = self.libs.sel(c"alloc");
            let sel_init = self.libs.sel(c"init");
            let sel_new_rps = self
                .libs
                .sel(c"newRenderPipelineStateWithDescriptor:error:");
            let sel_sub = self.libs.sel(c"objectAtIndexedSubscript:");

            let src_ns = self.libs.ns_string(TEXTURED_QUAD_MSL_SOURCE)?;
            let mut err: Id = ptr::null_mut();
            let library_raw = unsafe {
                self.libs.msg_new_library(
                    self.device,
                    sel_new_lib,
                    src_ns,
                    ptr::null_mut(),
                    &mut err,
                )
            };
            if library_raw.is_null() {
                return Err(format!(
                    "Metal textured-quad shader compilation failed: {}",
                    self.libs.error_description(err)
                ));
            }
            let library = OwnedObjc::new(Arc::clone(&self.libs), library_raw);

            let vs_ns = self.libs.ns_string("smith_tex_quad_vs")?;
            let vs_fn_raw = unsafe { self.libs.msg_id_id(library.raw(), sel_new_fn, vs_ns) };
            if vs_fn_raw.is_null() {
                return Err("Metal textured-quad vertex function not found".to_string());
            }
            let vs_fn = OwnedObjc::new(Arc::clone(&self.libs), vs_fn_raw);

            let fs_ns = self.libs.ns_string("smith_tex_quad_fs")?;
            let fs_fn_raw = unsafe { self.libs.msg_id_id(library.raw(), sel_new_fn, fs_ns) };
            if fs_fn_raw.is_null() {
                return Err("Metal textured-quad fragment function not found".to_string());
            }
            let fs_fn = OwnedObjc::new(Arc::clone(&self.libs), fs_fn_raw);

            let vd_cls = self.libs.class(c"MTLVertexDescriptor");
            let vd = unsafe { self.libs.msg_id(vd_cls, self.libs.sel(c"vertexDescriptor")) };
            let vd_attrs = unsafe { self.libs.msg_id(vd, self.libs.sel(c"attributes")) };
            let sel_set_fmt = self.libs.sel(c"setFormat:");
            let sel_set_off = self.libs.sel(c"setOffset:");
            let sel_set_buf_idx = self.libs.sel(c"setBufferIndex:");
            unsafe {
                let attr0 = self.libs.msg_id_usize(vd_attrs, sel_sub, 0);
                self.libs
                    .msg_void_usize(attr0, sel_set_fmt, MTL_VERTEX_FORMAT_FLOAT2);
                self.libs.msg_void_usize(attr0, sel_set_off, 0);
                self.libs.msg_void_usize(attr0, sel_set_buf_idx, 0);
                let attr1 = self.libs.msg_id_usize(vd_attrs, sel_sub, 1);
                self.libs
                    .msg_void_usize(attr1, sel_set_fmt, MTL_VERTEX_FORMAT_FLOAT2);
                self.libs.msg_void_usize(attr1, sel_set_off, 8);
                self.libs.msg_void_usize(attr1, sel_set_buf_idx, 0);
                let vd_layouts = self.libs.msg_id(vd, self.libs.sel(c"layouts"));
                let layout0 = self.libs.msg_id_usize(vd_layouts, sel_sub, 0);
                self.libs
                    .msg_void_usize(layout0, self.libs.sel(c"setStride:"), 16);
            }

            let rp_cls = self.libs.class(c"MTLRenderPipelineDescriptor");
            let rp_alloc = unsafe { self.libs.msg_id(rp_cls, sel_alloc) };
            let rp_desc = OwnedObjc::new(Arc::clone(&self.libs), unsafe {
                self.libs.msg_id(rp_alloc, sel_init)
            });
            unsafe {
                self.libs.msg_void_id(
                    rp_desc.raw(),
                    self.libs.sel(c"setVertexFunction:"),
                    vs_fn.raw(),
                );
                self.libs.msg_void_id(
                    rp_desc.raw(),
                    self.libs.sel(c"setFragmentFunction:"),
                    fs_fn.raw(),
                );
                self.libs
                    .msg_void_id(rp_desc.raw(), self.libs.sel(c"setVertexDescriptor:"), vd);
                let rp_colors = self
                    .libs
                    .msg_id(rp_desc.raw(), self.libs.sel(c"colorAttachments"));
                let rp_c0 = self.libs.msg_id_usize(rp_colors, sel_sub, 0);
                self.libs
                    .msg_void_usize(rp_c0, self.libs.sel(c"setPixelFormat:"), pixel_format);
            }
            let mut pipe_err: Id = ptr::null_mut();
            let state = unsafe {
                self.libs
                    .msg_new_pipeline(self.device, sel_new_rps, rp_desc.raw(), &mut pipe_err)
            };
            drop(rp_desc);
            drop(fs_fn);
            drop(vs_fn);
            drop(library);
            if state.is_null() {
                return Err(format!(
                    "Metal textured-quad pipeline creation failed: {}",
                    self.libs.error_description(pipe_err)
                ));
            }
            if pixel_format == MTL_PIXEL_FORMAT_BGRA8_UNORM {
                self.tex_quad_rps_bgra8 = state;
            } else {
                self.tex_quad_rps_rgba8 = state;
            }
            Ok(state)
        }

        fn mesh_pipeline_state(
            &mut self,
            draw: &MslOffscreenDraw<'_>,
            pixel_format: usize,
        ) -> Result<Id, String> {
            let key = MeshPipelineKey::from_pipeline(draw.pipeline, pixel_format);
            if let Some(&state) = self.mesh_pipelines.get(&key) {
                return Ok(state);
            }
            let state = self.compile_mesh_pipeline_state(draw, pixel_format)?;
            self.mesh_pipelines.insert(key, state);
            self.render_pipeline_compiles += 1;
            Ok(state)
        }

        fn compile_mesh_pipeline_state(
            &self,
            draw: &MslOffscreenDraw<'_>,
            pixel_format: usize,
        ) -> Result<Id, String> {
            let spec = &draw.pipeline.spec;
            let sel_new_lib = self.libs.sel(c"newLibraryWithSource:options:error:");
            let sel_new_fn = self.libs.sel(c"newFunctionWithName:");
            let sel_alloc = self.libs.sel(c"alloc");
            let sel_init = self.libs.sel(c"init");
            let sel_new_rps = self
                .libs
                .sel(c"newRenderPipelineStateWithDescriptor:error:");
            let sel_sub = self.libs.sel(c"objectAtIndexedSubscript:");

            let src_ns = self.libs.ns_string(&draw.pipeline.source)?;
            let mut err: Id = ptr::null_mut();
            let library_raw = unsafe {
                self.libs.msg_new_library(
                    self.device,
                    sel_new_lib,
                    src_ns,
                    ptr::null_mut(),
                    &mut err,
                )
            };
            if library_raw.is_null() {
                return Err(format!(
                    "Metal graphics shader compilation failed: {}",
                    self.libs.error_description(err)
                ));
            }
            let library = OwnedObjc::new(Arc::clone(&self.libs), library_raw);

            let vs_ns = self.libs.ns_string(&draw.pipeline.vertex_entry)?;
            let vs_fn_raw = unsafe { self.libs.msg_id_id(library.raw(), sel_new_fn, vs_ns) };
            if vs_fn_raw.is_null() {
                return Err(format!(
                    "Metal vertex function `{}` not found",
                    draw.pipeline.vertex_entry
                ));
            }
            let vs_fn = OwnedObjc::new(Arc::clone(&self.libs), vs_fn_raw);

            let fs_ns = self.libs.ns_string(&draw.pipeline.fragment_entry)?;
            let fs_fn_raw = unsafe { self.libs.msg_id_id(library.raw(), sel_new_fn, fs_ns) };
            if fs_fn_raw.is_null() {
                return Err(format!(
                    "Metal fragment function `{}` not found",
                    draw.pipeline.fragment_entry
                ));
            }
            let fs_fn = OwnedObjc::new(Arc::clone(&self.libs), fs_fn_raw);

            let vd_cls = self.libs.class(c"MTLVertexDescriptor");
            let vd = unsafe { self.libs.msg_id(vd_cls, self.libs.sel(c"vertexDescriptor")) };
            let vd_attrs = unsafe { self.libs.msg_id(vd, self.libs.sel(c"attributes")) };
            let sel_set_fmt = self.libs.sel(c"setFormat:");
            let sel_set_off = self.libs.sel(c"setOffset:");
            let sel_set_buf_idx = self.libs.sel(c"setBufferIndex:");
            for field in &spec.vertex_fields {
                let attr = unsafe {
                    self.libs
                        .msg_id_usize(vd_attrs, sel_sub, field.location as usize)
                };
                unsafe {
                    self.libs.msg_void_usize(
                        attr,
                        sel_set_fmt,
                        shader_type_mtl_vertex_format(field.ty),
                    );
                    self.libs
                        .msg_void_usize(attr, sel_set_off, field.offset as usize);
                    self.libs.msg_void_usize(attr, sel_set_buf_idx, 0);
                }
            }
            let vd_layouts = unsafe { self.libs.msg_id(vd, self.libs.sel(c"layouts")) };
            let layout0 = unsafe { self.libs.msg_id_usize(vd_layouts, sel_sub, 0) };
            unsafe {
                self.libs.msg_void_usize(
                    layout0,
                    self.libs.sel(c"setStride:"),
                    spec.vertex_stride as usize,
                );
            }

            let rp_cls = self.libs.class(c"MTLRenderPipelineDescriptor");
            let rp_alloc = unsafe { self.libs.msg_id(rp_cls, sel_alloc) };
            let rp_desc = OwnedObjc::new(Arc::clone(&self.libs), unsafe {
                self.libs.msg_id(rp_alloc, sel_init)
            });
            unsafe {
                self.libs.msg_void_id(
                    rp_desc.raw(),
                    self.libs.sel(c"setVertexFunction:"),
                    vs_fn.raw(),
                );
                self.libs.msg_void_id(
                    rp_desc.raw(),
                    self.libs.sel(c"setFragmentFunction:"),
                    fs_fn.raw(),
                );
                self.libs
                    .msg_void_id(rp_desc.raw(), self.libs.sel(c"setVertexDescriptor:"), vd);
                let rp_colors = self
                    .libs
                    .msg_id(rp_desc.raw(), self.libs.sel(c"colorAttachments"));
                let rp_c0 = self.libs.msg_id_usize(rp_colors, sel_sub, 0);
                self.libs
                    .msg_void_usize(rp_c0, self.libs.sel(c"setPixelFormat:"), pixel_format);
            }

            let mut pipe_err: Id = ptr::null_mut();
            let state = unsafe {
                self.libs
                    .msg_new_pipeline(self.device, sel_new_rps, rp_desc.raw(), &mut pipe_err)
            };
            drop(rp_desc);
            drop(fs_fn);
            drop(vs_fn);
            drop(library);
            if state.is_null() {
                return Err(format!(
                    "Metal render pipeline creation failed: {}",
                    self.libs.error_description(pipe_err)
                ));
            }
            Ok(state)
        }

        /// Executes a headless offscreen `MTLRenderPassDescriptor` into an
        /// `MTLPixelFormatRGBA8Unorm` `MTLStorageModePrivate` render target
        /// texture of size `width x height`, clears to `clear_color`, executes
        /// all `draws`, blits into a shared `MetalBuffer`, and reads back
        /// `width * height * 4` RGBA8 bytes (top-to-bottom row order, clip-space
        /// +Y pointing up).
        pub fn render_offscreen(
            &mut self,
            width: u32,
            height: u32,
            clear_color: [f32; 4],
            draws: &[MslOffscreenDraw<'_>],
        ) -> Result<Vec<u8>, String> {
            let ops: Vec<MslFrameOp<'_>> = draws
                .iter()
                .map(|d| {
                    MslFrameOp::Mesh(MslOffscreenDraw {
                        pipeline: d.pipeline,
                        vertex_bytes: d.vertex_bytes,
                        vertex_count: d.vertex_count,
                        uniform_bytes: d.uniform_bytes,
                    })
                })
                .collect();
            self.render_offscreen_ops(width, height, clear_color, &ops)
        }

        /// Executes an ordered sequence of mesh and 2D textured-quad draws into
        /// an offscreen RGBA8 render target and reads back the pixels.
        pub fn render_offscreen_ops(
            &mut self,
            width: u32,
            height: u32,
            clear_color: [f32; 4],
            ops: &[MslFrameOp<'_>],
        ) -> Result<Vec<u8>, String> {
            if width == 0 || height == 0 {
                return Err(format!("invalid offscreen dimensions {width}x{height}"));
            }
            // Flush any open compute batch (and any in-flight present) before
            // allocating a new command buffer on the same FIFO `MTLCommandQueue`.
            self.flush()?;
            let pool_libs = Arc::clone(&self.libs);
            let _pool = AutoreleasePool::new(&pool_libs);

            // 1. Create offscreen RGBA8Unorm private render-target texture.
            let tex_desc_cls = self.libs.class(c"MTLTextureDescriptor");
            if tex_desc_cls.is_null() {
                return Err("MTLTextureDescriptor class not found".to_string());
            }
            let sel_tex2d = self
                .libs
                .sel(c"texture2DDescriptorWithPixelFormat:width:height:mipmapped:");
            let tex_desc = unsafe {
                self.libs.msg_tex2d_desc(
                    tex_desc_cls,
                    sel_tex2d,
                    MTL_PIXEL_FORMAT_RGBA8_UNORM,
                    width as usize,
                    height as usize,
                    0,
                )
            };
            if tex_desc.is_null() {
                return Err("MTLTextureDescriptor creation returned nil".to_string());
            }
            unsafe {
                self.libs.msg_void_usize(
                    tex_desc,
                    self.libs.sel(c"setUsage:"),
                    MTL_TEXTURE_USAGE_RENDER_AND_READ,
                );
                self.libs.msg_void_usize(
                    tex_desc,
                    self.libs.sel(c"setStorageMode:"),
                    MTL_STORAGE_MODE_PRIVATE,
                );
            }
            let texture = unsafe {
                self.libs.msg_id_id(
                    self.device,
                    self.libs.sel(c"newTextureWithDescriptor:"),
                    tex_desc,
                )
            };
            if texture.is_null() {
                return Err("MTLDevice newTextureWithDescriptor: returned nil".to_string());
            }

            // 2. Configure render pass descriptor.
            let rpd_cls = self.libs.class(c"MTLRenderPassDescriptor");
            let rpd = unsafe {
                self.libs
                    .msg_id(rpd_cls, self.libs.sel(c"renderPassDescriptor"))
            };
            if rpd.is_null() {
                unsafe { self.libs.release(texture) };
                return Err("MTLRenderPassDescriptor renderPassDescriptor returned nil".to_string());
            }
            let color_attachments =
                unsafe { self.libs.msg_id(rpd, self.libs.sel(c"colorAttachments")) };
            let attach0 = unsafe {
                self.libs.msg_id_usize(
                    color_attachments,
                    self.libs.sel(c"objectAtIndexedSubscript:"),
                    0,
                )
            };
            unsafe {
                self.libs
                    .msg_void_id(attach0, self.libs.sel(c"setTexture:"), texture);
                self.libs.msg_void_usize(
                    attach0,
                    self.libs.sel(c"setLoadAction:"),
                    MTL_LOAD_ACTION_CLEAR,
                );
                self.libs.msg_void_usize(
                    attach0,
                    self.libs.sel(c"setStoreAction:"),
                    MTL_STORE_ACTION_STORE,
                );
                self.libs.msg_set_clear_color(
                    attach0,
                    self.libs.sel(c"setClearColor:"),
                    MtlClearColor {
                        red: f64::from(clear_color[0]),
                        green: f64::from(clear_color[1]),
                        blue: f64::from(clear_color[2]),
                        alpha: f64::from(clear_color[3]),
                    },
                );
            }

            // 3. Prepare draw calls (meshes and 2-triangle textured quads).
            struct PreparedMslOp {
                state: Id,
                vertex_buf: MetalBuffer,
                uniform_buf: Option<MetalBuffer>,
                fragment_tex: Id,
                vertex_count: usize,
            }
            let mut prepared: Vec<PreparedMslOp> = Vec::with_capacity(ops.len());

            let render_res: Result<Vec<u8>, String> = (|| {
                for op in ops {
                    match op {
                        MslFrameOp::Mesh(draw) => {
                            let spec = &draw.pipeline.spec;
                            let state =
                                self.mesh_pipeline_state(draw, MTL_PIXEL_FORMAT_RGBA8_UNORM)?;
                            let vertex_buf = self.upload(draw.vertex_bytes)?;
                            let uniform_buf = if !spec.uniform_fields.is_empty() {
                                let mut ubo = draw.uniform_bytes.to_vec();
                                let min_len = (spec.uniform_size as usize).max(16);
                                if ubo.len() < min_len {
                                    ubo.resize(min_len, 0);
                                }
                                Some(self.upload(&ubo)?)
                            } else {
                                None
                            };
                            prepared.push(PreparedMslOp {
                                state,
                                vertex_buf,
                                uniform_buf,
                                fragment_tex: ptr::null_mut(),
                                vertex_count: draw.vertex_count as usize,
                            });
                        }
                        MslFrameOp::Texture(td) => {
                            if !(td.min[0] < td.max[0] && td.min[1] < td.max[1]) {
                                continue;
                            }
                            let state =
                                self.textured_quad_pipeline_state(MTL_PIXEL_FORMAT_RGBA8_UNORM)?;
                            let quad_bytes = textured_quad_vertex_bytes(td.min, td.max);
                            let vertex_buf = self.upload(&quad_bytes)?;
                            prepared.push(PreparedMslOp {
                                state,
                                vertex_buf,
                                uniform_buf: None,
                                fragment_tex: td.texture.texture,
                                vertex_count: 6,
                            });
                        }
                    }
                }

                // 4. Encode render pass and submit.
                let cmd_buf = unsafe {
                    self.libs
                        .msg_id(self.command_queue, self.libs.sel(c"commandBuffer"))
                };
                if cmd_buf.is_null() {
                    return Err("MTLCommandQueue commandBuffer returned nil".to_string());
                }
                let encoder = unsafe {
                    self.libs.msg_id_id(
                        cmd_buf,
                        self.libs.sel(c"renderCommandEncoderWithDescriptor:"),
                        rpd,
                    )
                };
                if encoder.is_null() {
                    return Err(
                        "MTLCommandBuffer renderCommandEncoderWithDescriptor: returned nil"
                            .to_string(),
                    );
                }

                let sel_set_rps = self.libs.sel(c"setRenderPipelineState:");
                let sel_set_vb = self.libs.sel(c"setVertexBuffer:offset:atIndex:");
                let sel_set_fb = self.libs.sel(c"setFragmentBuffer:offset:atIndex:");
                let sel_set_ft = self.libs.sel(c"setFragmentTexture:atIndex:");
                let sel_draw = self.libs.sel(c"drawPrimitives:vertexStart:vertexCount:");
                unsafe {
                    for d in &prepared {
                        self.libs.msg_void_id(encoder, sel_set_rps, d.state);
                        self.libs
                            .msg_set_buffer(encoder, sel_set_vb, d.vertex_buf.buffer, 0, 0);
                        if let Some(ref ubo) = d.uniform_buf {
                            self.libs
                                .msg_set_buffer(encoder, sel_set_vb, ubo.buffer, 0, 1);
                            self.libs
                                .msg_set_buffer(encoder, sel_set_fb, ubo.buffer, 0, 1);
                        }
                        if !d.fragment_tex.is_null() {
                            self.libs.msg_set_fragment_texture(
                                encoder,
                                sel_set_ft,
                                d.fragment_tex,
                                0,
                            );
                        }
                        self.libs.msg_draw_primitives(
                            encoder,
                            sel_draw,
                            MTL_PRIMITIVE_TYPE_TRIANGLE,
                            0,
                            d.vertex_count,
                        );
                    }
                    self.libs.msg_void(encoder, self.libs.sel(c"endEncoding"));
                }

                // 5. Blit private render target texture into a shared MetalBuffer for CPU readback.
                let bytes_per_row = (width as usize) * 4;
                let total_bytes = bytes_per_row * (height as usize);
                let readback = self.alloc_buffer(total_bytes)?;
                let blit = unsafe {
                    self.libs
                        .msg_id(cmd_buf, self.libs.sel(c"blitCommandEncoder"))
                };
                if blit.is_null() {
                    return Err("MTLCommandBuffer blitCommandEncoder returned nil".to_string());
                }
                let sel_copy = self.libs.sel(
                    c"copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:",
                );
                unsafe {
                    self.libs.msg_blit_copy_tex_to_buf(
                        blit,
                        sel_copy,
                        texture,
                        0,
                        0,
                        MtlOrigin { x: 0, y: 0, z: 0 },
                        MtlSize {
                            width: width as usize,
                            height: height as usize,
                            depth: 1,
                        },
                        readback.buffer,
                        0,
                        bytes_per_row,
                        total_bytes,
                    );
                    self.libs.msg_void(blit, self.libs.sel(c"endEncoding"));
                    self.libs.msg_void(cmd_buf, self.libs.sel(c"commit"));
                    self.libs
                        .msg_void(cmd_buf, self.libs.sel(c"waitUntilCompleted"));
                }

                let status = unsafe { self.libs.msg_usize(cmd_buf, self.libs.sel(c"status")) };
                if status == MTL_COMMAND_BUFFER_STATUS_ERROR {
                    let err = unsafe { self.libs.msg_id(cmd_buf, self.libs.sel(c"error")) };
                    return Err(format!(
                        "Metal render command buffer failed: {}",
                        self.libs.error_description(err)
                    ));
                }

                self.download(&readback)
            })();

            for d in prepared {
                drop(d.vertex_buf);
                drop(d.uniform_buf);
            }
            unsafe { self.libs.release(texture) };

            render_res
        }

        /// Acquires the next drawable from a `CAMetalLayer`, clears it to
        /// `clear_color`, executes `draws`, presents the drawable, and waits
        /// for completion while releasing all transient frame resources.
        ///
        /// # Safety
        /// `metal_layer` must be a valid `CAMetalLayer` pointer whose device
        /// matches this `MetalContext`.
        pub unsafe fn present_layer_drawable(
            &mut self,
            metal_layer: *mut c_void,
            clear_color: [f32; 4],
            draws: &[MslOffscreenDraw<'_>],
        ) -> Result<(), String> {
            let ops: Vec<MslFrameOp<'_>> = draws
                .iter()
                .map(|d| {
                    MslFrameOp::Mesh(MslOffscreenDraw {
                        pipeline: d.pipeline,
                        vertex_bytes: d.vertex_bytes,
                        vertex_count: d.vertex_count,
                        uniform_bytes: d.uniform_bytes,
                    })
                })
                .collect();
            unsafe { self.present_layer_drawable_ops(metal_layer, clear_color, &ops) }
        }

        /// Acquires the next drawable from a `CAMetalLayer`, clears it to
        /// `clear_color`, executes ordered mesh and 2D textured-quad draws,
        /// and presents the drawable asynchronously using a triple-buffered
        /// in-flight pipeline (`MAX_IN_FLIGHT_PRESENTS = 3`) so frame N+1
        /// encoding never stalls on frame N `waitUntilCompleted`.
        ///
        /// If `nextDrawable` returns `nil` (for example while the window is
        /// occluded, minimized, or resizing), skips the frame cleanly with
        /// `Ok(())`.
        ///
        /// # Safety
        /// `metal_layer` must be a valid `CAMetalLayer` pointer whose device
        /// matches this `MetalContext`.
        pub unsafe fn present_layer_drawable_ops(
            &mut self,
            metal_layer: *mut c_void,
            clear_color: [f32; 4],
            ops: &[MslFrameOp<'_>],
        ) -> Result<(), String> {
            if metal_layer.is_null() {
                return Err("CAMetalLayer pointer is null".to_string());
            }
            // Flush any open compute batch (preventing FIFO command-queue
            // deadlock), non-blockingly recycle any completed present frames,
            // and only wait on the oldest frame if all 3 triple-buffered
            // in-flight slots are occupied.
            self.flush_compute_batch()?;
            self.reap_completed_presents()?;
            self.wait_oldest_present_if_full()?;

            let pool_libs = Arc::clone(&self.libs);
            let _pool = AutoreleasePool::new(&pool_libs);

            let drawable = unsafe {
                self.libs
                    .msg_id(metal_layer, self.libs.sel(c"nextDrawable"))
            };
            if drawable.is_null() {
                // Window is occluded, minimized, or drawable acquisition timed
                // out; skip this frame gracefully instead of failing.
                return Ok(());
            }
            let texture = unsafe { self.libs.msg_id(drawable, self.libs.sel(c"texture")) };
            if texture.is_null() {
                return Err("CAMetalDrawable texture returned nil".to_string());
            }

            let rpd_cls = self.libs.class(c"MTLRenderPassDescriptor");
            let rpd = unsafe {
                self.libs
                    .msg_id(rpd_cls, self.libs.sel(c"renderPassDescriptor"))
            };
            if rpd.is_null() {
                return Err("MTLRenderPassDescriptor renderPassDescriptor returned nil".to_string());
            }
            let color_attachments =
                unsafe { self.libs.msg_id(rpd, self.libs.sel(c"colorAttachments")) };
            let attach0 = unsafe {
                self.libs.msg_id_usize(
                    color_attachments,
                    self.libs.sel(c"objectAtIndexedSubscript:"),
                    0,
                )
            };
            unsafe {
                self.libs
                    .msg_void_id(attach0, self.libs.sel(c"setTexture:"), texture);
                self.libs.msg_void_usize(
                    attach0,
                    self.libs.sel(c"setLoadAction:"),
                    MTL_LOAD_ACTION_CLEAR,
                );
                self.libs.msg_void_usize(
                    attach0,
                    self.libs.sel(c"setStoreAction:"),
                    MTL_STORE_ACTION_STORE,
                );
                self.libs.msg_set_clear_color(
                    attach0,
                    self.libs.sel(c"setClearColor:"),
                    MtlClearColor {
                        red: f64::from(clear_color[0]),
                        green: f64::from(clear_color[1]),
                        blue: f64::from(clear_color[2]),
                        alpha: f64::from(clear_color[3]),
                    },
                );
            }

            struct PreparedPresentOp {
                state: Id,
                vertex_buf: MetalBuffer,
                uniform_buf: Option<MetalBuffer>,
                fragment_tex: Id,
                vertex_count: usize,
            }
            let mut prepared: Vec<PreparedPresentOp> = Vec::with_capacity(ops.len());
            let mut committed_cmd: Id = ptr::null_mut();

            let present_res: Result<(), String> = (|| {
                for op in ops {
                    match op {
                        MslFrameOp::Mesh(draw) => {
                            let spec = &draw.pipeline.spec;
                            let state =
                                self.mesh_pipeline_state(draw, MTL_PIXEL_FORMAT_BGRA8_UNORM)?;
                            let vertex_buf = self.upload(draw.vertex_bytes)?;
                            let uniform_buf = if !spec.uniform_fields.is_empty() {
                                let mut ubo = draw.uniform_bytes.to_vec();
                                let min_len = (spec.uniform_size as usize).max(16);
                                if ubo.len() < min_len {
                                    ubo.resize(min_len, 0);
                                }
                                Some(self.upload(&ubo)?)
                            } else {
                                None
                            };
                            prepared.push(PreparedPresentOp {
                                state,
                                vertex_buf,
                                uniform_buf,
                                fragment_tex: ptr::null_mut(),
                                vertex_count: draw.vertex_count as usize,
                            });
                        }
                        MslFrameOp::Texture(td) => {
                            if !(td.min[0] < td.max[0] && td.min[1] < td.max[1]) {
                                continue;
                            }
                            let state =
                                self.textured_quad_pipeline_state(MTL_PIXEL_FORMAT_BGRA8_UNORM)?;
                            let quad_bytes = textured_quad_vertex_bytes(td.min, td.max);
                            let vertex_buf = self.upload(&quad_bytes)?;
                            prepared.push(PreparedPresentOp {
                                state,
                                vertex_buf,
                                uniform_buf: None,
                                fragment_tex: td.texture.texture,
                                vertex_count: 6,
                            });
                        }
                    }
                }

                let cmd_buf = unsafe { self.libs.msg_id(self.command_queue, self.sel_cmd_buf) };
                if cmd_buf.is_null() {
                    return Err("MTLCommandQueue commandBuffer returned nil".to_string());
                }
                let encoder = unsafe {
                    self.libs.msg_id_id(
                        cmd_buf,
                        self.libs.sel(c"renderCommandEncoderWithDescriptor:"),
                        rpd,
                    )
                };
                if encoder.is_null() {
                    return Err(
                        "MTLCommandBuffer renderCommandEncoderWithDescriptor: returned nil"
                            .to_string(),
                    );
                }

                let sel_set_rps = self.libs.sel(c"setRenderPipelineState:");
                let sel_set_vb = self.libs.sel(c"setVertexBuffer:offset:atIndex:");
                let sel_set_fb = self.libs.sel(c"setFragmentBuffer:offset:atIndex:");
                let sel_set_ft = self.libs.sel(c"setFragmentTexture:atIndex:");
                let sel_draw = self.libs.sel(c"drawPrimitives:vertexStart:vertexCount:");
                unsafe {
                    for d in &prepared {
                        self.libs.msg_void_id(encoder, sel_set_rps, d.state);
                        self.libs
                            .msg_set_buffer(encoder, sel_set_vb, d.vertex_buf.buffer, 0, 0);
                        if let Some(ref ubo) = d.uniform_buf {
                            self.libs
                                .msg_set_buffer(encoder, sel_set_vb, ubo.buffer, 0, 1);
                            self.libs
                                .msg_set_buffer(encoder, sel_set_fb, ubo.buffer, 0, 1);
                        }
                        if !d.fragment_tex.is_null() {
                            self.libs.msg_set_fragment_texture(
                                encoder,
                                sel_set_ft,
                                d.fragment_tex,
                                0,
                            );
                        }
                        self.libs.msg_draw_primitives(
                            encoder,
                            sel_draw,
                            MTL_PRIMITIVE_TYPE_TRIANGLE,
                            0,
                            d.vertex_count,
                        );
                    }
                    self.libs.msg_void(encoder, self.sel_end_enc);
                    self.libs
                        .msg_void_id(cmd_buf, self.libs.sel(c"presentDrawable:"), drawable);
                    self.libs.msg_void(cmd_buf, self.sel_commit);
                    if prepared.iter().any(|d| !d.fragment_tex.is_null()) {
                        self.libs.msg_void(cmd_buf, self.sel_wait_sched);
                    }
                    let _ = self.libs.msg_id(cmd_buf, self.sel_retain);
                }
                committed_cmd = cmd_buf;
                self.stats.dispatches += 1;
                Ok(())
            })();

            if !committed_cmd.is_null() {
                let mut frame_buffers = Vec::with_capacity(prepared.len() * 2);
                for d in prepared {
                    frame_buffers.push(d.vertex_buf);
                    if let Some(ubo) = d.uniform_buf {
                        frame_buffers.push(ubo);
                    }
                }
                self.present_pipeline.push(InFlightPresent {
                    cmd: committed_cmd,
                    buffers: frame_buffers,
                });
            } else {
                for d in prepared {
                    self.destroy_buffer(d.vertex_buf);
                    if let Some(ubo) = d.uniform_buf {
                        self.destroy_buffer(ubo);
                    }
                }
            }

            present_res
        }
    }

    impl Drop for MetalContext {
        fn drop(&mut self) {
            let _ = self.flush();
            // Release all pooled buffers and Metal objects BEFORE `self.libs`
            // (`Arc<MetalLibs>`) drops, guaranteeing `dlclose` never runs before `release`.
            let mut pool = self.buffer_pool.borrow_mut();
            for entry in pool.ready.drain(..) {
                unsafe { self.libs.release(entry.buffer) };
            }
            for entry in pool.pending_free.drain(..) {
                unsafe { self.libs.release(entry.buffer) };
            }
            drop(pool);
            for (_, state) in self.mesh_pipelines.drain() {
                if !state.is_null() {
                    unsafe { self.libs.release(state) };
                }
            }
            unsafe {
                if !self.tex_quad_rps_rgba8.is_null() {
                    self.libs.release(self.tex_quad_rps_rgba8);
                    self.tex_quad_rps_rgba8 = ptr::null_mut();
                }
                if !self.tex_quad_rps_bgra8.is_null() {
                    self.libs.release(self.tex_quad_rps_bgra8);
                    self.tex_quad_rps_bgra8 = ptr::null_mut();
                }
                if !self.blit_rgb_pso.is_null() {
                    self.libs.release(self.blit_rgb_pso);
                    self.blit_rgb_pso = ptr::null_mut();
                }
                self.libs.release(self.command_queue);
                self.command_queue = ptr::null_mut();
                self.libs.release(self.device);
                self.device = ptr::null_mut();
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::super::msl::CompiledMslKernel;
    use super::{MslFrameOp, MslOffscreenDraw, TransferStats};

    /// A buffer residing in Metal shared unified memory (`MTLResourceStorageModeShared`).
    pub struct MetalBuffer {
        _private: (),
    }

    impl MetalBuffer {
        /// Logical size of the buffer in bytes.
        pub fn byte_len(&self) -> usize {
            0
        }

        /// Zero-copy read-only view of the shared unified memory buffer.
        pub fn as_slice(&self) -> &[u8] {
            &[]
        }

        /// Zero-copy mutable view of the shared unified memory buffer.
        pub fn as_mut_slice(&mut self) -> &mut [u8] {
            &mut []
        }
    }

    /// A compiled Metal compute pipeline state ready to dispatch.
    pub struct MetalPipeline {
        _private: (),
    }

    /// A 2D RGBA8 texture residing in Metal memory (`MTLTexture`).
    pub struct MetalTexture {
        _private: (),
    }

    impl MetalTexture {
        pub fn width(&self) -> u32 {
            0
        }

        pub fn height(&self) -> u32 {
            0
        }

        pub fn iosurface_id(&self) -> Option<u32> {
            None
        }
    }

    /// Live Metal compute context (unavailable on non-macOS platforms).
    pub struct MetalContext {
        _private: (),
    }

    impl MetalContext {
        /// Always returns `None` on non-macOS platforms.
        pub fn new() -> Option<Self> {
            None
        }

        pub fn device_name(&self) -> &str {
            ""
        }

        pub fn device_raw(&self) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }

        pub fn stats(&self) -> TransferStats {
            TransferStats::default()
        }

        pub fn reset_stats(&mut self) {}

        pub fn render_pipeline_compiles(&self) -> usize {
            0
        }

        pub fn pooled_buffer_count(&self) -> usize {
            0
        }

        pub fn pooled_bytes(&self) -> usize {
            0
        }

        pub fn driver_alloc_count(&self) -> usize {
            0
        }

        pub fn pool_hit_count(&self) -> usize {
            0
        }

        pub fn set_pool_limits(&self, _max_entries: usize, _max_bytes: usize) {}

        pub fn pending_free_count(&self) -> usize {
            0
        }

        pub fn alloc_gpu_output_buffer(&self, _size: usize) -> Result<MetalBuffer, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn alloc_buffer(&self, _size: usize) -> Result<MetalBuffer, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn upload(&mut self, _data: &[u8]) -> Result<MetalBuffer, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn flush(&mut self) -> Result<(), String> {
            Ok(())
        }

        pub fn download(&mut self, _buf: &MetalBuffer) -> Result<Vec<u8>, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn destroy_buffer(&self, _buf: MetalBuffer) {}

        pub fn create_texture_rgba8(
            &mut self,
            _width: u32,
            _height: u32,
            _rgba8: &[u8],
        ) -> Result<MetalTexture, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn create_texture_from_iosurface(
            &mut self,
            _width: u32,
            _height: u32,
            _iosurface_id: u32,
        ) -> Result<MetalTexture, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn update_texture_rgba8(
            &mut self,
            _tex: &mut MetalTexture,
            _rgba8: &[u8],
        ) -> Result<(), String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn blit_buffer_to_texture(
            &mut self,
            _tex: &mut MetalTexture,
            _buf: &MetalBuffer,
        ) -> Result<(), String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn compile_pipeline(
            &self,
            _kernel: &CompiledMslKernel,
        ) -> Result<MetalPipeline, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn compile_pipeline_raw(
            &self,
            _source: &str,
            _entry_point: &str,
            _binding_count: u32,
        ) -> Result<MetalPipeline, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn compile_pipelines_from_source(
            &self,
            _source: &str,
            _entries: &[(&str, u32)],
        ) -> Result<Vec<MetalPipeline>, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn destroy_pipeline(&self, _p: MetalPipeline) {}

        pub fn dispatch_batched(
            &mut self,
            _pipeline: &MetalPipeline,
            _inputs: &[&MetalBuffer],
            _output: &mut MetalBuffer,
            _groups: (u32, u32, u32),
            _threads_per_group: (u32, u32, u32),
        ) -> Result<(), String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn dispatch(
            &mut self,
            _pipeline: &MetalPipeline,
            _inputs: &[&MetalBuffer],
            _output: &mut MetalBuffer,
            _groups: (u32, u32, u32),
            _threads_per_group: (u32, u32, u32),
        ) -> Result<(), String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn run_kernel(
            &mut self,
            _kernel: &CompiledMslKernel,
            _inputs: &[&[u8]],
        ) -> Result<Vec<u8>, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn render_offscreen(
            &mut self,
            _width: u32,
            _height: u32,
            _clear_color: [f32; 4],
            _draws: &[MslOffscreenDraw<'_>],
        ) -> Result<Vec<u8>, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn render_offscreen_ops(
            &mut self,
            _width: u32,
            _height: u32,
            _clear_color: [f32; 4],
            _ops: &[MslFrameOp<'_>],
        ) -> Result<Vec<u8>, String> {
            Err("Metal is only available on macOS".to_string())
        }

        /// Always returns `Err` on non-macOS platforms.
        ///
        /// # Safety
        /// No-op on non-macOS platforms.
        pub unsafe fn present_layer_drawable(
            &mut self,
            _metal_layer: *mut std::ffi::c_void,
            _clear_color: [f32; 4],
            _draws: &[MslOffscreenDraw<'_>],
        ) -> Result<(), String> {
            Err("Metal is only available on macOS".to_string())
        }

        /// Always returns `Err` on non-macOS platforms.
        ///
        /// # Safety
        /// No-op on non-macOS platforms.
        pub unsafe fn present_layer_drawable_ops(
            &mut self,
            _metal_layer: *mut std::ffi::c_void,
            _clear_color: [f32; 4],
            _ops: &[MslFrameOp<'_>],
        ) -> Result<(), String> {
            Err("Metal is only available on macOS".to_string())
        }
    }
}

pub use imp::{MetalBuffer, MetalContext, MetalPipeline, MetalTexture};

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::super::msl::CompiledMslGraphicsPipeline;
    use super::super::spirv::{GraphicsPipelineSpec, ShaderField, ShaderType};
    use super::MeshPipelineKey;
    use crate::scalar::Function;

    fn empty_fn() -> Function {
        Function {
            types: Vec::new(),
            results: Vec::new(),
            blocks: Vec::new(),
            cold: false,
            name: String::new(),
        }
    }

    fn sample_pipeline() -> CompiledMslGraphicsPipeline {
        CompiledMslGraphicsPipeline {
            spec: GraphicsPipelineSpec {
                name: "tri".to_string(),
                vertex_fields: vec![
                    ShaderField {
                        name: "pos".to_string(),
                        ty: ShaderType::Vec2,
                        location: 0,
                        offset: 0,
                    },
                    ShaderField {
                        name: "col".to_string(),
                        ty: ShaderType::Vec3,
                        location: 1,
                        offset: 8,
                    },
                ],
                vertex_stride: 20,
                uniform_fields: Vec::new(),
                uniform_size: 0,
                interpolant_fields: Vec::new(),
                vertex_body: empty_fn(),
                fragment_body: empty_fn(),
            },
            vertex_entry: "tri_vs".to_string(),
            fragment_entry: "tri_fs".to_string(),
            source: "vertex void tri_vs() {} fragment void tri_fs() {}".to_string(),
        }
    }

    #[test]
    fn mesh_pipeline_key_distinguishes_all_pipeline_inputs() {
        let base = sample_pipeline();
        let k_base = MeshPipelineKey::from_pipeline(&base, 70);
        assert_eq!(k_base, MeshPipelineKey::from_pipeline(&base, 70));

        // Different pixel format (e.g. RGBA8 vs BGRA8).
        assert_ne!(k_base, MeshPipelineKey::from_pipeline(&base, 80));

        // Different MSL source.
        let mut diff_src = base.clone();
        diff_src.source.push_str(" // v2");
        assert_ne!(k_base, MeshPipelineKey::from_pipeline(&diff_src, 70));

        // Different vertex entry name.
        let mut diff_vs = base.clone();
        diff_vs.vertex_entry = "tri_vs_2".to_string();
        assert_ne!(k_base, MeshPipelineKey::from_pipeline(&diff_vs, 70));

        // Different fragment entry name.
        let mut diff_fs = base.clone();
        diff_fs.fragment_entry = "tri_fs_2".to_string();
        assert_ne!(k_base, MeshPipelineKey::from_pipeline(&diff_fs, 70));

        // Different vertex stride.
        let mut diff_stride = base.clone();
        diff_stride.spec.vertex_stride = 24;
        assert_ne!(k_base, MeshPipelineKey::from_pipeline(&diff_stride, 70));

        // Different vertex field format.
        let mut diff_ty = base.clone();
        diff_ty.spec.vertex_fields[1].ty = ShaderType::Vec4;
        assert_ne!(k_base, MeshPipelineKey::from_pipeline(&diff_ty, 70));

        // Different vertex field offset.
        let mut diff_off = base.clone();
        diff_off.spec.vertex_fields[1].offset = 12;
        assert_ne!(k_base, MeshPipelineKey::from_pipeline(&diff_off, 70));

        // Different vertex field location.
        let mut diff_loc = base.clone();
        diff_loc.spec.vertex_fields[1].location = 2;
        assert_ne!(k_base, MeshPipelineKey::from_pipeline(&diff_loc, 70));
    }

    #[test]
    fn mesh_pipeline_cache_reuses_entries_across_repeated_draws() {
        fn lookup_or_compile(
            cache: &mut HashMap<MeshPipelineKey, usize>,
            compiles: &mut usize,
            pipe: &CompiledMslGraphicsPipeline,
            fmt: usize,
        ) -> usize {
            let key = MeshPipelineKey::from_pipeline(pipe, fmt);
            *cache.entry(key).or_insert_with(|| {
                *compiles += 1;
                *compiles
            })
        }

        let pipe_a = sample_pipeline();
        let mut pipe_b = sample_pipeline();
        pipe_b.source.push_str(" // hud");

        let mut cache: HashMap<MeshPipelineKey, usize> = HashMap::new();
        let mut compiles = 0usize;

        // Simulate 10 frames drawing two pipelines into BGRA8 (window) and RGBA8 (offscreen).
        let id_a_bgra = lookup_or_compile(&mut cache, &mut compiles, &pipe_a, 80);
        let id_b_bgra = lookup_or_compile(&mut cache, &mut compiles, &pipe_b, 80);
        let id_a_rgba = lookup_or_compile(&mut cache, &mut compiles, &pipe_a, 70);
        assert_eq!(compiles, 3);
        assert_ne!(id_a_bgra, id_b_bgra);
        assert_ne!(id_a_bgra, id_a_rgba);

        for _ in 0..10 {
            assert_eq!(
                lookup_or_compile(&mut cache, &mut compiles, &pipe_a, 80),
                id_a_bgra
            );
            assert_eq!(
                lookup_or_compile(&mut cache, &mut compiles, &pipe_b, 80),
                id_b_bgra
            );
            assert_eq!(
                lookup_or_compile(&mut cache, &mut compiles, &pipe_a, 70),
                id_a_rgba
            );
        }
        assert_eq!(compiles, 3);
    }
}
